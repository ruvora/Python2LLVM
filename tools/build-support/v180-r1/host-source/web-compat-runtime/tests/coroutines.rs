use pyrustc_web_compat_runtime::*;
fn metadata() -> NativeCodeMetadata {
    let mut code =
        NativeCodeMetadata::new("native_coroutines.py", "body", "factory.<locals>.body", 10);
    code.native_key = "coroutine_fixture/body".into();
    code.flags = 131;
    code.argcount = 1;
    code.varnames = vec!["value".into()];
    code
}
fn coroutine(heap: &Heap, body: CoroutineBody, value: Value) -> ObjectHandle {
    let globals = heap.module("coroutine_fixture").unwrap();
    let log = heap.list(vec![]).unwrap();
    heap.set_attr(globals, "log", Value::Object(log)).unwrap();
    let locals = heap.locals_storage(vec!["value".into()]).unwrap();
    heap.locals_set(locals, Value::from("value"), value)
        .unwrap();
    heap.coroutine_new(body, metadata(), globals, locals, 100)
        .unwrap()
}
fn body(heap: &mut Heap, coroutine: ObjectHandle) -> RuntimeResult<Value> {
    let info = heap.coroutine_info(coroutine)?;
    assert_eq!(info.state, CoroutineState::Running);
    let frame = info.frame.unwrap();
    assert_eq!(heap.get_frame(0)?.get()?, Value::Object(frame));
    assert!(heap.frame_info(frame)?.active);
    heap.set_frame_line(12, 120)?;
    let log = heap
        .get_attr(info.globals.unwrap(), "log")?
        .unwrap()
        .object()
        .unwrap();
    heap.list_append(log, Value::from("body"))?;
    heap.collect()?;
    heap.locals_get(info.locals.unwrap(), &Value::from("value"))?
        .ok_or(RuntimeError::ValueError("missing argument".into()))
}
fn stop(heap: &Heap, error: RuntimeError) -> (ObjectHandle, Value) {
    let RuntimeError::Raised(error) = error else {
        panic!("{error:?}")
    };
    assert!(
        heap.exception_matches(
            error,
            heap.builtin_type(BuiltinType::StopIteration).unwrap()
        )
        .unwrap()
    );
    (error, heap.exception_info(error).unwrap().value)
}
#[test]
fn coroutine_creation_is_lazy_and_completion_preserves_return_identity_and_detached_frame() {
    let heap = Heap::new();
    let value = heap.list(vec![Value::from("result")]).unwrap();
    let c = coroutine(&heap, body, Value::Object(value));
    let _c = heap.root(Value::Object(c)).unwrap();
    let info = heap.coroutine_info(c).unwrap();
    let frame = info.frame.unwrap();
    let _frame = heap.root(Value::Object(frame)).unwrap();
    let log = heap
        .get_attr(info.globals.unwrap(), "log")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    let _log = heap.root(Value::Object(log)).unwrap();
    heap.collect().unwrap();
    assert!(heap.list_items(log).unwrap().is_empty());
    assert_eq!(info.state, CoroutineState::Created);
    assert_eq!(heap.frame_info(frame).unwrap().back, None);
    assert!(!heap.frame_info(frame).unwrap().active);
    assert_eq!(
        heap.type_of(&Value::Object(c)).unwrap(),
        heap.builtin_type(BuiltinType::Coroutine).unwrap()
    );
    assert_eq!(info.code, heap.native_code(metadata()).unwrap());
    assert!(
        matches!(heap.coroutine_send(c,Value::from(7i64)),Err(RuntimeError::TypeError(message))if message=="can't send non-None value to a just-started coroutine")
    );
    assert_eq!(
        heap.coroutine_info(c).unwrap().state,
        CoroutineState::Created
    );
    let (error, returned) = stop(&heap, heap.coroutine_send(c, Value::None).err().unwrap());
    assert_eq!(returned, Value::Object(value));
    assert_eq!(
        heap.exception_info(error).unwrap().arguments,
        vec![Value::Object(value)]
    );
    assert_eq!(heap.list_items(log).unwrap(), vec![Value::from("body")]);
    heap.collect().unwrap();
    assert_eq!(heap.list_items(value).unwrap(), vec![Value::from("result")]);
    assert_eq!(heap.frame_info(frame).unwrap().lineno, 12);
    assert_eq!(heap.frame_info(frame).unwrap().back, None);
    assert!(!heap.frame_info(frame).unwrap().active);
    let info = heap.coroutine_info(c).unwrap();
    assert_eq!(info.state, CoroutineState::Closed);
    assert!(info.frame.is_none() && info.locals.is_none() && info.globals.is_none());
    heap.clear_exception(error).unwrap();
    for value in [Value::None, Value::from(1i64)] {
        assert!(
            matches!(heap.coroutine_send(c,value),Err(RuntimeError::RuntimeError(message))if message=="cannot reuse already awaited coroutine")
        );
    }
    assert_eq!(heap.coroutine_close(c).unwrap(), Value::None);
}
#[test]
fn coroutine_wrapper_has_distinct_native_identity_keeps_owner_alive_and_delegates_once() {
    let mut heap = Heap::new();
    let c = coroutine(&heap, body, Value::None);
    let a = heap.coroutine_await(c).unwrap();
    let b = heap.coroutine_await(c).unwrap();
    assert_ne!(a.get().unwrap(), b.get().unwrap());
    assert_eq!(
        heap.kind(a.get().unwrap().object().unwrap()).unwrap(),
        ObjectKind::CoroutineWrapper
    );
    assert_eq!(
        heap.type_metadata(heap.type_of(&a.get().unwrap()).unwrap())
            .unwrap()
            .name,
        "coroutine_wrapper"
    );
    assert_eq!(
        get_iterator(&heap, a.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        a.get().unwrap()
    );
    assert!(
        matches!(get_iterator(&heap,Value::Object(c)),Err(RuntimeError::TypeError(message))if message=="'coroutine' object is not iterable")
    );
    assert!(
        matches!(next_value(&heap,&Value::Object(c)),Err(RuntimeError::TypeError(message))if message=="'coroutine' object is not an iterator")
    );
    heap.collect().unwrap();
    assert_eq!(heap.kind(c).unwrap(), ObjectKind::Coroutine);
    let (error, value) = stop(&heap, next_value(&heap, &a.get().unwrap()).err().unwrap());
    assert_eq!(value, Value::None);
    assert!(heap.exception_info(error).unwrap().arguments.is_empty());
    heap.clear_exception(error).unwrap();
    assert!(matches!(
        next_value(&heap, &b.get().unwrap()),
        Err(RuntimeError::RuntimeError(_))
    ));
    let c = coroutine(&heap, body, Value::from(9i64));
    let wrapper = heap.coroutine_await(c).unwrap();
    let method = heap.get_attribute(wrapper.get().unwrap(), "close").unwrap();
    assert_eq!(
        heap.call(method.get().unwrap().object().unwrap(), CallArgs::default())
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
    assert!(heap.coroutine_info(c).unwrap().frame.is_none());
    assert!(matches!(
        heap.coroutine_send(c, Value::None),
        Err(RuntimeError::RuntimeError(_))
    ));
    let class = heap.builtin_type(BuiltinType::Coroutine).unwrap();
    assert!(matches!(
        heap.instance(class),
        Err(RuntimeError::TypeError(_))
    ));
    assert!(matches!(
        heap.type_object(TypeMetadata {
            name: "Fake".into(),
            module: "__main__".into(),
            bases: vec![class]
        }),
        Err(RuntimeError::TypeError(_))
    ));
}
fn fails(heap: &mut Heap, coroutine: ObjectHandle) -> RuntimeResult<Value> {
    let info = heap.coroutine_info(coroutine)?;
    heap.set_frame_line(13, 130)?;
    let error = heap
        .get_attr(info.globals.unwrap(), "error")?
        .unwrap()
        .object()
        .unwrap();
    Err(heap.raise(error)?)
}
#[test]
fn coroutine_body_errors_and_created_throw_have_exact_identity_pep479_and_traceback_behavior() {
    let heap = Heap::new();
    for kind in [BuiltinType::ValueError, BuiltinType::StopIteration] {
        let c = coroutine(&heap, fails, Value::None);
        let _c = heap.root(Value::Object(c)).unwrap();
        let info = heap.coroutine_info(c).unwrap();
        let frame = info.frame.unwrap();
        let original = heap
            .builtin_exception(kind, vec![Value::from("identity")], None)
            .unwrap();
        let _original = heap.root(Value::Object(original)).unwrap();
        heap.set_attr(info.globals.unwrap(), "error", Value::Object(original))
            .unwrap();
        let RuntimeError::Raised(error) = heap.coroutine_send(c, Value::None).err().unwrap() else {
            panic!()
        };
        let actual = heap.exception_info(error).unwrap();
        if kind == BuiltinType::StopIteration {
            assert!(
                heap.exception_matches(
                    error,
                    heap.builtin_type(BuiltinType::RuntimeError).unwrap()
                )
                .unwrap()
            );
            assert_eq!(actual.cause, Some(original));
            assert_eq!(actual.context, Some(original));
            assert!(actual.suppress_context);
            assert!(actual.traceback.is_none());
            assert_eq!(
                actual.arguments,
                vec![Value::from("coroutine raised StopIteration")]
            );
        } else {
            assert_eq!(error, original);
        }
        let tb = heap
            .traceback_info(heap.exception_info(original).unwrap().traceback.unwrap())
            .unwrap();
        assert_eq!(tb.frame, frame);
        assert_eq!(tb.lineno, 13);
        assert!(tb.next.is_none());
        heap.clear_exception(error).unwrap();
        assert_eq!(
            heap.coroutine_info(c).unwrap().state,
            CoroutineState::Closed
        );
    }
    let c = coroutine(&heap, body, Value::None);
    let _c = heap.root(Value::Object(c)).unwrap();
    let original = heap
        .builtin_exception(
            BuiltinType::StopIteration,
            vec![Value::from("injected")],
            None,
        )
        .unwrap();
    assert_eq!(
        heap.coroutine_throw(c, Value::Object(original))
            .err()
            .unwrap(),
        RuntimeError::Raised(original)
    );
    assert!(heap.exception_info(original).unwrap().cause.is_none());
    assert_eq!(
        heap.coroutine_info(c).unwrap().state,
        CoroutineState::Closed
    );
    heap.clear_exception(original).unwrap();
    assert!(
        matches!(heap.coroutine_throw(c,Value::from(1i64)),Err(RuntimeError::TypeError(message))if message=="exceptions must be classes or instances deriving from BaseException, not int")
    );
    assert!(
        matches!(heap.coroutine_throw(c,Value::Object(heap.builtin_type(BuiltinType::ValueError).unwrap())),Err(RuntimeError::RuntimeError(message))if message=="cannot reuse already awaited coroutine")
    );
}
fn reentrant(heap: &mut Heap, c: ObjectHandle) -> RuntimeResult<Value> {
    assert!(matches!(
        heap.coroutine_send(c, Value::None),
        Err(RuntimeError::ValueError(_))
    ));
    assert!(matches!(
        heap.coroutine_close(c),
        Err(RuntimeError::ValueError(_))
    ));
    assert!(matches!(
        heap.coroutine_throw(c, Value::from(1i64)),
        Err(RuntimeError::TypeError(_))
    ));
    let exception = heap.builtin_exception(BuiltinType::ValueError, vec![], None)?;
    assert!(matches!(
        heap.coroutine_throw(c, Value::Object(exception)),
        Err(RuntimeError::ValueError(_))
    ));
    let frame = heap.frame_info(heap.coroutine_info(c)?.frame.unwrap())?;
    assert_eq!(
        frame.back,
        Some(heap.get_frame(1)?.get()?.object().unwrap())
    );
    body(heap, c)
}
fn drive(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let globals = env.unwrap();
    let locals = heap.locals_storage(vec![])?;
    let mut metadata = NativeCodeMetadata::new("native_coroutines.py", "caller", "caller", 1);
    metadata.flags = 3;
    heap.set_frame_code(
        metadata,
        2,
        20,
        Value::Object(globals),
        Value::Object(locals),
    )?;
    let c = coroutine(heap, reentrant, Value::from(9i64));
    let _c = heap.root(Value::Object(c))?;
    let (error, value) = stop(heap, heap.coroutine_send(c, Value::None).err().unwrap());
    heap.clear_exception(error)?;
    Ok(value)
}
#[test]
fn coroutine_reentry_checks_and_real_caller_frame_are_preserved() {
    let mut heap = Heap::new();
    let module = heap.module("caller").unwrap();
    let f = heap
        .function(NativeFunction {
            code: drive,
            environment: Some(module),
            metadata: FunctionMetadata::default(),
        })
        .unwrap();
    assert_eq!(
        heap.call(f, CallArgs::default()).unwrap().get().unwrap(),
        Value::from(9i64)
    );
    assert_eq!(heap.collect().unwrap().frames, 0);
}
fn builtin_body(heap: &mut Heap, c: ObjectHandle) -> RuntimeResult<Value> {
    let info = heap.coroutine_info(c)?;
    heap.load_global(info.globals.unwrap(), "sentinel")
}
fn factory(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let globals = env.unwrap();
    let locals = heap.locals_storage(vec!["value".into()])?;
    Ok(Value::Object(heap.coroutine_new(
        builtin_body,
        metadata(),
        globals,
        locals,
        100,
    )?))
}
#[test]
fn coroutine_captures_actual_builtins_mapping_before_later_reassignment_and_observes_mapping_mutation()
 {
    let mut heap = Heap::new();
    let module = heap.module("factory").unwrap();
    let original = heap.dict().unwrap();
    heap.dict_set(original, Value::from("sentinel"), Value::from("original"))
        .unwrap();
    heap.set_attr(module, "__builtins__", Value::Object(original))
        .unwrap();
    let f = heap
        .function(NativeFunction {
            code: factory,
            environment: Some(module),
            metadata: FunctionMetadata::default(),
        })
        .unwrap();
    let result = heap.call(f, CallArgs::default()).unwrap();
    let c = result.get().unwrap().object().unwrap();
    let replacement = heap.dict().unwrap();
    heap.dict_set(
        replacement,
        Value::from("sentinel"),
        Value::from("replacement"),
    )
    .unwrap();
    heap.set_attr(module, "__builtins__", Value::Object(replacement))
        .unwrap();
    heap.dict_set(original, Value::from("sentinel"), Value::from("mutated"))
        .unwrap();
    heap.collect().unwrap();
    let (error, value) = stop(&heap, heap.coroutine_send(c, Value::None).err().unwrap());
    assert_eq!(value, Value::from("mutated"));
    heap.clear_exception(error).unwrap();
}
#[test]
fn coroutine_gc_cycles_internal_errors_and_panic_do_not_leak_frames_or_execute_unawaited_body() {
    let heap = Heap::new();
    let c = coroutine(&heap, body, Value::None);
    let info = heap.coroutine_info(c).unwrap();
    let wrapper = heap.coroutine_await(c).unwrap();
    heap.locals_set(
        info.locals.unwrap(),
        Value::from("cycle"),
        wrapper.get().unwrap(),
    )
    .unwrap();
    drop(wrapper);
    heap.collect().unwrap();
    assert!(matches!(heap.kind(c), Err(RuntimeError::StaleHandle(_))));
    fn unsupported(_: &mut Heap, _: ObjectHandle) -> RuntimeResult<Value> {
        Err(RuntimeError::Unsupported("test capability failure"))
    }
    let c = coroutine(&heap, unsupported, Value::None);
    let _c = heap.root(Value::Object(c)).unwrap();
    assert!(matches!(
        heap.coroutine_send(c, Value::None),
        Err(RuntimeError::Unsupported("test capability failure"))
    ));
    assert_eq!(
        heap.coroutine_info(c).unwrap().state,
        CoroutineState::Closed
    );
    assert_eq!(heap.collect().unwrap().frames, 0);
    fn panics(_: &mut Heap, _: ObjectHandle) -> RuntimeResult<Value> {
        panic!("native coroutine panic")
    }
    let c = coroutine(&heap, panics, Value::None);
    let _c = heap.root(Value::Object(c)).unwrap();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || heap.coroutine_send(c, Value::None)
        ))
        .is_err()
    );
    assert_eq!(
        heap.coroutine_info(c).unwrap().state,
        CoroutineState::Closed
    );
    assert_eq!(heap.collect().unwrap().frames, 0);
}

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
fn await_method(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    heap.list_append(
        heap.get_attr(env, "log")?.unwrap().object().unwrap(),
        Value::from("await"),
    )?;
    heap.collect()?;
    heap.get_attr(env, "iterator")?
        .ok_or(RuntimeError::ValueError("missing iterator".into()))
}
fn forbidden_iter(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    panic!("GET_AWAITABLE must not call __iter__")
}
fn await_next(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    heap.list_append(
        heap.get_attr(env, "log")?.unwrap().object().unwrap(),
        Value::from("next"),
    )?;
    heap.collect()?;
    if let Some(Value::Object(error)) = heap.get_attr(env, "error")? {
        return Err(heap.raise(error)?);
    }
    if heap.get_attr(env, "yield")? == Some(Value::Bool(true)) {
        return Ok(Value::from(99i64));
    }
    let value = heap.get_attr(env, "value")?.unwrap_or(Value::None);
    let exception = heap.builtin_exception(
        BuiltinType::StopIteration,
        vec![Value::from("args differ from .value")],
        None,
    )?;
    heap.set_stop_iteration_value(exception, value)?;
    Err(heap.raise(exception)?)
}
fn awaitable(
    heap: &Heap,
    value: Value,
    yielded: bool,
) -> (ObjectHandle, ObjectHandle, ObjectHandle) {
    let env = heap.module("await_fixture").unwrap();
    let log = heap.list(vec![]).unwrap();
    heap.set_attr(env, "log", Value::Object(log)).unwrap();
    heap.set_attr(env, "value", value).unwrap();
    heap.set_attr(env, "yield", Value::Bool(yielded)).unwrap();
    let object = heap.builtin_type(BuiltinType::Object).unwrap();
    let iter_class = heap
        .type_object(TypeMetadata {
            name: "AwaitIterator".into(),
            module: "__main__".into(),
            bases: vec![object],
        })
        .unwrap();
    for (name, code) in [
        ("__iter__", forbidden_iter as NativeCode),
        ("__next__", await_next),
    ] {
        let f = native(heap, code, env);
        heap.set_attr(iter_class, name, Value::Object(f)).unwrap();
    }
    let iterator = heap.instance(iter_class).unwrap();
    heap.set_attr(env, "iterator", Value::Object(iterator))
        .unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "Awaitable".into(),
            module: "__main__".into(),
            bases: vec![object],
        })
        .unwrap();
    let f = native(heap, await_method, env);
    heap.set_attr(class, "__await__", Value::Object(f)).unwrap();
    (env, heap.instance(class).unwrap(), log)
}
#[test]
fn immediate_await_uses_class_protocol_without_iter_and_returns_stop_value_identity_under_gc() {
    let heap = Heap::new();
    let value = heap.list(vec![Value::from("result")]).unwrap();
    let (env, awaitable, log) = awaitable(&heap, Value::Object(value), false);
    let _awaitable = heap.root(Value::Object(awaitable)).unwrap();
    assert_eq!(
        await_no_suspend(&heap, Value::Object(awaitable)).unwrap(),
        Value::Object(value)
    );
    assert_eq!(
        heap.list_items(log).unwrap(),
        vec![Value::from("await"), Value::from("next")]
    );
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
    heap.collect().unwrap();
    assert_eq!(heap.list_items(value).unwrap(), vec![Value::from("result")]);
    let original = heap
        .builtin_exception(BuiltinType::IndexError, vec![Value::from("identity")], None)
        .unwrap();
    heap.set_attr(env, "error", Value::Object(original))
        .unwrap();
    assert_eq!(
        await_no_suspend(&heap, Value::Object(awaitable)).unwrap_err(),
        RuntimeError::Raised(original)
    );
    heap.clear_exception(original).unwrap();
}
#[test]
fn immediate_await_rejects_first_yield_without_running_another_step_or_faking_completion() {
    let heap = Heap::new();
    let (_, awaitable, log) = awaitable(&heap, Value::from(1i64), true);
    let _awaitable = heap.root(Value::Object(awaitable)).unwrap();
    assert!(matches!(
        await_no_suspend(&heap, Value::Object(awaitable)),
        Err(RuntimeError::Unsupported(
            "native await suspended; scheduler/CPS support is not implemented"
        ))
    ));
    assert_eq!(
        heap.list_items(log).unwrap(),
        vec![Value::from("await"), Value::from("next")]
    );
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
}
#[test]
fn immediate_await_validates_actual_awaitable_and_returned_iterator_types() {
    let heap = Heap::new();
    let (env, awaitable, _) = awaitable(&heap, Value::None, false);
    let _awaitable = heap.root(Value::Object(awaitable)).unwrap();
    for value in [
        Value::None,
        Value::from(1i64),
        Value::Object(heap.list(vec![]).unwrap()),
    ] {
        assert!(matches!(
            await_no_suspend(&heap, value),
            Err(RuntimeError::TypeError(_))
        ));
    }
    heap.set_attr(env, "iterator", Value::from(1i64)).unwrap();
    assert!(
        matches!(await_no_suspend(&heap,Value::Object(awaitable)),Err(RuntimeError::TypeError(message))if message=="__await__() returned non-iterator of type 'int'")
    );
    let c = coroutine(&heap, body, Value::None);
    let _c = heap.root(Value::Object(c)).unwrap();
    heap.set_attr(env, "iterator", Value::Object(c)).unwrap();
    assert!(
        matches!(await_no_suspend(&heap,Value::Object(awaitable)),Err(RuntimeError::TypeError(message))if message=="__await__() returned a coroutine")
    );
    let wrapper = heap.coroutine_await(c).unwrap();
    assert!(
        matches!(await_no_suspend(&heap,wrapper.get().unwrap()),Err(RuntimeError::TypeError(message))if message=="'coroutine_wrapper' object can't be awaited")
    );
    heap.set_attr(env, "iterator", wrapper.get().unwrap())
        .unwrap();
    assert_eq!(
        await_no_suspend(&heap, Value::Object(awaitable)).unwrap(),
        Value::None
    );
}
fn child_body(heap: &mut Heap, child: ObjectHandle) -> RuntimeResult<Value> {
    let child = heap.coroutine_info(child)?;
    let frame = heap.frame_info(child.frame.unwrap())?;
    assert_eq!(
        frame.back,
        Some(heap.get_frame(1)?.get()?.object().unwrap())
    );
    assert_eq!(
        heap.code_info(heap.frame_info(frame.back.unwrap())?.code)?
            .name,
        "body"
    );
    heap.collect()?;
    heap.locals_get(child.locals.unwrap(), &Value::from("value"))?
        .ok_or(RuntimeError::ValueError("missing value".into()))
}
fn composed_body(heap: &mut Heap, parent: ObjectHandle) -> RuntimeResult<Value> {
    let info = heap.coroutine_info(parent)?;
    let value = heap
        .locals_get(info.locals.unwrap(), &Value::from("value"))?
        .unwrap();
    let child = coroutine(heap, child_body, value);
    let value = await_no_suspend(heap, Value::Object(child))?;
    assert_eq!(heap.coroutine_info(child)?.state, CoroutineState::Closed);
    Ok(value)
}
#[test]
fn immediate_native_coroutine_composition_keeps_real_parent_child_frames_and_return_alias() {
    let heap = Heap::new();
    let value = heap.list(vec![Value::from(7i64)]).unwrap();
    let parent = coroutine(&heap, composed_body, Value::Object(value));
    let _parent = heap.root(Value::Object(parent)).unwrap();
    let returned = await_no_suspend(&heap, Value::Object(parent)).unwrap();
    let _returned = heap.root(returned.clone()).unwrap();
    assert_eq!(returned, Value::Object(value));
    heap.collect().unwrap();
    assert_eq!(heap.list_items(value).unwrap(), vec![Value::from(7i64)]);
    assert_eq!(heap.collect().unwrap().frames, 0);
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
}

fn error_json(heap: &Heap, error: RuntimeError) -> serde_json::Value {
    use serde_json::json;
    let error = heap.prepare_error(error).unwrap();
    let RuntimeError::Raised(error) = error else {
        panic!("{error:?}")
    };
    let info = heap.exception_info(error).unwrap();
    let result =
        json!({"class":info.type_name,"message":string_value(heap,&Value::Object(error)).unwrap()});
    heap.clear_exception(error).unwrap();
    result
}
pub fn observations() -> serde_json::Value {
    use serde_json::json;
    let mut heap = Heap::new();
    let mut rows = serde_json::Map::new();
    let c = coroutine(&heap, body, Value::from(7i64));
    let _c = heap.root(Value::Object(c)).unwrap();
    let info = heap.coroutine_info(c).unwrap();
    let frame = info.frame.unwrap();
    let _frame = heap.root(Value::Object(frame)).unwrap();
    rows.insert(
        "created".into(),
        json!([
            info.state == CoroutineState::Created,
            info.name == "body",
            info.qualname == "factory.<locals>.body",
            heap.code_info(info.code).unwrap().flags & 128 != 0,
            heap.frame_info(frame).unwrap().back.is_none(),
            heap.frame_info(frame).unwrap().code == info.code
        ]),
    );
    let error = heap.coroutine_send(c, Value::from(1i64)).err().unwrap();
    rows.insert("initial_send".into(), error_json(&heap, error));
    let a = heap.coroutine_await(c).unwrap();
    let b = heap.coroutine_await(c).unwrap();
    rows.insert(
        "await_wrapper".into(),
        json!([
            heap.type_metadata(heap.type_of(&a.get().unwrap()).unwrap())
                .unwrap()
                .name
                == "coroutine_wrapper",
            a.get().unwrap() != b.get().unwrap(),
            get_iterator(&heap, a.get().unwrap())
                .unwrap()
                .get()
                .unwrap()
                == a.get().unwrap()
        ]),
    );
    let (error, value) = stop(&heap, next_value(&heap, &a.get().unwrap()).err().unwrap());
    rows.insert(
        "first_result".into(),
        json!([
            value == Value::from(7i64),
            heap.exception_info(error).unwrap().arguments == vec![Value::from(7i64)]
        ]),
    );
    heap.clear_exception(error).unwrap();
    rows.insert(
        "frame_closed".into(),
        json!([
            heap.coroutine_info(c).unwrap().frame.is_none(),
            !heap.frame_info(frame).unwrap().active,
            heap.frame_info(frame).unwrap().back.is_none()
        ]),
    );
    let mut reuse = Vec::new();
    for value in [Value::None, Value::from(1i64)] {
        let error = heap.coroutine_send(c, value).err().unwrap();
        reuse.push(error_json(&heap, error));
    }
    for wrapper in [a.get().unwrap(), b.get().unwrap()] {
        let error = next_value(&heap, &wrapper).err().unwrap();
        reuse.push(error_json(&heap, error));
    }
    rows.insert("reuse".into(), json!(reuse));
    let c = coroutine(&heap, body, Value::None);
    let _c = heap.root(Value::Object(c)).unwrap();
    let mut methods = Vec::new();
    for (name, arguments) in [
        ("send", vec![]),
        (
            "send",
            vec![
                Argument::Positional(Value::None),
                Argument::Positional(Value::None),
            ],
        ),
        ("close", vec![Argument::Positional(Value::None)]),
        ("throw", vec![]),
        ("send", vec![Argument::Keyword("x".into(), Value::None)]),
        ("__await__", vec![Argument::Positional(Value::None)]),
    ] {
        let method = heap.get_attribute(Value::Object(c), name).unwrap();
        let error = heap
            .call(
                method.get().unwrap().object().unwrap(),
                CallArgs { arguments },
            )
            .err()
            .unwrap();
        methods.push(error_json(&heap, error));
    }
    rows.insert("method_errors".into(), json!(methods));
    let mut setters = Vec::new();
    for name in [
        "cr_frame",
        "cr_running",
        "__name__",
        "__qualname__",
        "__class__",
        "absent",
    ] {
        let error = heap
            .set_attribute(Value::Object(c), name, Value::from(42i64))
            .unwrap_err();
        setters.push(error_json(&heap, error));
    }
    rows.insert("attribute_errors".into(), json!(setters));
    heap.coroutine_close(c).unwrap();
    let mut throws = Vec::new();
    for kind in [BuiltinType::ValueError, BuiltinType::StopIteration] {
        let c = coroutine(&heap, body, Value::None);
        let _c = heap.root(Value::Object(c)).unwrap();
        let original = heap
            .builtin_exception(kind, vec![Value::from("injected")], None)
            .unwrap();
        let error = heap
            .coroutine_throw(c, Value::Object(original))
            .err()
            .unwrap();
        throws.push(error_json(&heap, error));
        assert_eq!(
            heap.coroutine_info(c).unwrap().state,
            CoroutineState::Closed
        );
    }
    rows.insert("created_throw".into(), json!(throws));
    let error = heap.coroutine_throw(c, Value::from(1i64)).err().unwrap();
    rows.insert("closed_invalid_throw".into(), error_json(&heap, error));
    let mut errors = Vec::new();
    for kind in [BuiltinType::ValueError, BuiltinType::StopIteration] {
        let c = coroutine(&heap, fails, Value::None);
        let _c = heap.root(Value::Object(c)).unwrap();
        let original = heap
            .builtin_exception(kind, vec![Value::from("body failure")], None)
            .unwrap();
        heap.set_attr(
            heap.coroutine_info(c).unwrap().globals.unwrap(),
            "error",
            Value::Object(original),
        )
        .unwrap();
        let RuntimeError::Raised(error) = heap.coroutine_send(c, Value::None).err().unwrap() else {
            panic!()
        };
        let info = heap.exception_info(error).unwrap();
        errors.push(json!({"class":info.type_name,"same":error==original,"cause":info.cause==Some(original),"context":info.context==Some(original),"suppressed":info.suppress_context,"message":string_value(&heap,&Value::Object(error)).unwrap()}));
        heap.clear_exception(error).unwrap();
    }
    rows.insert("body_errors".into(), json!(errors));
    let (env, custom, log) = awaitable(&heap, Value::from(8i64), false);
    let _custom = heap.root(Value::Object(custom)).unwrap();
    let returned = await_no_suspend(&heap, Value::Object(custom)).unwrap();
    rows.insert(
        "custom_await".into(),
        json!([
            returned == Value::from(8i64),
            heap.list_items(log).unwrap() == vec![Value::from("await"), Value::from("next")]
        ]),
    );
    heap.set_attr(env, "iterator", Value::from(1i64)).unwrap();
    let error = await_no_suspend(&heap, Value::Object(custom)).unwrap_err();
    rows.insert("bad_await_result".into(), error_json(&heap, error));
    let error = await_no_suspend(&heap, Value::from(1i64)).unwrap_err();
    rows.insert("bad_await_input".into(), error_json(&heap, error));
    let (_, custom, log) = awaitable(&heap, Value::None, true);
    let _custom = heap.root(Value::Object(custom)).unwrap();
    let outcome = await_no_suspend(&heap, Value::Object(custom));
    rows.insert("suspension_boundary".into(),json!({"unsupported":matches!(outcome,Err(RuntimeError::Unsupported(_))),"next_calls":heap.list_items(log).unwrap().iter().filter(|value|**value==Value::from("next")).count()}));
    serde_json::Value::Object(rows)
}
