use crate::{
    BoundCall, BuiltinType, CallArgs, Heap, ObjectHandle, RuntimeError, RuntimeResult, Value,
};

pub(super) fn initialize(heap: &Heap, class: ObjectHandle) -> RuntimeResult<()> {
    let descriptor = heap.class_method_descriptor(
        class,
        "fromhex",
        Some("Create bytes from pairs of hexadecimal digits, ignoring ASCII whitespace between pairs."),
        fromhex,
    )?;
    heap.set_attr(class, "fromhex", Value::Object(descriptor))
}

fn fromhex(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let class = heap
        .native_method_receiver(env)?
        .object()
        .expect("validated class receiver");
    if !call.varkw.is_empty() {
        let name = heap.type_metadata(class)?.name;
        return Err(RuntimeError::TypeError(format!(
            "{name}.fromhex() takes no keyword arguments"
        )));
    }
    let [argument] = call.varargs.as_slice() else {
        let name = heap.type_metadata(class)?.name;
        return Err(RuntimeError::TypeError(format!(
            "{name}.fromhex() takes exactly one argument ({} given)",
            call.varargs.len()
        )));
    };
    let decoded = if let Some(text) = heap.native_unicode(argument)? {
        let input = text.as_bytes();
        // CPython checks the full Unicode string for non-ASCII before parsing
        // its hex pairs. The first non-ASCII byte still has a scalar index.
        if let Some(position) = input.iter().position(|byte| !byte.is_ascii()) {
            return Err(invalid_digit(position));
        }
        decode(heap, input)?
    } else if crate::bytearrays::has_byte_buffer(heap, argument)? {
        let input = crate::bytearrays::buffer_bytes(heap, argument)?;
        decode(heap, &input)?
    } else {
        let name = heap.type_metadata(heap.type_of(argument)?)?.name;
        return Err(RuntimeError::TypeError(format!(
            "fromhex() argument must be str or bytes-like, not {name}"
        )));
    };
    let decoded = Value::from(decoded);
    if class == heap.builtin_type(BuiltinType::Bytes)? {
        return Ok(decoded);
    }
    let mut arguments = CallArgs::default();
    arguments.positional(decoded);
    heap.call(class, arguments)?.get()
}

fn invalid_digit(position: usize) -> RuntimeError {
    RuntimeError::ValueError(format!(
        "non-hexadecimal number found in fromhex() arg at position {position}"
    ))
}

fn nibble(byte: u8, position: usize) -> RuntimeResult<u8> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        _ => Err(invalid_digit(position)),
    }
}

fn decode(heap: &Heap, input: &[u8]) -> RuntimeResult<Vec<u8>> {
    let mut decoded = Vec::new();
    if decoded.try_reserve_exact(input.len() / 2).is_err() {
        return Err(crate::bytearrays::bytes_memory_error(heap)?);
    }
    let mut position = 0;
    while position < input.len() {
        if matches!(input[position], b'\t'..=b'\r' | b' ') {
            position += 1;
            continue;
        }
        let high = nibble(input[position], position)?;
        let Some(&low) = input.get(position + 1) else {
            return Err(RuntimeError::ValueError(
                "fromhex() arg must contain an even number of hexadecimal digits".into(),
            ));
        };
        decoded.push(high << 4 | nibble(low, position + 1)?);
        position += 2;
    }
    Ok(decoded)
}
