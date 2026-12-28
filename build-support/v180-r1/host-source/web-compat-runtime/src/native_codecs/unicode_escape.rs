//! Real Python unicode-escape scalar codec and incremental byte decoder.
//! Native strings contain Unicode scalars; valid lone-surrogate outputs and
//! Unicode name lookup remain explicit boundaries, never replacements.
use super::*;
use std::fmt::Write;

pub(super) fn initialize(
    heap: &Heap,
    module: ObjectHandle,
    state: ObjectHandle,
) -> RuntimeResult<()> {
    let positional = ParameterKind::PositionalOnly;
    for (name, code, parameters) in [
        (
            "unicode_escape_encode",
            encode as NativeCode,
            vec![
                Parameter::required("str", positional),
                Parameter::defaulted("errors", positional, Value::None),
            ],
        ),
        (
            "unicode_escape_decode",
            decode,
            vec![
                Parameter::required("data", positional),
                Parameter::defaulted("errors", positional, Value::None),
                Parameter::defaulted("final", positional, Value::Bool(true)),
            ],
        ),
    ] {
        let value = function(heap, name, Some(state), code, parameters)?;
        heap.bind_builtin_receiver(
            value.object().expect("native codec function"),
            Value::Object(module),
        )?;
        heap.set_attr(module, name, value)?;
    }
    Ok(())
}

pub(crate) fn encode_scalars(text: &str) -> Vec<u8> {
    let mut output = String::with_capacity(text.len());
    for scalar in text.chars() {
        match scalar {
            '\\' => output.push_str("\\\\"),
            '\t' => output.push_str("\\t"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            ' '..='~' => output.push(scalar),
            scalar if scalar as u32 <= 0xff => {
                write!(output, "\\x{:02x}", scalar as u32).expect("String formatting");
            }
            scalar if scalar as u32 <= 0xffff => {
                write!(output, "\\u{:04x}", scalar as u32).expect("String formatting");
            }
            scalar => {
                write!(output, "\\U{:08x}", scalar as u32).expect("String formatting");
            }
        }
    }
    output.into_bytes()
}

fn error_option(heap: &Heap, call: &BoundCall, function: &str) -> RuntimeResult<Rc<str>> {
    let value = argument(call, "errors");
    if value == Value::None {
        Ok(Rc::from("strict"))
    } else {
        if heap.native_unicode(&value)?.is_none() {
            let name = heap.type_metadata(heap.type_of(&value)?)?.name;
            return Err(RuntimeError::TypeError(format!(
                "{function}() argument 2 must be str or None, not {name}"
            )));
        }
        name_arg(heap, &value, "errors")
    }
}

fn encode(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = argument(&call, "str");
    let Some(text) = heap.native_unicode(&value)? else {
        let name = heap.type_metadata(heap.type_of(&value)?)?.name;
        return Err(RuntimeError::TypeError(format!(
            "unicode_escape_encode() argument 1 must be str, not {name}"
        )));
    };
    let _errors = error_option(heap, &call, "unicode_escape_encode")?;
    consumed(
        heap,
        Value::from(encode_scalars(&text)),
        text.chars().count(),
    )
}

#[derive(Debug, PartialEq, Eq)]
enum Escape {
    Text(String, usize, Option<String>),
    Incomplete,
    Fault(usize, &'static str),
    Unsupported(&'static str),
}

fn escaped(bytes: &[u8], start: usize, final_chunk: bool) -> Escape {
    let mut position = start + 1;
    let Some(&escape) = bytes.get(position) else {
        return if final_chunk {
            Escape::Fault(position, "\\ at end of string")
        } else {
            Escape::Incomplete
        };
    };
    position += 1;
    let scalar = match escape {
        b'\n' => return Escape::Text(String::new(), position, None),
        b'\\' => '\\',
        b'\'' => '\'',
        b'"' => '"',
        b'a' => '\x07',
        b'b' => '\x08',
        b'f' => '\x0c',
        b'n' => '\n',
        b'r' => '\r',
        b't' => '\t',
        b'v' => '\x0b',
        b'0'..=b'7' => {
            let mut value = u32::from(escape - b'0');
            while position < bytes.len()
                && position < start + 4
                && (b'0'..=b'7').contains(&bytes[position])
            {
                value = value * 8 + u32::from(bytes[position] - b'0');
                position += 1;
            }
            let warning = if value > 0xff {
                Some(format!(
                    "\"{}\" is an invalid octal escape sequence. Such sequences will not work in the future. ",
                    crate::text_codecs::decode_latin1(&bytes[start..position])
                ))
            } else {
                None
            };
            return Escape::Text(
                char::from_u32(value).expect("octal scalar").to_string(),
                position,
                warning,
            );
        }
        b'x' | b'u' | b'U' => {
            let (digits, reason) = match escape {
                b'x' => (2, "truncated \\xXX escape"),
                b'u' => (4, "truncated \\uXXXX escape"),
                _ => (8, "truncated \\UXXXXXXXX escape"),
            };
            let mut value = 0u32;
            for _ in 0..digits {
                let Some(&byte) = bytes.get(position) else {
                    return if final_chunk {
                        Escape::Fault(position, reason)
                    } else {
                        Escape::Incomplete
                    };
                };
                let Some(digit) = char::from(byte).to_digit(16) else {
                    return Escape::Fault(position, reason);
                };
                value = (value << 4) | digit;
                position += 1;
            }
            if value > 0x10ffff {
                return Escape::Fault(position, "illegal Unicode character");
            }
            let Some(value) = char::from_u32(value) else {
                return Escape::Unsupported(
                    "unicode-escape decoding of lone surrogates requires surrogate Unicode storage",
                );
            };
            value
        }
        b'N' => {
            let Some(&open) = bytes.get(position) else {
                return if final_chunk {
                    Escape::Fault(position, "malformed \\N character escape")
                } else {
                    Escape::Incomplete
                };
            };
            if open != b'{' {
                return Escape::Fault(position, "malformed \\N character escape");
            }
            position += 1;
            let beginning = position;
            while position < bytes.len() && bytes[position] != b'}' {
                position += 1;
            }
            if position == bytes.len() {
                return if final_chunk {
                    Escape::Fault(position, "malformed \\N character escape")
                } else {
                    Escape::Incomplete
                };
            }
            if beginning == position {
                return Escape::Fault(position, "malformed \\N character escape");
            }
            return Escape::Unsupported(
                "unicode-escape named character decoding requires native Unicode name lookup",
            );
        }
        byte => {
            return Escape::Text(
                format!("\\{}", char::from(byte)),
                position,
                Some(format!(
                    "\"\\{}\" is an invalid escape sequence. Such sequences will not work in the future. ",
                    char::from(byte)
                )),
            );
        }
    };
    Escape::Text(scalar.to_string(), position, None)
}

fn decode(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = argument(&call, "data");
    let mut bytes = match heap.native_unicode(&value)? {
        Some(text) => Rc::from(text.as_bytes()),
        None => conversion::bytes(heap, &value)?,
    };
    let errors = error_option(heap, &call, "unicode_escape_decode")?;
    let input_length = bytes.len();
    let final_chunk = truthy(heap, call.get("final").expect("bound final"))?;
    let registry = Registry::from_environment(heap, env)?;
    let mut text = String::new();
    let mut position = 0;
    let mut warning = None;
    let mut incomplete = false;
    while position < bytes.len() {
        if bytes[position] != b'\\' {
            text.push(char::from(bytes[position]));
            position += 1;
            continue;
        }
        match escaped(&bytes, position, final_chunk) {
            Escape::Text(value, end, notice) => {
                text.push_str(&value);
                if warning.is_none() {
                    warning = notice;
                }
                position = end;
            }
            Escape::Incomplete => {
                incomplete = true;
                break;
            }
            Escape::Unsupported(message) => return Err(RuntimeError::Unsupported(message)),
            Escape::Fault(end, reason) => {
                let (replacement, resume, source) = errors::recover_named(
                    heap,
                    registry,
                    &errors,
                    "unicodeescape",
                    errors::Kind::Decode,
                    Value::Bytes(bytes.clone()),
                    position..end,
                    reason,
                )?;
                let replacement = heap.native_unicode(&replacement)?.ok_or_else(|| {
                    RuntimeError::TypeError(
                        "decoding error handler must return (str, int) tuple".into(),
                    )
                })?;
                bytes = conversion::bytes(heap, &source)?;
                position = errors::resume_position(heap, &resume, bytes.len())?;
                text.push_str(&replacement);
            }
        }
    }
    if let Some(warning) = warning {
        emit_warning(heap, warning)?;
    }
    // CP initializes consumed to the original buffer size and changes it only
    // when an unfinished escape is returned to the buffered decoder. A handler
    // may replace exception.object with a differently sized byte string.
    consumed(
        heap,
        Value::from(text),
        if incomplete { position } else { input_length },
    )
}

fn emit_warning(heap: &mut Heap, message: String) -> RuntimeResult<()> {
    // Preserve real warning filters/actions rather than silently dropping the
    // codec's first invalid-escape warning. This requires the original module.
    let module = heap.import_module("_warnings")?;
    let warn = heap.get_attribute(module.get()?, "warn")?;
    let category = heap.builtin_type(BuiltinType::DeprecationWarning)?;
    invoke(
        heap,
        warn.get()?,
        [
            Value::from(message),
            Value::Object(category),
            Value::from(1),
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoder_matches_scalar_widths_controls_and_django_path() {
        assert_eq!(
            encode_scalars("a\t\n\r\x07\x08\x0c\x0b\0\u{7f}é한🙂\\\"'"),
            b"a\\t\\n\\r\\x07\\x08\\x0c\\x0b\\x00\\x7f\\xe9\\ud55c\\U0001f642\\\\\"'"
        );
        assert_eq!(
            encode_scalars("/not-found/한?x=🙂"),
            b"/not-found/\\ud55c?x=\\U0001f642"
        );
    }

    #[test]
    fn decoder_honors_incomplete_spans_and_scalar_boundaries() {
        assert_eq!(escaped(b"\\x1", 0, false), Escape::Incomplete);
        assert_eq!(
            escaped(b"\\x1", 0, true),
            Escape::Fault(3, "truncated \\xXX escape")
        );
        assert_eq!(
            escaped(b"\\x1Z", 0, false),
            Escape::Fault(3, "truncated \\xXX escape")
        );
        assert_eq!(
            escaped(b"\\U00110000", 0, true),
            Escape::Fault(10, "illegal Unicode character")
        );
        assert_eq!(
            escaped(b"\\U0001f642", 0, true),
            Escape::Text("🙂".into(), 10, None)
        );
        assert!(matches!(
            escaped(b"\\ud800", 0, true),
            Escape::Unsupported(_)
        ));
        assert!(matches!(
            escaped(b"\\N{LATIN CAPITAL LETTER A}", 0, true),
            Escape::Unsupported(_)
        ));
    }

    fn invoke_export(
        heap: &mut Heap,
        module: &RootGuard,
        name: &str,
        values: Vec<Value>,
    ) -> RuntimeResult<RootGuard> {
        let function = heap.get_attribute(module.get()?, name)?;
        let mut arguments = CallArgs::default();
        for value in values {
            arguments.positional(value);
        }
        heap.call_value(function.get()?, arguments)
    }

    fn replace_source(
        heap: &mut Heap,
        _: Option<ObjectHandle>,
        call: BoundCall,
    ) -> RuntimeResult<Value> {
        let exception = call
            .get("error")
            .expect("bound Unicode error")
            .object()
            .expect("Unicode error instance");
        assert_eq!(
            heap.get_attr(exception, "encoding")?,
            Some(Value::from("unicodeescape"))
        );
        assert_eq!(heap.get_attr(exception, "start")?, Some(Value::from(0)));
        assert_eq!(heap.get_attr(exception, "end")?, Some(Value::from(2)));
        heap.set_attr(exception, "object", Value::from(b"new!".to_vec()))?;
        heap.collect()?;
        consumed(heap, Value::from("<input>"), 3)
    }

    #[test]
    fn native_exports_recover_real_exception_after_callback_gc() {
        let mut heap = Heap::new();
        let module = heap.import_module("_codecs").unwrap();
        let function = heap
            .function(NativeFunction {
                code: replace_source,
                environment: None,
                metadata: FunctionMetadata {
                    name: "replace_source".into(),
                    signature: Signature {
                        parameters: vec![Parameter::required(
                            "error",
                            ParameterKind::PositionalOnly,
                        )],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })
            .unwrap();
        invoke_export(
            &mut heap,
            &module,
            "register_error",
            vec![Value::from("native_escape_gc"), Value::Object(function)],
        )
        .unwrap();
        let result = invoke_export(
            &mut heap,
            &module,
            "unicode_escape_decode",
            vec![
                Value::from(b"\\xZ".to_vec()),
                Value::from("native_escape_gc"),
            ],
        )
        .unwrap();
        assert_eq!(
            heap.tuple_items(result.get().unwrap().object().unwrap())
                .unwrap(),
            vec![Value::from("<input>!"), Value::from(3)]
        );
        let partial = invoke_export(
            &mut heap,
            &module,
            "unicode_escape_decode",
            vec![
                Value::from(b"ab\\u12".to_vec()),
                Value::None,
                Value::Bool(false),
            ],
        )
        .unwrap();
        assert_eq!(
            heap.tuple_items(partial.get().unwrap().object().unwrap())
                .unwrap(),
            vec![Value::from("ab"), Value::from(2)]
        );
        let error = invoke_export(
            &mut heap,
            &module,
            "unicode_escape_decode",
            vec![Value::from(b"\\x1Z".to_vec())],
        )
        .err()
        .unwrap();
        let RuntimeError::Raised(error) = error else {
            panic!("actual UnicodeDecodeError");
        };
        assert_eq!(
            heap.get_attr(error, "encoding").unwrap(),
            Some(Value::from("unicodeescape"))
        );
        assert_eq!(heap.get_attr(error, "end").unwrap(), Some(Value::from(3)));
        heap.clear_exception(error).unwrap();
    }
}
