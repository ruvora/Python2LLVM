use pyrustc_web_compat_runtime::*;
fn generator(heap: &Heap, resume: NativeResume, temps: usize) -> ObjectHandle {
    let globals = heap.module("resumable_fixture").unwrap();
    let locals = heap.locals_storage(vec!["x".into()]).unwrap();
    let mut code = NativeCodeMetadata::new("resumable_fixture.py", "body", "body", 10);
    code.flags = 35;
    code.varnames = vec!["x".into()];
    heap.generator_new_resumable(resume, code, globals, locals, 100, temps)
        .unwrap()
}
fn exchange(heap: &mut Heap, g: ObjectHandle, input: ResumeInput) -> RuntimeResult<ResumeOutcome> {
    match heap.resumable_pc(g)? {
        0 => {
            let list = heap.list(vec![Value::from(1i64), Value::Object(g)])?;
            heap.resumable_set_temp(g, 0, Value::Object(list))?;
            heap.resumable_set_pc(g, 1)?;
            heap.set_frame_line(11, 110)?;
            Ok(ResumeOutcome::Yield(Value::Object(list)))
        }
        1 => {
            let value = resume_input_value(heap, input)?;
            heap.resumable_set_temp(g, 1, value.clone())?;
            heap.resumable_set_pc(g, 2)?;
            heap.collect()?;
            Ok(ResumeOutcome::Yield(value))
        }
        2 => {
            resume_input_value(heap, input)?;
            let value = heap.resumable_get_temp(g, 1)?;
            heap.resumable_clear_temp(g, 0)?;
            Ok(ResumeOutcome::Return(value))
        }
        _ => unreachable!(),
    }
}
fn return_value(heap: &Heap, error: RuntimeError) -> Value {
    let RuntimeError::Raised(e) = error else {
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
fn generator_function_exchange_return_alias_state_gc_and_same_actual_frame() {
    let heap = Heap::new();
    let g = generator(&heap, exchange, 2);
    let owner = heap.root(Value::Object(g)).unwrap();
    let frame = heap.generator_info(g).unwrap().frame.unwrap();
    let frame = heap.root(Value::Object(frame)).unwrap();
    let f = frame.get().unwrap().object().unwrap();
    assert!(matches!(
        heap.generator_send(g, Value::from(2i64)),
        Err(RuntimeError::TypeError(_))
    ));
    assert_eq!(heap.resumable_pc(g).unwrap(), 0);
    let first = heap.generator_next(g).unwrap();
    let first_h = first.get().unwrap().object().unwrap();
    assert_eq!(heap.resumable_pc(g).unwrap(), 1);
    assert_eq!(heap.generator_info(g).unwrap().frame, Some(f));
    assert!(heap.frame_info(f).unwrap().back.is_none());
    drop(first);
    heap.collect().unwrap();
    assert_eq!(heap.list_items(first_h).unwrap()[1], Value::Object(g));
    let payload = heap.list(vec![Value::from(9i64)]).unwrap();
    let yielded = heap.generator_send(g, Value::Object(payload)).unwrap();
    assert_eq!(yielded.get().unwrap(), Value::Object(payload));
    drop(yielded);
    heap.collect().unwrap();
    let returned = return_value(&heap, heap.generator_next(g).err().unwrap());
    assert_eq!(returned, Value::Object(payload));
    assert!(heap.generator_info(g).unwrap().frame.is_none());
    assert!(heap.frame_info(f).unwrap().back.is_none());
    assert_eq!(
        return_value(&heap, heap.generator_next(g).err().unwrap()),
        Value::None
    );
    drop(owner);
    drop(frame);
    heap.collect().unwrap();
    assert!(matches!(heap.kind(g), Err(RuntimeError::StaleHandle(_))));
    assert!(matches!(
        heap.kind(payload),
        Err(RuntimeError::StaleHandle(_))
    ));
}
fn owned_exception(
    heap: &mut Heap,
    g: ObjectHandle,
    input: ResumeInput,
) -> RuntimeResult<ResumeOutcome> {
    match heap.resumable_pc(g)? {
        0 => {
            let e =
                heap.builtin_exception(BuiltinType::ValueError, vec![Value::from("owned")], None)?;
            heap.resumable_enter_exception(g, e)?;
            heap.resumable_set_pc(g, 1)?;
            Ok(ResumeOutcome::Yield(Value::Object(
                heap.active_exception()?.unwrap(),
            )))
        }
        1 => {
            resume_input_value(heap, input)?;
            let e = heap.active_exception()?.unwrap();
            heap.resumable_leave_exception(g)?;
            Ok(ResumeOutcome::Return(Value::Object(e)))
        }
        _ => unreachable!(),
    }
}
#[test]
fn owned_exception_state_is_traced_across_suspension_and_never_leaks_into_callers() {
    let heap = Heap::new();
    let g = generator(&heap, owned_exception, 0);
    let _g = heap.root(Value::Object(g)).unwrap();
    let caller = heap
        .builtin_exception(BuiltinType::KeyError, vec![], None)
        .unwrap();
    let caller_scope = heap.enter_exception(caller).unwrap();
    let yielded = heap.generator_next(g).unwrap();
    let owned = yielded.get().unwrap().object().unwrap();
    drop(yielded);
    assert_eq!(heap.active_exception().unwrap(), Some(caller));
    drop(caller_scope);
    heap.collect().unwrap();
    assert_eq!(heap.active_exception().unwrap(), None);
    heap.exception_info(owned).unwrap();
    let caller_scope = heap.enter_exception(caller).err();
    assert!(caller_scope.is_some(), "unrooted old caller was collected");
    let caller = heap
        .builtin_exception(BuiltinType::TypeError, vec![], None)
        .unwrap();
    let _scope = heap.enter_exception(caller).unwrap();
    let returned = return_value(&heap, heap.generator_next(g).err().unwrap());
    assert_eq!(returned, Value::Object(owned));
    assert_eq!(heap.active_exception().unwrap(), Some(caller));
}
fn cleanup(heap: &mut Heap, g: ObjectHandle, input: ResumeInput) -> RuntimeResult<ResumeOutcome> {
    if heap.resumable_pc(g)? == 0 {
        heap.resumable_set_pc(g, 1)?;
        return Ok(ResumeOutcome::Yield(Value::from(1i64)));
    }
    if let ResumeInput::Throw(e) = input {
        if heap.exception_matches(e, heap.builtin_type(BuiltinType::GeneratorExit)?)? {
            return Ok(ResumeOutcome::Return(Value::from(7i64)));
        }
    }
    resume_input_value(heap, input)?;
    Ok(ResumeOutcome::Return(Value::None))
}
fn ignored_close(
    heap: &mut Heap,
    g: ObjectHandle,
    input: ResumeInput,
) -> RuntimeResult<ResumeOutcome> {
    let pc = heap.resumable_pc(g)?;
    heap.resumable_set_pc(g, pc + 1)?;
    if pc == 0 {
        return Ok(ResumeOutcome::Yield(Value::from(1i64)));
    }
    if pc == 1 {
        return Ok(ResumeOutcome::Yield(Value::from(2i64)));
    }
    resume_input_value(heap, input)?;
    Ok(ResumeOutcome::Return(Value::None))
}
#[test]
fn close_injects_generator_exit_returns_cleanup_value_and_ignored_close_keeps_frame_suspended() {
    let heap = Heap::new();
    let g = generator(&heap, cleanup, 0);
    heap.generator_next(g).unwrap();
    assert_eq!(heap.generator_close(g).unwrap(), Value::from(7i64));
    assert_eq!(heap.generator_close(g).unwrap(), Value::None);
    let g = generator(&heap, ignored_close, 0);
    let _g = heap.root(Value::Object(g)).unwrap();
    heap.generator_next(g).unwrap();
    assert!(
        matches!(heap.generator_close(g),Err(RuntimeError::RuntimeError(message))if message=="generator ignored GeneratorExit")
    );
    assert_eq!(
        heap.generator_info(g).unwrap().state,
        GeneratorState::Suspended
    );
    assert!(heap.generator_info(g).unwrap().frame.is_some());
    assert_eq!(heap.generator_close(g).unwrap(), Value::None);
    assert!(heap.generator_info(g).unwrap().frame.is_none());
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
}
fn throws(heap: &mut Heap, g: ObjectHandle, input: ResumeInput) -> RuntimeResult<ResumeOutcome> {
    if heap.resumable_pc(g)? == 0 {
        heap.resumable_set_pc(g, 1)?;
        return Ok(ResumeOutcome::Yield(Value::None));
    }
    resume_input_value(heap, input)?;
    let e = heap.builtin_exception(BuiltinType::StopIteration, vec![Value::from("body")], None)?;
    Err(heap.raise(e)?)
}
#[test]
fn thrown_exception_identity_tb_created_rules_and_pep479_are_preserved() {
    let heap = Heap::new();
    let g = generator(&heap, throws, 0);
    heap.generator_next(g).unwrap();
    let original = heap
        .builtin_exception(BuiltinType::ValueError, vec![], None)
        .unwrap();
    assert_eq!(
        heap.generator_throw(g, Value::Object(original))
            .err()
            .unwrap(),
        RuntimeError::Raised(original)
    );
    assert!(heap.exception_info(original).unwrap().traceback.is_some());
    heap.clear_exception(original).unwrap();
    let g = generator(&heap, throws, 0);
    heap.generator_next(g).unwrap();
    let RuntimeError::Raised(error) = heap.generator_next(g).err().unwrap() else {
        panic!()
    };
    let info = heap.exception_info(error).unwrap();
    assert_eq!(info.type_name, "RuntimeError");
    assert!(info.cause.is_some());
    assert_eq!(info.cause, info.context);
    heap.clear_exception(error).unwrap();
    let g = generator(&heap, throws, 0);
    let e = heap
        .builtin_exception(BuiltinType::StopIteration, vec![], None)
        .unwrap();
    assert_eq!(
        heap.generator_throw(g, Value::Object(e)).err().unwrap(),
        RuntimeError::Raised(e)
    );
    heap.clear_exception(e).unwrap();
    assert_eq!(
        heap.generator_info(g).unwrap().state,
        GeneratorState::Closed
    );
}
fn panics(heap: &mut Heap, g: ObjectHandle, _: ResumeInput) -> RuntimeResult<ResumeOutcome> {
    let cycle = heap.list(vec![Value::Object(g)])?;
    heap.resumable_set_temp(g, 0, Value::Object(cycle))?;
    let e = heap.builtin_exception(BuiltinType::ValueError, vec![], None)?;
    heap.resumable_enter_exception(g, e)?;
    panic!("native panic")
}
#[test]
fn panic_reentry_temp_validation_and_unreachable_cycles_release_execution_state() {
    let heap = Heap::new();
    let g = generator(&heap, panics, 1);
    let foreign = Heap::new().module("foreign").unwrap();
    assert!(matches!(
        heap.resumable_set_temp(g, 0, Value::Object(foreign)),
        Err(RuntimeError::ForeignHeap { .. })
    ));
    assert!(matches!(
        heap.resumable_get_temp(g, 0),
        Err(RuntimeError::Unsupported(_))
    ));
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| heap.generator_next(g))).is_err()
    );
    assert_eq!(
        heap.generator_info(g).unwrap().state,
        GeneratorState::Closed
    );
    assert_eq!(heap.active_exception().unwrap(), None);
    let stats = heap.collect().unwrap();
    assert_eq!(stats.frames, 0);
    assert!(matches!(heap.kind(g), Err(RuntimeError::StaleHandle(_))));
}
