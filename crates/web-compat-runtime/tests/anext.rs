use pyrustc_web_compat_runtime::*;
fn callback(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let env = heap.tuple_items(env.unwrap())?;
    let state = env[0].object().unwrap();
    let Value::Unicode(name) = &env[1] else {
        unreachable!()
    };
    let log = heap.get_attr(state, "log")?.unwrap().object().unwrap();
    heap.list_append(log, Value::from(name.as_ref()))?;
    let args = heap.tuple(call.varargs.clone())?;
    heap.set_attr(state, "arguments", Value::Object(args))?;
    heap.collect()?;
    let mode = heap.get_attr(state, "mode")?.unwrap_or(Value::None);
    if name.as_ref() == "__anext__" {
        if mode == Value::from("sync_stop") {
            return Err(heap.raise(heap.get_attr(state, "stop")?.unwrap().object().unwrap())?);
        }
        return Ok(heap.get_attr(state, "wrapped")?.unwrap());
    }
    if name.as_ref() == "__aiter__" {
        return Ok(heap
            .get_attr(state, "aiter_result")?
            .unwrap_or(call.varargs[0].clone()));
    }
    if name.as_ref() == "__await__" {
        if mode == Value::from("acquire_stop") {
            return Err(heap.raise(heap.get_attr(state, "stop")?.unwrap().object().unwrap())?);
        }
        if mode == Value::from("acquire_bad") {
            return Ok(Value::from(7i64));
        }
        return Ok(heap.get_attr(state, "iterator")?.unwrap());
    }
    if mode == Value::from("drive_stop") || name.as_ref() == "__getattr__" {
        return Err(heap.raise(heap.get_attr(state, "stop")?.unwrap().object().unwrap())?);
    }
    if mode == Value::from("drive_error") {
        return Err(heap.raise(heap.get_attr(state, "error")?.unwrap().object().unwrap())?);
    }
    Ok(Value::from(match name.as_ref() {
        "__next__" => 99i64,
        "send" => 7,
        "throw" => 8,
        "close" => 9,
        _ => unreachable!(),
    }))
}
fn function(heap: &Heap, env: ObjectHandle, name: &str) -> ObjectHandle {
    let env = heap
        .tuple(vec![Value::Object(env), Value::from(name)])
        .unwrap();
    heap.function(NativeFunction {
        code: callback,
        environment: Some(env),
        metadata: FunctionMetadata {
            signature: Signature {
                varargs: Some("args".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })
    .unwrap()
}
fn class(heap: &Heap, name: &str) -> ObjectHandle {
    heap.type_object(TypeMetadata {
        name: name.into(),
        module: "__main__".into(),
        bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
    })
    .unwrap()
}
fn fixture(heap: &Heap) -> (ObjectHandle, ObjectHandle, ObjectHandle) {
    let env = heap.module("anext_fixture").unwrap();
    heap.set_attr(env, "log", Value::Object(heap.list(vec![]).unwrap()))
        .unwrap();
    let stop = heap
        .builtin_exception(
            BuiltinType::StopAsyncIteration,
            vec![Value::from("stop")],
            None,
        )
        .unwrap();
    heap.set_attr(env, "stop", Value::Object(stop)).unwrap();
    let error = heap
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("original")], None)
        .unwrap();
    heap.set_attr(env, "error", Value::Object(error)).unwrap();
    let iterator = class(heap, "Iterator");
    for name in ["__next__", "send", "throw", "close"] {
        let f = function(heap, env, name);
        heap.set_attr(iterator, name, Value::Object(f)).unwrap();
    }
    let object = heap.instance(iterator).unwrap();
    heap.set_attr(env, "iterator", Value::Object(object))
        .unwrap();
    heap.set_attr(env, "iterator_class", Value::Object(iterator))
        .unwrap();
    let wrapped = class(heap, "Awaitable");
    let f = function(heap, env, "__await__");
    heap.set_attr(wrapped, "__await__", Value::Object(f))
        .unwrap();
    let wrapped = heap.instance(wrapped).unwrap();
    heap.set_attr(env, "wrapped", Value::Object(wrapped))
        .unwrap();
    let source = class(heap, "Source");
    for name in ["__aiter__", "__anext__"] {
        let f = function(heap, env, name);
        heap.set_attr(source, name, Value::Object(f)).unwrap();
    }
    let source = heap.instance(source).unwrap();
    (env, source, wrapped)
}
fn logs(heap: &Heap, env: ObjectHandle) -> Vec<Value> {
    heap.list_items(
        heap.get_attr(env, "log")
            .unwrap()
            .unwrap()
            .object()
            .unwrap(),
    )
    .unwrap()
}
fn stopped_value(heap: &Heap, result: RuntimeResult<RootGuard>) -> Value {
    let RuntimeError::Raised(e) = result.err().unwrap() else {
        panic!()
    };
    assert!(
        heap.exception_matches(e, heap.builtin_type(BuiltinType::StopIteration).unwrap())
            .unwrap()
    );
    let value = heap.exception_info(e).unwrap().value;
    heap.clear_exception(e).unwrap();
    value
}
#[test]
fn no_default_preserves_raw_anext_result_and_default_is_actual_independent_native_wrapper() {
    let heap = Heap::new();
    let (env, source, wrapped) = fixture(&heap);
    let _source = heap.root(Value::Object(source)).unwrap();
    assert_eq!(
        aiter_value(&heap, &Value::Object(source))
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(source)
    );
    assert_eq!(
        anext_value(&heap, Value::Object(source), None)
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(wrapped)
    );
    heap.set_attr(env, "wrapped", Value::from(7i64)).unwrap();
    assert_eq!(
        anext_value(&heap, Value::Object(source), None)
            .unwrap()
            .get()
            .unwrap(),
        Value::from(7i64)
    );
    let wrapper = anext_value(&heap, Value::Object(source), Some(Value::None)).unwrap();
    let h = wrapper.get().unwrap().object().unwrap();
    assert_eq!(heap.kind(h).unwrap(), ObjectKind::AnextAwaitable);
    assert_eq!(
        heap.type_of(&Value::Object(h)).unwrap(),
        heap.builtin_type(BuiltinType::AnextAwaitable).unwrap()
    );
    assert!(
        matches!(heap.anext_awaitable_next(h),Err(RuntimeError::TypeError(message))if message=="'int' object can't be awaited")
    );
}
#[test]
fn wrapper_reacquires_await_iterator_for_every_operation_and_forwards_all_throw_arguments() {
    let heap = Heap::new();
    let (env, source, _) = fixture(&heap);
    let wrapper = anext_value(&heap, Value::Object(source), Some(Value::from("default"))).unwrap();
    let h = wrapper.get().unwrap().object().unwrap();
    assert_eq!(
        get_iterator(&heap, Value::Object(h))
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(h)
    );
    assert_eq!(
        get_await_iterator(&heap, Value::Object(h))
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(h)
    );
    assert_eq!(
        heap.anext_awaitable_next(h).unwrap().get().unwrap(),
        Value::from(99i64)
    );
    assert_eq!(
        heap.anext_awaitable_next(h).unwrap().get().unwrap(),
        Value::from(99i64)
    );
    assert_eq!(
        heap.anext_awaitable_send(h, Value::None)
            .unwrap()
            .get()
            .unwrap(),
        Value::from(7i64)
    );
    let e = heap
        .builtin_exception(BuiltinType::ValueError, vec![], None)
        .unwrap();
    assert_eq!(
        heap.anext_awaitable_throw(h, vec![Value::Object(e), Value::None])
            .unwrap()
            .get()
            .unwrap(),
        Value::from(8i64)
    );
    let args = heap
        .tuple_items(
            heap.get_attr(env, "arguments")
                .unwrap()
                .unwrap()
                .object()
                .unwrap(),
        )
        .unwrap();
    assert_eq!(&args[1..], &[Value::Object(e), Value::None]);
    assert_eq!(
        heap.anext_awaitable_close(h).unwrap().get().unwrap(),
        Value::from(9i64)
    );
    assert_eq!(
        logs(&heap, env),
        [
            "__anext__",
            "__await__",
            "__next__",
            "__await__",
            "__next__",
            "__await__",
            "send",
            "__await__",
            "throw",
            "__await__",
            "close"
        ]
        .map(Value::from)
    );
}
#[test]
fn default_conversion_is_limited_to_driving_and_proxy_lookup_never_acquisition_or_sync_anext() {
    let heap = Heap::new();
    let (env, source, _) = fixture(&heap);
    let _source = heap.root(Value::Object(source)).unwrap();
    let default = heap.list(vec![Value::from(3i64)]).unwrap();
    let wrapper = anext_value(&heap, Value::Object(source), Some(Value::Object(default))).unwrap();
    let h = wrapper.get().unwrap().object().unwrap();
    heap.set_attr(env, "mode", Value::from("drive_stop"))
        .unwrap();
    for operation in ["next", "send", "throw", "close"] {
        let result = match operation {
            "next" => heap.anext_awaitable_next(h),
            "send" => heap.anext_awaitable_send(h, Value::None),
            "throw" => heap.anext_awaitable_throw(h, vec![]),
            _ => heap.anext_awaitable_close(h),
        };
        assert_eq!(stopped_value(&heap, result), Value::Object(default));
        heap.list_items(default).unwrap();
    }
    heap.set_attr(env, "mode", Value::from("acquire_stop"))
        .unwrap();
    let original = heap
        .get_attr(env, "stop")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(
        heap.anext_awaitable_next(h).err().unwrap(),
        RuntimeError::Raised(original)
    );
    heap.clear_exception(original).unwrap();
    heap.set_attr(env, "mode", Value::from("sync_stop"))
        .unwrap();
    assert_eq!(
        anext_value(&heap, Value::Object(source), Some(Value::Object(default)))
            .err()
            .unwrap(),
        RuntimeError::Raised(original)
    );
    heap.clear_exception(original).unwrap();
    heap.remove_attr(env, "mode").unwrap();
    let iterator_class = heap
        .get_attr(env, "iterator_class")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    heap.remove_attr(iterator_class, "send").unwrap();
    let get = function(&heap, env, "__getattr__");
    heap.set_attr(iterator_class, "__getattr__", Value::Object(get))
        .unwrap();
    assert_eq!(
        stopped_value(&heap, heap.anext_awaitable_send(h, Value::None)),
        Value::Object(default)
    );
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
}
fn one(heap: &mut Heap, g: ObjectHandle, input: ResumeInput) -> RuntimeResult<ResumeOutcome> {
    if heap.resumable_pc(g)? == 0 {
        heap.resumable_set_pc(g, 1)?;
        Ok(ResumeOutcome::AsyncYield(Value::from(7i64)))
    } else {
        resume_input_value(heap, input)?;
        Ok(ResumeOutcome::Return(Value::None))
    }
}
#[test]
fn actual_async_generator_exhaustion_uses_default_identity_and_custom_aiter_can_return_it() {
    let heap = Heap::new();
    let (env, source, _) = fixture(&heap);
    let _source = heap.root(Value::Object(source)).unwrap();
    let locals = heap.locals_storage(vec![]).unwrap();
    let mut code = NativeCodeMetadata::new("anext_fixture.py", "one", "one", 1);
    code.flags = 515;
    let g = heap
        .async_generator_new(one, code, env, locals, 0, 0)
        .unwrap();
    heap.set_attr(env, "aiter_result", Value::Object(g))
        .unwrap();
    assert_eq!(
        aiter_value(&heap, &Value::Object(source))
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(g)
    );
    assert_eq!(
        get_async_iterator(&heap, Value::Object(source))
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(g)
    );
    let op = anext_value(&heap, Value::Object(g), None).unwrap();
    assert_eq!(
        await_no_suspend(&heap, op.get().unwrap()).unwrap(),
        Value::from(7i64)
    );
    let default = heap.list(vec![Value::from(9i64)]).unwrap();
    let op = anext_value(&heap, Value::Object(g), Some(Value::Object(default))).unwrap();
    assert_eq!(
        await_no_suspend(&heap, op.get().unwrap()).unwrap(),
        Value::Object(default)
    );
    assert!(heap.async_generator_info(g).unwrap().frame.is_none());
}
#[test]
fn wrapper_traces_default_and_wrapped_graph_cycles_without_rootguard_leaks() {
    let heap = Heap::new();
    let (env, source, _) = fixture(&heap);
    let default = heap.list(vec![]).unwrap();
    let wrapper = anext_value(&heap, Value::Object(source), Some(Value::Object(default))).unwrap();
    let h = wrapper.get().unwrap().object().unwrap();
    heap.list_append(default, Value::Object(h)).unwrap();
    heap.collect().unwrap();
    heap.list_items(default).unwrap();
    heap.anext_awaitable_next(h).unwrap();
    drop(wrapper);
    heap.collect().unwrap();
    assert!(matches!(heap.kind(h), Err(RuntimeError::StaleHandle(_))));
    assert!(matches!(
        heap.kind(default),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(heap.kind(env), Err(RuntimeError::StaleHandle(_))));
}
#[test]
fn async_next_pair_acquires_once_and_roots_both_identities_after_source_and_namespace_removal() {
    let heap = Heap::new();
    let (env, source, wrapped) = fixture(&heap);
    let source_root = heap.root(Value::Object(source)).unwrap();
    let AsyncNext {
        awaitable,
        iterator,
    } = acquire_async_next(&heap, &Value::Object(source)).unwrap();
    let iterator_handle = iterator.get().unwrap().object().unwrap();
    assert_eq!(awaitable.get().unwrap(), Value::Object(wrapped));
    assert_eq!(
        logs(&heap, env),
        vec![Value::from("__anext__"), Value::from("__await__")]
    );
    heap.remove_attr(env, "wrapped").unwrap();
    heap.remove_attr(env, "iterator").unwrap();
    // The fixture records method arguments for forwarding assertions. Remove
    // that independent owner too before testing the acquired pair's lifetime.
    heap.remove_attr(env, "arguments").unwrap();
    drop(source_root);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(source),
        Err(RuntimeError::StaleHandle(_))
    ));
    heap.kind(wrapped).unwrap();
    heap.kind(iterator_handle).unwrap();
    drop(awaitable);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(wrapped),
        Err(RuntimeError::StaleHandle(_))
    ));
    heap.kind(iterator_handle).unwrap();
    drop(iterator);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(iterator_handle),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(heap.kind(env), Err(RuntimeError::StaleHandle(_))));
}
fn builtin_call(heap: &Heap, name: &str, args: Vec<Argument>) -> RuntimeResult<RootGuard> {
    let function = heap.lookup_builtin(name)?.unwrap();
    heap.clone().call(
        function.get()?.object().unwrap(),
        CallArgs { arguments: args },
    )
}
#[test]
fn actual_canonical_builtins_have_positional_only_arity_and_native_layout_rejects_forgery() {
    let heap = Heap::new();
    for (name, args, message) in [
        (
            "aiter",
            vec![],
            "aiter() takes exactly one argument (0 given)",
        ),
        (
            "aiter",
            vec![
                Argument::Positional(Value::None),
                Argument::Positional(Value::None),
            ],
            "aiter() takes exactly one argument (2 given)",
        ),
        (
            "aiter",
            vec![Argument::Keyword("x".into(), Value::None)],
            "aiter() takes no keyword arguments",
        ),
        ("anext", vec![], "anext expected at least 1 argument, got 0"),
        (
            "anext",
            vec![Argument::Positional(Value::None); 3],
            "anext expected at most 2 arguments, got 3",
        ),
        (
            "anext",
            vec![Argument::Keyword("x".into(), Value::None)],
            "anext() takes no keyword arguments",
        ),
    ] {
        assert!(
            matches!(builtin_call(&heap,name,args),Err(RuntimeError::TypeError(actual))if actual==message)
        );
    }
    let class = heap.builtin_type(BuiltinType::AnextAwaitable).unwrap();
    assert!(
        matches!(heap.clone().call(class,CallArgs::default()),Err(RuntimeError::TypeError(message))if message=="cannot create 'anext_awaitable' instances")
    );
    assert!(matches!(
        heap.instance(class),
        Err(RuntimeError::TypeError(_))
    ));
    assert!(
        matches!(heap.type_object(TypeMetadata{name:"Subclass".into(),module:"__main__".into(),bases:vec![class]}),Err(RuntimeError::TypeError(message))if message=="type 'anext_awaitable' is not an acceptable base type")
    );
}
fn error_json(heap: &Heap, result: RuntimeResult<RootGuard>) -> serde_json::Value {
    use serde_json::json;
    match result {
        Ok(root) => match root.get().unwrap() {
            Value::Int(n) => json!({"ok":n.to_string().parse::<i64>().unwrap()}),
            Value::None => json!({"ok":null}),
            _ => panic!(),
        },
        Err(error) => {
            let RuntimeError::Raised(e) = heap.prepare_error(error).unwrap() else {
                panic!()
            };
            let info = heap.exception_info(e).unwrap();
            let value = match info.value {
                Value::None => json!(null),
                Value::Unicode(s) => json!(s.to_string()),
                Value::Int(n) => json!(n.to_string().parse::<i64>().unwrap()),
                _ => panic!(),
            };
            let row = json!({"error":info.type_name,"message":string_value(heap,&Value::Object(e)).unwrap(),"value":value});
            heap.clear_exception(e).unwrap();
            row
        }
    }
}
fn log_json(heap: &Heap, env: ObjectHandle) -> serde_json::Value {
    serde_json::json!(
        logs(heap, env)
            .into_iter()
            .map(|v| {
                let Value::Unicode(v) = v else { unreachable!() };
                v.to_string()
            })
            .collect::<Vec<_>>()
    )
}
fn clear_log(heap: &Heap, env: ObjectHandle) {
    heap.list_replace(
        heap.get_attr(env, "log")
            .unwrap()
            .unwrap()
            .object()
            .unwrap(),
        vec![],
    )
    .unwrap();
}
pub fn observations() -> serde_json::Value {
    use serde_json::json;
    let heap = Heap::new();
    let mut rows = serde_json::Map::new();
    let (env, source, wrapped) = fixture(&heap);
    let _source = heap.root(Value::Object(source)).unwrap();
    rows.insert(
        "raw_identity".into(),
        json!([
            aiter_value(&heap, &Value::Object(source))
                .unwrap()
                .get()
                .unwrap()
                == Value::Object(source),
            anext_value(&heap, Value::Object(source), None)
                .unwrap()
                .get()
                .unwrap()
                == Value::Object(wrapped)
        ]),
    );
    let wrapper = anext_value(&heap, Value::Object(source), Some(Value::from("D"))).unwrap();
    let h = wrapper.get().unwrap().object().unwrap();
    rows.insert(
        "wrapper_identity".into(),
        json!([
            heap.type_metadata(heap.type_of(&Value::Object(h)).unwrap())
                .unwrap()
                .name,
            get_iterator(&heap, Value::Object(h))
                .unwrap()
                .get()
                .unwrap()
                == Value::Object(h),
            get_await_iterator(&heap, Value::Object(h))
                .unwrap()
                .get()
                .unwrap()
                == Value::Object(h)
        ]),
    );
    clear_log(&heap, env);
    let results = vec![
        error_json(&heap, heap.anext_awaitable_next(h)),
        error_json(&heap, heap.anext_awaitable_next(h)),
        error_json(&heap, heap.anext_awaitable_send(h, Value::None)),
        error_json(&heap, heap.anext_awaitable_throw(h, vec![])),
        error_json(&heap, heap.anext_awaitable_close(h)),
    ];
    rows.insert(
        "repeated_proxy".into(),
        json!({"results":results,"log":log_json(&heap,env)}),
    );
    for mode in ["drive_stop", "acquire_stop", "drive_error"] {
        clear_log(&heap, env);
        heap.set_attr(env, "mode", Value::from(mode)).unwrap();
        let results = vec![
            error_json(&heap, heap.anext_awaitable_next(h)),
            error_json(&heap, heap.anext_awaitable_send(h, Value::None)),
            error_json(&heap, heap.anext_awaitable_throw(h, vec![])),
            error_json(&heap, heap.anext_awaitable_close(h)),
        ];
        rows.insert(
            mode.into(),
            json!({"results":results,"log":log_json(&heap,env)}),
        );
    }
    heap.set_attr(env, "mode", Value::from("sync_stop"))
        .unwrap();
    rows.insert(
        "sync_stop".into(),
        error_json(
            &heap,
            anext_value(&heap, Value::Object(source), Some(Value::from("D"))),
        ),
    );
    heap.remove_attr(env, "mode").unwrap();
    heap.set_attr(env, "wrapped", Value::from(7i64)).unwrap();
    let raw = error_json(&heap, anext_value(&heap, Value::Object(source), None));
    let bad = anext_value(&heap, Value::Object(source), Some(Value::None)).unwrap();
    let later = error_json(
        &heap,
        heap.anext_awaitable_next(bad.get().unwrap().object().unwrap()),
    );
    rows.insert("invalid_wrapped".into(), json!([raw, later]));
    heap.set_attr(env, "wrapped", Value::Object(wrapped))
        .unwrap();
    let iterator_class = heap
        .get_attr(env, "iterator_class")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    heap.remove_attr(iterator_class, "send").unwrap();
    let missing = error_json(&heap, heap.anext_awaitable_send(h, Value::None));
    let next = error_json(&heap, heap.anext_awaitable_next(h));
    rows.insert("next_vs_send".into(), json!([missing, next]));
    let fallback = function(&heap, env, "__getattr__");
    heap.set_attr(iterator_class, "__getattr__", Value::Object(fallback))
        .unwrap();
    rows.insert(
        "lookup_stop".into(),
        error_json(&heap, heap.anext_awaitable_send(h, Value::None)),
    );
    rows.insert(
        "bad_protocols".into(),
        json!([
            error_json(&heap, aiter_value(&heap, &Value::from(1i64))),
            error_json(&heap, anext_value(&heap, Value::from(1i64), None))
        ]),
    );
    heap.set_attr(env, "aiter_result", Value::from(1i64))
        .unwrap();
    rows.insert(
        "bad_aiter_result".into(),
        error_json(&heap, aiter_value(&heap, &Value::Object(source))),
    );
    let mut errors = Vec::new();
    for (name, args) in [
        ("aiter", vec![]),
        ("aiter", vec![Argument::Positional(Value::None); 2]),
        ("aiter", vec![Argument::Keyword("x".into(), Value::None)]),
        ("anext", vec![]),
        ("anext", vec![Argument::Positional(Value::None); 3]),
        ("anext", vec![Argument::Keyword("x".into(), Value::None)]),
    ] {
        errors.push(error_json(&heap, builtin_call(&heap, name, args)));
    }
    rows.insert("arity".into(), json!(errors));
    let mut errors = Vec::new();
    for (name, args) in [
        ("__await__", vec![Argument::Positional(Value::None)]),
        ("__iter__", vec![Argument::Positional(Value::None)]),
        ("__next__", vec![Argument::Positional(Value::None)]),
        ("send", vec![]),
        ("send", vec![Argument::Positional(Value::None); 2]),
        ("close", vec![Argument::Positional(Value::None)]),
        (
            "__await__",
            vec![Argument::Keyword("x".into(), Value::None)],
        ),
    ] {
        let method = heap.clone().get_attribute(Value::Object(h), name).unwrap();
        errors.push(error_json(
            &heap,
            heap.clone().call(
                method.get().unwrap().object().unwrap(),
                CallArgs { arguments: args },
            ),
        ));
    }
    rows.insert("method_arity".into(), json!(errors));
    json!(rows)
}
