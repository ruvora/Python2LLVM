use pyrustc_web_compat_runtime::*;
fn generator(heap: &Heap, body: NativeResume, temps: usize) -> ObjectHandle {
    let globals = heap.module("async_generator_fixture").unwrap();
    let locals = heap.locals_storage(vec![]).unwrap();
    let mut code = NativeCodeMetadata::new("async_generator_fixture.py", "body", "body", 1);
    code.flags = 515;
    heap.async_generator_new(body, code, globals, locals, 0, temps)
        .unwrap()
}
fn sequence(heap: &mut Heap, g: ObjectHandle, input: ResumeInput) -> RuntimeResult<ResumeOutcome> {
    match heap.resumable_pc(g)? {
        0 => {
            heap.resumable_set_pc(g, 1)?;
            Ok(ResumeOutcome::AsyncYield(Value::from(1i64)))
        }
        1 => {
            let value = resume_input_value(heap, input)?;
            heap.resumable_set_pc(g, 2)?;
            Ok(ResumeOutcome::AsyncYield(value))
        }
        _ => {
            resume_input_value(heap, input)?;
            Ok(ResumeOutcome::Return(Value::None))
        }
    }
}
fn completion(heap: &Heap, result: RuntimeResult<RootGuard>, kind: BuiltinType) -> Value {
    let RuntimeError::Raised(e) = result.err().expect("expected completion") else {
        panic!()
    };
    assert!(
        heap.exception_matches(e, heap.builtin_type(kind).unwrap())
            .unwrap()
    );
    let value = heap.exception_info(e).unwrap().value;
    heap.clear_exception(e).unwrap();
    value
}
#[test]
fn async_generator_and_asend_are_actual_distinct_objects_with_lazy_exchange_and_frame_identity() {
    let heap = Heap::new();
    let g = generator(&heap, sequence, 0);
    let _g = heap.root(Value::Object(g)).unwrap();
    let frame = heap.async_generator_info(g).unwrap().frame.unwrap();
    let _frame = heap.root(Value::Object(frame)).unwrap();
    let op = heap.async_generator_anext(g).unwrap();
    let h = op.get().unwrap().object().unwrap();
    assert_eq!(heap.kind(g).unwrap(), ObjectKind::AsyncGenerator);
    assert_eq!(heap.kind(h).unwrap(), ObjectKind::AsyncGeneratorASend);
    assert_eq!(
        heap.type_of(&Value::Object(h)).unwrap(),
        heap.builtin_type(BuiltinType::AsyncGeneratorASend).unwrap()
    );
    assert_eq!(heap.resumable_pc(g).unwrap(), 0);
    assert_eq!(
        get_iterator(&heap, op.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        op.get().unwrap()
    );
    assert_eq!(
        get_await_iterator(&heap, op.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        op.get().unwrap()
    );
    assert_eq!(
        completion(
            &heap,
            heap.async_generator_operation_send(h, Value::None),
            BuiltinType::StopIteration
        ),
        Value::from(1i64)
    );
    assert_eq!(heap.async_generator_info(g).unwrap().frame, Some(frame));
    assert!(heap.frame_info(frame).unwrap().back.is_none());
    assert!(!heap.async_generator_info(g).unwrap().running_async);
    assert!(
        matches!(heap.async_generator_operation_send(h,Value::None),Err(RuntimeError::RuntimeError(message))if message=="cannot reuse already awaited __anext__()/asend()")
    );
    let payload = heap.list(vec![Value::from(7i64)]).unwrap();
    let op = heap
        .async_generator_asend(g, Value::Object(payload))
        .unwrap();
    let h = op.get().unwrap().object().unwrap();
    assert_eq!(
        completion(
            &heap,
            heap.async_generator_operation_send(h, Value::None),
            BuiltinType::StopIteration
        ),
        Value::Object(payload)
    );
    let op = heap.async_generator_anext(g).unwrap();
    assert_eq!(
        completion(
            &heap,
            heap.async_generator_operation_send(op.get().unwrap().object().unwrap(), Value::None),
            BuiltinType::StopAsyncIteration
        ),
        Value::None
    );
    assert!(heap.async_generator_info(g).unwrap().frame.is_none());
}
fn scheduled(heap: &mut Heap, g: ObjectHandle, input: ResumeInput) -> RuntimeResult<ResumeOutcome> {
    match heap.resumable_pc(g)? {
        0 => {
            let values = heap.list(vec![Value::from(99i64)])?;
            let iterator = get_iterator(heap, Value::Object(values))?;
            heap.resumable_set_awaiting(g, Some(iterator.get()?))?;
            heap.resumable_set_pc(g, 1)?;
            Ok(ResumeOutcome::AwaitYield(
                iterator_next(heap, &iterator.get()?)?.unwrap().get()?,
            ))
        }
        1 => {
            let value = resume_input_value(heap, input)?;
            heap.resumable_set_awaiting(g, None)?;
            heap.resumable_set_pc(g, 2)?;
            Ok(ResumeOutcome::AsyncYield(value))
        }
        _ => {
            resume_input_value(heap, input)?;
            Ok(ResumeOutcome::Return(Value::None))
        }
    }
}
#[test]
fn pending_await_keeps_async_running_operation_exclusive_and_actual_awaiter_traced() {
    let heap = Heap::new();
    let g = generator(&heap, scheduled, 0);
    let _g = heap.root(Value::Object(g)).unwrap();
    let op = heap.async_generator_anext(g).unwrap();
    let h = op.get().unwrap().object().unwrap();
    assert_eq!(
        heap.async_generator_operation_send(h, Value::None)
            .unwrap()
            .get()
            .unwrap(),
        Value::from(99i64)
    );
    assert!(heap.async_generator_info(g).unwrap().running_async);
    assert_eq!(
        heap.async_generator_info(g).unwrap().state,
        AsyncGeneratorState::Suspended
    );
    let awaiting = heap
        .clone()
        .get_attribute(Value::Object(g), "ag_await")
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(
        heap.kind(awaiting.object().unwrap()).unwrap(),
        ObjectKind::Iterator
    );
    heap.collect().unwrap();
    let other = heap.async_generator_anext(g).unwrap();
    assert!(
        matches!(heap.async_generator_operation_send(other.get().unwrap().object().unwrap(),Value::None),Err(RuntimeError::RuntimeError(message))if message=="anext(): asynchronous generator is already running")
    );
    assert!(heap.async_generator_info(g).unwrap().running_async);
    assert_eq!(
        completion(
            &heap,
            heap.async_generator_operation_send(h, Value::from(8i64)),
            BuiltinType::StopIteration
        ),
        Value::from(8i64)
    );
    assert!(!heap.async_generator_info(g).unwrap().running_async);
    let close = heap.async_generator_aclose(g).unwrap();
    completion(
        &heap,
        heap.async_generator_operation_send(close.get().unwrap().object().unwrap(), Value::None),
        BuiltinType::StopIteration,
    );
}
fn ignores_exit(
    heap: &mut Heap,
    g: ObjectHandle,
    input: ResumeInput,
) -> RuntimeResult<ResumeOutcome> {
    let pc = heap.resumable_pc(g)?;
    heap.resumable_set_pc(g, pc + 1)?;
    if pc <= 1 {
        return Ok(ResumeOutcome::AsyncYield(Value::from(pc as i64 + 1)));
    }
    resume_input_value(heap, input)?;
    Ok(ResumeOutcome::Return(Value::None))
}
#[test]
fn aclose_injects_generator_exit_and_ignored_exit_keeps_suspended_frame_until_next_completion() {
    let heap = Heap::new();
    let g = generator(&heap, ignores_exit, 0);
    let _g = heap.root(Value::Object(g)).unwrap();
    let op = heap.async_generator_anext(g).unwrap();
    completion(
        &heap,
        heap.async_generator_operation_send(op.get().unwrap().object().unwrap(), Value::None),
        BuiltinType::StopIteration,
    );
    let close = heap.async_generator_aclose(g).unwrap();
    assert_eq!(
        heap.kind(close.get().unwrap().object().unwrap()).unwrap(),
        ObjectKind::AsyncGeneratorAThrow
    );
    assert!(
        matches!(heap.async_generator_operation_send(close.get().unwrap().object().unwrap(),Value::None),Err(RuntimeError::RuntimeError(message))if message=="async generator ignored GeneratorExit")
    );
    assert!(heap.async_generator_info(g).unwrap().frame.is_some());
    assert!(!heap.async_generator_info(g).unwrap().running_async);
    let op = heap.async_generator_anext(g).unwrap();
    completion(
        &heap,
        heap.async_generator_operation_send(op.get().unwrap().object().unwrap(), Value::None),
        BuiltinType::StopAsyncIteration,
    );
    assert!(heap.async_generator_info(g).unwrap().frame.is_none());
}
fn fails(heap: &mut Heap, g: ObjectHandle, input: ResumeInput) -> RuntimeResult<ResumeOutcome> {
    if heap.resumable_pc(g)? == 0 {
        heap.resumable_set_pc(g, 1)?;
        return Ok(ResumeOutcome::AsyncYield(Value::None));
    }
    resume_input_value(heap, input)?;
    let kind = match heap.resumable_get_temp(g, 0)? {
        Value::Bool(true) => BuiltinType::StopAsyncIteration,
        _ => BuiltinType::StopIteration,
    };
    let e = heap.builtin_exception(kind, vec![Value::from("body")], None)?;
    Err(heap.raise(e)?)
}
#[test]
fn athrow_preserves_original_identity_created_rules_and_body_stop_errors_are_pep479() {
    let heap = Heap::new();
    for started in [false, true] {
        let g = generator(&heap, sequence, 0);
        let _g = heap.root(Value::Object(g)).unwrap();
        if started {
            let op = heap.async_generator_anext(g).unwrap();
            completion(
                &heap,
                heap.async_generator_operation_send(
                    op.get().unwrap().object().unwrap(),
                    Value::None,
                ),
                BuiltinType::StopIteration,
            );
        }
        let original = heap
            .builtin_exception(BuiltinType::ValueError, vec![Value::from("injected")], None)
            .unwrap();
        let op = heap
            .async_generator_athrow(g, Value::Object(original))
            .unwrap();
        assert_eq!(
            heap.async_generator_operation_send(op.get().unwrap().object().unwrap(), Value::None)
                .err()
                .unwrap(),
            RuntimeError::Raised(original)
        );
        assert!(heap.exception_info(original).unwrap().traceback.is_some());
        heap.clear_exception(original).unwrap();
    }
    for stop in [false, true] {
        let g = generator(&heap, fails, 1);
        heap.resumable_set_temp(g, 0, Value::Bool(stop)).unwrap();
        let op = heap.async_generator_anext(g).unwrap();
        completion(
            &heap,
            heap.async_generator_operation_send(op.get().unwrap().object().unwrap(), Value::None),
            BuiltinType::StopIteration,
        );
        let op = heap.async_generator_anext(g).unwrap();
        let RuntimeError::Raised(e) = heap
            .async_generator_operation_send(op.get().unwrap().object().unwrap(), Value::None)
            .err()
            .unwrap()
        else {
            panic!()
        };
        let info = heap.exception_info(e).unwrap();
        assert_eq!(info.type_name, "RuntimeError");
        assert_eq!(info.cause, info.context);
        assert!(info.suppress_context);
        heap.clear_exception(e).unwrap();
    }
}
fn panics(heap: &mut Heap, g: ObjectHandle, _: ResumeInput) -> RuntimeResult<ResumeOutcome> {
    let cycle = heap.list(vec![Value::Object(g)])?;
    heap.resumable_set_temp(g, 0, Value::Object(cycle))?;
    panic!("native async generator panic")
}
#[test]
fn panic_closes_actual_frame_and_operation_without_leaking_running_flag_or_cycles() {
    let heap = Heap::new();
    let g = generator(&heap, panics, 1);
    let op = heap.async_generator_anext(g).unwrap();
    let h = op.get().unwrap().object().unwrap();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || heap.async_generator_operation_send(h, Value::None)
        ))
        .is_err()
    );
    assert!(!heap.async_generator_info(g).unwrap().running_async);
    assert!(heap.async_generator_info(g).unwrap().frame.is_none());
    assert!(matches!(
        heap.async_generator_operation_send(h, Value::None),
        Err(RuntimeError::RuntimeError(_))
    ));
    drop(op);
    let stats = heap.collect().unwrap();
    assert_eq!(stats.frames, 0);
    assert!(matches!(heap.kind(g), Err(RuntimeError::StaleHandle(_))));
}
fn primitive(value: Value) -> serde_json::Value {
    use serde_json::json;
    match value {
        Value::None => json!(null),
        Value::Bool(v) => json!(v),
        Value::Int(v) => json!(v.to_string().parse::<i64>().unwrap()),
        Value::Unicode(v) => json!(v.to_string()),
        _ => panic!(),
    }
}
fn observed(heap: &Heap, result: RuntimeResult<RootGuard>) -> serde_json::Value {
    use serde_json::json;
    match result {
        Ok(root) => json!({"ok":primitive(root.get().unwrap())}),
        Err(error) => {
            let RuntimeError::Raised(e) = heap.prepare_error(error).unwrap() else {
                panic!()
            };
            let info = heap.exception_info(e).unwrap();
            let row = json!({"error":info.type_name,"message":string_value(heap,&Value::Object(e)).unwrap(),"value":primitive(info.value)});
            heap.clear_exception(e).unwrap();
            row
        }
    }
}
fn op_handle(root: &RootGuard) -> ObjectHandle {
    root.get().unwrap().object().unwrap()
}
fn close_generator(heap: &Heap, g: ObjectHandle) {
    let op = heap.async_generator_aclose(g).unwrap();
    let result = heap.async_generator_operation_send(op_handle(&op), Value::None);
    if let Err(RuntimeError::Raised(h)) = result {
        heap.clear_exception(h).unwrap();
    }
}
pub fn observations() -> serde_json::Value {
    use serde_json::json;
    let heap = Heap::new();
    let mut rows = serde_json::Map::new();
    let g = generator(&heap, sequence, 0);
    let owner = heap.root(Value::Object(g)).unwrap();
    let frame = heap.async_generator_info(g).unwrap().frame.unwrap();
    let op = heap.async_generator_anext(g).unwrap();
    let h = op_handle(&op);
    rows.insert(
        "identity".into(),
        json!([
            heap.type_metadata(heap.type_of(&Value::Object(g)).unwrap())
                .unwrap()
                .name,
            heap.type_metadata(heap.type_of(&Value::Object(h)).unwrap())
                .unwrap()
                .name
        ]),
    );
    rows.insert(
        "created".into(),
        json!([
            heap.resumable_pc(g).unwrap() == 0,
            !heap.async_generator_info(g).unwrap().running_async,
            heap.async_generator_info(g).unwrap().state == AsyncGeneratorState::Created,
            heap.frame_info(frame).unwrap().back.is_none(),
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
    let first = observed(&heap, heap.async_generator_operation_send(h, Value::None));
    let reuse = observed(&heap, heap.async_generator_operation_send(h, Value::None));
    let second = heap.async_generator_asend(g, Value::from(7i64)).unwrap();
    let second = observed(
        &heap,
        heap.async_generator_operation_send(op_handle(&second), Value::None),
    );
    let last = heap.async_generator_anext(g).unwrap();
    let last = observed(
        &heap,
        heap.async_generator_operation_send(op_handle(&last), Value::None),
    );
    rows.insert(
        "sequence".into(),
        json!([
            first,
            reuse,
            second,
            last,
            heap.async_generator_info(g).unwrap().frame.is_none()
        ]),
    );
    drop(owner);
    let g = generator(&heap, sequence, 0);
    let _g = heap.root(Value::Object(g)).unwrap();
    let op = heap.async_generator_asend(g, Value::from(2i64)).unwrap();
    let error = observed(
        &heap,
        heap.async_generator_operation_send(op_handle(&op), Value::None),
    );
    let op = heap.async_generator_anext(g).unwrap();
    let first = observed(
        &heap,
        heap.async_generator_operation_send(op_handle(&op), Value::None),
    );
    let op = heap.async_generator_asend(g, Value::from(5i64)).unwrap();
    let value = observed(
        &heap,
        heap.async_generator_operation_send(op_handle(&op), Value::from(9i64)),
    );
    rows.insert(
        "initial_and_override_send".into(),
        json!([error, first, value]),
    );
    close_generator(&heap, g);
    let mut injected = Vec::new();
    for started in [false, true] {
        for kind in [
            BuiltinType::ValueError,
            BuiltinType::StopIteration,
            BuiltinType::StopAsyncIteration,
        ] {
            let g = generator(&heap, sequence, 0);
            let _g = heap.root(Value::Object(g)).unwrap();
            if started {
                let op = heap.async_generator_anext(g).unwrap();
                observed(
                    &heap,
                    heap.async_generator_operation_send(op_handle(&op), Value::None),
                );
            }
            let e = heap
                .builtin_exception(kind, vec![Value::from("injected")], None)
                .unwrap();
            let op = heap.async_generator_athrow(g, Value::Object(e)).unwrap();
            injected.push(observed(
                &heap,
                heap.async_generator_operation_send(op_handle(&op), Value::None),
            ));
            close_generator(&heap, g);
        }
    }
    rows.insert("injected".into(), json!(injected));
    let g = generator(&heap, sequence, 0);
    let _g = heap.root(Value::Object(g)).unwrap();
    let op = heap.async_generator_athrow(g, Value::from(1i64)).unwrap();
    let bad = observed(
        &heap,
        heap.async_generator_operation_send(op_handle(&op), Value::None),
    );
    let retry = observed(
        &heap,
        heap.async_generator_operation_send(op_handle(&op), Value::None),
    );
    rows.insert("bad_throw_then_reuse".into(), json!([bad, retry]));
    close_generator(&heap, g);
    let g = generator(&heap, sequence, 0);
    let _g = heap.root(Value::Object(g)).unwrap();
    let e = heap
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("injected")], None)
        .unwrap();
    let op = heap.async_generator_athrow(g, Value::Object(e)).unwrap();
    let bad = observed(
        &heap,
        heap.async_generator_operation_send(op_handle(&op), Value::from(1i64)),
    );
    let valid = observed(
        &heap,
        heap.async_generator_operation_send(op_handle(&op), Value::None),
    );
    rows.insert("throw_initial_send".into(), json!([bad, valid]));
    close_generator(&heap, g);
    let g = generator(&heap, ignores_exit, 0);
    let _g = heap.root(Value::Object(g)).unwrap();
    let op = heap.async_generator_anext(g).unwrap();
    observed(
        &heap,
        heap.async_generator_operation_send(op_handle(&op), Value::None),
    );
    let op = heap.async_generator_aclose(g).unwrap();
    let ignored = observed(
        &heap,
        heap.async_generator_operation_send(op_handle(&op), Value::None),
    );
    let frame = heap.async_generator_info(g).unwrap().frame.is_some();
    let again = heap.async_generator_aclose(g).unwrap();
    let again = observed(
        &heap,
        heap.async_generator_operation_send(op_handle(&again), Value::None),
    );
    let next = heap.async_generator_anext(g).unwrap();
    let next = observed(
        &heap,
        heap.async_generator_operation_send(op_handle(&next), Value::None),
    );
    rows.insert("ignored_close".into(), json!([ignored, frame, again, next]));
    let g = generator(&heap, scheduled, 0);
    let _g = heap.root(Value::Object(g)).unwrap();
    let op = heap.async_generator_anext(g).unwrap();
    let first = observed(
        &heap,
        heap.async_generator_operation_send(op_handle(&op), Value::None),
    );
    let info = heap.async_generator_info(g).unwrap();
    let flags = json!([
        info.running_async,
        info.state == AsyncGeneratorState::Suspended,
        heap.frame_info(info.frame.unwrap()).unwrap().back.is_none(),
        heap.clone()
            .get_attribute(Value::Object(g), "ag_await")
            .unwrap()
            .get()
            .unwrap()
            != Value::None
    ]);
    let other = heap.async_generator_anext(g).unwrap();
    let running = observed(
        &heap,
        heap.async_generator_operation_send(op_handle(&other), Value::None),
    );
    let resumed = observed(
        &heap,
        heap.async_generator_operation_send(op_handle(&op), Value::from(8i64)),
    );
    let done = !heap.async_generator_info(g).unwrap().running_async;
    rows.insert(
        "pending_await".into(),
        json!([first, flags, running, resumed, done]),
    );
    close_generator(&heap, g);
    let g = generator(&heap, sequence, 0);
    let _g = heap.root(Value::Object(g)).unwrap();
    let op = heap.async_generator_anext(g).unwrap();
    let closed = heap
        .async_generator_operation_close(op_handle(&op))
        .unwrap();
    let reuse = observed(
        &heap,
        heap.async_generator_operation_send(op_handle(&op), Value::None),
    );
    rows.insert(
        "close_created_operation".into(),
        json!([
            primitive(closed),
            heap.async_generator_info(g).unwrap().frame.is_none(),
            reuse
        ]),
    );
    close_generator(&heap, g);
    json!(rows)
}
