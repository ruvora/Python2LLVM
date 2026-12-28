use crate::{BoundCall, Heap, ObjectHandle, RuntimeError, RuntimeResult, Value};
use std::rc::Rc;

pub(crate) fn options(
    heap: &Heap,
    call: &BoundCall,
    method: &str,
) -> RuntimeResult<(String, Rc<str>)> {
    let supplied = call.varargs.len() + call.varkw.len();
    if supplied > 2 {
        return Err(RuntimeError::TypeError(format!(
            "{method}() takes at most 2 arguments ({supplied} given)"
        )));
    }
    let names = ["encoding", "errors"];
    let mut values = [call.varargs.first(), call.varargs.get(1)];
    for (index, name) in names.iter().enumerate() {
        if let Some((_, value)) = call.varkw.iter().find(|(key, _)| key == name) {
            if values[index].is_some() {
                return Err(RuntimeError::TypeError(format!(
                    "argument for {method}() given by name ('{name}') and position ({})",
                    index + 1
                )));
            }
            values[index] = Some(value);
        }
    }
    if let Some((key, _)) = call
        .varkw
        .iter()
        .find(|(key, _)| !names.contains(&key.as_str()))
    {
        return Err(RuntimeError::TypeError(format!(
            "{method}() got an unexpected keyword argument '{key}'"
        )));
    }
    let argument = |index: usize, default: &'static str| -> RuntimeResult<Rc<str>> {
        let Some(value) = values[index] else {
            return Ok(Rc::from(default));
        };
        let Some(text) = heap.native_unicode(value)? else {
            let type_name = if *value == Value::None {
                "None".into()
            } else {
                heap.type_metadata(heap.type_of(value)?)?.name
            };
            return Err(RuntimeError::TypeError(format!(
                "{method}() argument '{}' must be str, not {type_name}",
                names[index]
            )));
        };
        if text.contains('\0') {
            return Err(RuntimeError::ValueError("embedded null character".into()));
        }
        Ok(text)
    };
    Ok((
        normalize_encoding(&argument(0, "utf-8")?, '-'),
        argument(1, "strict")?,
    ))
}

pub(crate) fn normalize_encoding(encoding: &str, delimiter: char) -> String {
    let mut normalized = String::with_capacity(encoding.len());
    let mut separator = false;
    for ch in encoding.chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' {
            if separator && !normalized.is_empty() {
                normalized.push(delimiter);
            }
            normalized.push(ch.to_ascii_lowercase());
            separator = false;
        } else {
            separator = true;
        }
    }
    normalized
}

pub(crate) fn decode_latin1(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}

pub(crate) fn encode(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let (encoding, errors) = options(heap, &call, "encode")?;
    let receiver = heap.native_method_receiver(environment)?;
    encode_value(heap, receiver, &encoding, errors)
}

pub(crate) fn encode_value(
    heap: &mut Heap,
    receiver: Value,
    encoding: &str,
    errors: Rc<str>,
) -> RuntimeResult<Value> {
    let text = heap
        .native_unicode(&receiver)?
        .expect("validated Unicode receiver");
    let bytes = match encoding {
        "unicode-escape" => Rc::from(crate::native_codecs::unicode_escape_bytes(&text)),
        "utf-8" | "utf8" | "utf" | "u8" | "utf8-ucs2" | "utf8-ucs4" | "cp65001" => {
            Rc::from(text.as_bytes())
        }
        "utf-8-sig" => {
            let mut bytes = Vec::with_capacity(3 + text.len());
            bytes.extend_from_slice(&[0xef, 0xbb, 0xbf]);
            bytes.extend_from_slice(text.as_bytes());
            Rc::from(bytes)
        }
        _ => {
            if let Some(encoded) =
                crate::native_codecs::encode_single_byte(heap, receiver, &text, encoding, errors)?
            {
                return Ok(encoded);
            }
            return Err(RuntimeError::Unsupported(
                "native str.encode codec is not implemented",
            ));
        }
    };
    Ok(Value::Bytes(bytes))
}
