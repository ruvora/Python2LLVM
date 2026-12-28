use crate::*;
use num_traits::ToPrimitive;

fn unary(call: &BoundCall, name: &str) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes no keyword arguments"
        )));
    }
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes exactly one argument ({} given)",
            call.varargs.len()
        )));
    }
    Ok(call.varargs[0].clone())
}

pub(crate) fn builtin_ord(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let value = unary(&call, "ord")?;
    let from_bytes = |bytes: &[u8]| (bytes.len(), bytes.first().map(|&octet| i64::from(octet)));
    let (length, ordinal) = match &value {
        Value::Unicode(text) => (
            text.chars().count(),
            text.chars().next().map(|c| i64::from(u32::from(c))),
        ),
        Value::Bytes(bytes) => from_bytes(bytes),
        Value::Object(handle) if heap.kind(*handle)? == ObjectKind::ByteArray => {
            heap.bytearray_data(*handle, from_bytes)?
        }
        _ => {
            let name = heap.type_metadata(heap.type_of(&value)?)?.name;
            return Err(RuntimeError::TypeError(format!(
                "ord() expected string of length 1, but {name} found"
            )));
        }
    };
    if length != 1 {
        return Err(RuntimeError::TypeError(format!(
            "ord() expected a character, but string of length {length} found"
        )));
    }
    Ok(Value::from(ordinal.unwrap()))
}

pub(crate) fn builtin_chr(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let value = unary(&call, "chr")?;
    let Value::Int(index) = native_operator_index(heap, &value)? else {
        unreachable!()
    };
    let ordinal = index
        .to_u32()
        .filter(|&index| index <= 0x10ffff)
        .ok_or_else(|| RuntimeError::ValueError("chr() arg not in range(0x110000)".into()))?;
    let ch = char::from_u32(ordinal).ok_or(RuntimeError::Unsupported(
        "Unicode surrogate strings are not implemented",
    ))?;
    Ok(Value::from(ch.to_string()))
}
