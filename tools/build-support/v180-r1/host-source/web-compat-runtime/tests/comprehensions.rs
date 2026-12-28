use pyrustc_web_compat_runtime::*;

fn function(heap: &Heap, code: NativeCode, env: ObjectHandle) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment: Some(env),
        metadata: FunctionMetadata::default(),
    })
    .unwrap()
}
fn instrument(
    heap: &Heap,
    globals: ObjectHandle,
    locals: ObjectHandle,
    optimized: bool,
) -> RuntimeResult<()> {
    let mut code = NativeCodeMetadata::new(
        "native_comprehensions.py",
        if optimized { "function" } else { "Class" },
        if optimized { "function" } else { "Class" },
        1,
    );
    code.flags = if optimized { 3 } else { 0 };
    code.varnames = vec!["item".into(), "untouched".into(), "new".into()];
    heap.set_frame_code(code, 2, 20, Value::Object(globals), Value::Object(locals))
}
fn fixture(heap: &Heap, code: NativeCode) -> (ObjectHandle, ObjectHandle, ObjectHandle) {
    let globals = heap.module("comprehension_fixture").unwrap();
    let locals = heap
        .locals_storage_layout(vec![("item".into(), false), ("untouched".into(), true)])
        .unwrap();
    let child = heap.list(vec![Value::from("old child")]).unwrap();
    heap.locals_set(locals, Value::from("item"), Value::Object(child))
        .unwrap();
    heap.locals_set(locals, Value::from("untouched"), Value::from(8i64))
        .unwrap();
    let env = heap
        .tuple(vec![Value::Object(globals), Value::Object(locals)])
        .unwrap();
    (function(heap, code, env), locals, child)
}
fn parts(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<(ObjectHandle, ObjectHandle)> {
    let parts = heap.tuple_items(env.unwrap())?;
    Ok((parts[0].object().unwrap(), parts[1].object().unwrap()))
}
fn cell_value(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    heap.cell_get(env.unwrap())?
        .ok_or_else(|| RuntimeError::ValueError("empty captured cell".into()))
}
fn shared_frame(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let (globals, locals) = parts(heap, env)?;
    instrument(heap, globals, locals, true)?;
    let before = heap.get_frame(0)?;
    let before_handle = before.get()?.object().unwrap();
    let before_info = heap.frame_info(before_handle)?;
    let proxy = heap.frame_locals(before_handle)?;
    let proxy_handle = proxy.get()?.object().unwrap();
    let untouched = heap.locals_cell(locals, "untouched")?;
    let guard = heap.begin_comprehension(
        Some(locals),
        vec!["item".into(), "new".into(), "item".into()],
    )?;
    assert_eq!(guard.locals(), locals);
    assert_eq!(heap.get_frame(0)?.get()?, before.get()?);
    let inside = heap.frame_info(before_handle)?;
    assert_eq!(inside.id, before_info.id);
    assert_eq!(inside.code, before_info.code);
    assert_eq!(inside.globals, before_info.globals);
    assert_eq!(inside.builtins, before_info.builtins);
    assert_eq!(heap.collect()?.frames, 1);
    assert_eq!(heap.locals_cell(locals, "untouched")?, untouched);
    assert!(heap.locals_get(locals, &Value::from("item"))?.is_none());
    heap.locals_set(locals, Value::from("item"), Value::from(1i64))?;
    heap.locals_set(locals, Value::from("new"), Value::from(2i64))?;
    heap.locals_set(locals, Value::from("untouched"), Value::from(9i64))?;
    assert_eq!(
        heap.frame_local_get(proxy_handle, &Value::from("item"))?,
        Value::from(1i64)
    );
    let fresh_cell = heap.locals_cell(locals, "item")?;
    let closure = function(heap, cell_value, fresh_cell);
    let closure_root = heap.root(Value::Object(closure))?;
    heap.collect()?;
    heap.set_frame_line(7, 70)?;
    drop(guard);
    assert_eq!(heap.frame_info(before_handle)?.lineno, 7);
    assert_eq!(
        heap.locals_get(locals, &Value::from("untouched"))?,
        Some(Value::from(9i64))
    );
    assert!(matches!(
        heap.locals_cell(locals, "new"),
        Err(RuntimeError::NameError(_))
    ));
    let original = heap
        .frame_local_get(proxy_handle, &Value::from("item"))?
        .object()
        .unwrap();
    assert_eq!(heap.list_items(original)?, vec![Value::from("old child")]);
    assert_ne!(heap.locals_cell(locals, "item")?, fresh_cell);
    assert_eq!(
        heap.call(closure_root.get()?.object().unwrap(), CallArgs::default())?
            .get()?,
        Value::from(1i64)
    );
    heap.set_attr(globals, "closure", Value::Object(closure))?;
    before.get()
}
#[test]
fn function_comprehension_swaps_only_target_cells_and_preserves_same_frame_and_captures() {
    let mut heap = Heap::new();
    let (callback, locals, child) = fixture(&heap, shared_frame);
    let root = heap.call(callback, CallArgs::default()).unwrap();
    let frame = root.get().unwrap().object().unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.frame_info(frame).unwrap().locals, locals);
    assert_eq!(
        heap.locals_get(locals, &Value::from("item")).unwrap(),
        Some(Value::Object(child))
    );
    assert_eq!(
        heap.list_items(child).unwrap(),
        vec![Value::from("old child")]
    );
    assert_eq!(heap.collect().unwrap().frames, 0);
}
fn nested(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let (globals, locals) = parts(heap, env)?;
    instrument(heap, globals, locals, true)?;
    let outer = heap.begin_comprehension(Some(locals), vec!["item".into()])?;
    heap.locals_set(locals, Value::from("item"), Value::from(1i64))?;
    let outer_cell = heap.locals_cell(locals, "item")?;
    {
        let inner = heap.begin_comprehension(Some(locals), vec!["item".into(), "new".into()])?;
        heap.locals_set(inner.locals(), Value::from("item"), Value::from(2i64))?;
        heap.collect()?;
        assert_ne!(heap.locals_cell(locals, "item")?, outer_cell);
    }
    assert_eq!(heap.locals_cell(locals, "item")?, outer_cell);
    assert_eq!(
        heap.locals_get(locals, &Value::from("item"))?,
        Some(Value::from(1i64))
    );
    let inner = heap.begin_comprehension(Some(locals), vec!["item".into()])?;
    heap.locals_set(locals, Value::from("item"), Value::from(3i64))?;
    drop(outer);
    heap.collect()?;
    assert_eq!(
        heap.locals_get(locals, &Value::from("item"))?,
        Some(Value::from(3i64))
    );
    drop(inner);
    assert!(matches!(
        heap.locals_get(locals, &Value::from("item"))?,
        Some(Value::Object(_))
    ));
    assert!(matches!(
        heap.locals_cell(locals, "new"),
        Err(RuntimeError::NameError(_))
    ));
    heap.get_frame(0)?.get()
}
#[test]
fn nested_guards_restore_cells_and_defer_out_of_order_host_drops_without_losing_gc_roots() {
    let mut heap = Heap::new();
    let (callback, _, child) = fixture(&heap, nested);
    let result = heap.call(callback, CallArgs::default()).unwrap();
    heap.collect().unwrap();
    let frame = heap
        .frame_info(result.get().unwrap().object().unwrap())
        .unwrap();
    assert_eq!(
        heap.locals_get(frame.locals, &Value::from("item")).unwrap(),
        Some(Value::Object(child))
    );
}
fn unoptimized(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let (globals, _) = parts(heap, env)?;
    let dictionary = heap.dict()?;
    heap.dict_set(dictionary, Value::from("outer"), Value::from(8i64))?;
    instrument(heap, globals, dictionary, false)?;
    let frame = heap.get_frame(0)?;
    let handle = frame.get()?.object().unwrap();
    assert_eq!(heap.frame_locals(handle)?.get()?, Value::Object(dictionary));
    let guard = heap.begin_comprehension(None, vec!["item".into()])?;
    heap.locals_set(guard.locals(), Value::from("item"), Value::from(1i64))?;
    let proxy = heap.frame_locals(handle)?;
    let proxy_handle = proxy.get()?.object().unwrap();
    assert_eq!(heap.kind(proxy_handle)?, ObjectKind::FrameLocalsProxy);
    let pairs = heap.frame_locals_pairs(proxy_handle)?;
    assert_eq!(pairs, vec![(Value::from("item"), Value::from(1i64))]);
    assert!(heap.frame_info(handle)?.optimized);
    heap.collect()?;
    drop(guard);
    assert_eq!(heap.frame_locals(handle)?.get()?, Value::Object(dictionary));
    assert!(!heap.frame_info(handle)?.optimized);
    assert!(heap.frame_locals_pairs(proxy_handle)?.is_empty());
    let error = heap
        .frame_local_get(proxy_handle, &Value::from("item"))
        .unwrap_err();
    assert!(heap.error_matches(&error, BuiltinType::KeyError)?);
    if let RuntimeError::Raised(error) = error {
        heap.clear_exception(error)?;
    }
    assert_eq!(
        heap.dict_get(dictionary, &Value::from("outer"))?,
        Some(Value::from(8i64))
    );
    // Saved proxies continue viewing this frame's persistent fast slots, not
    // the class/module dictionary, including across later comprehensions.
    heap.frame_local_set(proxy_handle, Value::from("item"), Value::from(90i64))?;
    heap.frame_local_set(proxy_handle, Value::from("extra"), Value::from(9i64))?;
    let fast = heap.frame_info(handle)?.fast_locals.unwrap();
    let second = heap.begin_comprehension(None, vec!["item".into()])?;
    assert_eq!(second.locals(), fast);
    heap.locals_set(second.locals(), Value::from("item"), Value::from(2i64))?;
    assert_eq!(
        heap.frame_local_get(proxy_handle, &Value::from("item"))?,
        Value::from(2i64)
    );
    heap.collect()?;
    drop(second);
    assert_eq!(
        heap.frame_local_get(proxy_handle, &Value::from("item"))?,
        Value::from(90i64)
    );
    assert_eq!(
        heap.frame_local_get(proxy_handle, &Value::from("extra"))?,
        Value::from(9i64)
    );
    assert_eq!(heap.dict_get(dictionary, &Value::from("item"))?, None);
    heap.set_attr(globals, "saved_proxy", Value::Object(proxy_handle))?;
    frame.get()
}
#[test]
fn module_or_class_comprehension_restores_dictionary_but_saved_proxy_retains_fast_storage() {
    let mut heap = Heap::new();
    let (callback, _, _) = fixture(&heap, unoptimized);
    let result = heap.call(callback, CallArgs::default()).unwrap();
    heap.collect().unwrap();
    let frame = heap
        .frame_info(result.get().unwrap().object().unwrap())
        .unwrap();
    assert_eq!(heap.kind(frame.locals).unwrap(), ObjectKind::Dict);
    assert_eq!(
        heap.dict_get(frame.locals, &Value::from("outer")).unwrap(),
        Some(Value::from(8i64))
    );
}
fn failing(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let (globals, locals) = parts(heap, env)?;
    instrument(heap, globals, locals, true)?;
    let guard = heap.begin_comprehension(Some(locals), vec!["item".into()])?;
    heap.locals_set(guard.locals(), Value::from("item"), Value::from(1i64))?;
    heap.set_frame_line(19, 190)?;
    Err(RuntimeError::ValueError("comprehension failed".into()))
}
#[test]
fn error_unwinding_restores_parent_binding_without_reverting_failure_source_location() {
    let mut heap = Heap::new();
    let (callback, locals, child) = fixture(&heap, failing);
    let error = heap.call(callback, CallArgs::default()).err().unwrap();
    let RuntimeError::Raised(error) = error else {
        panic!()
    };
    let traceback = heap.exception_info(error).unwrap().traceback.unwrap();
    let tb = heap.traceback_info(traceback).unwrap();
    let frame = heap.frame_info(tb.frame).unwrap();
    assert_eq!(tb.lineno, 19);
    assert_eq!(frame.locals, locals);
    assert_eq!(
        heap.locals_get(locals, &Value::from("item")).unwrap(),
        Some(Value::Object(child))
    );
    heap.collect().unwrap();
    assert_eq!(
        heap.list_items(child).unwrap(),
        vec![Value::from("old child")]
    );
    heap.clear_exception(error).unwrap();
}
fn panicking(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let (globals, locals) = parts(heap, env)?;
    instrument(heap, globals, locals, true)?;
    let _guard = heap.begin_comprehension(Some(locals), vec!["item".into()])?;
    heap.locals_set(locals, Value::from("item"), Value::from(1i64))?;
    panic!("native comprehension panic")
}
#[test]
fn panic_unwinding_restores_cells_and_registration_rejects_missing_source_or_wrong_backend() {
    let mut heap = Heap::new();
    assert!(matches!(
        heap.begin_comprehension(None, vec![]),
        Err(RuntimeError::Unsupported(_))
    ));
    let (callback, locals, child) = fixture(&heap, panicking);
    let _callback = heap.root(Value::Object(callback)).unwrap();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || heap.call(callback, CallArgs::default())
        ))
        .is_err()
    );
    heap.collect().unwrap();
    assert_eq!(
        heap.locals_get(locals, &Value::from("item")).unwrap(),
        Some(Value::Object(child))
    );
    assert_eq!(heap.collect().unwrap().frames, 0);
}

fn class_free_cells(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let (globals, _) = parts(heap, env)?;
    let namespace = heap.dict()?;
    heap.dict_set(namespace, Value::from("outer"), Value::from(99i64))?;
    let locals = heap.locals_storage(vec![])?;
    let cell = heap.cell(Some(Value::from(8i64)))?;
    heap.locals_bind_free_cell(locals, "x", cell)?;
    let mut code = NativeCodeMetadata::new(
        "native_comprehensions.py",
        "ClassFree",
        "outer.<locals>.ClassFree",
        30,
    );
    code.varnames = vec!["x".into(), "item".into()];
    code.freevars = vec!["x".into()];
    heap.set_frame_code(
        code,
        31,
        310,
        Value::Object(globals),
        Value::Object(namespace),
    )?;
    let frame = heap.get_frame(0)?;
    let frame_handle = frame.get()?.object().unwrap();
    let scope = heap.begin_comprehension(Some(locals), vec!["x".into()])?;
    assert_eq!(scope.locals(), locals);
    heap.locals_set(locals, Value::from("x"), Value::from(1i64))?;
    let proxy = heap.frame_locals(frame_handle)?;
    let proxy_handle = proxy.get()?.object().unwrap();
    assert_eq!(
        heap.frame_local_get(proxy_handle, &Value::from("x"))?,
        Value::from(1i64)
    );
    heap.collect()?;
    drop(scope);
    assert_eq!(heap.frame_info(frame_handle)?.locals, namespace);
    assert_eq!(heap.frame_info(frame_handle)?.fast_locals, Some(locals));
    assert_eq!(
        heap.frame_local_get(proxy_handle, &Value::from("x"))?,
        Value::from(8i64)
    );
    assert_eq!(heap.locals_free_cell(locals, "x")?, cell);
    let scope = heap.begin_comprehension(Some(locals), vec!["item".into()])?;
    heap.locals_set(locals, Value::from("item"), Value::from(2i64))?;
    assert_eq!(
        heap.frame_local_get(proxy_handle, &Value::from("x"))?,
        Value::from(8i64)
    );
    heap.collect()?;
    drop(scope);
    assert_eq!(
        heap.frame_locals_pairs(proxy_handle)?,
        vec![(Value::from("x"), Value::from(8i64))]
    );
    frame.get()
}
#[test]
fn class_free_cell_backend_is_distinct_from_namespace_and_preserves_shadowed_free_cell_under_gc() {
    let mut heap = Heap::new();
    let (callback, _, _) = fixture(&heap, class_free_cells);
    let frame = heap.call(callback, CallArgs::default()).unwrap();
    heap.collect().unwrap();
    let info = heap
        .frame_info(frame.get().unwrap().object().unwrap())
        .unwrap();
    assert!(!info.optimized);
    assert_eq!(heap.kind(info.locals).unwrap(), ObjectKind::Dict);
    assert_eq!(
        heap.kind(info.fast_locals.unwrap()).unwrap(),
        ObjectKind::LocalsStorage
    );
}
