use crate::*;
use num_traits::ToPrimitive;
mod fromhex;
mod strip;
mod subclasses;

impl Heap {
    pub(crate) fn construct_bytes_from(&self, source: Option<&Value>) -> RuntimeResult<Value> {
        let Some(source) = source else {
            return Ok(Value::from(Vec::<u8>::new()));
        };
        if matches!(source, Value::Bytes(_)) {
            return Ok(source.clone());
        }
        let _source = self.root(source.clone())?;
        if let Some(handle) = source.object() {
            match self.kind(handle)? {
                ObjectKind::ByteArray => {
                    return Ok(Value::from(
                        self.bytearray_data(handle, |data| data.to_vec())?,
                    ));
                }
                ObjectKind::MemoryView => {
                    return Ok(Value::from(self.memory_view(handle)?.bytes(self)?));
                }
                _ => {}
            }
        }
        if let Some(converted) = invoke_special(self, source, "__bytes__", &[])? {
            let value = converted.get()?;
            if self.native_bytes(&value)?.is_some() {
                return Ok(value);
            }
            let kind = self.type_metadata(self.type_of(&value)?)?.name;
            return Err(RuntimeError::TypeError(format!(
                "__bytes__ returned non-bytes (type {kind})"
            )));
        }
        if self.native_unicode(source)?.is_some() {
            return Err(RuntimeError::TypeError(
                "string argument without an encoding".into(),
            ));
        }
        let count = if let Some(value) = self.native_integer(source)? {
            Some(value)
        } else if let Some(class) = self.special_class(source)? {
            if self.lookup_type_attr(class, "__index__")?.is_some() {
                let Value::Int(count) = native_operator_index(self, source)? else {
                    unreachable!("index protocol returns integer")
                };
                Some(count)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(count) = count {
            let size = count.to_isize().ok_or_else(|| {
                RuntimeError::OverflowError("cannot fit 'int' into an index-sized integer".into())
            })?;
            if size < 0 {
                return Err(RuntimeError::ValueError("negative count".into()));
            }
            let size = size as usize;
            check_size(size)?;
            let mut bytes = Vec::new();
            if bytes.try_reserve_exact(size).is_err() {
                return Err(crate::bytearrays::bytes_memory_error(self)?);
            }
            bytes.resize(size, 0);
            return Ok(Value::from(bytes));
        }
        if let Some(bytes) = crate::native_array::packed_bytes(self, source)? {
            return Ok(Value::from(bytes));
        }

        let iterator = match get_iterator(self, source.clone()) {
            Ok(iterator) => iterator,
            Err(error) if self.error_matches(&error, BuiltinType::TypeError)? => {
                if let RuntimeError::Raised(exception) = error {
                    self.clear_exception(exception)?;
                }
                let kind = self.type_metadata(self.type_of(source)?)?.name;
                return Err(RuntimeError::TypeError(format!(
                    "cannot convert '{kind}' object to bytes"
                )));
            }
            Err(error) => return Err(error),
        };
        let Value::Int(hint) =
            native_operator_call(self, "length_hint", &[source.clone(), Value::from(64)])?
        else {
            unreachable!("length hint returns integer")
        };
        let hint = hint.to_usize().expect("nonnegative native length hint");
        let bytes = crate::bytearrays::collect_iterator_octets(
            self,
            &iterator,
            hint,
            "bytes must be in range(0, 256)",
        )?;
        Ok(Value::from(bytes))
    }
}

fn check_size(size: usize) -> RuntimeResult<()> {
    // CPython's variable-length bytes allocation includes four words and NUL.
    let overhead = 4 * size_of::<isize>() + 1;
    if size > isize::MAX as usize - overhead {
        return Err(RuntimeError::OverflowError(
            "byte string is too large".into(),
        ));
    }
    Ok(())
}

pub(super) fn initialize(heap: &Heap, class: ObjectHandle) -> RuntimeResult<()> {
    subclasses::initialize(heap, class)?;
    fromhex::initialize(heap, class)?;
    crate::bytearrays::install_maketrans(heap, class, BuiltinType::Bytes)?;
    for (name, doc, code) in [
        (
            "decode",
            "Decode the bytes using the codec registered for encoding.",
            decode as NativeCode,
        ),
        (
            "find",
            "Return the lowest index of the byte or subsequence, or -1.",
            find,
        ),
        (
            "hex",
            "Return two hexadecimal digits per byte, with optional group separators.",
            crate::bytearrays::hex::bytes_hex,
        ),
        (
            "endswith",
            "Return whether the selected bytes end with the suffix.",
            endswith,
        ),
        (
            "startswith",
            "Return whether the selected bytes start with the prefix.",
            startswith,
        ),
        ("ljust", "Return a left-justified copy of the bytes.", ljust),
        (
            "strip",
            "Remove bytes from both ends, using ASCII whitespace by default.",
            strip::both,
        ),
        (
            "lstrip",
            "Remove leading bytes, using ASCII whitespace by default.",
            strip::left,
        ),
        (
            "rstrip",
            "Strip trailing bytes contained in the argument.",
            strip::right,
        ),
        (
            "split",
            "Split the bytes into a list of subsequences separated by sep.",
            split,
        ),
        (
            "translate",
            "Return a copy with the specified octet translation and deletions.",
            translate,
        ),
    ] {
        let method = heap.method_descriptor(class, name, Some(doc), code)?;
        heap.set_attr(class, name, Value::Object(method))?;
    }
    Ok(())
}

fn split(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let positional = call.varargs.len();
    let supplied = positional + call.varkw.len();
    if supplied > 2 {
        let kind = if positional == 0 { "keyword arguments" } else { "arguments" };
        return Err(RuntimeError::TypeError(format!("split() takes at most 2 {kind} ({supplied} given)")));
    }
    let mut arguments = [call.varargs.first(), call.varargs.get(1)];
    for (name, value) in &call.varkw {
        let index = match name.as_str() {
            "sep" => 0,
            "maxsplit" => 1,
            _ => return Err(RuntimeError::TypeError(format!("split() got an unexpected keyword argument '{name}'"))),
        };
        if arguments[index].replace(value).is_some() {
            return Err(RuntimeError::TypeError(format!("argument for split() given by name ('{name}') and position ({})", index + 1)));
        }
    }
    let [separator, limit] = arguments;
    let limit = if let Some(value) = limit {
        let Value::Int(value) = native_operator_index(heap, value)? else { unreachable!("index returns int") };
        value.to_isize().ok_or_else(|| RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into()))?
    } else {
        -1
    };
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let (receiver, bytes) = subclasses::receiver(heap, env)?;
    let parts = match separator {
        None | Some(Value::None) => split_ascii_whitespace(&receiver, &bytes, limit),
        Some(separator) => {
            let separator = crate::bytearrays::buffer_bytes(heap, separator)?;
            if separator.is_empty() { return Err(RuntimeError::ValueError("empty separator".into())); }
            split_separator(&receiver, &bytes, &separator, limit)
        }
    };
    Ok(Value::Object(heap.list(parts)?))
}

fn split_ascii_whitespace(receiver: &Value, bytes: &std::rc::Rc<[u8]>, limit: usize) -> Vec<Value> {
    let is_space = |byte| matches!(byte, b'\t'..=b'\r' | b' ');
    let mut start = 0;
    let mut parts = Vec::new();
    while let Some(word) = bytes[start..].iter().position(|&byte| !is_space(byte)) {
        start += word;
        if parts.len() == limit {
            parts.push(Value::Bytes(bytes[start..].into()));
            break;
        }
        let end = bytes[start..].iter().position(|&byte| is_space(byte)).map_or(bytes.len(), |length| start + length);
        if start == 0 && end == bytes.len() {
            parts.push(subclasses::exact_result(receiver, bytes.clone()));
            break;
        }
        parts.push(Value::Bytes(bytes[start..end].into()));
        start = end;
    }
    parts
}

fn split_separator(receiver: &Value, bytes: &std::rc::Rc<[u8]>, separator: &[u8], limit: usize) -> Vec<Value> {
    let mut start = 0;
    let mut parts = Vec::new();
    for _ in 0..limit {
        let remaining = &bytes[start..];
        let offset = match separator {
            [separator] => remaining.iter().position(|byte| byte == separator),
            _ => remaining.windows(separator.len()).position(|part| part == separator),
        };
        let Some(offset) = offset else { break; };
        let end = start + offset;
        parts.push(Value::Bytes(bytes[start..end].into()));
        start = end + separator.len();
    }
    parts.push(if start == 0 {
        subclasses::exact_result(receiver, bytes.clone())
    } else {
        Value::Bytes(bytes[start..].into())
    });
    parts
}

fn find(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let bounds = crate::bytearrays::search_bounds(heap, &call, "bytes", "find")?;
    let needle = crate::bytearrays::find_needle(heap, &call.varargs[0])?;
    let (_, bytes) = subclasses::receiver(heap, env)?;
    Ok(crate::bytearrays::find_in(&bytes, &needle, bounds))
}

fn endswith(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let receiver = heap.native_method_receiver(env)?;
    crate::bytearrays::affix_test(heap, &receiver, &call, "bytes", true)
}

fn startswith(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let receiver = heap.native_method_receiver(env)?;
    crate::bytearrays::affix_test(heap, &receiver, &call, "bytes", false)
}

fn ljust(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (width, fill) = crate::bytearrays::ljust_arguments(heap, &call, "bytes")?;
    let (receiver, bytes) = subclasses::receiver(heap, env)?;
    if width <= bytes.len() {
        return Ok(subclasses::exact_result(&receiver, bytes));
    }
    check_size(width)?;
    let result = crate::bytearrays::padded_bytes(&bytes, width, fill);
    let Ok(result) = result else {
        return Err(crate::bytearrays::bytes_memory_error(heap)?);
    };
    Ok(Value::from(result))
}

fn translate(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let translation = crate::bytearrays::translation(heap, &call)?;
    let (receiver, bytes) = subclasses::receiver(heap, env)?;
    let Ok(result) = translation.apply(&bytes) else {
        return Err(crate::bytearrays::bytes_memory_error(heap)?);
    };
    Ok(result.map_or_else(|| subclasses::exact_result(&receiver, bytes), Value::from))
}

fn decode(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (encoding, errors) = crate::text_codecs::options(heap, &call, "decode")?;
    let (_, bytes) = subclasses::receiver(heap, env)?;
    match encoding.as_str() {
        "utf-8" | "utf8" | "utf" | "u8" | "utf8-ucs2" | "utf8-ucs4" | "cp65001" | "utf-8-sig" => {
            let bytes = if encoding == "utf-8-sig" {
                bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes)
            } else {
                &bytes
            };
            decode_utf8(bytes, &errors).map(Value::from)
        }
        "ascii" | "us-ascii" | "646" => {
            let mut text = String::new();
            for &byte in bytes.iter() {
                if byte.is_ascii() {
                    text.push(char::from(byte));
                } else if errors.as_ref() == "replace" {
                    text.push('\u{fffd}');
                } else if errors.as_ref() != "ignore" {
                    return Err(malformed("ASCII", &errors));
                }
            }
            Ok(Value::from(text))
        }
        "latin1" | "latin-1" | "iso-8859-1" | "iso8859-1" => {
            Ok(Value::from(crate::text_codecs::decode_latin1(&bytes)))
        }
        _ => Err(RuntimeError::Unsupported(
            "native bytes.decode codec is not implemented",
        )),
    }
}

fn malformed(encoding: &str, errors: &str) -> RuntimeError {
    match (encoding, errors) {
        (_, "surrogateescape") => RuntimeError::Unsupported(
            "malformed surrogateescape decoding requires surrogate Unicode storage",
        ),
        ("ASCII", "strict") => {
            RuntimeError::Unsupported("strict malformed ASCII decode requires UnicodeDecodeError")
        }
        ("UTF-8", "strict") => {
            RuntimeError::Unsupported("strict malformed UTF-8 decode requires UnicodeDecodeError")
        }
        _ => RuntimeError::Unsupported("native decode error handler is not implemented"),
    }
}

fn decode_utf8(mut bytes: &[u8], errors: &str) -> RuntimeResult<String> {
    if errors == "replace" {
        return Ok(String::from_utf8_lossy(bytes).into_owned());
    }
    if errors != "ignore" {
        return std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| malformed("UTF-8", errors));
    }
    let mut decoded = String::new();
    loop {
        match std::str::from_utf8(bytes) {
            Ok(text) => {
                decoded.push_str(text);
                return Ok(decoded);
            }
            Err(err) => {
                let valid = err.valid_up_to();
                decoded.push_str(
                    std::str::from_utf8(&bytes[..valid]).expect("validated UTF-8 prefix"),
                );
                let Some(invalid) = err.error_len() else {
                    return Ok(decoded);
                };
                bytes = &bytes[valid + invalid..];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_search_bounds_suffix_order_and_rstrip_identity() {
        let mut heap = Heap::new();
        let data = Value::from(b"abcbca".to_vec());
        let mut invoke = |name, operands: Vec<Value>| {
            let method = heap.get_attribute(data.clone(), name).unwrap();
            let args = CallArgs {
                arguments: operands.into_iter().map(Argument::Positional).collect(),
            };
            heap.call_value(method.get().unwrap(), args)?.get()
        };
        assert_eq!(
            invoke("find", vec![Value::from(b"bc".to_vec()), Value::from(2)]).unwrap(),
            Value::from(3)
        );
        assert_eq!(
            invoke("find", vec![Value::from(Vec::<u8>::new()), Value::from(7)]).unwrap(),
            Value::from(-1)
        );
        let unchanged = invoke("rstrip", vec![Value::from(b"!".to_vec())]).unwrap();
        let (Value::Bytes(original), Value::Bytes(result)) = (&data, unchanged) else {
            panic!("expected native bytes")
        };
        assert!(std::rc::Rc::ptr_eq(original, &result));

        let suffixes = Value::Object(
            heap.tuple(vec![Value::from(b"ca".to_vec()), Value::from(7)])
                .unwrap(),
        );
        let endswith = heap.get_attribute(data, "endswith").unwrap();
        let args = CallArgs {
            arguments: vec![Argument::Positional(suffixes)],
        };
        assert_eq!(
            heap.call_value(endswith.get().unwrap(), args)
                .unwrap()
                .get()
                .unwrap(),
            Value::Bool(true)
        );
    }

    #[test]
    fn bytes_constructor_consumes_actual_iterators_and_keeps_existing_bytes_identity() {
        let mut heap = Heap::new();
        let constructor = Value::Object(heap.builtin_type(BuiltinType::Bytes).unwrap());
        let source = Value::Object(
            heap.list(vec![Value::Bool(false), Value::from(126), Value::from(255)])
                .unwrap(),
        );
        let iterable = get_iterator(&heap, source).unwrap();
        let args = |source| CallArgs {
            arguments: vec![Argument::Positional(source)],
        };
        let result = heap
            .call_value(constructor.clone(), args(iterable.get().unwrap()))
            .unwrap();
        let Value::Bytes(octets) = result.get().unwrap() else {
            panic!("expected direct bytes")
        };
        assert_eq!(octets.as_ref(), &[0, 126, 255]);
        let result = heap
            .call_value(constructor.clone(), args(Value::Bytes(octets.clone())))
            .unwrap();
        let Value::Bytes(same) = result.get().unwrap() else {
            panic!("expected direct bytes")
        };
        assert!(std::rc::Rc::ptr_eq(&octets, &same));
        let bad = Value::Object(heap.list(vec![Value::from(256)]).unwrap());
        assert_eq!(
            heap.call_value(constructor, args(bad)).err().unwrap(),
            RuntimeError::ValueError("bytes must be in range(0, 256)".into())
        );
    }

    #[test]
    fn bytes_and_bytearray_use_real_padding_and_deletion_tables() {
        let mut heap = Heap::new();
        let immutable = Value::from(b"ab".to_vec());
        let mutable = Value::Object(heap.bytearray(b"ab".to_vec()).unwrap());
        let _mutable = heap.root(mutable.clone()).unwrap();
        for (receiver, is_mutable) in [(immutable, false), (mutable, true)] {
            let method = heap.get_attribute(receiver, "ljust").unwrap();
            let mut arguments = CallArgs::default();
            arguments.positional(Value::from(4));
            arguments.positional(Value::from(b"!".to_vec()));
            let padded = heap.call_value(method.get().unwrap(), arguments).unwrap();
            let translate = heap
                .get_attribute(padded.get().unwrap(), "translate")
                .unwrap();
            let mut arguments = CallArgs::default();
            arguments.positional(Value::None);
            arguments.keyword("delete", Value::from(b"b".to_vec()));
            let translated = heap
                .call_value(translate.get().unwrap(), arguments)
                .unwrap();
            let value = translated.get().unwrap();
            if is_mutable {
                assert_eq!(
                    heap.bytearray_data(value.object().unwrap(), |data| data.to_vec())
                        .unwrap(),
                    b"a!!"
                );
            } else {
                assert_eq!(value, Value::from(b"a!!".to_vec()));
            }
        }
    }
}
