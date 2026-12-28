use pyrustc_web_compat_runtime::*;

fn idle(_: &mut Heap, _: ObjectHandle, _: ResumeInput) -> RuntimeResult<ResumeOutcome> {
    Ok(ResumeOutcome::Return(Value::None))
}
fn generator(heap: &Heap) -> ObjectHandle {
    let globals = heap.module("resumable_cleanup_fixture").unwrap();
    let locals = heap.locals_storage(vec![]).unwrap();
    let mut code = NativeCodeMetadata::new("resumable_cleanup_fixture.py", "cleanup", "cleanup", 1);
    code.flags = 35;
    heap.generator_new_resumable(idle, code, globals, locals, 0, 0)
        .unwrap()
}
fn stale(heap: &Heap, handle: ObjectHandle) {
    assert!(matches!(heap.kind(handle), Err(RuntimeError::StaleHandle(h)) if h == handle));
}

#[test]
fn pending_flows_trace_returns_exceptions_attribute_objects_and_release_cycles() {
    let heap = Heap::new();
    let owner = generator(&heap);
    let root = heap.root(Value::Object(owner)).unwrap();
    let payload = heap.list(vec![Value::Object(owner)]).unwrap();
    let object = heap.list(vec![]).unwrap();
    let exception = heap
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("pending")], None)
        .unwrap();
    heap.resumable_push_flow(owner, ResumableFlow::Return(Value::Object(payload)))
        .unwrap();
    heap.resumable_push_flow(
        owner,
        ResumableFlow::Raise(RuntimeError::AttributeMissing {
            object,
            name: "absent".into(),
        }),
    )
    .unwrap();
    let error = heap.raise(exception).unwrap();
    heap.resumable_push_flow(owner, ResumableFlow::Raise(error))
        .unwrap();
    heap.clear_exception(exception).unwrap();
    heap.resumable_push_flow(owner, ResumableFlow::Jump { pc: 9, depth: 2 })
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.list_items(payload).unwrap(),
        vec![Value::Object(owner)]
    );
    heap.list_items(object).unwrap();
    heap.exception_info(exception).unwrap();
    assert_eq!(heap.resumable_info(owner).unwrap().pending_flows.len(), 4);
    assert!(matches!(
        heap.resumable_pop_flow(owner).unwrap(),
        Some(ResumableFlow::Jump { pc: 9, depth: 2 })
    ));
    assert!(matches!(
        heap.resumable_peek_flow(owner).unwrap(),
        Some(ResumableFlow::Raise(RuntimeError::Raised(h))) if h == exception
    ));
    heap.resumable_clear_flow(owner).unwrap();
    assert!(heap.resumable_pop_flow(owner).unwrap().is_none());
    heap.collect().unwrap();
    stale(&heap, payload);
    stale(&heap, object);
    stale(&heap, exception);

    // The heap must not retain a RootGuard through owner -> flow -> owner.
    let cycle = heap.list(vec![Value::Object(owner)]).unwrap();
    heap.resumable_push_flow(owner, ResumableFlow::Return(Value::Object(cycle)))
        .unwrap();
    drop(root);
    heap.collect().unwrap();
    stale(&heap, owner);
    stale(&heap, cycle);
}

#[test]
fn flow_validation_is_transactional_and_diagnostic_handles_are_not_gc_edges() {
    let heap = Heap::new();
    let owner = generator(&heap);
    let _owner = heap.root(Value::Object(owner)).unwrap();
    heap.resumable_push_flow(owner, ResumableFlow::Jump { pc: 7, depth: 1 })
        .unwrap();
    let other = Heap::new();
    let foreign = other.list(vec![]).unwrap();
    for flow in [
        ResumableFlow::Return(Value::Object(foreign)),
        ResumableFlow::Raise(RuntimeError::Raised(foreign)),
        ResumableFlow::Raise(RuntimeError::AttributeMissing {
            object: foreign,
            name: "x".into(),
        }),
    ] {
        assert!(matches!(
            heap.resumable_push_flow(owner, flow),
            Err(RuntimeError::ForeignHeap { .. })
        ));
        assert_eq!(heap.resumable_info(owner).unwrap().pending_flows.len(), 1);
    }
    let old = heap.list(vec![]).unwrap();
    heap.collect().unwrap();
    stale(&heap, old);
    assert!(matches!(
        heap.resumable_push_flow(owner, ResumableFlow::Return(Value::Object(old))),
        Err(RuntimeError::StaleHandle(h)) if h == old
    ));
    heap.resumable_push_flow(owner, ResumableFlow::Raise(RuntimeError::StaleHandle(old)))
        .unwrap();
    heap.collect().unwrap();
    assert!(matches!(
        heap.resumable_pop_flow(owner).unwrap(),
        Some(ResumableFlow::Raise(RuntimeError::StaleHandle(h))) if h == old
    ));
    assert!(matches!(
        heap.resumable_pop_flow(owner).unwrap(),
        Some(ResumableFlow::Jump { pc: 7, depth: 1 })
    ));
}

fn pop_and_collect(
    heap: &mut Heap,
    owner: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let owner = owner.unwrap();
    let Some(ResumableFlow::Return(value)) = heap.resumable_pop_flow(owner)? else {
        panic!("return flow expected")
    };
    let Some(ResumableFlow::Raise(RuntimeError::AttributeMissing { object, .. })) =
        heap.resumable_peek_flow(owner)?
    else {
        panic!("attribute flow expected")
    };
    heap.resumable_pop_flow(owner)?;
    let Some(ResumableFlow::Raise(RuntimeError::Raised(exception))) =
        heap.resumable_pop_flow(owner)?
    else {
        panic!("exception flow expected")
    };
    heap.resumable_clear_flow(owner)?;
    heap.collect()?;
    heap.list_items(value.object().unwrap())?;
    heap.list_items(object)?;
    heap.exception_info(exception)?;
    Ok(value)
}

#[test]
fn pop_and_peek_pin_payloads_after_owner_edges_are_removed_before_reentrant_gc() {
    let mut heap = Heap::new();
    let owner = generator(&heap);
    let _owner = heap.root(Value::Object(owner)).unwrap();
    let object = heap.list(vec![]).unwrap();
    let payload = heap.list(vec![Value::from(42i64)]).unwrap();
    let exception = heap
        .builtin_exception(BuiltinType::ValueError, vec![], None)
        .unwrap();
    let error = heap.raise(exception).unwrap();
    heap.resumable_push_flow(owner, ResumableFlow::Raise(error))
        .unwrap();
    heap.clear_exception(exception).unwrap();
    heap.resumable_push_flow(
        owner,
        ResumableFlow::Raise(RuntimeError::AttributeMissing {
            object,
            name: "missing".into(),
        }),
    )
    .unwrap();
    heap.resumable_push_flow(owner, ResumableFlow::Return(Value::Object(payload)))
        .unwrap();
    let function = heap
        .function(NativeFunction {
            code: pop_and_collect,
            environment: Some(owner),
            metadata: FunctionMetadata::default(),
        })
        .unwrap();
    let result = heap.call(function, CallArgs::default()).unwrap();
    assert_eq!(result.get().unwrap(), Value::Object(payload));
    heap.collect().unwrap();
    stale(&heap, object);
    stale(&heap, exception);
    heap.list_items(payload).unwrap();
    drop(result);
    heap.collect().unwrap();
    stale(&heap, payload);
}
