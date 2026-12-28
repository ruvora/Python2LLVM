use super::*;
use num_traits::ToPrimitive;
use std::fmt::Write;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Encode,
    Decode,
    Translate,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Encode => "UnicodeEncodeError",
            Self::Decode => "UnicodeDecodeError",
            Self::Translate => "UnicodeTranslateError",
        }
    }

    fn fields(self) -> &'static [&'static str] {
        match self {
            Self::Encode | Self::Decode => &["encoding", "object", "start", "end", "reason"],
            Self::Translate => &["object", "start", "end", "reason"],
        }
    }
}

pub(super) fn initialize(heap: &Heap, registry: Registry) -> RuntimeResult<()> {
    let unicode_error = error_class(heap, "UnicodeError", heap.builtin_type(BuiltinType::ValueError)?)?;
    for kind in [Kind::Encode, Kind::Decode, Kind::Translate] {
        let class = error_class(heap, kind.name(), unicode_error)?;
        let init = heap.method_descriptor(class, "__init__", None, initialize_exception)?;
        heap.set_attr(class, "__init__", Value::Object(init))?;
        let text = heap.method_descriptor(class, "__str__", None, exception_text)?;
        heap.set_attr(class, "__str__", Value::Object(text))?;
    }
    let parameters = || vec![Parameter::required("exc", ParameterKind::PositionalOnly)];
    for (name, code) in [
        ("strict", strict as NativeCode),
        ("ignore", ignore),
        ("replace", replace),
        ("backslashreplace", backslash_replace),
        ("xmlcharrefreplace", xml_replace),
        ("namereplace", name_replace),
        ("surrogateescape", surrogate),
        ("surrogatepass", surrogate),
    ] {
        let handler = function(heap, &format!("{name}_errors"), None, code, parameters())?;
        heap.dict_set(registry.errors, Value::from(name), handler)?;
    }
    Ok(())
}

fn error_class(heap: &Heap, name: &'static str, base: ObjectHandle) -> RuntimeResult<ObjectHandle> {
    if let Some(existing) = heap.cached_native_class(name)? {
        return Ok(existing);
    }
    let class = heap.type_object(TypeMetadata {
        name: name.into(),
        module: "builtins".into(),
        bases: vec![base],
    })?;
    let _root = heap.root(Value::Object(class))?;
    heap.cache_native_class(name, class)?;
    heap.dict_set(heap.builtins()?, Value::from(name), Value::Object(class))?;
    Ok(class)
}

fn error_kind(heap: &Heap, value: &Value) -> RuntimeResult<Kind> {
    let class = heap.type_of(value)?;
    for kind in [Kind::Encode, Kind::Decode, Kind::Translate] {
        if let Some(expected) = heap.cached_native_class(kind.name())? {
            if heap.is_subclass(class, expected)? {
                return Ok(kind);
            }
        }
    }
    Err(RuntimeError::TypeError(
        "codec error handler requires a Unicode error instance".into(),
    ))
}

fn initialize_exception(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let exception = heap.native_method_receiver(env)?;
    let kind = error_kind(heap, &exception)?;
    if !call.varkw.is_empty() || call.varargs.len() != kind.fields().len() {
        return Err(RuntimeError::TypeError(format!(
            "{} requires {} positional arguments",
            kind.name(),
            kind.fields().len(),
        )));
    }
    let handle = exception.object().expect("Unicode exception");
    for (&name, value) in kind.fields().iter().zip(call.varargs) {
        let value = match name {
            "encoding" | "reason" => {
                heap.native_unicode(&value)?.ok_or_else(|| {
                    RuntimeError::TypeError(format!("{name} must be str"))
                })?;
                value
            }
            "start" | "end" => Value::from(integer(heap, &value)? as i64),
            "object" if kind == Kind::Decode => Value::Bytes(conversion::bytes(heap, &value)?),
            "object" => {
                heap.native_unicode(&value)?.ok_or_else(|| {
                    RuntimeError::TypeError("object must be str".into())
                })?;
                value
            }
            _ => unreachable!("Unicode exception field"),
        };
        heap.set_attr(handle, name, value)?;
    }
    Ok(Value::None)
}

fn integer(heap: &Heap, value: &Value) -> RuntimeResult<isize> {
    let value = heap.native_integer(value)?.ok_or_else(|| {
        RuntimeError::TypeError("codec error position must be an integer".into())
    })?;
    value.to_isize().ok_or_else(|| RuntimeError::OverflowError("codec error position is too large".into()))
}

struct Fault {
    kind: Kind,
    source: Value,
    start: usize,
    end: usize,
}

impl Fault {
    fn read(heap: &mut Heap, value: Value) -> RuntimeResult<Self> {
        let kind = error_kind(heap, &value)?;
        let source = heap.get_attribute(value.clone(), "object")?.get()?;
        let len = match kind {
            Kind::Decode => conversion::bytes(heap, &source)?.len(),
            _ => heap
                .native_unicode(&source)?
                .ok_or_else(|| RuntimeError::TypeError("codec error object must be str".into()))?
                .chars()
                .count(),
        };
        let start = heap.get_attribute(value.clone(), "start")?.get()?;
        let end = heap.get_attribute(value, "end")?.get()?;
        let start = integer(heap, &start)?.max(0) as usize;
        let end = integer(heap, &end)?.max(0) as usize;
        Ok(Self {
            kind,
            source,
            start: start.min(len.saturating_sub(1)),
            end: end.clamp(1, len.max(1)).min(len),
        })
    }

    fn selected_text(&self, heap: &Heap) -> RuntimeResult<String> {
        let source = heap.native_unicode(&self.source)?.ok_or_else(|| {
            RuntimeError::TypeError("codec error object must be str".into())
        })?;
        Ok(source.chars().skip(self.start).take(self.end.saturating_sub(self.start)).collect())
    }
}

fn strict(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let exception = argument(&call, "exc").object().ok_or_else(|| {
        RuntimeError::TypeError("codec must pass exception instance".into())
    })?;
    if heap.kind(exception)? != ObjectKind::Exception {
        return Err(RuntimeError::TypeError("codec must pass exception instance".into()));
    }
    Err(heap.raise(exception)?)
}

fn ignore(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let fault = Fault::read(heap, argument(&call, "exc"))?;
    consumed(heap, Value::from(""), fault.end)
}

fn replace(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let fault = Fault::read(heap, argument(&call, "exc"))?;
    let text = match fault.kind {
        Kind::Decode => "\u{fffd}".to_owned(),
        Kind::Encode => "?".repeat(fault.end.saturating_sub(fault.start)),
        Kind::Translate => "\u{fffd}".repeat(fault.end.saturating_sub(fault.start)),
    };
    consumed(heap, Value::from(text), fault.end)
}

fn escape_scalar(output: &mut String, scalar: char) {
    let point = u32::from(scalar);
    if point <= 0xff {
        write!(output, "\\x{point:02x}").expect("String formatting");
    } else if point <= 0xffff {
        write!(output, "\\u{point:04x}").expect("String formatting");
    } else {
        write!(output, "\\U{point:08x}").expect("String formatting");
    }
}

fn backslash_replace(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let fault = Fault::read(heap, argument(&call, "exc"))?;
    let mut text = String::new();
    if fault.kind == Kind::Decode {
        let bytes = conversion::bytes(heap, &fault.source)?;
        for &byte in bytes.iter().skip(fault.start).take(fault.end.saturating_sub(fault.start)) {
            escape_scalar(&mut text, char::from(byte));
        }
    } else {
        for scalar in fault.selected_text(heap)?.chars() {
            escape_scalar(&mut text, scalar);
        }
    }
    consumed(heap, Value::from(text), fault.end)
}

fn xml_replace(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let fault = Fault::read(heap, argument(&call, "exc"))?;
    if fault.kind != Kind::Encode {
        return Err(RuntimeError::TypeError("xmlcharrefreplace requires UnicodeEncodeError".into()));
    }
    let mut text = String::new();
    for scalar in fault.selected_text(heap)?.chars() {
        write!(text, "&#{};", u32::from(scalar)).expect("String formatting");
    }
    consumed(heap, Value::from(text), fault.end)
}

fn name_replace(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let fault = Fault::read(heap, argument(&call, "exc"))?;
    if fault.kind != Kind::Encode {
        return Err(RuntimeError::TypeError("namereplace requires UnicodeEncodeError".into()));
    }
    if !heap.module_child_provider("unicodedata")? {
        return Err(RuntimeError::Unsupported("namereplace requires the Unicode names database"));
    }
    let module = heap.import_module("unicodedata")?;
    let name = heap.get_attribute(module.get()?, "name")?;
    let mut text = String::new();
    for scalar in fault.selected_text(heap)?.chars() {
        let result = invoke(heap, name.get()?, [Value::from(scalar.to_string()), Value::None])?;
        if let Some(name) = heap.native_unicode(&result.get()?)? {
            write!(text, "\\N{{{name}}}").expect("String formatting");
        } else {
            escape_scalar(&mut text, scalar);
        }
    }
    consumed(heap, Value::from(text), fault.end)
}

fn surrogate(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if error_kind(heap, &argument(&call, "exc"))? == Kind::Translate {
        return Err(RuntimeError::TypeError("surrogate handler requires a Unicode encoding error".into()));
    }
    Err(RuntimeError::Unsupported("surrogate codec handlers require surrogate Unicode storage"))
}

fn exception_text(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let exception = heap.native_method_receiver(env)?;
    let fault = Fault::read(heap, exception.clone())?;
    let reason = heap.get_attribute(exception.clone(), "reason")?.get()?;
    let reason = name_arg(heap, &reason, "error reason")?;
    let position = if fault.end == fault.start + 1 {
        format!("position {}", fault.start)
    } else {
        format!("position {}-{}", fault.start, fault.end.saturating_sub(1))
    };
    let text = if fault.kind == Kind::Translate {
        format!("can't translate characters in {position}: {reason}")
    } else {
        let encoding = heap.get_attribute(exception, "encoding")?.get()?;
        let encoding = name_arg(heap, &encoding, "error encoding")?;
        match fault.kind {
            Kind::Decode if fault.end == fault.start + 1 => {
                let bytes = conversion::bytes(heap, &fault.source)?;
                format!("'{encoding}' codec can't decode byte 0x{:02x} in {position}: {reason}", bytes[fault.start])
            }
            Kind::Decode => format!("'{encoding}' codec can't decode bytes in {position}: {reason}"),
            Kind::Encode if fault.end == fault.start + 1 => {
                let mut escaped = String::new();
                if let Some(scalar) = fault.selected_text(heap)?.chars().next() {
                    escape_scalar(&mut escaped, scalar);
                }
                format!("'{encoding}' codec can't encode character '{escaped}' in {position}: {reason}")
            }
            Kind::Encode => format!("'{encoding}' codec can't encode characters in {position}: {reason}"),
            Kind::Translate => unreachable!(),
        }
    };
    Ok(Value::from(text))
}

pub(super) fn recover(
    heap: &mut Heap,
    registry: Registry,
    handler: &str,
    encoding: conversion::Encoding,
    kind: Kind,
    source: Value,
    span: std::ops::Range<usize>,
    reason: &str,
    length: usize,
) -> RuntimeResult<(Value, usize)> {
    let (replacement, position, _) = recover_named(
        heap, registry, handler, encoding.name(), kind, source, span, reason,
    )?;
    Ok((replacement, resume_position(heap, &position, length)?))
}

/// Shared real Unicode exception/handler protocol. Returning the handler's
/// actual exception.object lets incremental decoders honor object replacement.
pub(super) fn recover_named(
    heap: &mut Heap,
    registry: Registry,
    handler: &str,
    encoding: &str,
    kind: Kind,
    source: Value,
    span: std::ops::Range<usize>,
    reason: &str,
) -> RuntimeResult<(Value, Value, Value)> {
    let callback = registry.error_handler(heap, handler)?;
    let class = heap.cached_native_class(kind.name())?.expect("Unicode error type");
    let exception = invoke(heap, Value::Object(class), [
        Value::from(encoding), source, Value::from(span.start as i64),
        Value::from(span.end as i64), Value::from(reason),
    ])?;
    let replacement = invoke(heap, callback, [exception.get()?])?;
    let message = match kind {
        Kind::Decode => "decoding error handler must return (str, int) tuple",
        _ => "encoding error handler must return (str/bytes, int) tuple",
    };
    let items = checked_tuple(heap, &replacement.get()?, 2, message)?;
    let source = heap.get_attr(exception.get()?.object().expect("Unicode exception"), "object")?
        .expect("Unicode exception input object");
    Ok((items[0].clone(), items[1].clone(), source))
}

pub(super) fn resume_position(heap: &Heap, value: &Value, length: usize) -> RuntimeResult<usize> {
    let position = integer(heap, value)?;
    let position = if position.is_negative() { length.checked_sub(position.unsigned_abs()) }
        else { Some(position as usize).filter(|index| *index <= length) }
        .ok_or_else(|| RuntimeError::IndexError(format!("position {position} from error handler out of bounds")))?;
    Ok(position)
}
