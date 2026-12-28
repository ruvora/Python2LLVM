use pyrustc_web_compat_runtime::*;
fn exception(heap: &Heap, kind: BuiltinType) -> ObjectHandle {
    heap.builtin_exception(kind, vec![], None).unwrap()
}
fn pending_finally(
    heap: &mut Heap,
    g: ObjectHandle,
    input: ResumeInput,
) -> RuntimeResult<ResumeOutcome> {
    if heap.resumable_pc(g)? == 0 {
        let e = heap.resumable_get_temp(g, 0)?.object().unwrap();
        let error = heap.contextual_error(heap.raise(e)?);
        heap.resumable_push_flow(g, ResumableFlow::Raise(error))?;
        continuation_enter_finally(heap, g)?;
        heap.resumable_set_pc(g, 1)?;
        return Ok(ResumeOutcome::Yield(Value::from("cleanup")));
    }
    if let ResumeInput::Throw(e) = input {
        let error = heap.raise_explicit(e)?;
        continuation_route(
            heap,
            g,
            0,
            Err(error),
            &[ContinuationBlock {
                cleanup: None,
                pending: 1,
                handler: None,
            }],
            &[],
            &[],
        )?;
        unreachable!()
    }
    let _ = continuation_finish_finally(heap, g)?;
    unreachable!()
}
fn generator(heap: &Heap, e: ObjectHandle) -> ObjectHandle {
    let globals = heap.module("context_event_fixture").unwrap();
    let locals = heap.locals_storage(vec![]).unwrap();
    let mut code = NativeCodeMetadata::new("context_event_fixture.py", "body", "body", 1);
    code.flags = 35;
    let g = heap
        .generator_new_resumable(pending_finally, code, globals, locals, 0, 1)
        .unwrap();
    heap.resumable_set_temp(g, 0, Value::Object(e)).unwrap();
    g
}
#[test]
fn pending_finally_error_keeps_none_context_when_resumed_inside_an_unrelated_caller_except() {
    let heap = Heap::new();
    let original = exception(&heap, BuiltinType::ValueError);
    let _original = heap.root(Value::Object(original)).unwrap();
    let g = generator(&heap, original);
    let _g = heap.root(Value::Object(g)).unwrap();
    heap.generator_next(g).unwrap();
    assert!(heap.exception_info(original).unwrap().context.is_none());
    let caller = exception(&heap, BuiltinType::KeyError);
    let _caller = heap.enter_exception(caller).unwrap();
    assert_eq!(
        heap.generator_next(g).err().unwrap(),
        RuntimeError::Raised(original)
    );
    assert_eq!(heap.exception_info(original).unwrap().context, None);
    assert_eq!(heap.active_exception().unwrap(), Some(caller));
    heap.clear_exception(original).unwrap();
}
#[test]
fn replacement_in_suspended_finally_keeps_pending_body_context_through_caller_unwinding() {
    let heap = Heap::new();
    let original = exception(&heap, BuiltinType::ValueError);
    let _original = heap.root(Value::Object(original)).unwrap();
    let g = generator(&heap, original);
    let _g = heap.root(Value::Object(g)).unwrap();
    heap.generator_next(g).unwrap();
    let caller = exception(&heap, BuiltinType::KeyError);
    let _caller = heap.enter_exception(caller).unwrap();
    let replacement = exception(&heap, BuiltinType::IndexError);
    let _replacement = heap.root(Value::Object(replacement)).unwrap();
    assert_eq!(
        heap.generator_throw(g, Value::Object(replacement))
            .err()
            .unwrap(),
        RuntimeError::Raised(replacement)
    );
    assert_eq!(
        heap.exception_info(replacement).unwrap().context,
        Some(original)
    );
    assert_eq!(heap.active_exception().unwrap(), Some(caller));
    heap.clear_exception(replacement).unwrap();
}
#[test]
fn native_fresh_raise_and_source_explicit_raise_rebind_context_but_repropagation_does_not() {
    let heap = Heap::new();
    let value = exception(&heap, BuiltinType::ValueError);
    let _value = heap.root(Value::Object(value)).unwrap();
    let a = exception(&heap, BuiltinType::KeyError);
    let _a = heap.root(Value::Object(a)).unwrap();
    let b = exception(&heap, BuiltinType::IndexError);
    let _b = heap.root(Value::Object(b)).unwrap();
    {
        let _a = heap.enter_exception(a).unwrap();
        heap.prepare_error(heap.raise(value).unwrap()).unwrap();
        assert_eq!(heap.exception_info(value).unwrap().context, Some(a));
    }
    heap.clear_exception(value).unwrap();
    let _b = heap.enter_exception(b).unwrap();
    heap.prepare_error(heap.raise_preserved(value).unwrap())
        .unwrap();
    assert_eq!(heap.exception_info(value).unwrap().context, Some(a));
    heap.clear_exception(value).unwrap();
    heap.prepare_error(heap.raise(value).unwrap()).unwrap();
    assert_eq!(heap.exception_info(value).unwrap().context, Some(b));
    {
        let _a = heap.enter_exception(a).unwrap();
        heap.raise_explicit(value).unwrap();
        assert_eq!(heap.exception_info(value).unwrap().context, Some(a));
    }
    heap.clear_exception(value).unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.exception_info(value).unwrap().context, Some(a));
}
#[test]
fn bare_reraise_and_source_none_native_propagation_keep_the_existing_event_context() {
    let heap = Heap::new();
    let value = exception(&heap, BuiltinType::ValueError);
    let _value = heap.root(Value::Object(value)).unwrap();
    let a = exception(&heap, BuiltinType::KeyError);
    let _a = heap.root(Value::Object(a)).unwrap();
    let b = exception(&heap, BuiltinType::IndexError);
    let _b = heap.enter_exception(b).unwrap();
    heap.set_exception_links(value, None, Some(a), false)
        .unwrap();
    heap.raise_explicit(value).unwrap();
    assert_eq!(heap.exception_info(value).unwrap().context, Some(b));
    heap.set_exception_links(value, None, Some(a), false)
        .unwrap();
    heap.clear_exception(value).unwrap();
    let error = {
        let _active = heap.enter_exception(value).unwrap();
        heap.reraise().unwrap()
    };
    let error = heap.propagate_frame_error(error);
    heap.prepare_error(error).unwrap();
    assert_eq!(heap.exception_info(value).unwrap().context, Some(a));
    heap.clear_exception(value).unwrap();
}
pub fn observations() -> serde_json::Value {
    use serde_json::json;
    let heap = Heap::new();
    let mut rows = serde_json::Map::new();
    for replacement in [false, true] {
        let original = exception(&heap, BuiltinType::ValueError);
        let _e = heap.root(Value::Object(original)).unwrap();
        let g = generator(&heap, original);
        let _g = heap.root(Value::Object(g)).unwrap();
        heap.generator_next(g).unwrap();
        let caller = exception(&heap, BuiltinType::KeyError);
        let _caller = heap.enter_exception(caller).unwrap();
        let replacement_error = exception(&heap, BuiltinType::IndexError);
        let _replacement = heap.root(Value::Object(replacement_error)).unwrap();
        let result = if replacement {
            heap.generator_throw(g, Value::Object(replacement_error))
        } else {
            heap.generator_next(g)
        };
        let RuntimeError::Raised(e) = result.err().unwrap() else {
            panic!()
        };
        let info = heap.exception_info(e).unwrap();
        rows.insert(
            if replacement {
                "replacement"
            } else {
                "pending"
            }
            .into(),
            json!([
                e == if replacement {
                    replacement_error
                } else {
                    original
                },
                info.context == if replacement { Some(original) } else { None },
                heap.active_exception().unwrap() == Some(caller)
            ]),
        );
        heap.clear_exception(e).unwrap();
    }
    let e = exception(&heap, BuiltinType::ValueError);
    let _e = heap.root(Value::Object(e)).unwrap();
    let a = exception(&heap, BuiltinType::KeyError);
    let _a = heap.root(Value::Object(a)).unwrap();
    let b = exception(&heap, BuiltinType::IndexError);
    let _b = heap.root(Value::Object(b)).unwrap();
    {
        let _a = heap.enter_exception(a).unwrap();
        heap.raise_explicit(e).unwrap();
    }
    let first = heap.exception_info(e).unwrap().context == Some(a);
    heap.clear_exception(e).unwrap();
    {
        let _b = heap.enter_exception(b).unwrap();
        heap.raise_explicit(e).unwrap();
    }
    let second = heap.exception_info(e).unwrap().context == Some(b);
    heap.clear_exception(e).unwrap();
    rows.insert("new_raise".into(), json!([first, second]));
    let _b = heap.enter_exception(b).unwrap();
    heap.set_exception_links(e, None, Some(a), false).unwrap();
    let error = {
        let _e = heap.enter_exception(e).unwrap();
        heap.reraise().unwrap()
    };
    heap.prepare_error(heap.propagate_frame_error(error))
        .unwrap();
    rows.insert(
        "bare".into(),
        json!([
            heap.exception_info(e).unwrap().context == Some(a),
            heap.active_exception().unwrap() == Some(b)
        ]),
    );
    heap.clear_exception(e).unwrap();
    json!(rows)
}
