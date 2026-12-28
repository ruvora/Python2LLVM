use pyrustc_web_compat_runtime::*;

fn args(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn invoke(
    heap: &mut Heap,
    module: ObjectHandle,
    name: &str,
    arguments: CallArgs,
) -> RuntimeResult<Value> {
    let method = heap.get_attribute(Value::Object(module), name)?;
    heap.call_value(method.get()?, arguments)?.get()
}
fn callback(heap: &Heap, code: NativeCode, env: ObjectHandle) -> RuntimeResult<ObjectHandle> {
    heap.function(NativeFunction {
        code,
        environment: Some(env),
        metadata: FunctionMetadata {
            name: "exit_callback".into(),
            qualname: "exit_callback".into(),
            signature: Signature {
                varargs: Some("args".into()),
                varkw: Some("kwargs".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })
}
fn log(heap: &Heap, env: ObjectHandle, value: Value) -> RuntimeResult<()> {
    let log = heap.get_attr(env, "log")?.unwrap().object().unwrap();
    heap.list_append(log, value)
}
fn retained(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let payload = call.varargs[0].clone();
    heap.collect()?;
    heap.validate(&payload)?;
    log(heap, env.unwrap(), call.varkw[0].1.clone())?;
    Ok(Value::None)
}
#[test]
fn registration_is_per_heap_traces_callbacks_and_arguments_and_releases_them_after_run() {
    let mut heap = Heap::new();
    let (function, payload, log_root) = heap
        .native_host_scope(|heap| {
            let module = heap.import_module("atexit")?.get()?.object().unwrap();
            let env = heap.module("exit_fixture")?;
            let log_list = heap.list(vec![])?;
            heap.set_attr(env, "log", Value::Object(log_list))?;
            let function = callback(heap, retained, env)?;
            let payload = heap.list(vec![Value::from("payload")])?;
            let mut arguments = args(vec![Value::Object(function), Value::Object(payload)]);
            arguments.keyword("flag", Value::from("retained"));
            assert_eq!(
                invoke(heap, module, "register", arguments)?,
                Value::Object(function)
            );
            Ok((function, payload, heap.root(Value::Object(log_list))?))
        })
        .unwrap();
    heap.collect().unwrap();
    heap.validate(&Value::Object(function)).unwrap();
    heap.validate(&Value::Object(payload)).unwrap();
    let mut other = Heap::new();
    let other_module = other
        .import_module("atexit")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(
        invoke(&mut other, other_module, "_ncallbacks", CallArgs::default()).unwrap(),
        Value::from(0)
    );
    heap.run_atexit().unwrap();
    assert_eq!(
        heap.list_items(log_root.get().unwrap().object().unwrap())
            .unwrap(),
        vec![Value::from("retained")]
    );
    heap.collect().unwrap();
    assert!(heap.validate(&Value::Object(function)).is_err());
    assert!(heap.validate(&Value::Object(payload)).is_err());
    heap.run_atexit().unwrap();
}

fn record(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    log(heap, env.unwrap(), call.varargs[0].clone())?;
    Ok(Value::None)
}
fn change_snapshot(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, Value::from("newest"))?;
    let module = heap.import_module("atexit")?.get()?.object().unwrap();
    let first = heap.get_attr(env, "first")?.unwrap();
    invoke(heap, module, "unregister", args(vec![first.clone()]))?;
    invoke(
        heap,
        module,
        "register",
        args(vec![first, Value::from("added")]),
    )?;
    heap.collect()?;
    Ok(Value::None)
}
#[test]
fn reverse_snapshot_survives_unregister_register_and_callback_collection_and_is_cleared_afterward()
{
    Heap::new()
        .native_host_scope(|heap| {
            let module = heap.import_module("atexit")?.get()?.object().unwrap();
            let env = heap.module("exit_fixture")?;
            let log_list = heap.list(vec![])?;
            heap.set_attr(env, "log", Value::Object(log_list))?;
            let first = callback(heap, record, env)?;
            heap.set_attr(env, "first", Value::Object(first))?;
            let newest = callback(heap, change_snapshot, env)?;
            invoke(
                heap,
                module,
                "register",
                args(vec![Value::Object(first), Value::from("oldest")]),
            )?;
            invoke(heap, module, "register", args(vec![Value::Object(newest)]))?;
            heap.run_atexit()?;
            assert_eq!(
                heap.list_items(log_list)?,
                vec![Value::from("newest"), Value::from("oldest")]
            );
            assert_eq!(
                invoke(heap, module, "_ncallbacks", CallArgs::default())?,
                Value::from(0)
            );
            Ok(())
        })
        .unwrap();
}

fn fail(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let expected = heap.get_attr(env, "caller")?.unwrap().object().unwrap();
    assert_eq!(heap.active_exception()?, Some(expected));
    let error = heap.builtin_exception(
        BuiltinType::ValueError,
        vec![Value::from("exit-body")],
        None,
    )?;
    Err(heap.raise(error)?)
}
fn write(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let text = call.varargs[1].clone();
    log(heap, env.unwrap(), text)?;
    heap.collect()?;
    Ok(Value::None)
}
#[test]
fn callback_failures_are_reported_and_do_not_skip_callbacks_or_replace_the_callers_exception() {
    Heap::new().native_host_scope(|heap| {
        let module = heap.import_module("atexit")?.get()?.object().unwrap();
        let env = heap.module("exit_fixture")?;
        let log_list = heap.list(vec![])?;
        heap.set_attr(env, "log", Value::Object(log_list))?;
        let pending = heap.builtin_exception(BuiltinType::KeyError, vec![Value::from("caller")], None)?;
        heap.set_attr(env, "caller", Value::Object(pending))?;
        let _active = heap.enter_exception(pending)?;
        let _raised = heap.raise(pending)?;
        let object = heap.builtin_type(BuiltinType::Object)?;
        let stream_type = heap.type_object(TypeMetadata {name: "Writer".into(), module: "fixture".into(), bases: vec![object]})?;
        heap.set_attr(stream_type, "write", Value::Object(callback(heap, write, env)?))?;
        let stream = heap.instance(stream_type)?;
        let sys = heap.ensure_sys_module()?.get()?.object().unwrap();
        heap.set_attr(sys, "stderr", Value::Object(stream))?;
        let first = callback(heap, record, env)?;
        let failed = callback(heap, fail, env)?;
        invoke(heap, module, "register", args(vec![Value::Object(first), Value::from("survived")]))?;
        invoke(heap, module, "register", args(vec![Value::Object(failed)]))?;
        heap.run_atexit()?;
        assert_eq!(heap.active_exception()?, Some(pending));
        let values = heap.list_items(log_list)?;
        assert_eq!(values.last(), Some(&Value::from("survived")));
        assert!(values.iter().any(|value| matches!(value, Value::Unicode(text) if text.contains("Exception ignored in atexit callback") && text.contains("ValueError: exit-body"))));
        heap.clear_exception(pending)?;
        Ok(())
    }).unwrap();
}
