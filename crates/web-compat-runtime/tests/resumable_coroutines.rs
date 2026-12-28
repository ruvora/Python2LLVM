use pyrustc_web_compat_runtime::*;
fn coroutine(heap: &Heap, body: NativeResume, temps: usize) -> ObjectHandle {
    let globals = heap.module("resumable_coro_fixture").unwrap();
    let locals = heap.locals_storage(vec![]).unwrap();
    let mut code = NativeCodeMetadata::new("resumable_coro_fixture.py", "body", "body", 1);
    code.flags = 131;
    heap.coroutine_new_resumable(body, code, globals, locals, 0, temps)
        .unwrap()
}
fn child(heap: &mut Heap, g: ObjectHandle, input: ResumeInput) -> RuntimeResult<ResumeOutcome> {
    if heap.resumable_pc(g)? == 0 {
        heap.resumable_set_pc(g, 1)?;
        return Ok(ResumeOutcome::Yield(Value::from(99i64)));
    }
    Ok(ResumeOutcome::Return(resume_input_value(heap, input)?))
}
fn delegated(heap: &mut Heap, c: ObjectHandle, input: ResumeInput) -> RuntimeResult<ResumeOutcome> {
    if heap.resumable_pc(c)? == 0 {
        let info = heap.coroutine_info(c)?;
        let mut code = NativeCodeMetadata::new("resumable_coro_fixture.py", "child", "child", 10);
        code.flags = 35;
        let g = heap.generator_new_resumable(
            child,
            code,
            info.globals.unwrap(),
            info.locals.unwrap(),
            100,
            0,
        )?;
        heap.resumable_set_temp(c, 0, Value::Object(g))?;
        heap.resumable_set_awaiting(c, Some(Value::Object(g)))?;
        let first = heap.generator_next(g)?.get()?;
        assert_eq!(heap.coroutine_attribute_for_test(c), Value::None);
        heap.resumable_set_pc(c, 1)?;
        return Ok(ResumeOutcome::AwaitYield(first));
    }
    let g = heap.resumable_get_temp(c, 0)?.object().unwrap();
    if let ResumeInput::Throw(e) = input {
        if heap.exception_matches(e, heap.builtin_type(BuiltinType::GeneratorExit)?)? {
            heap.generator_close(g)?;
            heap.resumable_set_awaiting(c, None)?;
            return Ok(ResumeOutcome::Return(Value::from(8i64)));
        }
    }
    let result = match input {
        ResumeInput::Send(v) => heap.generator_send(g, v),
        ResumeInput::Throw(e) => heap.generator_throw(g, Value::Object(e)),
    };
    match result {
        Ok(v) => Ok(ResumeOutcome::AwaitYield(v.get()?)),
        Err(error) if heap.error_matches(&error, BuiltinType::StopIteration)? => {
            let RuntimeError::Raised(e) = error else {
                panic!()
            };
            let value = heap.exception_info(e)?.value;
            heap.clear_exception(e)?;
            heap.resumable_set_awaiting(c, None)?;
            heap.resumable_clear_temp(c, 0)?;
            Ok(ResumeOutcome::Return(value))
        }
        Err(error) => Err(error),
    }
}
trait AwaitAttribute {
    fn coroutine_attribute_for_test(&self, c: ObjectHandle) -> Value;
}
impl AwaitAttribute for Heap {
    fn coroutine_attribute_for_test(&self, c: ObjectHandle) -> Value {
        self.clone()
            .get_attribute(Value::Object(c), "cr_await")
            .unwrap()
            .get()
            .unwrap()
    }
}
fn stop_value(heap: &Heap, error: RuntimeError) -> Value {
    let RuntimeError::Raised(h) = error else {
        panic!()
    };
    assert_eq!(heap.exception_info(h).unwrap().type_name, "StopIteration");
    let value = heap.exception_info(h).unwrap().value;
    heap.clear_exception(h).unwrap();
    value
}
#[test]
fn coroutine_suspends_with_actual_awaiter_and_frame_then_resumes_with_sent_value_identity() {
    let heap = Heap::new();
    let c = coroutine(&heap, delegated, 1);
    let _c = heap.root(Value::Object(c)).unwrap();
    let frame = heap.coroutine_info(c).unwrap().frame.unwrap();
    assert_eq!(
        heap.coroutine_send(c, Value::None).unwrap().get().unwrap(),
        Value::from(99i64)
    );
    assert_eq!(
        heap.coroutine_info(c).unwrap().state,
        CoroutineState::Suspended
    );
    assert_eq!(heap.coroutine_info(c).unwrap().frame, Some(frame));
    assert!(heap.frame_info(frame).unwrap().back.is_none());
    let g = heap.resumable_get_temp(c, 0).unwrap().object().unwrap();
    assert_eq!(heap.coroutine_attribute_for_test(c), Value::Object(g));
    heap.collect().unwrap();
    let payload = heap.list(vec![Value::from(7i64)]).unwrap();
    let result = stop_value(
        &heap,
        heap.coroutine_send(c, Value::Object(payload))
            .err()
            .unwrap(),
    );
    assert_eq!(result, Value::Object(payload));
    assert_eq!(heap.list_items(payload).unwrap(), vec![Value::from(7i64)]);
    assert_eq!(
        heap.coroutine_info(c).unwrap().state,
        CoroutineState::Closed
    );
    assert!(heap.coroutine_info(c).unwrap().frame.is_none());
    assert!(
        matches!(heap.coroutine_send(c,Value::None),Err(RuntimeError::RuntimeError(message))if message=="cannot reuse already awaited coroutine")
    );
}
#[test]
fn coroutine_close_executes_static_cleanup_and_returns_its_value_without_running_created_body() {
    let heap = Heap::new();
    let c = coroutine(&heap, delegated, 1);
    assert_eq!(heap.coroutine_close(c).unwrap(), Value::None);
    assert_eq!(
        heap.coroutine_info(c).unwrap().state,
        CoroutineState::Closed
    );
    let c = coroutine(&heap, delegated, 1);
    heap.coroutine_send(c, Value::None).unwrap();
    let g = heap.resumable_get_temp(c, 0).unwrap().object().unwrap();
    assert_eq!(heap.coroutine_close(c).unwrap(), Value::from(8i64));
    assert_eq!(
        heap.generator_info(g).unwrap().state,
        GeneratorState::Closed
    );
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
}
fn ignores_exit(
    heap: &mut Heap,
    c: ObjectHandle,
    input: ResumeInput,
) -> RuntimeResult<ResumeOutcome> {
    let pc = heap.resumable_pc(c)?;
    heap.resumable_set_pc(c, pc + 1)?;
    if pc <= 1 {
        return Ok(ResumeOutcome::AwaitYield(Value::from(99i64)));
    }
    resume_input_value(heap, input)?;
    Ok(ResumeOutcome::Return(Value::None))
}
#[test]
fn ignored_coroutine_close_keeps_suspended_frame_and_later_close_can_finish() {
    let heap = Heap::new();
    let c = coroutine(&heap, ignores_exit, 0);
    let _c = heap.root(Value::Object(c)).unwrap();
    heap.coroutine_send(c, Value::None).unwrap();
    assert!(
        matches!(heap.coroutine_close(c),Err(RuntimeError::RuntimeError(message))if message=="coroutine ignored GeneratorExit")
    );
    assert_eq!(
        heap.coroutine_info(c).unwrap().state,
        CoroutineState::Suspended
    );
    assert!(heap.coroutine_info(c).unwrap().frame.is_some());
    assert_eq!(heap.coroutine_close(c).unwrap(), Value::None);
}
