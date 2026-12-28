//! Conversion and construction for exact floats and their native subtypes.
use crate::*;
use crate::heap::{NativeInstancePayload, slots::NativeSlotLayout};
use num_bigint::BigInt;
use num_traits::ToPrimitive;

pub(crate) fn construct(heap: &mut Heap, arguments: &CallArgs) -> RuntimeResult<RootGuard> {
    if arguments
        .arguments
        .iter()
        .any(|argument| matches!(argument, Argument::Keyword(..)))
    {
        return Err(RuntimeError::TypeError(
            "float() takes no keyword arguments".into(),
        ));
    }
    let number = constructor_value(heap, arguments.values().next(), arguments.arguments.len())?;
    heap.root(Value::Float(number))
}

impl Heap {
    pub(crate) fn initialize_float_type(&self, class: ObjectHandle) -> RuntimeResult<()> {
        self.store_type_slot_layout(class, NativeSlotLayout {
            dictionary: false,
            weakrefs: false,
            entries: Vec::new(),
            solid_base: Some(class),
        })?;
        let function = self.builtin_function(NativeFunction {
            code: float_new,
            environment: Some(class),
            metadata: FunctionMetadata {
                name: "__new__".into(),
                qualname: "float.__new__".into(),
                module: "builtins".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        let _function = self.root(Value::Object(function))?;
        self.set_attr(class, "__new__", Value::Object(self.static_method(function)?))?;
        let descriptor = self.slot_wrapper_descriptor(class, "__float__", Some("Return float(self)."), float_slot)?;
        self.set_attr(class, "__float__", Value::Object(descriptor))?;
        crate::native_float_numeric::install(self, class)
    }
}

fn constructor_value(heap: &Heap, first: Option<&Value>, count: usize) -> RuntimeResult<f64> {
    if count > 1 {
        return Err(RuntimeError::TypeError(format!("float expected at most 1 argument, got {count}")));
    }
    first.map_or(Ok(0.0), |value| convert(heap, value))
}

fn float_new(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let base = environment.expect("float constructor owner");
    let Some((class, arguments)) = call.varargs.split_first() else {
        return Err(RuntimeError::TypeError("float.__new__(): not enough arguments".into()));
    };
    let Some(class) = class.object().filter(|class| heap.kind(*class) == Ok(ObjectKind::Type)) else {
        let name = heap.type_metadata(heap.type_of(class)?)?.name;
        return Err(RuntimeError::TypeError(format!(
            "float.__new__(X): X is not a type object ({name})"
        )));
    };
    if !heap.is_subclass(class, base)? {
        let name = heap.type_metadata(class)?.name;
        return Err(RuntimeError::TypeError(format!("float.__new__({name}): {name} is not a subtype of float")));
    }
    if !call.varkw.is_empty()
        && (class == base || heap.lookup_type_attr(class, "__init__")? == heap.lookup_type_attr(base, "__init__")?)
    {
        return Err(RuntimeError::TypeError("float() takes no keyword arguments".into()));
    }
    let number = constructor_value(heap, arguments.first(), arguments.len())?;
    if class == base {
        return Ok(Value::Float(number));
    }
    Ok(Value::Object(heap.allocate_instance_payload(class, Some(NativeInstancePayload::Float(number)))?))
}

fn float_slot(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varargs.is_empty() || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError("float.__float__() takes no arguments".into()));
    }
    let receiver = heap.native_method_receiver(environment)?;
    let number = heap.native_float(&receiver)?.ok_or_else(|| RuntimeError::TypeError("expected a float".into()))?;
    Ok(Value::Float(number))
}

fn convert(heap: &Heap, value: &Value) -> RuntimeResult<f64> {
    let _input = heap.root(value.clone())?;
    match value {
        Value::Float(value) => return Ok(*value),
        Value::Int(value) => return integer_to_float(value),
        Value::Bool(value) => return Ok(f64::from(u8::from(*value))),
        Value::Unicode(text) => return parsed(heap, value, parse_unicode(text)),
        Value::Bytes(bytes) => return parsed(heap, value, parse_ascii(bytes)),
        _ => {}
    }

    if let Some(result) = invoke_special(heap, value, "__float__", &[])? {
        let result = result.get()?;
        if let Some(number) = heap.native_float(&result)? {
            return Ok(number);
        }
        let owner = heap.type_metadata(heap.type_of(value)?)?.name;
        let actual = heap.type_metadata(heap.type_of(&result)?)?.name;
        return Err(RuntimeError::TypeError(format!(
            "{owner}.__float__ returned non-float (type {actual})",
        )));
    }
    // An int subclass inherits its real numeric conversion in addition to
    // any explicitly overridden Python __float__.
    if let Some(integer) = heap.native_integer(value)? {
        return integer_to_float(&integer);
    }
    if let Some(result) = invoke_special(heap, value, "__index__", &[])? {
        let result = result.get()?;
        let Some(integer) = heap.native_integer(&result)? else {
            let actual = heap.type_metadata(heap.type_of(&result)?)?.name;
            return Err(RuntimeError::TypeError(format!(
                "__index__ returned non-int (type {actual})",
            )));
        };
        return integer_to_float(&integer);
    }
    if let Some(text) = heap.native_unicode(value)? {
        return parsed(heap, value, parse_unicode(&text));
    }
    if let Some(handle) = value.object() {
        match heap.kind(handle)? {
            ObjectKind::ByteArray => {
                return parsed(heap, value, heap.bytearray_data(handle, parse_ascii)?);
            }
            ObjectKind::MemoryView => {
                let view = heap.memory_view(handle)?;
                if view.contiguous() || view.length == 0 {
                    return parsed(heap, value, parse_ascii(&view.bytes(heap)?));
                }
            }
            _ => {}
        }
    }
    let name = heap.type_metadata(heap.type_of(value)?)?.name;
    Err(RuntimeError::TypeError(format!(
        "float() argument must be a string or a real number, not '{name}'",
    )))
}

fn integer_to_float(value: &BigInt) -> RuntimeResult<f64> {
    value
        .to_f64()
        .filter(|result| result.is_finite())
        .ok_or_else(|| RuntimeError::OverflowError("int too large to convert to float".into()))
}

fn parsed(heap: &Heap, original: &Value, result: Option<f64>) -> RuntimeResult<f64> {
    if let Some(value) = result {
        return Ok(value);
    }
    Err(RuntimeError::ValueError(format!(
        "could not convert string to float: {}",
        representation_value(heap, original)?,
    )))
}

fn parse_unicode(text: &str) -> Option<f64> {
    if text.is_ascii() {
        return parse_ascii(text.as_bytes());
    }
    let mut ascii = Vec::with_capacity(text.len());
    for character in text.chars() {
        let byte = if character.is_ascii() {
            character as u8
        } else if let Some(digit) = crate::strings::decimal_digit(character) {
            b'0' + digit as u8
        } else if character.is_whitespace() {
            b' '
        } else {
            return None;
        };
        ascii.push(byte);
    }
    parse_ascii(&ascii)
}

fn parse_ascii(bytes: &[u8]) -> Option<f64> {
    if !bytes.is_ascii() {
        return None;
    }
    let text = std::str::from_utf8(bytes)
        .ok()?
        .trim_matches(|character| matches!(character, '\t'..='\r' | ' '));
    let (unsigned, sign) = if let Some(unsigned) = text.strip_prefix('-') {
        (unsigned, -1.0)
    } else {
        (text.strip_prefix('+').unwrap_or(text), 1.0)
    };
    if unsigned.eq_ignore_ascii_case("nan") {
        return Some(f64::NAN.copysign(sign));
    }
    if unsigned.eq_ignore_ascii_case("inf") || unsigned.eq_ignore_ascii_case("infinity") {
        return Some(f64::INFINITY.copysign(sign));
    }
    if !text.contains('_') {
        return text.parse().ok();
    }

    let bytes = text.as_bytes();
    for (index, &byte) in bytes.iter().enumerate() {
        if byte == b'_'
            && (index == 0
                || index + 1 == bytes.len()
                || !bytes[index - 1].is_ascii_digit()
                || !bytes[index + 1].is_ascii_digit())
        {
            return None;
        }
    }
    text.replace('_', "").parse().ok()
}
