use super::*;
#[cfg(windows)]
use num_traits::ToPrimitive;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Encoding {
    Utf8,
    Ascii,
    Latin1,
}

impl Encoding {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Ascii => "ascii",
            Self::Latin1 => "latin-1",
        }
    }

    fn limit(self) -> u32 {
        match self {
            Self::Ascii => 0x80,
            Self::Latin1 => 0x100,
            Self::Utf8 => unreachable!("UTF-8 accepts all Unicode scalars"),
        }
    }

    pub(super) fn representable_bytes(self, text: &str) -> Option<Rc<[u8]>> {
        if self == Self::Utf8 || text.is_ascii() {
            return Some(Rc::from(text.as_bytes()));
        }
        if self == Self::Latin1 {
            return text.chars()
                .map(|point| u8::try_from(u32::from(point)))
                .collect::<Result<Vec<_>, _>>()
                .ok()
                .map(Rc::from);
        }
        None
    }
}

pub(super) fn initialize(heap: &Heap, module: ObjectHandle, state: ObjectHandle) -> RuntimeResult<()> {
    for (name, code, incremental) in [
        ("utf_8_encode", utf8_encode as NativeCode, false),
        ("ascii_encode", ascii_encode, false),
        ("latin_1_encode", latin1_encode, false),
        ("utf_8_decode", utf8_decode, true),
        ("ascii_decode", ascii_decode, false),
        ("latin_1_decode", latin1_decode, false),
    ] {
        export(heap, module, state, name, code, false, incremental)?;
    }
    #[cfg(windows)]
    {
        export(heap, module, state, "code_page_encode", code_page_encode, true, false)?;
        export(heap, module, state, "code_page_decode", code_page_decode, true, true)?;
    }
    Ok(())
}

fn export(
    heap: &Heap,
    module: ObjectHandle,
    state: ObjectHandle,
    name: &str,
    code: NativeCode,
    code_page: bool,
    incremental: bool,
) -> RuntimeResult<()> {
    let positional = ParameterKind::PositionalOnly;
    let mut parameters = Vec::new();
    if code_page {
        parameters.push(Parameter::required("code_page", positional));
    }
    parameters.extend([
        Parameter::required("data", positional),
        Parameter::defaulted("errors", positional, Value::None),
    ]);
    if incremental {
        parameters.push(Parameter::defaulted("final", positional, Value::Bool(false)));
    }
    let value = function(heap, name, Some(state), code, parameters)?;
    heap.set_attr(module, name, value)
}

pub(super) fn bytes(heap: &Heap, value: &Value) -> RuntimeResult<Rc<[u8]>> {
    if let Some(bytes) = heap.native_bytes(value)? {
        return Ok(bytes);
    }
    match value {
        Value::Bytes(bytes) => return Ok(bytes.clone()),
        Value::Object(handle) => match heap.kind(*handle)? {
            ObjectKind::ByteArray => return heap.bytearray_data(*handle, |buffer| Rc::from(buffer)),
            ObjectKind::MemoryView => {
                let view = heap.memory_view(*handle)?;
                if view.length != 0 && !view.contiguous() {
                    return Err(RuntimeError::BufferError(
                        "memoryview: underlying buffer is not C-contiguous".into(),
                    ));
                }
                return Ok(Rc::from(view.bytes(heap)?));
            }
            _ => {}
        },
        _ => {}
    }
    let name = heap.type_metadata(heap.type_of(value)?)?.name;
    Err(RuntimeError::TypeError(format!("a bytes-like object is required, not '{name}'")))
}

fn options(heap: &Heap, call: &BoundCall) -> RuntimeResult<(Value, Rc<str>)> {
    let errors = argument(call, "errors");
    let errors = if errors == Value::None {
        Rc::from("strict")
    } else {
        name_arg(heap, &errors, "errors")?
    };
    Ok((argument(call, "data"), errors))
}

fn encode(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    encoding: Encoding,
) -> RuntimeResult<Value> {
    let (data, errors) = options(heap, &call)?;
    let text = heap.native_unicode(&data)?.ok_or_else(|| {
        RuntimeError::TypeError("codec encoder requires str".into())
    })?;
    if let Some(bytes) = encoding.representable_bytes(&text) {
        return consumed(heap, Value::Bytes(bytes), text.chars().count());
    }
    let registry = Registry::from_environment(heap, env)?;
    let limit = encoding.limit();
    let reason = match encoding {
        Encoding::Ascii => "ordinal not in range(128)",
        _ => "ordinal not in range(256)",
    };
    let points = text.chars().collect::<Vec<_>>();
    let mut bytes = Vec::with_capacity(points.len());
    let mut position = 0;
    while position < points.len() {
        let point = u32::from(points[position]);
        if point < limit {
            bytes.push(point as u8);
            position += 1;
            continue;
        }
        let start = position;
        while position < points.len() && u32::from(points[position]) >= limit {
            position += 1;
        }
        let (replacement, resume) = errors::recover(
            heap, registry, &errors, encoding, errors::Kind::Encode,
            data.clone(), start..position, reason, points.len(),
        )?;
        if let Value::Bytes(replacement) = replacement {
            bytes.extend_from_slice(&replacement);
        } else if let Some(replacement) = heap.native_unicode(&replacement)? {
            for replacement in replacement.chars().map(u32::from) {
                if replacement >= limit {
                    errors::recover(
                        heap, registry, "strict", encoding, errors::Kind::Encode,
                        data.clone(), start..position, reason, points.len(),
                    )?;
                    return Err(RuntimeError::TypeError("error handler returned characters outside the codec's range".into()));
                }
                bytes.push(replacement as u8);
            }
        } else {
            return Err(RuntimeError::TypeError(
                "encoding error handler must return (str/bytes, int) tuple".into(),
            ));
        }
        position = resume;
    }
    consumed(heap, Value::from(bytes), points.len())
}

fn decode(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    encoding: Encoding,
) -> RuntimeResult<Value> {
    let (data, errors) = options(heap, &call)?;
    let bytes = bytes(heap, &data)?;
    if encoding == Encoding::Latin1 {
        let text = crate::text_codecs::decode_latin1(&bytes);
        return consumed(heap, Value::from(text), bytes.len());
    }
    let final_chunk = call.get("final").map(|value| truthy(heap, value)).transpose()?.unwrap_or(true);
    let mut position = 0;
    let mut text = String::new();
    while position < bytes.len() {
        let input = &bytes[position..];
        let (prefix, malformed, reason) = match encoding {
            Encoding::Ascii => match input.iter().position(|byte| !byte.is_ascii()) {
                Some(prefix) => (prefix, 1, "ordinal not in range(128)"),
                None => (input.len(), 0, ""),
            },
            Encoding::Utf8 => match std::str::from_utf8(input) {
                Ok(_) => (input.len(), 0, ""),
                Err(error) => {
                    let prefix = error.valid_up_to();
                    let (length, reason) = match error.error_len() {
                        None if !final_chunk => (0, ""),
                        None => (input.len() - prefix, "unexpected end of data"),
                        Some(length) if (0xc2..=0xf4).contains(&input[prefix]) => {
                            (length, "invalid continuation byte")
                        }
                        Some(length) => (length, "invalid start byte"),
                    };
                    (prefix, length, reason)
                }
            },
            Encoding::Latin1 => unreachable!("Latin-1 consumed before validation"),
        };
        text.push_str(std::str::from_utf8(&input[..prefix]).expect("validated text prefix"));
        position += prefix;
        if malformed == 0 {
            break;
        }
        let registry = Registry::from_environment(heap, env)?;
        let (replacement, resume) = errors::recover(
            heap, registry, &errors, encoding, errors::Kind::Decode,
            Value::Bytes(bytes.clone()), position..position + malformed, reason, bytes.len(),
        )?;
        let replacement = heap.native_unicode(&replacement)?.ok_or_else(|| {
            RuntimeError::TypeError("decoding error handler must return (str, int) tuple".into())
        })?;
        text.push_str(&replacement);
        position = resume;
    }
    consumed(heap, Value::from(text), position)
}

fn utf8_encode(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    encode(heap, env, call, Encoding::Utf8)
}

fn ascii_encode(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    encode(heap, env, call, Encoding::Ascii)
}

fn latin1_encode(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    encode(heap, env, call, Encoding::Latin1)
}

fn utf8_decode(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    decode(heap, env, call, Encoding::Utf8)
}

fn ascii_decode(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    decode(heap, env, call, Encoding::Ascii)
}

fn latin1_decode(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    decode(heap, env, call, Encoding::Latin1)
}

#[cfg(windows)]
fn code_page(heap: &Heap, call: &BoundCall) -> RuntimeResult<Encoding> {
    let page = heap.native_integer(&argument(call, "code_page"))?.ok_or_else(|| {
        RuntimeError::TypeError("code_page must be an integer".into())
    })?;
    let page = page
        .to_i32()
        .ok_or_else(|| RuntimeError::OverflowError("code page does not fit in C int".into()))?;
    match page {
        65001 => Ok(Encoding::Utf8),
        20127 => Ok(Encoding::Ascii),
        28591 => Ok(Encoding::Latin1),
        _ => {
            let error = heap.builtin_exception(
                BuiltinType::OSError, vec![Value::from("code page is unavailable")], None,
            )?;
            Err(heap.raise(error)?)
        }
    }
}

#[cfg(windows)]
fn code_page_encode(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let encoding = code_page(heap, &call)?;
    encode(heap, env, call, encoding)
}

#[cfg(windows)]
fn code_page_decode(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let encoding = code_page(heap, &call)?;
    decode(heap, env, call, encoding)
}
