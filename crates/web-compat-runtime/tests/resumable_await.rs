use pyrustc_web_compat_runtime::*;
fn method(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let env = heap.tuple_items(env.unwrap())?;
    let state = env[0].object().unwrap();
    let Value::Unicode(name) = &env[1] else {
        panic!()
    };
    let log = heap.get_attr(state, "log")?.unwrap().object().unwrap();
    heap.list_append(log, Value::from(name.as_ref()))?;
    if let Some(active) = heap.active_exception()? {
        heap.set_attr(state, "active", Value::Object(active))?;
    }
    let args = heap.tuple(call.varargs.clone())?;
    heap.set_attr(state, "arguments", Value::Object(args))?;
    heap.collect()?;
    match name.as_ref() {
        "__await__" => Ok(heap.get_attr(state, "iterator")?.unwrap()),
        "__next__" => Ok(Value::from(99i64)),
        "send" => {
            let value = call.varargs[1].clone();
            let e =
                heap.builtin_exception(BuiltinType::StopIteration, vec![value.clone()], None)?;
            heap.set_stop_iteration_value(e, value)?;
            Err(heap.raise(e)?)
        }
        "throw" => Err(heap.raise(heap.get_attr(state, "error")?.unwrap().object().unwrap())?),
        "close" => {
            if let Some(Value::Object(e)) = heap.get_attr(state, "close_error")? {
                return Err(heap.raise(e)?);
            }
            Ok(Value::from(7i64))
        }
        _ => panic!(),
    }
}
fn function(heap: &Heap, env: ObjectHandle, name: &str) -> ObjectHandle {
    let env = heap
        .tuple(vec![Value::Object(env), Value::from(name)])
        .unwrap();
    heap.function(NativeFunction {
        code: method,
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
fn fixture(heap: &Heap) -> (ObjectHandle, ObjectHandle, ObjectHandle, ObjectHandle) {
    let state = heap.module("await_driver_fixture").unwrap();
    heap.set_attr(state, "log", Value::Object(heap.list(vec![]).unwrap()))
        .unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "Iterator".into(),
            module: "__main__".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
        })
        .unwrap();
    for name in ["__next__", "send", "throw", "close"] {
        let f = function(heap, state, name);
        heap.set_attr(class, name, Value::Object(f)).unwrap();
    }
    let iterator = heap.instance(class).unwrap();
    heap.set_attr(state, "iterator", Value::Object(iterator))
        .unwrap();
    let await_class = heap
        .type_object(TypeMetadata {
            name: "Awaitable".into(),
            module: "__main__".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
        })
        .unwrap();
    let f = function(heap, state, "__await__");
    heap.set_attr(await_class, "__await__", Value::Object(f))
        .unwrap();
    (state, class, iterator, heap.instance(await_class).unwrap())
}
#[test]
fn await_driver_acquires_once_then_steps_and_sends_without_iter_or_implicit_draining() {
    let heap = Heap::new();
    let (state, _, iterator, awaitable) = fixture(&heap);
    let _a = heap.root(Value::Object(awaitable)).unwrap();
    let actual = get_await_iterator(&heap, Value::Object(awaitable)).unwrap();
    assert_eq!(actual.get().unwrap(), Value::Object(iterator));
    assert_eq!(
        resume_await_iterator(
            &heap,
            &actual.get().unwrap(),
            ResumeInput::Send(Value::None)
        )
        .unwrap(),
        Value::from(99i64)
    );
    let payload = heap.list(vec![Value::from(12i64)]).unwrap();
    let error = resume_await_iterator(
        &heap,
        &actual.get().unwrap(),
        ResumeInput::Send(Value::Object(payload)),
    )
    .err()
    .unwrap();
    let RuntimeError::Raised(e) = error else {
        panic!()
    };
    assert_eq!(
        heap.exception_info(e).unwrap().value,
        Value::Object(payload)
    );
    heap.clear_exception(e).unwrap();
    let payload_root = heap.root(Value::Object(payload)).unwrap();
    let step = resume_await_step(
        &heap,
        &actual.get().unwrap(),
        ResumeInput::Send(payload_root.get().unwrap()),
    )
    .unwrap();
    assert!(matches!(step,AwaitStep::Return(value)if value==Value::Object(payload)));
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
    let logs = heap
        .list_items(
            heap.get_attr(state, "log")
                .unwrap()
                .unwrap()
                .object()
                .unwrap(),
        )
        .unwrap();
    assert_eq!(
        logs,
        vec![
            Value::from("__await__"),
            Value::from("__next__"),
            Value::from("send"),
            Value::from("send")
        ]
    );
}
#[test]
fn await_throw_uses_one_normal_attribute_argument_preserves_context_and_missing_throw_identity() {
    let heap = Heap::new();
    let (state, class, iterator, awaitable) = fixture(&heap);
    let _a = heap.root(Value::Object(awaitable)).unwrap();
    let actual = get_await_iterator(&heap, Value::Object(awaitable)).unwrap();
    let original = heap
        .builtin_exception(BuiltinType::KeyError, vec![], None)
        .unwrap();
    let caller = heap
        .builtin_exception(BuiltinType::ValueError, vec![], None)
        .unwrap();
    let _caller = heap.enter_exception(caller).unwrap();
    let child = heap
        .builtin_exception(BuiltinType::TypeError, vec![Value::from("child")], None)
        .unwrap();
    heap.set_attr(state, "error", Value::Object(child)).unwrap();
    assert_eq!(
        resume_await_iterator(&heap, &actual.get().unwrap(), ResumeInput::Throw(original))
            .err()
            .unwrap(),
        RuntimeError::Raised(child)
    );
    heap.clear_exception(child).unwrap();
    let arguments = heap
        .tuple_items(
            heap.get_attr(state, "arguments")
                .unwrap()
                .unwrap()
                .object()
                .unwrap(),
        )
        .unwrap();
    assert_eq!(
        arguments,
        vec![Value::Object(iterator), Value::Object(original)]
    );
    assert_eq!(
        heap.get_attr(state, "active").unwrap(),
        Some(Value::Object(caller))
    );
    heap.remove_attr(class, "throw").unwrap();
    assert_eq!(
        resume_await_iterator(&heap, &actual.get().unwrap(), ResumeInput::Throw(original))
            .err()
            .unwrap(),
        RuntimeError::Raised(original)
    );
    heap.clear_exception(original).unwrap();
    heap.set_attr(iterator, "send", Value::None).unwrap();
    assert!(
        matches!(resume_await_iterator(&heap,&actual.get().unwrap(),ResumeInput::Send(Value::from(1i64))),Err(RuntimeError::TypeError(message))if message=="'NoneType' object is not callable")
    );
}
#[test]
fn generator_exit_closes_delegate_then_propagates_original_and_keeps_close_stop_value() {
    let heap = Heap::new();
    let (state, class, _, awaitable) = fixture(&heap);
    let _a = heap.root(Value::Object(awaitable)).unwrap();
    let actual = get_await_iterator(&heap, Value::Object(awaitable)).unwrap();
    let original = heap
        .builtin_exception(BuiltinType::GeneratorExit, vec![], None)
        .unwrap();
    let _e = heap.root(Value::Object(original)).unwrap();
    assert_eq!(
        resume_await_iterator(&heap, &actual.get().unwrap(), ResumeInput::Throw(original))
            .err()
            .unwrap(),
        RuntimeError::Raised(original)
    );
    heap.clear_exception(original).unwrap();
    let close_error = heap
        .builtin_exception(
            BuiltinType::StopIteration,
            vec![Value::from("different args")],
            None,
        )
        .unwrap();
    heap.set_stop_iteration_value(close_error, Value::from("actual value"))
        .unwrap();
    heap.set_attr(state, "close_error", Value::Object(close_error))
        .unwrap();
    assert_eq!(
        resume_await_iterator(&heap, &actual.get().unwrap(), ResumeInput::Throw(original))
            .err()
            .unwrap(),
        RuntimeError::Raised(close_error)
    );
    assert_eq!(
        heap.exception_info(close_error).unwrap().value,
        Value::from("actual value")
    );
    heap.clear_exception(close_error).unwrap();
    heap.remove_attr(class, "close").unwrap();
    assert_eq!(
        resume_await_iterator(&heap, &actual.get().unwrap(), ResumeInput::Throw(original))
            .err()
            .unwrap(),
        RuntimeError::Raised(original)
    );
    heap.clear_exception(original).unwrap();
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
}
