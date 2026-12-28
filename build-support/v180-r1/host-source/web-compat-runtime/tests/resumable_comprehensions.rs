use pyrustc_web_compat_runtime::*;
fn h(root: &RootGuard) -> ObjectHandle {
    root.get().unwrap().object().unwrap()
}
fn rooted(heap: &Heap, value: ObjectHandle) -> RootGuard {
    heap.root(Value::Object(value)).unwrap()
}

fn resume(
    heap: &mut Heap,
    owner: ObjectHandle,
    input: ResumeInput,
) -> RuntimeResult<ResumeOutcome> {
    resume_input_value(heap, input)?;
    let frame = heap.get_frame(0)?;
    let frame = frame.get()?.object().unwrap();
    let locals = heap.frame_info(frame)?.locals;
    match heap.resumable_pc(owner)? {
        0 => {
            let before = heap.frame_info(frame)?;
            let outer =
                heap.begin_resumable_comprehension(owner, vec!["item".into(), "new".into()])?;
            heap.resumable_set_temp(owner, 0, outer.get()?)?;
            assert_eq!(heap.frame_info(frame)?.id, before.id);
            assert_eq!(heap.frame_info(frame)?.code, before.code);
            assert_eq!(heap.get_frame(0)?.get()?, Value::Object(frame));
            let marker = heap.resumable_get_temp(owner, 2)?;
            heap.locals_set(locals, Value::from("item"), marker.clone())?;
            let inner = heap.begin_resumable_comprehension(owner, vec!["item".into()])?;
            heap.resumable_set_temp(owner, 1, inner.get()?)?;
            heap.locals_set(locals, Value::from("item"), Value::from("nested"))?;
            heap.resumable_set_temp(owner, 3, Value::Object(heap.locals_cell(locals, "item")?))?;
            heap.resumable_set_pc(owner, 1)?;
            heap.collect()?;
            Ok(if heap.kind(owner)? == ObjectKind::Generator {
                ResumeOutcome::Yield(marker)
            } else {
                ResumeOutcome::AwaitYield(marker)
            })
        }
        1 => {
            assert_eq!(
                heap.locals_get(locals, &Value::from("item"))?,
                Some(Value::from("nested"))
            );
            let inner = heap.resumable_get_temp(owner, 1)?.object().unwrap();
            heap.end_resumable_comprehension(inner)?;
            heap.end_resumable_comprehension(inner)?;
            assert_eq!(
                heap.locals_get(locals, &Value::from("item"))?,
                Some(heap.resumable_get_temp(owner, 2)?)
            );
            let outer = heap.resumable_get_temp(owner, 0)?.object().unwrap();
            heap.end_resumable_comprehension(outer)?;
            assert_eq!(heap.frame_info(frame)?.locals, locals);
            assert!(heap.frame_info(frame)?.optimized);
            assert!(heap.locals_get(locals, &Value::from("new"))?.is_none());
            let value = heap.locals_get(locals, &Value::from("item"))?.unwrap();
            heap.resumable_clear_temp(owner, 0)?;
            heap.resumable_clear_temp(owner, 1)?;
            heap.resumable_set_pc(owner, 2)?;
            Ok(ResumeOutcome::Return(value))
        }
        _ => unreachable!(),
    }
}
fn owner(
    heap: &Heap,
    tag: i64,
    coroutine: bool,
) -> (RootGuard, ObjectHandle, ObjectHandle, ObjectHandle) {
    let globals = heap.module("resumable_comprehensions").unwrap();
    let locals = heap.locals_storage(vec!["item".into()]).unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "Saved".into(),
            module: "test".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
        })
        .unwrap();
    let saved = heap.instance(class).unwrap();
    heap.set_attr(saved, "tag", Value::from(tag)).unwrap();
    heap.locals_set(locals, Value::from("item"), Value::Object(saved))
        .unwrap();
    let old_cell = heap.locals_cell(locals, "item").unwrap();
    let mut code = NativeCodeMetadata::new("resumable_comprehensions.py", "body", "body", 1);
    code.flags = if coroutine { 131 } else { 35 };
    code.varnames = vec!["item".into(), "new".into()];
    let owner = if coroutine {
        heap.coroutine_new_resumable(resume, code, globals, locals, 0, 4)
    } else {
        heap.generator_new_resumable(resume, code, globals, locals, 0, 4)
    }
    .unwrap();
    heap.resumable_set_temp(owner, 2, Value::from(tag)).unwrap();
    (rooted(heap, owner), locals, saved, old_cell)
}
fn finished(heap: &Heap, error: RuntimeError) -> Value {
    let RuntimeError::Raised(error) = error else {
        panic!("expected StopIteration")
    };
    assert!(
        heap.exception_matches(
            error,
            heap.builtin_type(BuiltinType::StopIteration).unwrap()
        )
        .unwrap()
    );
    let value = heap.exception_info(error).unwrap().value;
    heap.clear_exception(error).unwrap();
    value
}

#[test]
fn nested_generator_scopes_restore_cells_and_frame_and_can_interleave_independent_owners() {
    let heap = Heap::new();
    let (a, al, av, ac) = owner(&heap, 1, false);
    let (b, bl, bv, bc) = owner(&heap, 2, false);
    let af = heap.generator_info(h(&a)).unwrap().frame.unwrap();
    let bf = heap.generator_info(h(&b)).unwrap().frame.unwrap();
    let _frames = [rooted(&heap, af), rooted(&heap, bf)];
    assert_eq!(
        heap.generator_next(h(&a)).unwrap().get().unwrap(),
        Value::from(1)
    );
    assert_eq!(
        heap.generator_next(h(&b)).unwrap().get().unwrap(),
        Value::from(2)
    );
    let capture = heap.resumable_get_temp(h(&a), 3).unwrap().object().unwrap();
    let capture = rooted(&heap, capture);
    heap.collect().unwrap();
    assert_eq!(heap.kind(av).unwrap(), ObjectKind::Instance);
    assert_eq!(heap.kind(bv).unwrap(), ObjectKind::Instance);
    assert_eq!(heap.collect().unwrap().frames, 0);
    let state = heap.resumable_get_temp(h(&a), 0).unwrap().object().unwrap();
    let state = rooted(&heap, state);
    assert!(
        heap.end_resumable_comprehension(h(&state)).is_err(),
        "suspended owners cannot mutate bindings from an unrelated host frame"
    );
    assert_eq!(
        finished(&heap, heap.generator_next(h(&a)).err().unwrap()),
        Value::Object(av)
    );
    assert_eq!(heap.locals_cell(al, "item").unwrap(), ac);
    assert_eq!(
        heap.locals_get(bl, &Value::from("item")).unwrap(),
        Some(Value::from("nested"))
    );
    heap.end_resumable_comprehension(h(&state)).unwrap();
    assert_eq!(
        heap.cell_get(h(&capture)).unwrap(),
        Some(Value::from("nested"))
    );
    assert_eq!(
        finished(&heap, heap.generator_next(h(&b)).err().unwrap()),
        Value::Object(bv)
    );
    assert_eq!(heap.locals_cell(bl, "item").unwrap(), bc);
    assert_eq!(heap.frame_info(af).unwrap().locals, al);
    assert_eq!(heap.frame_info(bf).unwrap().locals, bl);
}
#[test]
fn actual_coroutine_suspension_keeps_only_owner_traced_state_and_restores_on_resume() {
    let heap = Heap::new();
    let (owner, locals, saved, old_cell) = owner(&heap, 8, true);
    let id = h(&owner);
    let iterator = get_await_iterator(&heap, Value::Object(id)).unwrap();
    assert!(matches!(
        resume_await_step(
            &heap,
            &iterator.get().unwrap(),
            ResumeInput::Send(Value::None)
        )
        .unwrap(),
        AwaitStep::Yield(Value::Int(_))
    ));
    heap.collect().unwrap();
    assert_eq!(heap.kind(saved).unwrap(), ObjectKind::Instance);
    assert_ne!(heap.locals_cell(locals, "item").unwrap(), old_cell);
    assert!(
        matches!(resume_await_step(&heap,&iterator.get().unwrap(),ResumeInput::Send(Value::None)).unwrap(),AwaitStep::Return(Value::Object(value)) if value==saved)
    );
    assert_eq!(heap.locals_cell(locals, "item").unwrap(), old_cell);
}
#[test]
fn abandoning_owner_and_opaque_state_reclaims_cycles_instead_of_leaking_global_scope_roots() {
    let heap = Heap::new();
    let (owner, _locals, saved, old_cell) = owner(&heap, 3, false);
    let id = h(&owner);
    let weak_owner = heap.weak_reference(id).unwrap();
    let weak_saved = heap.weak_reference(saved).unwrap();
    heap.generator_next(id).unwrap();
    let state = heap.resumable_get_temp(id, 0).unwrap().object().unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.kind(old_cell).unwrap(), ObjectKind::Cell);
    assert_eq!(heap.kind(state).unwrap(), ObjectKind::ComprehensionState);
    drop(owner);
    heap.collect().unwrap();
    assert_eq!(
        heap.weak_reference_target(h(&weak_owner))
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
    assert_eq!(
        heap.weak_reference_target(h(&weak_saved))
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
    assert!(matches!(
        heap.kind(state),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        heap.kind(old_cell),
        Err(RuntimeError::StaleHandle(_))
    ));
}
