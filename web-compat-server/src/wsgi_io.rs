//! Buffered WSGI input and Unicode error output, implemented by native callbacks.
//! These are the server's own `pyrustc_web.WsgiInput`/`WsgiErrors` classes, not
//! claims to implement the complete layouts or API of Python's io module.
use pyrustc_web_compat_runtime::*;
use std::io::Write;

const MODULE: &str = "pyrustc_web";

/// Install the real server-owned classes in its canonical module namespace.
pub fn initialize(heap: &Heap, module: ObjectHandle) -> RuntimeResult<()> {
    if heap.kind(module)? != ObjectKind::Module {
        return Err(RuntimeError::TypeError(
            "WSGI IO initialization requires a module".into(),
        ));
    }
    for name in ["WsgiInput", "WsgiErrors"] {
        if let Some(existing) = heap.get_attr(module, name)? {
            validate_class(heap, existing, name)?;
            continue;
        }
        let class = heap.type_object(TypeMetadata {
            name: name.into(),
            module: MODULE.into(),
            bases: vec![heap.builtin_type(BuiltinType::Object)?],
        })?;
        let _class = heap.root(Value::Object(class))?;
        let constructor = heap.builtin_function(NativeFunction {
            code: cannot_construct,
            environment: None,
            metadata: metadata(name, "__new__"),
        })?;
        let _constructor = heap.root(Value::Object(constructor))?;
        heap.set_attr(
            class,
            "__new__",
            Value::Object(heap.static_method(constructor)?),
        )?;
        if name == "WsgiInput" {
            for (method, code) in [
                ("__iter__", input_iter as NativeCode),
                ("__next__", input_next),
            ] {
                let descriptor = heap.method_descriptor(class, method, None, code)?;
                heap.set_attr(class, method, Value::Object(descriptor))?;
            }
        }
        heap.set_attr(module, name, Value::Object(class))?;
    }
    Ok(())
}
fn metadata(class: &str, name: &str) -> FunctionMetadata {
    FunctionMetadata {
        name: name.into(),
        qualname: format!("{class}.{name}"),
        module: MODULE.into(),
        signature: Signature {
            varargs: Some("args".into()),
            varkw: Some("kwargs".into()),
            ..Default::default()
        },
        ..Default::default()
    }
}
fn validate_class(heap: &Heap, value: Value, name: &str) -> RuntimeResult<ObjectHandle> {
    let class = value
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Type))
        .ok_or_else(|| {
            RuntimeError::TypeError(format!("{MODULE}.{name} must be the native server class"))
        })?;
    let info = heap.type_metadata(class)?;
    if info.name != name || info.module != MODULE {
        return Err(RuntimeError::TypeError(format!(
            "{MODULE}.{name} has been replaced by an incompatible class"
        )));
    }
    Ok(class)
}
fn class(heap: &Heap, name: &str) -> RuntimeResult<ObjectHandle> {
    let module = heap
        .dict_get(heap.modules_dict()?, &Value::from(MODULE))?
        .and_then(|v| v.object())
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Module))
        .ok_or_else(|| {
            RuntimeError::RuntimeError(
                "initialize the native pyrustc_web module before creating WSGI streams".into(),
            )
        })?;
    let value = heap.get_attr(module, name)?.ok_or_else(|| {
        RuntimeError::RuntimeError(format!("native {name} class has not been initialized"))
    })?;
    validate_class(heap, value, name)
}
fn cannot_construct(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let name = call
        .varargs
        .first()
        .and_then(Value::object)
        .map(|class| heap.type_metadata(class).map(|m| m.name))
        .transpose()?
        .unwrap_or_else(|| "WSGI stream".into());
    Err(RuntimeError::TypeError(format!(
        "{name} objects are created by the native server"
    )))
}
fn install(
    heap: &Heap,
    receiver: ObjectHandle,
    state: ObjectHandle,
    class: &str,
    name: &str,
    code: NativeCode,
) -> RuntimeResult<()> {
    let environment = heap.tuple(vec![Value::Object(state)])?;
    let _environment = heap.root(Value::Object(environment))?;
    let function = heap.builtin_function(NativeFunction {
        code,
        environment: Some(environment),
        metadata: metadata(class, name),
    })?;
    let _function = heap.root(Value::Object(function))?;
    heap.bind_builtin_receiver(function, Value::Object(receiver))?;
    heap.clone()
        .set_attribute(Value::Object(function), "__module__", Value::None)?;
    heap.set_attr(receiver, name, Value::Object(function))
}
fn environment(heap: &Heap, environment: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    let environment = environment
        .ok_or_else(|| RuntimeError::RuntimeError("missing native WSGI stream state".into()))?;
    heap.tuple_items(environment)?
        .first()
        .and_then(Value::object)
        .ok_or_else(|| RuntimeError::RuntimeError("invalid native WSGI stream state".into()))
}
fn arguments(call: &BoundCall, name: &str, min: usize, max: usize) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes no keyword arguments"
        )));
    }
    if call.varargs.len() < min || call.varargs.len() > max {
        return Err(RuntimeError::TypeError(if min == max {
            format!(
                "{name}() takes exactly {min} argument{} ({} given)",
                if min == 1 { "" } else { "s" },
                call.varargs.len()
            )
        } else {
            format!(
                "{} expected at most {max} argument, got {}",
                name.rsplit('.').next().unwrap_or(name),
                call.varargs.len()
            )
        }));
    }
    Ok(())
}
fn typename(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    Ok(heap.type_metadata(heap.type_of(value)?)?.name)
}
fn size(heap: &Heap, value: Option<&Value>, lines: bool) -> RuntimeResult<isize> {
    let Some(value) = value.filter(|v| !matches!(v, Value::None)) else {
        return Ok(-1);
    };
    let integer = match value {
        Value::Int(integer) => integer.to_string(),
        Value::Bool(flag) => usize::from(*flag).to_string(),
        _ => match invoke_special(heap, value, "__index__", &[])? {
            Some(result) => match result.get()? {
                Value::Int(integer) => integer.to_string(),
                Value::Bool(flag) => usize::from(flag).to_string(),
                other => {
                    return Err(RuntimeError::TypeError(format!(
                        "__index__ returned non-int (type {})",
                        typename(heap, &other)?
                    )));
                }
            },
            None => {
                return Err(RuntimeError::TypeError(if lines {
                    format!(
                        "integer argument expected, got '{}'",
                        typename(heap, value)?
                    )
                } else {
                    format!(
                        "argument should be integer or None, not '{}'",
                        typename(heap, value)?
                    )
                }));
            }
        },
    };
    integer.parse().map_err(|_| {
        RuntimeError::OverflowError(
            if lines {
                "Python int too large to convert to C ssize_t"
            } else {
                "cannot fit 'int' into an index-sized integer"
            }
            .into(),
        )
    })
}

/// The body is already bounded to the actual HTTP request by the transport.
pub fn input(heap: &Heap, body: Vec<u8>) -> RuntimeResult<RootGuard> {
    Ok(make_input(heap, body)?.0)
}
fn make_input(heap: &Heap, body: Vec<u8>) -> RuntimeResult<(RootGuard, ObjectHandle)> {
    let class = class(heap, "WsgiInput")?;
    let _class = heap.root(Value::Object(class))?;
    let stream = heap.instance(class)?;
    let root = heap.root(Value::Object(stream))?;
    let cursor = heap.cell(Some(Value::from(0)))?;
    let _cursor = heap.root(Value::Object(cursor))?;
    let state = heap.tuple(vec![Value::from(body), Value::Object(cursor)])?;
    let _state = heap.root(Value::Object(state))?;
    for (name, code) in [
        ("read", input_read as NativeCode),
        ("readline", input_readline),
        ("readlines", input_readlines),
    ] {
        install(heap, stream, state, "WsgiInput", name, code)?;
    }
    Ok((root, state))
}
fn read_from(heap: &Heap, state: ObjectHandle, size: isize, line: bool) -> RuntimeResult<Value> {
    let values = heap.tuple_items(state)?;
    let Value::Bytes(bytes) = &values[0] else {
        return Err(RuntimeError::RuntimeError(
            "invalid native WSGI body".into(),
        ));
    };
    let cursor = values[1]
        .object()
        .ok_or_else(|| RuntimeError::RuntimeError("invalid native WSGI cursor".into()))?;
    let position = heap
        .cell_get(cursor)?
        .and_then(|v| match v {
            Value::Int(i) => i.to_string().parse::<usize>().ok(),
            _ => None,
        })
        .ok_or_else(|| RuntimeError::RuntimeError("invalid native WSGI cursor value".into()))?;
    let position = position.min(bytes.len());
    let mut end = if size < 0 {
        bytes.len()
    } else {
        position.saturating_add(size as usize).min(bytes.len())
    };
    if line {
        if let Some(newline) = bytes[position..end].iter().position(|b| *b == b'\n') {
            end = position + newline + 1;
        }
    }
    let value = Value::from(bytes[position..end].to_vec());
    heap.cell_set(cursor, Some(Value::Int(end.into())))?;
    Ok(value)
}
fn input_read(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    arguments(&call, "WsgiInput.read", 0, 1)?;
    let size = size(heap, call.varargs.first(), false)?;
    read_from(heap, environment(heap, env)?, size, false)
}
fn input_readline(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    arguments(&call, "WsgiInput.readline", 0, 1)?;
    let size = size(heap, call.varargs.first(), false)?;
    read_from(heap, environment(heap, env)?, size, true)
}
fn input_readlines(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    arguments(&call, "WsgiInput.readlines", 0, 1)?;
    let hint = size(heap, call.varargs.first(), true)?;
    let state = environment(heap, env)?;
    let mut total = 0usize;
    let mut lines = Vec::new();
    loop {
        let value = read_from(heap, state, -1, true)?;
        let Value::Bytes(bytes) = &value else {
            unreachable!()
        };
        if bytes.is_empty() {
            break;
        }
        total = total.saturating_add(bytes.len());
        lines.push(value);
        if hint > 0 && total >= hint as usize {
            break;
        }
    }
    Ok(Value::Object(heap.list(lines)?))
}
fn input_iter(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    arguments(&call, "WsgiInput.__iter__", 0, 0)?;
    heap.native_method_receiver(env)
}
fn input_next(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    arguments(&call, "WsgiInput.__next__", 0, 0)?;
    let receiver = heap.native_method_receiver(env)?;
    let method = heap.get_attribute(receiver, "readline")?;
    let method = method
        .get()?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("readline is not callable".into()))?;
    let result = heap.call(method, CallArgs::default())?;
    let value = result.get()?;
    if matches!(&value,Value::Bytes(bytes)if bytes.is_empty()) {
        let exception = heap.builtin_exception(BuiltinType::StopIteration, vec![], None)?;
        return Err(heap.raise(exception)?);
    }
    Ok(value)
}

/// Writes arbitrary Unicode to the process's actual stderr; flush reaches stderr.
pub fn errors(heap: &Heap) -> RuntimeResult<RootGuard> {
    Ok(make_errors(heap, false)?.0)
}
fn make_errors(heap: &Heap, capture: bool) -> RuntimeResult<(RootGuard, ObjectHandle)> {
    let class = class(heap, "WsgiErrors")?;
    let _class = heap.root(Value::Object(class))?;
    let stream = heap.instance(class)?;
    let root = heap.root(Value::Object(stream))?;
    let chunks = heap.list(vec![])?;
    let _chunks = heap.root(Value::Object(chunks))?;
    let state = heap.tuple(vec![Value::Bool(capture), Value::Object(chunks)])?;
    let _state = heap.root(Value::Object(state))?;
    for (name, code) in [
        ("write", errors_write as NativeCode),
        ("writelines", errors_writelines),
        ("flush", errors_flush),
    ] {
        install(heap, stream, state, "WsgiErrors", name, code)?;
    }
    Ok((root, chunks))
}
fn emit(heap: &Heap, state: ObjectHandle, text: &str) -> RuntimeResult<()> {
    let values = heap.tuple_items(state)?;
    if values[0] == Value::Bool(true) {
        return heap.list_append(values[1].object().unwrap(), Value::from(text));
    }
    std::io::stderr()
        .lock()
        .write_all(text.as_bytes())
        .map_err(|error| io_error(heap, error))
}
fn io_error(heap: &Heap, error: std::io::Error) -> RuntimeError {
    match heap
        .os_error_from_io(error, None, None)
        .and_then(|exception| heap.raise(exception))
    {
        Ok(error) => error,
        Err(error) => error,
    }
}
fn errors_write(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    arguments(&call, "WsgiErrors.write", 1, 1)?;
    let Value::Unicode(text) = &call.varargs[0] else {
        return Err(RuntimeError::TypeError(format!(
            "string argument expected, got '{}'",
            typename(heap, &call.varargs[0])?
        )));
    };
    emit(heap, environment(heap, env)?, text)?;
    Ok(Value::Int(text.chars().count().into()))
}
fn errors_writelines(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    arguments(&call, "WsgiErrors.writelines", 1, 1)?;
    let state = environment(heap, env)?;
    let iterator = iter_value(heap, &call.varargs[0])?;
    while let Some(value) = iterator_next(heap, &iterator.get()?)? {
        let value = value.get()?;
        let Value::Unicode(text) = &value else {
            return Err(RuntimeError::TypeError(format!(
                "string argument expected, got '{}'",
                typename(heap, &value)?
            )));
        };
        emit(heap, state, text)?;
    }
    Ok(Value::None)
}
fn errors_flush(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    arguments(&call, "WsgiErrors.flush", 0, 0)?;
    let values = heap.tuple_items(environment(heap, env)?)?;
    if values[0] != Value::Bool(true) {
        std::io::stderr()
            .lock()
            .flush()
            .map_err(|error| io_error(heap, error))?;
    }
    Ok(Value::None)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup() -> Heap {
        let heap = Heap::new();
        let module = heap.module(MODULE).unwrap();
        let _module = heap.root(Value::Object(module)).unwrap();
        initialize(&heap, module).unwrap();
        heap.dict_set(
            heap.modules_dict().unwrap(),
            Value::from(MODULE),
            Value::Object(module),
        )
        .unwrap();
        heap
    }
    fn call(
        heap: &mut Heap,
        receiver: Value,
        name: &str,
        values: Vec<Value>,
    ) -> RuntimeResult<Value> {
        let method = heap.get_attribute(receiver, name)?;
        heap.call(
            method.get()?.object().unwrap(),
            CallArgs {
                arguments: values.into_iter().map(Argument::Positional).collect(),
            },
        )?
        .get()
    }
    fn hex(value: &[u8]) -> String {
        value.iter().map(|v| format!("{v:02x}")).collect()
    }
    fn normalized(heap: &Heap, value: Value) -> String {
        match value {
            Value::Bytes(bytes) => format!("b:{}", hex(&bytes)),
            Value::Unicode(text) => format!("s:{}", hex(text.as_bytes())),
            Value::Int(value) => value.to_string(),
            Value::Bool(value) => value.to_string(),
            Value::None => "None".into(),
            Value::Object(handle) if heap.kind(handle) == Ok(ObjectKind::List) => format!(
                "[{}]",
                heap.list_items(handle)
                    .unwrap()
                    .into_iter()
                    .map(|v| normalized(heap, v))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            other => panic!("unexpected observation {other:?}"),
        }
    }
    fn error(heap: &Heap, error: RuntimeError) -> String {
        let RuntimeError::Raised(exception) = heap.prepare_error(error).unwrap() else {
            panic!("expected a Python exception")
        };
        let kind = heap
            .type_metadata(heap.exception_info(exception).unwrap().class.unwrap())
            .unwrap()
            .name;
        let text = string_value(heap, &Value::Object(exception)).unwrap();
        heap.clear_exception(exception).unwrap();
        format!("{kind}:{text}")
    }
    fn outcome(heap: &Heap, result: RuntimeResult<Value>) -> String {
        match result {
            Ok(value) => normalized(heap, value),
            Err(e) => error(heap, e),
        }
    }
    fn chunks(heap: &Heap, buffer: ObjectHandle) -> String {
        heap.list_items(buffer)
            .unwrap()
            .into_iter()
            .map(|v| match v {
                Value::Unicode(text) => text.to_string(),
                _ => panic!(),
            })
            .collect()
    }
    fn observations() -> Vec<String> {
        let mut out = Vec::new();
        for (name, limit) in [
            ("none", Value::None),
            ("negative", Value::from(-1)),
            ("zero", Value::from(0)),
            ("one", Value::from(1)),
            ("two", Value::from(2)),
            ("large", Value::from(999)),
        ] {
            for method in ["read", "readline", "readlines"] {
                let mut heap = setup();
                let stream = input(&heap, b"a\nbb\nccc".to_vec()).unwrap();
                let result = call(
                    &mut heap,
                    stream.get().unwrap(),
                    method,
                    vec![limit.clone()],
                );
                let value = outcome(&heap, result);
                let rest = call(&mut heap, stream.get().unwrap(), "read", vec![]).unwrap();
                out.push(format!(
                    "{method}_{name}\t{value}\t{}",
                    normalized(&heap, rest)
                ));
            }
        }
        for (name, value) in [
            ("float", Value::Float(1.5)),
            ("str", Value::from("x")),
            (
                "huge",
                Value::Int(
                    "1000000000000000000000000000000000000000000"
                        .parse()
                        .unwrap(),
                ),
            ),
        ] {
            for method in ["read", "readline", "readlines"] {
                let mut heap = setup();
                let stream = input(&heap, b"abc".to_vec()).unwrap();
                let result = call(
                    &mut heap,
                    stream.get().unwrap(),
                    method,
                    vec![value.clone()],
                );
                let message = outcome(&heap, result);
                let rest = call(&mut heap, stream.get().unwrap(), "read", vec![]).unwrap();
                out.push(format!(
                    "{method}_{name}\t{message}\t{}",
                    normalized(&heap, rest)
                ));
            }
        }
        for (name, body) in [
            ("empty", vec![]),
            ("binary", vec![0, 255, 10, 13, 10, 1]),
            ("tail", b"a\nb".to_vec()),
        ] {
            let mut heap = setup();
            let stream = input(&heap, body).unwrap();
            let iter = iter_value(&heap, &stream.get().unwrap()).unwrap();
            assert_eq!(iter.get().unwrap(), stream.get().unwrap());
            let mut values = Vec::new();
            while let Some(value) = iterator_next(&heap, &iter.get().unwrap()).unwrap() {
                values.push(normalized(&heap, value.get().unwrap()));
            }
            let read = call(&mut heap, stream.get().unwrap(), "read", vec![]).unwrap();
            out.push(format!(
                "iterate_{name}\t[{}]\t{}",
                values.join(","),
                normalized(&heap, read)
            ));
        }
        {
            let mut heap = setup();
            let (stream, buffer) = make_errors(&heap, true).unwrap();
            let a = call(
                &mut heap,
                stream.get().unwrap(),
                "write",
                vec![Value::from("가😀\n")],
            )
            .unwrap();
            let lines = heap
                .list(vec![Value::from("a"), Value::from(""), Value::from("β")])
                .unwrap();
            let b = call(
                &mut heap,
                stream.get().unwrap(),
                "writelines",
                vec![Value::Object(lines)],
            )
            .unwrap();
            let c = call(&mut heap, stream.get().unwrap(), "flush", vec![]).unwrap();
            out.push(format!(
                "unicode_errors\t{},{},{}\t{}",
                normalized(&heap, a),
                normalized(&heap, b),
                normalized(&heap, c),
                hex(chunks(&heap, buffer).as_bytes())
            ));
        }
        for (name, values) in [
            ("string", Value::from("ab")),
            ("bad_list", Value::None),
            ("noniter", Value::from(42)),
        ] {
            let mut heap = setup();
            let (stream, buffer) = make_errors(&heap, true).unwrap();
            let values = if name == "bad_list" {
                Value::Object(
                    heap.list(vec![
                        Value::from("first"),
                        Value::from(b"bad".to_vec()),
                        Value::from("later"),
                    ])
                    .unwrap(),
                )
            } else {
                values
            };
            let result = call(&mut heap, stream.get().unwrap(), "writelines", vec![values]);
            out.push(format!(
                "writelines_{name}\t{}\t{}",
                outcome(&heap, result),
                hex(chunks(&heap, buffer).as_bytes())
            ));
        }
        out
    }
    #[test]
    fn buffered_input_and_unicode_error_stream_observations_match_cpython314() {
        assert_eq!(
            observations().join("\n") + "\n",
            include_str!("../tests/fixtures/wsgi_io_cpython314.txt").replace("\r\n", "\n")
        );
    }
    #[test]
    fn canonical_native_class_bound_receiver_and_hidden_state_survive_callbacks_then_collect() {
        let mut heap = setup();
        let (first, state) = make_input(&heap, b"abc".to_vec()).unwrap();
        let instance = first.get().unwrap().object().unwrap();
        let second = input(&heap, vec![]).unwrap();
        assert_eq!(
            heap.type_of(&first.get().unwrap()).unwrap(),
            heap.type_of(&second.get().unwrap()).unwrap()
        );
        let class = heap.type_of(&first.get().unwrap()).unwrap();
        assert_eq!(heap.type_metadata(class).unwrap().module, MODULE);
        let method = heap.get_attribute(first.get().unwrap(), "read").unwrap();
        let function = method.get().unwrap().object().unwrap();
        assert_eq!(
            heap.get_attribute(Value::Object(function), "__self__")
                .unwrap()
                .get()
                .unwrap(),
            first.get().unwrap()
        );
        assert_eq!(
            heap.get_attribute(Value::Object(function), "__module__")
                .unwrap()
                .get()
                .unwrap(),
            Value::None
        );
        drop(first);
        heap.collect().unwrap();
        assert_eq!(heap.kind(state).unwrap(), ObjectKind::Tuple);
        let value = heap.call(function, CallArgs::default()).unwrap();
        assert_eq!(value.get().unwrap(), Value::from(b"abc".to_vec()));
        drop(value);
        drop(method);
        heap.collect().unwrap();
        assert!(matches!(
            heap.kind(instance),
            Err(RuntimeError::StaleHandle(_))
        ));
        assert!(matches!(
            heap.kind(state),
            Err(RuntimeError::StaleHandle(_))
        ));
        assert_eq!(heap.kind(class).unwrap(), ObjectKind::Type);
    }
    fn index_callback(
        heap: &mut Heap,
        env: Option<ObjectHandle>,
        _: BoundCall,
    ) -> RuntimeResult<Value> {
        heap.collect()?;
        let stream = Value::Object(env.unwrap());
        assert_eq!(
            call(heap, stream, "read", vec![Value::from(1)])?,
            Value::from(b"a".to_vec())
        );
        Ok(Value::from(2))
    }
    #[test]
    fn index_callback_observes_current_cursor_and_keeps_stream_alive_during_collection() {
        let mut heap = setup();
        let stream = input(&heap, b"abcd".to_vec()).unwrap();
        let index_class = heap
            .type_object(TypeMetadata {
                name: "Index".into(),
                module: "test".into(),
                bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
            })
            .unwrap();
        let _class = heap.root(Value::Object(index_class)).unwrap();
        let method = heap
            .function(NativeFunction {
                code: index_callback,
                environment: stream.get().unwrap().object(),
                metadata: FunctionMetadata {
                    name: "__index__".into(),
                    signature: Signature {
                        parameters: vec![Parameter::required(
                            "self",
                            ParameterKind::PositionalOnly,
                        )],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })
            .unwrap();
        heap.set_attr(index_class, "__index__", Value::Object(method))
            .unwrap();
        let index = heap.instance(index_class).unwrap();
        assert_eq!(
            call(
                &mut heap,
                stream.get().unwrap(),
                "read",
                vec![Value::Object(index)]
            )
            .unwrap(),
            Value::from(b"bc".to_vec())
        );
        assert_eq!(
            call(&mut heap, stream.get().unwrap(), "read", vec![]).unwrap(),
            Value::from(b"d".to_vec())
        );
    }
    fn iterator_self(
        _: &mut Heap,
        _: Option<ObjectHandle>,
        call: BoundCall,
    ) -> RuntimeResult<Value> {
        Ok(call.get("self").unwrap().clone())
    }
    fn failing_next(
        heap: &mut Heap,
        env: Option<ObjectHandle>,
        _: BoundCall,
    ) -> RuntimeResult<Value> {
        let state = heap.tuple_items(env.unwrap())?;
        let cursor = state[0].object().unwrap();
        let n = heap.cell_get(cursor)?.unwrap();
        heap.cell_set(cursor, Some(Value::from(1)))?;
        heap.collect()?;
        if n == Value::from(0) {
            Ok(Value::from("first"))
        } else {
            Err(heap.raise(state[1].object().unwrap())?)
        }
    }
    #[test]
    fn writelines_streams_partial_mutation_and_preserves_iterator_error_identity_under_gc() {
        let mut heap = setup();
        let (stream, buffer) = make_errors(&heap, true).unwrap();
        let exception = heap
            .builtin_exception(BuiltinType::ValueError, vec![Value::from("body")], None)
            .unwrap();
        let _exception = heap.root(Value::Object(exception)).unwrap();
        let cursor = heap.cell(Some(Value::from(0))).unwrap();
        let _cursor = heap.root(Value::Object(cursor)).unwrap();
        let state = heap
            .tuple(vec![Value::Object(cursor), Value::Object(exception)])
            .unwrap();
        let _state = heap.root(Value::Object(state)).unwrap();
        let class = heap
            .type_object(TypeMetadata {
                name: "Lines".into(),
                module: "test".into(),
                bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
            })
            .unwrap();
        let _class = heap.root(Value::Object(class)).unwrap();
        for (name, code) in [
            ("__iter__", iterator_self as NativeCode),
            ("__next__", failing_next),
        ] {
            let function = heap
                .function(NativeFunction {
                    code,
                    environment: Some(state),
                    metadata: FunctionMetadata {
                        name: name.into(),
                        signature: Signature {
                            parameters: vec![Parameter::required(
                                "self",
                                ParameterKind::PositionalOnly,
                            )],
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                })
                .unwrap();
            heap.set_attr(class, name, Value::Object(function)).unwrap();
        }
        let iterator = heap.instance(class).unwrap();
        let result = call(
            &mut heap,
            stream.get().unwrap(),
            "writelines",
            vec![Value::Object(iterator)],
        )
        .unwrap_err();
        assert_eq!(result, RuntimeError::Raised(exception));
        heap.clear_exception(exception).unwrap();
        assert_eq!(chunks(&heap, buffer), "first");
        assert_eq!(
            call(&mut heap, stream.get().unwrap(), "flush", vec![]).unwrap(),
            Value::None
        );
    }
    #[test]
    fn production_error_stream_reaches_actual_process_stderr_and_flushes_unicode() {
        const CHILD: &str = "PYRUSTC_WSGI_STDERR_PROOF_CHILD";
        const MESSAGE: &str = "native WSGI stderr: 가😀\n";
        if std::env::var_os(CHILD).is_some() {
            let mut heap = setup();
            let stream = errors(&heap).unwrap();
            assert_eq!(
                call(
                    &mut heap,
                    stream.get().unwrap(),
                    "write",
                    vec![Value::from(MESSAGE)]
                )
                .unwrap(),
                Value::Int(MESSAGE.chars().count().into())
            );
            assert_eq!(
                call(&mut heap, stream.get().unwrap(), "flush", vec![]).unwrap(),
                Value::None
            );
            return;
        }
        let output=std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact","wsgi_io::tests::production_error_stream_reaches_actual_process_stderr_and_flushes_unicode","--nocapture"])
            .env(CHILD,"1").output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stderr, MESSAGE.as_bytes());
    }
    #[test]
    fn initialization_is_idempotent_and_streams_cannot_be_constructed_without_request_state() {
        let mut heap = setup();
        let module = heap
            .dict_get(heap.modules_dict().unwrap(), &Value::from(MODULE))
            .unwrap()
            .unwrap()
            .object()
            .unwrap();
        let before = heap.get_attr(module, "WsgiInput").unwrap();
        initialize(&heap, module).unwrap();
        assert_eq!(before, heap.get_attr(module, "WsgiInput").unwrap());
        for name in ["WsgiInput", "WsgiErrors"] {
            let class = heap
                .get_attr(module, name)
                .unwrap()
                .unwrap()
                .object()
                .unwrap();
            let result = heap
                .call(class, CallArgs::default())
                .err()
                .expect("uninitialized stream construction must fail");
            assert_eq!(
                error(&heap, result),
                format!("TypeError:{name} objects are created by the native server")
            );
        }
        let foreign = Heap::new().module("foreign").unwrap();
        assert!(matches!(
            initialize(&heap, foreign),
            Err(RuntimeError::ForeignHeap { .. })
        ));
    }
}
