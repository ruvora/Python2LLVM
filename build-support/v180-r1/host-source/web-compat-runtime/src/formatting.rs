//! Native f-string conversion and the format mini-language. This module calls
//! native object slots; it never evaluates Python source or bytecode.
use crate::{Heap, RuntimeError, RuntimeResult, Value, invoke_special};
use rustpython_format::{FormatSpec, FormatSpecError};

fn require_text_result(heap: &Heap, value: Value, method: &str) -> RuntimeResult<Value> {
    if heap.native_unicode(&value)?.is_some() {
        return Ok(value);
    }
    Err(RuntimeError::TypeError(if method == "__format__" {
        format!(
            "__format__ must return a str, not {}",
            heap.type_metadata(heap.type_of(&value)?)?.name
        )
    } else {
        format!(
            "{method} returned non-string (type {})",
            heap.type_metadata(heap.type_of(&value)?)?.name
        )
    }))
}

fn require_text(heap: &Heap, value: Value, method: &str) -> RuntimeResult<String> {
    let value = require_text_result(heap, value, method)?;
    Ok(heap
        .native_unicode(&value)?
        .expect("validated Unicode payload")
        .to_string())
}

/// Preserve the actual value returned by a Python string conversion slot.
pub fn string_result(heap: &Heap, value: &Value) -> RuntimeResult<Value> {
    let _root = heap.root(value.clone())?;
    if matches!(value, Value::Unicode(_)) {
        return Ok(value.clone());
    }
    if !heap.object_slot_is_canonical(value, "__str__")?
        || !heap.object_slot_is_canonical(value, "__repr__")?
    {
        if let Some(result) = invoke_special(heap, value, "__str__", &[])? {
            return require_text_result(heap, result.get()?, "__str__");
        }
    }
    crate::ops::printable(heap, value).map(Value::from)
}

pub fn string_value(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    require_text(heap, string_result(heap, value)?, "__str__")
}

/// Preserve a Unicode subclass returned by a Python representation slot.
pub fn representation_result(heap: &Heap, value: &Value) -> RuntimeResult<Value> {
    let _root = heap.root(value.clone())?;
    if !heap.object_slot_is_canonical(value, "__repr__")? {
        if let Some(result) = invoke_special(heap, value, "__repr__", &[])? {
            return require_text_result(heap, result.get()?, "__repr__");
        }
    }
    crate::ops::representation(heap, value).map(Value::from)
}

pub fn representation_value(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    require_text(heap, representation_result(heap, value)?, "__repr__")
}

/// ASCII representations retain the original result only when no escaping is
/// necessary. Non-ASCII input produces a fresh exact native Unicode value.
pub fn ascii_result(heap: &Heap, value: &Value) -> RuntimeResult<Value> {
    let repr = representation_result(heap, value)?;
    let _repr = heap.root(repr.clone())?;
    let text = heap
        .native_unicode(&repr)?
        .expect("validated representation payload");
    if text.is_ascii() {
        return Ok(repr);
    }
    let mut result = String::new();
    for character in text.chars() {
        let code = character as u32;
        if code <= 0x7f {
            result.push(character);
        } else if code <= 0xff {
            result.push_str(&format!("\\x{code:02x}"));
        } else if code <= 0xffff {
            result.push_str(&format!("\\u{code:04x}"));
        } else {
            result.push_str(&format!("\\U{code:08x}"));
        }
    }
    Ok(Value::from(result))
}

pub fn ascii_value(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    require_text(heap, ascii_result(heap, value)?, "__repr__")
}

/// Conversion is a separate operation because Python evaluates a nested format
/// specifier after !s/!r/!a has already called user code.
pub fn convert_formatted_value(heap: &Heap, value: Value, conversion: i64) -> RuntimeResult<Value> {
    Ok(match conversion {
        -1 => value,
        115 => string_result(heap, &value)?,
        114 => representation_result(heap, &value)?,
        97 => ascii_result(heap, &value)?,
        _ => {
            return Err(RuntimeError::ValueError(
                "invalid f-string conversion".into(),
            ));
        }
    })
}

#[derive(Debug)]
struct Spec {
    fill: char,
    align: Option<char>,
    sign: Option<char>,
    negative_zero: bool,
    alternate: bool,
    width: usize,
    grouping: Option<char>,
    grouping_byte: Option<usize>,
    precision: Option<usize>,
    fractional_grouping: Option<char>,
    kind: Option<char>,
}
fn invalid(spec: &str, kind: &str) -> RuntimeError {
    RuntimeError::ValueError(format!(
        "Invalid format specifier '{}' for object of type '{kind}'",
        spec
    ))
}
impl Spec {
    fn parse(text: &str, kind: &str) -> RuntimeResult<Self> {
        let mut chars = text.chars().peekable();
        let mut spec = Self {
            fill: ' ',
            align: None,
            sign: None,
            negative_zero: false,
            alternate: false,
            width: 0,
            grouping: None,
            grouping_byte: None,
            precision: None,
            fractional_grouping: None,
            kind: None,
        };
        let prefix = chars.clone().take(2).collect::<Vec<_>>();
        if prefix.len() == 2 && "<>=^".contains(prefix[1]) {
            spec.fill = chars.next().unwrap();
            spec.align = chars.next();
        } else if chars.peek().is_some_and(|c| "<>=^".contains(*c)) {
            spec.align = chars.next();
        }
        if chars.peek().is_some_and(|c| "+- ".contains(*c)) {
            spec.sign = chars.next();
        }
        if chars.peek() == Some(&'z') {
            chars.next();
            spec.negative_zero = true;
        }
        if chars.peek() == Some(&'#') {
            chars.next();
            spec.alternate = true;
        }
        if chars.peek() == Some(&'0') {
            chars.next();
            if prefix.len() < 2 || !"<>=^".contains(prefix[1]) {
                spec.fill = '0';
            }
        }
        let mut width = String::new();
        while chars.peek().is_some_and(char::is_ascii_digit) {
            width.push(chars.next().unwrap());
        }
        if !width.is_empty() {
            spec.width = width
                .parse::<usize>()
                .ok()
                .filter(|n| *n <= isize::MAX as usize)
                .ok_or_else(|| {
                    RuntimeError::ValueError("Too many decimal digits in format string".into())
                })?;
        }
        if chars.peek().is_some_and(|c| ",_".contains(*c)) {
            spec.grouping_byte = Some(text.len() - chars.clone().collect::<String>().len());
            spec.grouping = chars.next();
        }
        if chars.peek() == Some(&'.') {
            chars.next();
            let mut precision = String::new();
            while chars.peek().is_some_and(char::is_ascii_digit) {
                precision.push(chars.next().unwrap());
            }
            if precision.is_empty() {
                return Err(RuntimeError::ValueError(
                    "Format specifier missing precision".into(),
                ));
            }
            spec.precision = Some(
                precision
                    .parse::<usize>()
                    .ok()
                    .filter(|n| *n <= isize::MAX as usize)
                    .ok_or_else(|| {
                        RuntimeError::ValueError("Too many decimal digits in format string".into())
                    })?,
            );
            if chars.peek().is_some_and(|c| ",_".contains(*c)) {
                spec.fractional_grouping = chars.next();
            }
        }
        spec.kind = chars.next();
        if chars.next().is_some() {
            return Err(invalid(text, kind));
        }
        Ok(spec)
    }
}

fn format_text(text: &str, spec: &Spec, type_name: &str) -> RuntimeResult<String> {
    if spec.sign.is_some() {
        return Err(RuntimeError::ValueError(
            "Sign not allowed in string format specifier".into(),
        ));
    }
    if spec.negative_zero {
        return Err(RuntimeError::ValueError(
            "Negative zero coercion (z) not allowed in string format specifier".into(),
        ));
    }
    if spec.alternate {
        return Err(RuntimeError::ValueError(
            "Alternate form (#) not allowed in string format specifier".into(),
        ));
    }
    if spec.align == Some('=') {
        return Err(RuntimeError::ValueError(
            "'=' alignment not allowed in string format specifier".into(),
        ));
    }
    if let Some(group) = spec.grouping.or(spec.fractional_grouping) {
        return Err(RuntimeError::ValueError(format!(
            "Cannot specify '{group}' with 's'."
        )));
    }
    if let Some(code) = spec.kind.filter(|c| *c != 's') {
        return Err(RuntimeError::ValueError(format!(
            "Unknown format code '{code}' for object of type '{type_name}'"
        )));
    }
    let selected = text
        .chars()
        .take(spec.precision.unwrap_or(usize::MAX))
        .collect::<String>();
    let padding = spec.width.saturating_sub(selected.chars().count());
    let (left, right) = match spec.align.unwrap_or('<') {
        '<' => (0, padding),
        '>' => (padding, 0),
        '^' => (padding / 2, padding - padding / 2),
        _ => unreachable!(),
    };
    let mut result = String::new();
    result.extend(std::iter::repeat_n(spec.fill, left));
    result.push_str(&selected);
    result.extend(std::iter::repeat_n(spec.fill, right));
    Ok(result)
}

/// Base str.__format__ uses the immutable payload, rather than recursively
/// looking up __format__ on the receiver. The receiver's actual type name is
/// observable in invalid presentation-code errors.
pub(crate) fn format_unicode_payload(
    text: &str,
    spec: &str,
    type_name: &str,
) -> RuntimeResult<String> {
    let spec = Spec::parse(spec, type_name)?;
    format_text(text, &spec, type_name)
}

fn numeric_error(error: FormatSpecError, spec: &str, kind: &str) -> RuntimeError {
    use FormatSpecError::*;
    let message = match error {
        DecimalDigitsTooMany => "Too many decimal digits in format string".into(),
        PrecisionTooBig => "precision too big".into(),
        InvalidFormatSpecifier => return invalid(spec, kind),
        UnknownFormatCode(code, _) => {
            format!("Unknown format code '{code}' for object of type '{kind}'")
        }
        PrecisionNotAllowed => "Precision not allowed in integer format specifier".into(),
        NotAllowed(what) => format!("{what} not allowed with integer format specifier 'c'"),
        UnableToConvert => {
            return RuntimeError::OverflowError("int too large to convert to float".into());
        }
        CodeNotInRange => {
            return RuntimeError::OverflowError("%c arg not in range(0x110000)".into());
        }
        UnspecifiedFormat(group, code) => format!("Cannot specify '{group}' with '{code}'."),
        NotImplemented(_, _) => {
            return RuntimeError::Unsupported("this native numeric format is not implemented");
        }
    };
    RuntimeError::ValueError(message)
}

pub fn format_value(heap: &Heap, value: &Value, text: &str) -> RuntimeResult<String> {
    require_text(
        heap,
        format_result(heap, value, &Value::from(text))?,
        "__format__",
    )
}

/// Preserve both the format specification object and the Unicode value
/// returned by __format__. Public String helpers separately extract payloads.
pub fn format_result(heap: &Heap, value: &Value, spec: &Value) -> RuntimeResult<Value> {
    let _root = heap.root(value.clone())?;
    let _spec = heap.root(spec.clone())?;
    let text = match heap.native_unicode(spec)? {
        Some(text) => text,
        None => {
            return Err(RuntimeError::TypeError(format!(
                "format() argument 2 must be str, not {}",
                heap.type_metadata(heap.type_of(spec)?)?.name
            )));
        }
    };
    if let Some(result) = invoke_special(heap, value, "__format__", std::slice::from_ref(spec))? {
        return require_text_result(heap, result.get()?, "__format__");
    }
    if text.is_empty() {
        return string_result(heap, value);
    }
    format_fallback(heap, value, &text).map(Value::from)
}

fn format_fallback(heap: &Heap, value: &Value, text: &str) -> RuntimeResult<String> {
    let type_info = heap.type_metadata(heap.type_of(value)?)?;
    let kind = type_info.name.as_str();
    if !matches!(
        value,
        Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Unicode(_)
    ) {
        return Err(RuntimeError::TypeError(format!(
            "unsupported format string passed to {kind}.__format__"
        )));
    }
    let parsed = Spec::parse(text, kind)?;
    if let Value::Unicode(string) = value {
        return format_text(string, &parsed, kind);
    }
    if parsed.negative_zero || parsed.fractional_grouping.is_some() {
        return Err(RuntimeError::Unsupported(
            "native numeric z/fractional grouping formats need a newer formatting implementation",
        ));
    }
    // The pinned utility uses i32 field widths internally. Never permit its
    // narrowing casts to silently turn a large valid width into another value.
    if parsed.width > i32::MAX as usize || parsed.precision.is_some_and(|p| p > i32::MAX as usize) {
        return Err(RuntimeError::Unsupported(
            "native numeric formatting beyond i32 width/precision",
        ));
    }
    if parsed.kind == Some('c') {
        use num_traits::ToPrimitive;
        if let Value::Int(integer) = value {
            if integer
                .to_u32()
                .is_some_and(|n| (0xd800..=0xdfff).contains(&n))
            {
                return Err(RuntimeError::Unsupported(
                    "surrogate characters require native Python string storage",
                ));
            }
        }
    }
    let render = |spec: &FormatSpec| match value {
        Value::Int(integer) => spec.format_int(integer),
        Value::Bool(boolean) => spec.format_int(&u8::from(*boolean).into()),
        Value::Float(number) => spec.format_float(*number),
        _ => unreachable!(),
    };
    let mut numeric_spec = text.to_owned();
    if let Some(grouping_byte) = parsed.grouping_byte {
        // The pinned helper groups exponent text when there is no decimal
        // point (1e-08 became 1e_-08). Scientific notation has only one
        // integral digit, so removing integral grouping is exact. Probe without
        // padding first so an 'e' fill character cannot select this branch.
        let mut bare = String::new();
        if let Some(sign) = parsed.sign {
            bare.push(sign);
        }
        if parsed.alternate {
            bare.push('#');
        }
        if let Some(precision) = parsed.precision {
            bare.push_str(&format!(".{precision}"));
        }
        if let Some(kind) = parsed.kind {
            bare.push(kind);
        }
        if let Ok(bare) = FormatSpec::parse(&bare) {
            if render(&bare).is_ok_and(|number| number.contains(['e', 'E'])) {
                numeric_spec.remove(grouping_byte);
            }
        }
    }
    let spec = FormatSpec::parse(&numeric_spec).map_err(|e| numeric_error(e, text, kind))?;
    let result = render(&spec);
    result.map_err(|e| numeric_error(e, text, kind))
}

pub(crate) fn builtin_repr(
    heap: &mut Heap,
    _: Option<crate::ObjectHandle>,
    call: crate::BoundCall,
) -> RuntimeResult<Value> {
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "repr() takes exactly one argument ({} given)",
            call.varargs.len()
        )));
    }
    representation_result(heap, &call.varargs[0])
}
pub(crate) fn builtin_ascii(
    heap: &mut Heap,
    _: Option<crate::ObjectHandle>,
    call: crate::BoundCall,
) -> RuntimeResult<Value> {
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "ascii() takes exactly one argument ({} given)",
            call.varargs.len()
        )));
    }
    ascii_result(heap, &call.varargs[0])
}
pub(crate) fn builtin_format(
    heap: &mut Heap,
    _: Option<crate::ObjectHandle>,
    call: crate::BoundCall,
) -> RuntimeResult<Value> {
    if !(1..=2).contains(&call.varargs.len()) {
        return Err(RuntimeError::TypeError(format!(
            "format expected at most 2 arguments, got {}",
            call.varargs.len()
        )));
    }
    let empty = Value::from("");
    format_result(
        heap,
        &call.varargs[0],
        call.varargs.get(1).unwrap_or(&empty),
    )
}
