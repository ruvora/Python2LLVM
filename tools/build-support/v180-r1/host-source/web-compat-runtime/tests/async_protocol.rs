use pyrustc_web_compat_runtime::*;
fn native(heap: &Heap, code: NativeCode, env: ObjectHandle) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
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
fn log(heap: &Heap, env: ObjectHandle, text: &str) -> RuntimeResult<()> {
    heap.list_append(
        heap.get_attr(env, "log")?.unwrap().object().unwrap(),
        Value::from(text),
    )
}
fn logs(heap: &Heap, env: ObjectHandle) -> Vec<String> {
    heap.list_items(
        heap.get_attr(env, "log")
            .unwrap()
            .unwrap()
            .object()
            .unwrap(),
    )
    .unwrap()
    .into_iter()
    .map(|v| {
        let Value::Unicode(v) = v else { panic!() };
        v.to_string()
    })
    .collect()
}
fn environment(heap: &Heap) -> ObjectHandle {
    let env = heap.module("async_protocol_fixture").unwrap();
    let values = heap.list(vec![]).unwrap();
    heap.set_attr(env, "log", Value::Object(values)).unwrap();
    env
}
fn coroutine(
    heap: &Heap,
    env: ObjectHandle,
    name: &str,
    arguments: &[Value],
    body: CoroutineBody,
) -> RuntimeResult<Value> {
    let names = if arguments.len() == 4 {
        vec!["self", "typ", "value", "tb"]
    } else {
        vec!["self"]
    };
    let locals = heap.locals_storage(names.iter().map(|s| (*s).into()).collect())?;
    for (name, value) in names.iter().zip(arguments) {
        heap.locals_set(locals, Value::from(*name), value.clone())?;
    }
    let mut metadata = NativeCodeMetadata::new("async_protocol_fixture.py", name, name, 10);
    metadata.flags = 131;
    metadata.argcount = names.len() as u32;
    metadata.varnames = names.iter().map(|s| (*s).into()).collect();
    Ok(Value::Object(
        heap.coroutine_new(body, metadata, env, locals, 100)?,
    ))
}
fn mode(heap: &Heap, env: ObjectHandle, key: &str) -> String {
    match heap.get_attr(env, key).unwrap() {
        Some(Value::Unicode(s)) => s.to_string(),
        _ => "normal".into(),
    }
}
fn bad_await(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "__await__")?;
    heap.collect()?;
    match mode(heap, env, "mode").as_str() {
        "awaiterror" | "awaitstop" => {
            let error = heap.get_attr(env, "original")?.unwrap().object().unwrap();
            Err(heap.raise(error)?)
        }
        "next_error" | "yield" => heap
            .get_attr(env, "await_iterator")?
            .ok_or(RuntimeError::ValueError("missing await iterator".into())),
        _ => Ok(Value::from(7i64)),
    }
}
fn forbidden_iter(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    panic!("async await protocol must not call __iter__")
}
fn bad_next(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "next")?;
    heap.collect()?;
    if mode(heap, env, "mode") == "yield" {
        return Ok(Value::from(99i64));
    }
    let error = heap.get_attr(env, "original")?.unwrap().object().unwrap();
    Err(heap.raise(error)?)
}
fn invalid_awaitable(heap: &Heap, env: ObjectHandle) -> RuntimeResult<Value> {
    let c = class(heap, "Bad");
    let f = native(heap, bad_await, env);
    heap.set_attr(c, "__await__", Value::Object(f))?;
    if matches!(mode(heap, env, "mode").as_str(), "next_error" | "yield") {
        let c = class(heap, "AwaitIterator");
        for (name, code) in [
            ("__iter__", forbidden_iter as NativeCode),
            ("__next__", bad_next),
        ] {
            let f = native(heap, code, env);
            heap.set_attr(c, name, Value::Object(f))?;
        }
        let iterator = heap.instance(c)?;
        heap.set_attr(env, "await_iterator", Value::Object(iterator))?;
    }
    Ok(Value::Object(heap.instance(c)?))
}
fn aiter(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "aiter")?;
    Ok(heap
        .get_attr(env, "aiter_return")?
        .unwrap_or(call.varargs[0].clone()))
}
fn anext_body(heap: &mut Heap, c: ObjectHandle) -> RuntimeResult<Value> {
    let info = heap.coroutine_info(c)?;
    let env = info.globals.unwrap();
    log(heap, env, "await anext")?;
    heap.collect()?;
    let n = match heap.get_attr(env, "count")? {
        Some(Value::Int(n)) => n,
        _ => 0.into(),
    };
    heap.set_attr(env, "count", Value::Int(&n + 1))?;
    if n >= 1.into() {
        let error = heap.builtin_exception(BuiltinType::StopAsyncIteration, vec![], None)?;
        return Err(heap.raise(error)?);
    }
    Ok(Value::from(7i64))
}
fn anext(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "anext")?;
    match mode(heap, env, "mode").as_str() {
        "syncstop" => {
            let error = heap.builtin_exception(BuiltinType::StopAsyncIteration, vec![], None)?;
            Err(heap.raise(error)?)
        }
        "syncerror" => {
            let error = heap.get_attr(env, "original")?.unwrap().object().unwrap();
            Err(heap.raise(error)?)
        }
        "int" => Ok(Value::from(7i64)),
        "awaitbad" | "awaiterror" | "awaitstop" | "next_error" | "yield" => {
            invalid_awaitable(heap, env)
        }
        _ => coroutine(heap, env, "__anext__", &call.varargs, anext_body),
    }
}
fn iterator_fixture(heap: &Heap, mode: &str) -> (ObjectHandle, ObjectHandle, ObjectHandle) {
    let env = environment(heap);
    heap.set_attr(env, "mode", Value::from(mode)).unwrap();
    let kind = match mode {
        "awaitstop" => BuiltinType::StopAsyncIteration,
        "next_error" => BuiltinType::TypeError,
        _ => BuiltinType::ValueError,
    };
    let error = heap
        .builtin_exception(kind, vec![Value::from("original")], None)
        .unwrap();
    heap.set_attr(env, "original", Value::Object(error))
        .unwrap();
    let c = class(heap, "Iterator");
    for (name, code) in [("__aiter__", aiter as NativeCode), ("__anext__", anext)] {
        let f = native(heap, code, env);
        heap.set_attr(c, name, Value::Object(f)).unwrap();
    }
    (env, heap.instance(c).unwrap(), c)
}

#[test]
fn async_iteration_uses_type_slots_awaits_lazily_and_acknowledges_async_stop() {
    let heap = Heap::new();
    let (env, value, c) = iterator_fixture(&heap, "normal");
    let _value = heap.root(Value::Object(value)).unwrap();
    let iterator = get_async_iterator(&heap, Value::Object(value)).unwrap();
    assert_eq!(iterator.get().unwrap(), Value::Object(value));
    assert_eq!(logs(&heap, env), vec!["aiter"]);
    assert_eq!(
        async_iterator_next_no_suspend(&heap, &iterator.get().unwrap())
            .unwrap()
            .unwrap()
            .get()
            .unwrap(),
        Value::from(7i64)
    );
    assert!(
        async_iterator_next_no_suspend(&heap, &iterator.get().unwrap())
            .unwrap()
            .is_none()
    );
    assert_eq!(
        logs(&heap, env),
        vec!["aiter", "anext", "await anext", "anext", "await anext"]
    );
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
    heap.remove_attr(c, "__anext__").unwrap();
    assert!(
        matches!(async_iterator_next_no_suspend(&heap,&iterator.get().unwrap()),Err(RuntimeError::TypeError(message))if message=="'async for' requires an iterator with __anext__ method, got Iterator")
    );
    let (env, value, _) = iterator_fixture(&heap, "syncstop");
    let iterator = get_async_iterator(&heap, Value::Object(value)).unwrap();
    assert!(
        async_iterator_next_no_suspend(&heap, &iterator.get().unwrap())
            .unwrap()
            .is_none()
    );
    assert_eq!(logs(&heap, env), vec!["aiter", "anext"]);
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
}
#[test]
fn async_iteration_wraps_acquisition_errors_with_original_cause_but_not_step_errors() {
    let heap = Heap::new();
    for mode in ["int", "awaitbad", "awaiterror", "awaitstop"] {
        let (env, value, _) = iterator_fixture(&heap, mode);
        let iterator = get_async_iterator(&heap, Value::Object(value)).unwrap();
        let RuntimeError::Raised(error) =
            async_iterator_next_no_suspend(&heap, &iterator.get().unwrap())
                .err()
                .unwrap()
        else {
            panic!()
        };
        let info = heap.exception_info(error).unwrap();
        assert!(
            heap.exception_matches(error, heap.builtin_type(BuiltinType::TypeError).unwrap())
                .unwrap()
        );
        assert!(info.suppress_context);
        assert_eq!(info.cause, info.context);
        let cause = info.cause.unwrap();
        if matches!(mode, "awaiterror" | "awaitstop") {
            assert_eq!(
                heap.get_attr(env, "original").unwrap(),
                Some(Value::Object(cause))
            );
        }
        assert_eq!(
            info.arguments,
            vec![Value::from(format!(
                "'async for' received an invalid object from __anext__: {}",
                if mode == "int" { "int" } else { "Bad" }
            ))]
        );
        heap.clear_exception(error).unwrap();
    }
    for mode in ["syncerror", "next_error"] {
        let (env, value, _) = iterator_fixture(&heap, mode);
        let iterator = get_async_iterator(&heap, Value::Object(value)).unwrap();
        let original = heap
            .get_attr(env, "original")
            .unwrap()
            .unwrap()
            .object()
            .unwrap();
        assert_eq!(
            async_iterator_next_no_suspend(&heap, &iterator.get().unwrap())
                .err()
                .unwrap(),
            RuntimeError::Raised(original)
        );
        heap.clear_exception(original).unwrap();
    }
}
#[test]
fn async_iteration_rejects_bad_aiter_none_slots_and_real_suspension() {
    let heap = Heap::new();
    assert!(
        matches!(get_async_iterator(&heap,Value::from(1i64)),Err(RuntimeError::TypeError(message))if message=="'async for' requires an object with __aiter__ method, got int")
    );
    let (env, value, c) = iterator_fixture(&heap, "normal");
    let _value = heap.root(Value::Object(value)).unwrap();
    heap.set_attr(env, "aiter_return", Value::from(1i64))
        .unwrap();
    assert!(
        matches!(get_async_iterator(&heap,Value::Object(value)),Err(RuntimeError::TypeError(message))if message=="'async for' received an object from __aiter__ that does not implement __anext__: int")
    );
    heap.remove_attr(env, "aiter_return").unwrap();
    heap.set_attr(c, "__anext__", Value::None).unwrap();
    let iterator = get_async_iterator(&heap, Value::Object(value)).unwrap();
    assert!(
        matches!(async_iterator_next_no_suspend(&heap,&iterator.get().unwrap()),Err(RuntimeError::TypeError(message))if message=="'NoneType' object is not callable")
    );
    let (env, value, _) = iterator_fixture(&heap, "yield");
    let iterator = get_async_iterator(&heap, Value::Object(value)).unwrap();
    assert!(matches!(
        async_iterator_next_no_suspend(&heap, &iterator.get().unwrap()),
        Err(RuntimeError::Unsupported(_))
    ));
    assert_eq!(
        logs(&heap, env)
            .iter()
            .filter(|value| value.as_str() == "next")
            .count(),
        1
    );
}

fn enter_body(heap: &mut Heap, c: ObjectHandle) -> RuntimeResult<Value> {
    let env = heap.coroutine_info(c)?.globals.unwrap();
    log(heap, env, "await enter")?;
    heap.collect()?;
    Ok(heap
        .get_attr(env, "enter_value")?
        .unwrap_or(Value::from(11i64)))
}
fn exit_body(heap: &mut Heap, c: ObjectHandle) -> RuntimeResult<Value> {
    let env = heap.coroutine_info(c)?.globals.unwrap();
    log(heap, env, "await exit")?;
    if let Some(active) = heap.active_exception()? {
        heap.set_attr(env, "seen_active", Value::Object(active))?;
    }
    heap.collect()?;
    if let Some(Value::Object(error)) = heap.get_attr(env, "exit_error")? {
        return Err(heap.raise(error)?);
    }
    Ok(heap
        .get_attr(env, "exit_result")?
        .unwrap_or(Value::Bool(false)))
}
fn enter_method(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "call enter")?;
    match mode(heap, env, "enter_mode").as_str() {
        "int" => Ok(Value::from(7i64)),
        "bad" => invalid_awaitable(heap, env),
        _ => coroutine(heap, env, "__aenter__", &call.varargs, enter_body),
    }
}
fn exit_method(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "call exit")?;
    let arguments = heap.tuple(call.varargs[1..].to_vec())?;
    heap.set_attr(env, "exit_arguments", Value::Object(arguments))?;
    match mode(heap, env, "exit_mode").as_str() {
        "int" => Ok(Value::from(7i64)),
        _ => coroutine(heap, env, "__aexit__", &call.varargs, exit_body),
    }
}
fn descriptor_get(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let descriptor = call.varargs[0].object().unwrap();
    let Value::Unicode(name) = heap.get_attr(descriptor, "name")?.unwrap() else {
        panic!()
    };
    log(heap, env, &format!("bind {name}"))?;
    let method = heap
        .get_attr(descriptor, "function")?
        .unwrap()
        .object()
        .unwrap();
    Ok(Value::Object(
        heap.bound_method(method, call.varargs[1].clone())?,
    ))
}
fn manager_fixture(heap: &Heap) -> (ObjectHandle, ObjectHandle, ObjectHandle) {
    let env = environment(heap);
    let manager_class = class(heap, "Manager");
    let descriptor_class = class(heap, "Descriptor");
    let get = native(heap, descriptor_get, env);
    heap.set_attr(descriptor_class, "__get__", Value::Object(get))
        .unwrap();
    for (slot, label, code) in [
        ("__aenter__", "enter", enter_method as NativeCode),
        ("__aexit__", "exit", exit_method),
    ] {
        let descriptor = heap.instance(descriptor_class).unwrap();
        heap.set_attr(descriptor, "name", Value::from(label))
            .unwrap();
        let method = native(heap, code, env);
        heap.set_attr(descriptor, "function", Value::Object(method))
            .unwrap();
        heap.set_attr(manager_class, slot, Value::Object(descriptor))
            .unwrap();
    }
    (env, heap.instance(manager_class).unwrap(), manager_class)
}
fn truth(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    log(heap, env.unwrap(), "truth")?;
    heap.collect()?;
    Ok(Value::Bool(true))
}
#[test]
fn async_context_binding_awaiting_and_saved_exit_preserve_return_flow_and_gc() {
    let heap = Heap::new();
    let (env, manager, c) = manager_fixture(&heap);
    let entry = enter_async_context(&heap, Value::Object(manager)).unwrap();
    assert_eq!(entry.entered_value().unwrap(), Value::from(11i64));
    assert_eq!(
        logs(&heap, env),
        vec!["bind exit", "bind enter", "call enter", "await enter"]
    );
    heap.set_attr(c, "__aexit__", Value::None).unwrap();
    let truth_class = class(&heap, "Truth");
    let f = native(&heap, truth, env);
    heap.set_attr(truth_class, "__bool__", Value::Object(f))
        .unwrap();
    heap.set_attr(
        env,
        "exit_result",
        Value::Object(heap.instance(truth_class).unwrap()),
    )
    .unwrap();
    let payload = heap.list(vec![Value::from(4i64)]).unwrap();
    let flow = CapturedFlow::new(&heap, Ok(Flow::Return(Value::Object(payload)))).unwrap();
    let flow = complete_async_context(&heap, &entry, flow).unwrap();
    assert!(matches!(flow.outcome,Ok(Flow::Return(value))if value==Value::Object(payload)));
    assert_eq!(heap.list_items(payload).unwrap(), vec![Value::from(4i64)]);
    assert!(!logs(&heap, env).iter().any(|v| v == "truth"));
    let args = heap
        .get_attr(env, "exit_arguments")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(heap.tuple_items(args).unwrap(), vec![Value::None; 3]);
}

#[test]
fn async_context_snapshot_preserves_bound_exit_entered_identity_and_no_reentry() {
    let heap = Heap::new();
    let (env, manager, class) = manager_fixture(&heap);
    let entered = heap.list(vec![Value::from("entered")]).unwrap();
    heap.set_attr(env, "enter_value", Value::Object(entered))
        .unwrap();
    let entry = enter_async_context(&heap, Value::Object(manager)).unwrap();
    let values = entry.suspension_values().unwrap();
    let stored = heap.tuple(values).unwrap();
    let stored = heap.root(Value::Object(stored)).unwrap();
    drop(entry);
    heap.delete_binding(env, "enter_value").unwrap();
    heap.set_attr(class, "__aenter__", Value::None).unwrap();
    heap.set_attr(class, "__aexit__", Value::None).unwrap();
    heap.collect().unwrap();
    let values = heap
        .tuple_items(stored.get().unwrap().object().unwrap())
        .unwrap();
    let restored = AsyncContextEntry::from_suspension_values(&heap, &values).unwrap();
    assert_eq!(restored.entered_value().unwrap(), Value::Object(entered));
    drop(stored);
    heap.collect().unwrap();
    let payload = heap.list(vec![Value::from(12i64)]).unwrap();
    let flow = CapturedFlow::new(&heap, Ok(Flow::Return(Value::Object(payload)))).unwrap();
    let result = complete_async_context(&heap, &restored, flow).unwrap();
    assert!(matches!(result.outcome, Ok(Flow::Return(Value::Object(h))) if h == payload));
    assert_eq!(
        logs(&heap, env),
        vec![
            "bind exit",
            "bind enter",
            "call enter",
            "await enter",
            "call exit",
            "await exit"
        ]
    );
    heap.list_items(entered).unwrap();
    drop(restored);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(entered),
        Err(RuntimeError::StaleHandle(_))
    ));
}
#[test]
fn async_context_enter_bad_await_results_do_not_call_exit_and_keep_error_phases_distinct() {
    let heap = Heap::new();
    for mode in ["int", "bad"] {
        let (env, manager, _) = manager_fixture(&heap);
        let _manager = heap.root(Value::Object(manager)).unwrap();
        heap.set_attr(env, "enter_mode", Value::from(mode)).unwrap();
        let error = enter_async_context(&heap, Value::Object(manager))
            .err()
            .unwrap();
        assert!(
            matches!(error,RuntimeError::TypeError(ref message)if message==if mode=="int"{"'async with' received an object from __aenter__ that does not implement __await__: int"}else{"__await__() returned non-iterator of type 'int'"})
        );
        assert!(!logs(&heap, env).iter().any(|s| s == "call exit"));
    }
}
fn exception_case(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let manager = heap.get_attr(env, "manager")?.unwrap();
    let locals = heap.locals_storage(vec![])?;
    let mut code =
        NativeCodeMetadata::new("async_protocol_fixture.py", "with_case", "with_case", 1);
    code.flags = 3;
    heap.set_frame_code(code, 5, 50, Value::Object(env), Value::Object(locals))?;
    let entry = enter_async_context(heap, manager)?;
    let original =
        heap.builtin_exception(BuiltinType::ValueError, vec![Value::from("body")], None)?;
    heap.set_attr(env, "original", Value::Object(original))?;
    let error = heap.contextual_error(heap.raise(original)?);
    let flow = CapturedFlow::new(heap, Err(error))?;
    let result = complete_async_context(heap, &entry, flow)?;
    assert!(result.is_next());
    assert_eq!(
        heap.get_attr(env, "seen_active")?,
        Some(Value::Object(original))
    );
    let args = heap.tuple_items(
        heap.get_attr(env, "exit_arguments")?
            .unwrap()
            .object()
            .unwrap(),
    )?;
    assert_eq!(
        args[0],
        Value::Object(heap.builtin_type(BuiltinType::ValueError)?)
    );
    assert_eq!(args[1], Value::Object(original));
    assert_eq!(
        args[2],
        Value::Object(heap.exception_info(original)?.traceback.unwrap())
    );
    Ok(Value::None)
}
#[test]
fn async_context_exception_arguments_active_state_suppression_and_internal_failure_are_real() {
    let mut heap = Heap::new();
    let (env, manager, _) = manager_fixture(&heap);
    heap.set_attr(env, "manager", Value::Object(manager))
        .unwrap();
    heap.set_attr(env, "exit_result", Value::Bool(true))
        .unwrap();
    let f = native(&heap, exception_case, env);
    heap.call(f, CallArgs::default()).unwrap();
    assert_eq!(heap.active_exception().unwrap(), None);
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
    let (env, manager, _) = manager_fixture(&heap);
    let entry = enter_async_context(&heap, Value::Object(manager)).unwrap();
    heap.set_attr(env, "exit_result", Value::Bool(true))
        .unwrap();
    let flow = CapturedFlow::new(&heap, Err(RuntimeError::Unsupported("test boundary"))).unwrap();
    let flow = complete_async_context(&heap, &entry, flow).unwrap();
    assert!(matches!(
        flow.outcome,
        Err(RuntimeError::Unsupported("test boundary"))
    ));
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
}

fn error_json(
    heap: &Heap,
    error: RuntimeError,
    original: Option<ObjectHandle>,
) -> serde_json::Value {
    let RuntimeError::Raised(error) = heap.prepare_error(error).unwrap() else {
        panic!()
    };
    let info = heap.exception_info(error).unwrap();
    let cause = info
        .cause
        .map(|h| heap.exception_info(h).unwrap().type_name);
    let context = info
        .context
        .map(|h| heap.exception_info(h).unwrap().type_name);
    let value = serde_json::json!({"class":info.type_name,"message":string_value(heap,&Value::Object(error)).unwrap(),"cause":cause,"context":context,"suppressed":info.suppress_context,"same":original==Some(error)});
    heap.clear_exception(error).unwrap();
    value
}

pub fn observations() -> serde_json::Value {
    use serde_json::{Map, json};
    let mut rows = Map::new();
    let mut heap = Heap::new();
    let (env, value, c) = iterator_fixture(&heap, "normal");
    let iterator = get_async_iterator(&heap, Value::Object(value)).unwrap();
    let first = async_iterator_next_no_suspend(&heap, &iterator.get().unwrap())
        .unwrap()
        .unwrap()
        .get()
        .unwrap();
    let exhausted = async_iterator_next_no_suspend(&heap, &iterator.get().unwrap())
        .unwrap()
        .is_none();
    rows.insert("normal_iteration".into(),json!({"identity":iterator.get().unwrap()==Value::Object(value),"first":first==Value::from(7i64),"exhausted":exhausted,"log":logs(&heap,env)}));
    heap.remove_attr(c, "__anext__").unwrap();
    rows.insert(
        "removed_anext".into(),
        error_json(
            &heap,
            async_iterator_next_no_suspend(&heap, &iterator.get().unwrap())
                .err()
                .unwrap(),
            None,
        ),
    );
    let (env, value, _) = iterator_fixture(&heap, "syncstop");
    let iterator = get_async_iterator(&heap, Value::Object(value)).unwrap();
    rows.insert("sync_stop".into(),json!({"exhausted":async_iterator_next_no_suspend(&heap,&iterator.get().unwrap()).unwrap().is_none(),"log":logs(&heap,env)}));
    let mut errors = Map::new();
    for mode in [
        "int",
        "awaitbad",
        "awaiterror",
        "awaitstop",
        "syncerror",
        "next_error",
    ] {
        let (env, value, _) = iterator_fixture(&heap, mode);
        let iterator = get_async_iterator(&heap, Value::Object(value)).unwrap();
        let original = heap
            .get_attr(env, "original")
            .unwrap()
            .unwrap()
            .object()
            .unwrap();
        errors.insert(
            mode.into(),
            error_json(
                &heap,
                async_iterator_next_no_suspend(&heap, &iterator.get().unwrap())
                    .err()
                    .unwrap(),
                Some(original),
            ),
        );
    }
    rows.insert("iteration_errors".into(), json!(errors));
    rows.insert(
        "missing_aiter".into(),
        error_json(
            &heap,
            get_async_iterator(&heap, Value::from(1i64)).err().unwrap(),
            None,
        ),
    );
    let (env, value, c) = iterator_fixture(&heap, "normal");
    let _value = heap.root(Value::Object(value)).unwrap();
    heap.set_attr(env, "aiter_return", Value::from(1i64))
        .unwrap();
    rows.insert(
        "invalid_aiter".into(),
        error_json(
            &heap,
            get_async_iterator(&heap, Value::Object(value))
                .err()
                .unwrap(),
            None,
        ),
    );
    heap.remove_attr(env, "aiter_return").unwrap();
    heap.set_attr(c, "__anext__", Value::None).unwrap();
    let iterator = get_async_iterator(&heap, Value::Object(value)).unwrap();
    rows.insert(
        "none_anext".into(),
        error_json(
            &heap,
            async_iterator_next_no_suspend(&heap, &iterator.get().unwrap())
                .err()
                .unwrap(),
            None,
        ),
    );
    let (env, value, _) = iterator_fixture(&heap, "yield");
    let iterator = get_async_iterator(&heap, Value::Object(value)).unwrap();
    let error = async_iterator_next_no_suspend(&heap, &iterator.get().unwrap())
        .err()
        .unwrap();
    rows.insert("suspension_boundary".into(),json!({"first_yield_boundary":matches!(error,RuntimeError::Unsupported(_)),"next_calls":logs(&heap,env).iter().filter(|s|s.as_str()=="next").count()}));

    let (env, manager, c) = manager_fixture(&heap);
    let entry = enter_async_context(&heap, Value::Object(manager)).unwrap();
    heap.set_attr(c, "__aexit__", Value::None).unwrap();
    let result = class(&heap, "Truth");
    let f = native(&heap, truth, env);
    heap.set_attr(result, "__bool__", Value::Object(f)).unwrap();
    heap.set_attr(
        env,
        "exit_result",
        Value::Object(heap.instance(result).unwrap()),
    )
    .unwrap();
    log(&heap, env, "body").unwrap();
    let flow = complete_async_context(
        &heap,
        &entry,
        CapturedFlow::new(&heap, Ok(Flow::Return(Value::from(5i64)))).unwrap(),
    )
    .unwrap();
    let args = heap
        .tuple_items(
            heap.get_attr(env, "exit_arguments")
                .unwrap()
                .unwrap()
                .object()
                .unwrap(),
        )
        .unwrap();
    rows.insert("context_order_saved_exit".into(),json!({"entered":entry.entered_value().unwrap()==Value::from(11i64),"returned":matches!(flow.outcome,Ok(Flow::Return(v))if v==Value::from(5i64)),"none_arguments":args==vec![Value::None;3],"log":logs(&heap,env)}));
    let mut errors = Map::new();
    for mode in ["int", "bad"] {
        let (env, manager, _) = manager_fixture(&heap);
        let _manager = heap.root(Value::Object(manager)).unwrap();
        heap.set_attr(env, "enter_mode", Value::from(mode)).unwrap();
        let error = enter_async_context(&heap, Value::Object(manager))
            .err()
            .unwrap();
        errors.insert(
            mode.into(),
            json!({"error":error_json(&heap,error,None),"log":logs(&heap,env)}),
        );
    }
    rows.insert("enter_errors".into(), json!(errors));
    let (env, manager, _) = manager_fixture(&heap);
    let entry = enter_async_context(&heap, Value::Object(manager)).unwrap();
    heap.set_attr(env, "exit_mode", Value::from("int")).unwrap();
    let flow = complete_async_context(
        &heap,
        &entry,
        CapturedFlow::new(&heap, Ok(Flow::Next)).unwrap(),
    )
    .unwrap();
    rows.insert(
        "exit_invalid_await".into(),
        error_json(&heap, flow.error().unwrap(), None),
    );
    let (env, manager, _) = manager_fixture(&heap);
    heap.set_attr(env, "manager", Value::Object(manager))
        .unwrap();
    heap.set_attr(env, "exit_result", Value::Bool(true))
        .unwrap();
    let f = native(&heap, exception_case, env);
    heap.call(f, CallArgs::default()).unwrap();
    let original = heap
        .get_attr(env, "original")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    rows.insert("context_exception".into(),json!({"active":heap.get_attr(env,"seen_active").unwrap()==Some(Value::Object(original)),"traceback":heap.exception_info(original).unwrap().traceback.is_some(),"cleared":heap.active_exception().unwrap().is_none(),"log":logs(&heap,env)}));
    let mut errors = Map::new();
    for name in ["Missing", "Sync"] {
        let c = class(&heap, name);
        if name == "Sync" {
            for slot in ["__enter__", "__exit__"] {
                let f = native(&heap, enter_method, env);
                heap.set_attr(c, slot, Value::Object(f)).unwrap();
            }
        }
        let value = heap.instance(c).unwrap();
        errors.insert(
            name.into(),
            error_json(
                &heap,
                enter_async_context(&heap, Value::Object(value))
                    .err()
                    .unwrap(),
                None,
            ),
        );
    }
    rows.insert("missing_context".into(), json!(errors));
    json!(rows)
}
