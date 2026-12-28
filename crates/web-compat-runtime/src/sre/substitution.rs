//! Native substitution over validated SRE plans. Escaped replacements are
//! parsed by the actual original re._parser; no Python source is interpreted.
use super::scan::{MatchCursor, SearchText};
use super::*;

enum Replacement {
    Literal(Value),
    Callable(Value),
    Template {
        parts: Vec<Value>,
        _parsed: RootGuard,
    },
}

pub(super) fn sub(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    substitute(heap, env, call, false)
}
pub(super) fn subn(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    substitute(heap, env, call, true)
}

fn replacement(heap: &mut Heap, pattern: ObjectHandle, value: Value) -> RuntimeResult<Replacement> {
    if heap.annotation_callable(&value)? {
        return Ok(Replacement::Callable(value));
    }
    let literal = if let Some(text) = heap.native_unicode(&value)? {
        !text.contains('\\')
    } else if crate::bytearrays::has_byte_buffer(heap, &value)? {
        !crate::bytearrays::buffer_bytes(heap, &value)?.contains(&b'\\')
    } else {
        false
    };
    if literal {
        return Ok(Replacement::Literal(value));
    }
    let value =
        if crate::bytearrays::has_byte_buffer(heap, &value)? && !matches!(value, Value::Bytes(_)) {
            // CP retries an unhashable readable-buffer template as exact bytes.
            Value::Bytes(
                crate::bytearrays::buffer_bytes(heap, &value)?
                    .into_owned()
                    .into(),
            )
        } else {
            value
        };
    let _value = heap.root(value.clone())?;
    if !matches!(value, Value::Unicode(_) | Value::Bytes(_)) {
        // The real re template cache hashes an invalid replacement before its
        // parser diagnoses it (notably [] and {} are unhashable).
        crate::native_hash::native_hash_value(heap, value.clone())?;
        if heap.native_unicode(&value)?.is_some() {
            return Err(RuntimeError::Unsupported(
                "escaped regex templates with native str-subtype hash overrides require the original template cache",
            ));
        }
    }

    // The unchanged parser owns escape grammar, numeric/octal ambiguity,
    // named groups, diagnostics and warnings. It returns a genuine list of
    // literals alternating with validated group indices.
    let re = heap.import_module("re")?;
    let parser = heap.get_attribute(re.get()?, "_parser")?;
    let parse = heap.get_attribute(parser.get()?, "parse_template")?;
    let mut arguments = CallArgs::default();
    arguments.positional(value);
    arguments.positional(Value::Object(pattern));
    let parsed = heap.call_value(parse.get()?, arguments)?;
    let list = parsed
        .get()?
        .object()
        .filter(|handle| heap.kind(*handle) == Ok(ObjectKind::List))
        .ok_or(RuntimeError::Unsupported(
            "original re replacement parser did not return a native list",
        ))?;
    let parts = heap.list_items(list)?;
    let groups = heap.regex_pattern_info(pattern)?.groups;
    if parts.is_empty() || parts.len() % 2 == 0 {
        return Err(RuntimeError::Unsupported(
            "invalid original re replacement template extent",
        ));
    }
    for (index, part) in parts.iter().enumerate() {
        if index % 2 == 0 {
            if !matches!(part, Value::Unicode(_) | Value::Bytes(_)) {
                return Err(RuntimeError::Unsupported(
                    "invalid original re replacement literal",
                ));
            }
        } else if !matches!(part, Value::Int(value) if value.to_usize().is_some_and(|value| value <= groups))
        {
            return Err(RuntimeError::Unsupported(
                "invalid original re replacement group",
            ));
        }
    }
    if parts.len() == 1 {
        return Ok(Replacement::Literal(parts[0].clone()));
    }
    Ok(Replacement::Template {
        parts,
        _parsed: parsed,
    })
}

fn append(heap: &Heap, pieces: ObjectHandle, value: Value) -> RuntimeResult<()> {
    // None from a callable deletes the match but still counts as a replacement.
    if value != Value::None {
        heap.list_append(pieces, value)?;
    }
    Ok(())
}

fn expanded(
    heap: &Heap,
    parts: &[Value],
    matched: &RegexMatchResult,
    text: &SearchText,
) -> RuntimeResult<Value> {
    let mut pieces = Vec::with_capacity(parts.len());
    for (index, part) in parts.iter().enumerate() {
        if index % 2 == 0 {
            pieces.push(part.clone());
            continue;
        }
        let Value::Int(group) = part else {
            unreachable!("validated replacement group")
        };
        let group = group.to_usize().unwrap();
        let span = if group == 0 {
            Some(matched.span)
        } else {
            matched.marks[group * 2 - 2].zip(matched.marks[group * 2 - 1])
        };
        pieces.push(
            span.map(|(start, end)| text.value(start, end))
                .unwrap_or_else(|| text.value(0, 0)),
        );
    }
    joined(heap, &pieces, matches!(parts[0], Value::Bytes(_)))
}

fn memory_error(heap: &Heap) -> RuntimeResult<RuntimeError> {
    let exception = heap.builtin_exception(BuiltinType::MemoryError, vec![], None)?;
    heap.raise(exception)
}

fn joined(heap: &Heap, pieces: &[Value], bytes: bool) -> RuntimeResult<Value> {
    if bytes {
        if let [value @ Value::Bytes(_)] = pieces {
            return Ok(value.clone());
        }
        let mut output = Vec::new();
        for (index, value) in pieces.iter().enumerate() {
            if !crate::bytearrays::has_byte_buffer(heap, value)? {
                return Err(RuntimeError::TypeError(format!(
                    "sequence item {index}: expected a bytes-like object, {} found",
                    typename(heap, value)?
                )));
            }
            let data = crate::bytearrays::buffer_bytes(heap, value)?;
            if output.try_reserve(data.len()).is_err() {
                return Err(memory_error(heap)?);
            }
            output.extend_from_slice(&data);
        }
        Ok(Value::Bytes(output.into()))
    } else {
        if let [value @ Value::Unicode(_)] = pieces {
            return Ok(value.clone());
        }
        let mut output = String::new();
        for (index, value) in pieces.iter().enumerate() {
            let Some(data) = heap.native_unicode(value)? else {
                return Err(RuntimeError::TypeError(format!(
                    "sequence item {index}: expected str instance, {} found",
                    typename(heap, value)?
                )));
            };
            if output.try_reserve(data.len()).is_err() {
                return Err(memory_error(heap)?);
            }
            output.push_str(&data);
        }
        Ok(Value::from(output))
    }
}

fn substitute(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    pair: bool,
) -> RuntimeResult<Value> {
    let name = if pair { "subn" } else { "sub" };
    let pattern = receiver(heap, env)?;
    if call.varargs.len() + call.varkw.len() > 3 {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes at most 3 arguments ({} given)",
            call.varargs.len() + call.varkw.len()
        )));
    }
    let arguments = arguments(&call, &["repl", "string", "count"], 2, name)?;
    let replacement_value = arguments[0].clone().unwrap();
    let subject = arguments[1].clone().unwrap();
    let _roots = [
        heap.root(Value::Object(pattern))?,
        heap.root(replacement_value.clone())?,
        heap.root(subject.clone())?,
    ];
    // Clinic converts count before compiling a replacement or validating input.
    let count = arguments[2]
        .as_ref()
        .map(|value| integer(heap, value))
        .transpose()?
        .map(|value| {
            value.to_isize().ok_or_else(|| {
                RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into())
            })
        })
        .transpose()?
        .unwrap_or(0);
    let replacement = replacement(heap, pattern, replacement_value)?;
    let info = heap.regex_pattern_info(pattern)?;
    if !matches!(subject, Value::Unicode(_) | Value::Bytes(_))
        && (heap.native_unicode(&subject)?.is_some()
            || crate::bytearrays::has_byte_buffer(heap, &subject)?)
    {
        return Err(RuntimeError::Unsupported(
            "regex substitution currently requires an exact native str or bytes subject; mutable-buffer export and subtype match slicing are not implemented",
        ));
    }
    let text = SearchText::new(heap, &info, &subject)?;
    if matches!(replacement, Replacement::Callable(_))
        && !matches!(subject, Value::Unicode(_) | Value::Bytes(_))
    {
        return Err(RuntimeError::Unsupported(
            "regex callable substitution on non-exact native text requires live match subject slicing",
        ));
    }
    let pieces = heap.list(vec![])?;
    let _pieces = heap.root(Value::Object(pieces))?;
    let mut cursor = MatchCursor::new(0, text.len());
    let mut previous = 0;
    let mut replaced = 0isize;
    while count == 0 || replaced < count {
        let Some(matched) = cursor.next(&info.plan, text.units())? else {
            break;
        };
        if previous < matched.span.0 {
            append(heap, pieces, text.value(previous, matched.span.0))?;
        }
        let end = matched.span.1;
        let value = match &replacement {
            Replacement::Literal(value) => value.clone(),
            Replacement::Template { parts, .. } => expanded(heap, parts, &matched, &text)?,
            Replacement::Callable(function) => {
                let matched = heap.allocate_regex_match(NativeRegexMatchInfo {
                    pattern,
                    string: subject.clone(),
                    position: 0,
                    endpos: text.len(),
                    result: matched,
                    regs_cache: None,
                })?;
                let _matched = heap.root(Value::Object(matched))?;
                let mut arguments = CallArgs::default();
                arguments.positional(Value::Object(matched));
                heap.call_value(function.clone(), arguments)?.get()?
            }
        };
        // Preserve raw callback values until final joining: a later callback
        // exception wins over an earlier callback's invalid result type.
        append(heap, pieces, value)?;
        previous = end;
        replaced += 1;
    }
    if previous < text.len() {
        append(heap, pieces, text.value(previous, text.len()))?;
    }
    let value = joined(heap, &heap.list_items(pieces)?, text.is_bytes())?;
    Ok(if pair {
        Value::Object(heap.tuple(vec![value, Value::Int(replaced.into())])?)
    } else {
        value
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pattern(
        heap: &Heap,
        source: Value,
        code: &[u32],
        groups: usize,
    ) -> RuntimeResult<ObjectHandle> {
        let names = heap.dict()?;
        let indices = heap.tuple(vec![Value::None; groups + 1])?;
        heap.regex_compile(source, 0, code, groups, names, indices)
    }
    fn call(
        heap: &mut Heap,
        pattern: ObjectHandle,
        name: &str,
        values: Vec<Value>,
    ) -> RuntimeResult<Value> {
        let method = heap.get_attribute(Value::Object(pattern), name)?;
        let mut arguments = CallArgs::default();
        for value in values {
            arguments.positional(value);
        }
        heap.call_value(method.get()?, arguments)?.get()
    }
    #[test]
    fn empty_then_nonempty_at_the_same_offset_and_negative_count_match_cpython() {
        Heap::new()
            .native_host_scope(|heap| {
                // CPython 3.14.8 original compiler code for |a.
                let p = pattern(
                    heap,
                    Value::from("|a"),
                    &[14, 4, 0, 0, 1, 7, 3, 15, 7, 5, 16, 97, 15, 2, 0, 1],
                    0,
                )?;
                let result = call(heap, p, "subn", vec![Value::from("X"), Value::from("a")])?
                    .object()
                    .unwrap();
                assert_eq!(
                    heap.tuple_items(result)?,
                    vec![Value::from("XXX"), Value::from(3)]
                );
                assert_eq!(
                    call(
                        heap,
                        p,
                        "sub",
                        vec![Value::from("X"), Value::from("a"), Value::from(-1)]
                    )?,
                    Value::from("a")
                );
                let bytes = pattern(
                    heap,
                    Value::Bytes(b"|a".as_slice().into()),
                    &[14, 4, 0, 0, 1, 7, 3, 15, 7, 5, 16, 97, 15, 2, 0, 1],
                    0,
                )?;
                assert_eq!(
                    call(
                        heap,
                        bytes,
                        "sub",
                        vec![
                            Value::Bytes(b"X".as_slice().into()),
                            Value::Bytes(b"a".as_slice().into())
                        ]
                    )?,
                    Value::Bytes(b"XXX".as_slice().into())
                );
                Ok(())
            })
            .unwrap();
    }
    fn callback(
        heap: &mut Heap,
        env: Option<ObjectHandle>,
        call: BoundCall,
    ) -> RuntimeResult<Value> {
        let environment = env.unwrap();
        heap.collect()?;
        let matched = call.get("match").unwrap().object().unwrap();
        let info = heap.regex_match_info(matched)?;
        assert_eq!(
            heap.regex_group(matched, Value::from(0), Value::None)?,
            Value::from("a")
        );
        let log = heap
            .get_attr(environment, "log")?
            .unwrap()
            .object()
            .unwrap();
        heap.list_append(log, Value::Int(info.result.span.0.into()))?;
        if info.result.span.0 == 0 {
            return Ok(Value::from(42));
        }
        if heap.get_attr(environment, "raise")? == Some(Value::Bool(true)) {
            return Err(RuntimeError::ValueError("later callback wins".into()));
        }
        Ok(Value::None)
    }
    #[test]
    fn callback_gc_and_later_exception_precede_final_join_errors() {
        Heap::new()
            .native_host_scope(|heap| {
                let p = pattern(heap, Value::from("a"), &[16, 97, 1], 0)?;
                let environment = heap.module("callback")?;
                let log = heap.list(vec![])?;
                heap.set_attr(environment, "log", Value::Object(log))?;
                heap.set_attr(environment, "raise", Value::Bool(false))?;
                let function = heap.function(NativeFunction {
                    code: callback,
                    environment: Some(environment),
                    metadata: FunctionMetadata {
                        name: "replacement".into(),
                        signature: Signature {
                            parameters: vec![Parameter::required(
                                "match",
                                ParameterKind::PositionalOnly,
                            )],
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                })?;
                let error = call(
                    heap,
                    p,
                    "sub",
                    vec![Value::Object(function), Value::from("aba")],
                )
                .err()
                .unwrap();
                assert!(heap.error_matches(&error, BuiltinType::TypeError)?);
                if let RuntimeError::Raised(error) = error {
                    heap.clear_exception(error)?;
                }
                assert_eq!(heap.list_items(log)?, vec![Value::from(0), Value::from(2)]);
                heap.set_attr(environment, "raise", Value::Bool(true))?;
                let error = call(
                    heap,
                    p,
                    "sub",
                    vec![Value::Object(function), Value::from("aba")],
                )
                .err()
                .unwrap();
                assert!(heap.error_matches(&error, BuiltinType::ValueError)?);
                if let RuntimeError::Raised(error) = error {
                    heap.clear_exception(error)?;
                }
                assert_eq!(
                    heap.list_items(log)?,
                    vec![
                        Value::from(0),
                        Value::from(2),
                        Value::from(0),
                        Value::from(2)
                    ]
                );
                Ok(())
            })
            .unwrap();
    }
    #[test]
    fn validated_templates_expand_whole_and_unmatched_groups() {
        Heap::new()
            .native_host_scope(|heap| {
                let p = pattern(
                    heap,
                    Value::from("(a)|(b)"),
                    &[
                        14, 4, 0, 1, 1, 7, 9, 17, 0, 16, 97, 17, 1, 15, 11, 9, 17, 2, 16, 98, 17,
                        3, 15, 2, 0, 1,
                    ],
                    2,
                )?;
                let info = heap.regex_pattern_info(p)?;
                let text = SearchText::new(heap, &info, &Value::from("ab"))?;
                let mut cursor = MatchCursor::new(0, 2);
                let parts = vec![
                    Value::from("<"),
                    Value::from(0),
                    Value::from(":"),
                    Value::from(1),
                    Value::from(":"),
                    Value::from(2),
                    Value::from(">"),
                ];
                assert_eq!(
                    expanded(
                        heap,
                        &parts,
                        &cursor.next(&info.plan, text.units())?.unwrap(),
                        &text
                    )?,
                    Value::from("<a:a:>")
                );
                assert_eq!(
                    expanded(
                        heap,
                        &parts,
                        &cursor.next(&info.plan, text.units())?.unwrap(),
                        &text
                    )?,
                    Value::from("<b::b>")
                );
                Ok(())
            })
            .unwrap();
    }
}
