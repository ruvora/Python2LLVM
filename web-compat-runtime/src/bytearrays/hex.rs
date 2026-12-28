//! ASCII hexadecimal rendering for the two native byte layouts.
use crate::{
    BoundCall, Heap, ObjectHandle, RuntimeError, RuntimeResult, Value, length,
    native_operator_index,
};
use num_traits::ToPrimitive;

struct Options {
    separator: Option<char>,
    grouping: i32,
}

fn arguments(heap: &Heap, call: &BoundCall) -> RuntimeResult<Options> {
    let positional = call.varargs.len();
    let supplied = positional + call.varkw.len();
    if supplied > 2 {
        let kind = if positional == 0 {
            "keyword arguments"
        } else {
            "arguments"
        };
        return Err(RuntimeError::TypeError(format!(
            "hex() takes at most 2 {kind} ({supplied} given)"
        )));
    }
    let mut values = [call.varargs.first(), call.varargs.get(1)];
    for (name, value) in &call.varkw {
        let index = match name.as_str() {
            "sep" => 0,
            "bytes_per_sep" => 1,
            _ => {
                return Err(RuntimeError::TypeError(format!(
                    "hex() got an unexpected keyword argument '{name}'"
                )));
            }
        };
        if values[index].replace(value).is_some() {
            return Err(RuntimeError::TypeError(format!(
                "argument for hex() given by name ('{name}') and position ({})",
                index + 1
            )));
        }
    }
    let [separator, grouping] = values;
    let grouping = match grouping {
        None => 1,
        Some(value) => {
            let Value::Int(value) = native_operator_index(heap, value)? else {
                unreachable!("index returns int");
            };
            value.to_i32().ok_or_else(|| {
                RuntimeError::OverflowError("Python int too large to convert to C int".into())
            })?
        }
    };
    let separator = separator
        .map(|value| separator_character(heap, value))
        .transpose()?;
    Ok(Options {
        separator,
        grouping,
    })
}

fn separator_character(heap: &Heap, value: &Value) -> RuntimeResult<char> {
    let size = match length(heap, value) {
        Err(RuntimeError::TypeError(message))
            if message == format!("object of type '{}' has no len()", value.kind()) =>
        {
            let name = heap.type_metadata(heap.type_of(value)?)?.name;
            return Err(RuntimeError::TypeError(format!(
                "object of type '{name}' has no len()"
            )));
        }
        result => result?,
    };
    if size != 1 {
        return Err(RuntimeError::ValueError("sep must be length 1.".into()));
    }
    // CPython checks the length protocol before using the first unit of the
    // actual bytes or Unicode store. Empty stores still have a NUL terminator.
    let separator = if let Some(text) = heap.native_unicode(value)? {
        text.chars().next().unwrap_or('\0')
    } else if let Some(bytes) = heap.native_bytes(value)? {
        char::from(bytes.first().copied().unwrap_or(0))
    } else {
        return Err(RuntimeError::TypeError("sep must be str or bytes.".into()));
    };
    if !separator.is_ascii() {
        return Err(RuntimeError::ValueError("sep must be ASCII.".into()));
    }
    Ok(separator)
}

fn render(data: &[u8], options: Options) -> Option<String> {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let separator = options.separator.filter(|_| options.grouping != 0);
    let width = options.grouping.unsigned_abs() as usize;
    let separator_count = if separator.is_some() {
        data.len().saturating_sub(1) / width
    } else {
        0
    };
    let capacity = data.len().checked_mul(2)?.checked_add(separator_count)?;
    let mut output = String::new();
    output.try_reserve_exact(capacity).ok()?;
    for (index, &byte) in data.iter().enumerate() {
        if let Some(separator) = separator {
            let position = if options.grouping < 0 {
                index
            } else {
                data.len() - index
            };
            if index != 0 && position % width == 0 {
                output.push(separator);
            }
        }
        output.push(char::from(DIGITS[usize::from(byte >> 4)]));
        output.push(char::from(DIGITS[usize::from(byte & 15)]));
    }
    Some(output)
}

pub(crate) fn bytes_hex(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let options = arguments(heap, &call)?;
    let receiver = heap.native_method_receiver(env)?;
    let data = heap
        .native_bytes(&receiver)?
        .expect("validated bytes receiver");
    match render(&data, options) {
        Some(result) => Ok(Value::from(result)),
        None => Err(super::bytes_memory_error(heap)?),
    }
}

pub(super) fn bytearray_hex(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    // User __index__ and __len__ callbacks can mutate the receiver.
    let options = arguments(heap, &call)?;
    let receiver = heap
        .native_method_receiver(env)?
        .object()
        .expect("validated bytearray receiver");
    match heap.bytearray_data(receiver, |data| render(data, options))? {
        Some(result) => Ok(Value::from(result)),
        None => Err(super::bytes_memory_error(heap)?),
    }
}
