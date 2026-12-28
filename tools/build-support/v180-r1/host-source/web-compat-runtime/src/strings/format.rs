//! Streaming str.format evaluation over native values. Fields and nested
//! specifications are resolved in Python order; no VM/eval path is involved.
use super::*;
use crate::{convert_formatted_value, format_value, get_item};
mod decimal {
    include!("decimal.rs");
}

#[derive(Default)]
struct Numbering {
    next: usize,
    mode: Option<bool>,
}

enum FormatArguments<'a> {
    Call {
        positional: &'a [Value],
        keywords: &'a [(String, Value)],
    },
    Mapping(&'a Value),
}

fn value_error(message: &str) -> RuntimeError {
    RuntimeError::ValueError(message.into())
}

pub(crate) fn decimal_digit(character: char) -> Option<u32> {
    let point = character as u32;
    let position = decimal::RANGES.partition_point(|(start, _)| *start <= point);
    position.checked_sub(1).and_then(|i| {
        let (start, end) = decimal::RANGES[i];
        (point <= end).then_some(point - start)
    })
}

fn decimal_index(text: &str) -> RuntimeResult<Option<usize>> {
    if text.is_empty() {
        return Ok(None);
    }
    let mut value = 0usize;
    for c in text.chars() {
        let Some(digit) = decimal_digit(c) else {
            return Ok(None);
        };
        value = value
            .checked_mul(10)
            .and_then(|v| v.checked_add(digit as usize))
            .filter(|v| *v <= isize::MAX as usize)
            .ok_or_else(|| value_error("Too many decimal digits in format string"))?;
    }
    Ok(Some(value))
}

pub(crate) fn split_field_name(field: &str) -> RuntimeResult<(&str, Option<usize>)> {
    let first = &field[..field.find(['.', '[']).unwrap_or(field.len())];
    Ok((first, decimal_index(first)?))
}

pub(crate) enum FieldAccess<'a> {
    Attribute(&'a str),
    Item(&'a str, Option<usize>),
}

fn take_char(text: &str, cursor: &mut usize) -> Option<char> {
    let character = text[*cursor..].chars().next()?;
    *cursor += character.len_utf8();
    Some(character)
}

pub(crate) fn next_field_access<'a>(
    field: &'a str,
    cursor: &mut usize,
) -> RuntimeResult<Option<FieldAccess<'a>>> {
    let Some(marker) = take_char(field, cursor) else { return Ok(None) };
    let start = *cursor;
    let access = match marker {
        '.' => {
            *cursor = field[start..].find(['.', '[']).map_or(field.len(), |offset| start + offset);
            if *cursor == start {
                return Err(value_error("Empty attribute in format string"));
            }
            FieldAccess::Attribute(&field[start..*cursor])
        }
        '[' => {
            let Some(offset) = field[start..].find(']') else {
                *cursor = field.len();
                return Err(value_error("Missing ']' in format string"));
            };
            let end = start + offset;
            *cursor = end + 1;
            let key = &field[start..end];
            if key.is_empty() {
                return Err(value_error("Empty attribute in format string"));
            }
            FieldAccess::Item(key, decimal_index(key)?)
        }
        _ => return Err(value_error("Only '.' or '[' may follow ']' in format field specifier")),
    };
    Ok(Some(access))
}

fn keyword_error(heap: &Heap, key: &str) -> RuntimeResult<RuntimeError> {
    let exception = heap.builtin_exception(BuiltinType::KeyError, vec![Value::from(key)], None)?;
    heap.raise(exception)
}

fn replacement_index(
    first: &str,
    index: Option<usize>,
    numbering: &mut Numbering,
) -> RuntimeResult<Option<usize>> {
    if first.is_empty() {
        if numbering.mode == Some(false) {
            return Err(value_error(
                "cannot switch from manual field specification to automatic field numbering",
            ));
        }
        numbering.mode = Some(true);
        let index = numbering.next;
        numbering.next = numbering
            .next
            .checked_add(1)
            .ok_or_else(|| value_error("Too many decimal digits in format string"))?;
        Ok(Some(index))
    } else if let Some(index) = index {
        if numbering.mode == Some(true) {
            return Err(value_error(
                "cannot switch from automatic field numbering to manual field specification",
            ));
        }
        numbering.mode = Some(false);
        Ok(Some(index))
    } else {
        Ok(None)
    }
}

fn field_value(
    heap: &Heap,
    field: &str,
    arguments: &FormatArguments<'_>,
    numbering: &mut Numbering,
) -> RuntimeResult<RootGuard> {
    let (first, index) = split_field_name(field)?;
    let mut pos = first.len();
    let value = match arguments {
        FormatArguments::Call { positional, keywords } => {
            if let Some(index) = replacement_index(first, index, numbering)? {
                positional.get(index).cloned().ok_or_else(|| {
                    RuntimeError::IndexError(format!(
                        "Replacement index {index} out of range for positional args tuple"
                    ))
                })?
            } else {
                match keywords.iter().find(|(name, _)| name == first) {
                    Some((_, value)) => value.clone(),
                    None => return Err(keyword_error(heap, first)?),
                }
            }
        }
        FormatArguments::Mapping(mapping) => {
            if first.is_empty() || index.is_some() {
                return Err(value_error("Format string contains positional fields"));
            }
            get_item(heap, (**mapping).clone(), Value::from(first))?
        }
    };
    let mut current = heap.root(value)?;
    while let Some(access) = next_field_access(field, &mut pos)? {
        let value = match access {
            FieldAccess::Attribute(attribute) => heap.clone()
                .get_attribute(current.get()?, attribute)?.get()?,
            FieldAccess::Item(key, index) => {
                let key = index.map_or_else(|| Value::from(key), |index| Value::Int(index.into()));
                get_item(heap, current.get()?, key)?
            }
        };
        current = heap.root(value)?;
    }
    Ok(current)
}
pub(crate) struct FormatField<'a> {
    pub name: &'a str,
    pub conversion: Option<char>,
    pub spec: &'a str,
}

pub(crate) struct FormatPart<'a> {
    pub literal: &'a str,
    pub field: Option<FormatField<'a>>,
}

fn parse_field<'a>(template: &'a str, cursor: &mut usize) -> RuntimeResult<FormatField<'a>> {
    let start = *cursor;
    let (name, mut marker) = loop {
        let Some(offset) = template[*cursor..].find(['[', '{', '}', '!', ':']) else {
            *cursor = template.len();
            return Err(value_error("expected '}' before end of string"));
        };
        let end = *cursor + offset;
        *cursor = end + 1;
        match template.as_bytes()[end] {
            b'[' => {
                *cursor = template[*cursor..].find(']')
                    .map_or(template.len(), |offset| *cursor + offset + 1);
            }
            b'{' => return Err(value_error("unexpected '{' in field name")),
            marker => break (&template[start..end], marker as char),
        }
    };

    let mut conversion = None;
    if marker == '!' {
        conversion = Some(take_char(template, cursor).ok_or_else(|| {
            value_error("end of string while looking for conversion specifier")
        })?);
        marker = take_char(template, cursor)
            .ok_or_else(|| value_error("unmatched '{' in format spec"))?;
        if !matches!(marker, ':' | '}') {
            return Err(value_error("expected ':' after conversion specifier"));
        }
    }

    let spec = if marker == ':' {
        let start = *cursor;
        let mut depth = 1usize;
        loop {
            let Some(offset) = template[*cursor..].find(['{', '}']) else {
                *cursor = template.len();
                return Err(value_error("unmatched '{' in format spec"));
            };
            let end = *cursor + offset;
            *cursor = end + 1;
            if template.as_bytes()[end] == b'{' {
                depth += 1;
            } else {
                depth -= 1;
                if depth == 0 {
                    break &template[start..end];
                }
            }
        }
    } else {
        ""
    };
    Ok(FormatField { name, conversion, spec })
}

pub(crate) fn next_format_part<'a>(
    template: &'a str,
    cursor: &mut usize,
) -> RuntimeResult<Option<FormatPart<'a>>> {
    let start = *cursor;
    if start == template.len() {
        return Ok(None);
    }
    let Some(offset) = template[start..].find(['{', '}']) else {
        *cursor = template.len();
        return Ok(Some(FormatPart { literal: &template[start..], field: None }));
    };
    let end = start + offset;
    let marker = template.as_bytes()[end];
    *cursor = end + 1;
    if template.as_bytes().get(*cursor) == Some(&marker) {
        *cursor += 1;
        return Ok(Some(FormatPart { literal: &template[start..end + 1], field: None }));
    }
    if marker == b'}' {
        return Err(value_error("Single '}' encountered in format string"));
    }
    if *cursor == template.len() {
        return Err(value_error("Single '{' encountered in format string"));
    }
    let field = parse_field(template, cursor)?;
    Ok(Some(FormatPart { literal: &template[start..end], field: Some(field) }))
}
fn format_recursive(
    heap: &Heap,
    template: &str,
    arguments: &FormatArguments<'_>,
    numbering: &mut Numbering,
    depth: i32,
) -> RuntimeResult<String> {
    if depth == 0 {
        return Err(value_error("Max string recursion exceeded"));
    }
    let mut output = String::new();
    let mut pos = 0;
    while let Some(part) = next_format_part(template, &mut pos)? {
        output.push_str(part.literal);
        let Some(field) = part.field else { continue };
        let value = field_value(heap, field.name, arguments, numbering)?;
        let converted = match field.conversion {
            None => value.get()?,
            Some(c @ ('s' | 'r' | 'a')) => convert_formatted_value(heap, value.get()?, c as i64)?,
            Some(other) => {
                return Err(value_error(&format!("Unknown conversion specifier {other}")));
            }
        };
        let converted = heap.root(converted)?;
        let expanded;
        let spec: &str = if field.spec.contains('{') {
            expanded = format_recursive(heap, field.spec, arguments, numbering, depth - 1)?;
            &expanded
        } else {
            field.spec
        };
        output.push_str(&format_value(heap, &converted.get()?, spec)?);
    }
    Ok(output)
}
pub fn unicode_format(
    heap: &Heap,
    template: &str,
    args: &[Value],
    kwargs: &[(String, Value)],
) -> RuntimeResult<String> {
    let _roots = args
        .iter()
        .chain(kwargs.iter().map(|(_, value)| value))
        .map(|value| heap.root(value.clone()))
        .collect::<RuntimeResult<Vec<_>>>()?;
    format_recursive(
        heap,
        template,
        &FormatArguments::Call {
            positional: args,
            keywords: kwargs,
        },
        &mut Numbering::default(),
        2,
    )
}
fn formatted(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let values = heap.tuple_items(environment.unwrap())?;
    let template=heap.native_unicode(&values[0])?.expect("native Unicode format receiver");
    Ok(Value::from(unicode_format(
        heap,
        &template,
        &call.varargs,
        &call.varkw,
    )?))
}

fn formatted_mapping(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "str.format_map() takes no keyword arguments".into(),
        ));
    }
    let [mapping] = call.varargs.as_slice() else {
        return Err(RuntimeError::TypeError(format!(
            "str.format_map() takes exactly one argument ({} given)",
            call.varargs.len()
        )));
    };
    let receiver = heap.native_method_receiver(environment)?;
    let template = heap
        .native_unicode(&receiver)?
        .expect("native Unicode format_map receiver");
    if !template.contains(['{', '}']) {
        return Ok(Value::Unicode(template));
    }
    let _mapping = heap.root(mapping.clone())?;
    Ok(Value::from(format_recursive(
        heap,
        &template,
        &FormatArguments::Mapping(mapping),
        &mut Numbering::default(),
        2,
    )?))
}

pub(super) fn attribute(heap: &Heap, receiver: &Value) -> RuntimeResult<RootGuard> {
    let _receiver = heap.root(receiver.clone())?;
    let environment = heap.tuple(vec![receiver.clone()])?;
    let _environment = heap.root(Value::Object(environment))?;
    let function = heap.builtin_function(NativeFunction {
        code: formatted,
        environment: Some(environment),
        metadata: FunctionMetadata {
            name: "format".into(),
            qualname: "str.format".into(),
            module: "builtins".into(),
            signature: Signature {
                varargs: Some("args".into()),
                varkw: Some("kwargs".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    heap.bind_builtin_receiver(function, receiver.clone())?;
    heap.set_function_attribute(function, "__module__", Value::None)?;
    heap.root(Value::Object(function))
}
pub(super) fn initialize(heap:&Heap,class:ObjectHandle)->RuntimeResult<()>{
    let descriptor=heap.method_descriptor(class,"format",Some("S.format(*args, **kwargs) -> str\n\nReturn a formatted version of S, using substitutions from args and kwargs.\nThe substitutions are identified by braces ('{' and '}')."),formatted)?;
    heap.set_attr(class,"format",Value::Object(descriptor))?;
    let descriptor = heap.method_descriptor(
        class,
        "format_map",
        Some("S.format_map(mapping) -> str\n\nReturn a formatted version of S, using substitutions from mapping.\nThe substitutions are identified by braces ('{' and '}')."),
        formatted_mapping,
    )?;
    heap.set_attr(class, "format_map", Value::Object(descriptor))
}
