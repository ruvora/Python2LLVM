use pyrustc_web_compat_runtime::*;

fn read(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _arguments: BoundCall,
) -> RuntimeResult<Value> {
    let (_, closure) = heap.closure_parts(environment.unwrap())?;
    let cell = heap.tuple_items(closure)?[0].object().unwrap();
    heap.cell_get(cell)?
        .ok_or_else(|| RuntimeError::NameError("empty closure".into()))
}
fn closure(heap: &Heap, cell: ObjectHandle) -> ObjectHandle {
    let globals = heap.module("test").unwrap();
    let _root = heap.root(Value::Object(globals)).unwrap();
    let cells = heap.tuple(vec![Value::Object(cell)]).unwrap();
    let _cells = heap.root(Value::Object(cells)).unwrap();
    let environment = heap.closure_environment(globals, cells).unwrap();
    heap.function_with_globals(
        NativeFunction {
            code: read,
            environment: Some(environment),
            metadata: FunctionMetadata::default(),
        },
        globals,
        Some(cells),
    )
    .unwrap()
}
#[test]
fn frame_layout_allocates_cells_only_for_captures_and_keeps_inline_edges_live() -> RuntimeResult<()> {
    let heap = Heap::new();
    let value = heap.list(vec![Value::from(42)])?;
    heap.enable_activity_counters()?;
    let locals = heap.locals_storage_layout(vec![
        ("ordinary".into(), false),
        ("shared".into(), true),
        ("unset".into(), false),
    ])?;
    let _locals = heap.root(Value::Object(locals))?;
    // Storage, its extras dictionary, and the one shared cell.
    assert_eq!(heap.activity_counters()?.unwrap().object_allocations, 3);
    let key = Value::from("ordinary");
    heap.locals_set(locals, key.clone(), Value::Object(value))?;
    heap.collect()?;
    assert_eq!(heap.locals_view_get(locals, &key)?, Some(Value::Object(value)));
    assert_eq!(heap.locals_view_items(locals)?, vec![(key.clone(), Value::Object(value))]);
    assert_eq!(heap.activity_counters()?.unwrap().object_allocations, 3);

    let cell = heap.locals_cell(locals, "ordinary")?;
    assert_eq!(heap.locals_cell(locals, "ordinary")?, cell);
    assert_eq!(heap.activity_counters()?.unwrap().object_allocations, 4);
    heap.cell_set(cell, Some(Value::from(9)))?;
    assert_eq!(heap.locals_get(locals, &key)?, Some(Value::from(9)));
    heap.locals_view_set(locals, key.clone(), Value::from(10))?;
    assert_eq!(heap.cell_get(cell)?, Some(Value::from(10)));
    assert_eq!(heap.locals_view_remove(locals, &key)?, Some(Value::from(10)));
    assert_eq!(heap.cell_get(cell)?, None);
    Ok(())
}

#[test]
fn indexed_access_and_borrowed_arithmetic_observe_the_shared_frame() -> RuntimeResult<()> {
    let heap = Heap::new();
    let locals = heap.locals_storage_layout(vec![("left".into(), false), ("right".into(), true)])?;
    let _locals = heap.root(Value::Object(locals))?;
    assert_eq!(heap.source_try_integer_slots(locals, 0, 1, BinaryOperator::Add)?, None);
    assert!(matches!(heap.source_load_local_slot(locals, 0), Err(RuntimeError::Raised(_))));
    heap.source_store_local_slot(locals, 0, Value::from(19))?;
    let right = heap.locals_cell(locals, "right")?;
    heap.cell_set(right, Some(Value::from(23)))?;
    assert_eq!(heap.source_try_integer_slots(locals, 0, 1, BinaryOperator::Add)?, Some(Value::from(42)));
    assert_eq!(heap.locals_view_get(locals, &Value::from("left"))?, Some(Value::from(19)));
    heap.locals_view_set(locals, Value::from("left"), Value::from(i64::MAX))?;
    assert_eq!(heap.source_try_integer_slots(locals, 0, 1, BinaryOperator::Add)?, None);
    heap.source_store_local_slot(locals, 1, Value::from("dynamic"))?;
    assert_eq!(heap.cell_get(right)?, Some(Value::from("dynamic")));
    assert_eq!(heap.source_try_integer_slots(locals, 0, 1, BinaryOperator::Add)?, None);
    assert!(heap.source_store_local_slot(locals, 2, Value::None).is_err());
    Ok(())
}

#[test]
fn cell_alias_and_local_storage_mutations_share_one_value() {
    let heap = Heap::new();
    let outer = heap
        .locals_storage(vec!["value".into(), "empty".into()])
        .unwrap();
    let _outer = heap.root(Value::Object(outer)).unwrap();
    let inner = heap.locals_storage(vec![]).unwrap();
    let _inner = heap.root(Value::Object(inner)).unwrap();
    let cell = heap.locals_cell(outer, "value").unwrap();
    heap.locals_bind_cell(inner, "value", cell).unwrap();
    heap.locals_set(outer, Value::from("value"), Value::from(42))
        .unwrap();
    assert_eq!(
        heap.locals_get(inner, &Value::from("value")).unwrap(),
        Some(Value::from(42))
    );
    heap.locals_set(inner, Value::from("value"), Value::from(99))
        .unwrap();
    assert_eq!(heap.cell_get(cell).unwrap(), Some(Value::from(99)));
    assert_eq!(
        heap.locals_items(outer).unwrap(),
        vec![(Value::from("value"), Value::from(99))]
    );
    assert_eq!(
        heap.locals_remove(inner, &Value::from("value")).unwrap(),
        Some(Value::from(99))
    );
    assert_eq!(heap.cell_get(cell).unwrap(), None);
    assert!(heap.locals_items(outer).unwrap().is_empty());
}
#[test]
fn returned_functions_retain_cells_globals_and_captured_values_across_collection() {
    let mut heap = Heap::new();
    let object = heap.list(vec![Value::from(1)]).unwrap();
    let cell = heap.cell(Some(Value::Object(object))).unwrap();
    let function = closure(&heap, cell);
    let function_root = heap.root(Value::Object(function)).unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.call(function, CallArgs::default())
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(object)
    );
    assert_eq!(heap.kind(object).unwrap(), ObjectKind::List);
    heap.cell_set(cell, Some(Value::from(3))).unwrap();
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(object),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert_eq!(
        heap.call(function, CallArgs::default())
            .unwrap()
            .get()
            .unwrap(),
        Value::from(3)
    );
    drop(function_root);
    heap.collect().unwrap();
    assert!(matches!(heap.kind(cell), Err(RuntimeError::StaleHandle(_))));
}
#[test]
fn recursive_function_cell_cycles_are_collected_without_roots() {
    let heap = Heap::new();
    let cell = heap.cell(None).unwrap();
    let function = closure(&heap, cell);
    heap.cell_set(cell, Some(Value::Object(function))).unwrap();
    assert_eq!(heap.collect().unwrap().retained, 0);
}
#[test]
fn cell_and_closure_mutation_validate_foreign_and_stale_handles_atomically() {
    let mut heap = Heap::new();
    let foreign = Heap::new();
    let foreign_value = foreign.list(vec![]).unwrap();
    let cell = heap.cell(Some(Value::from(7))).unwrap();
    let _root = heap.root(Value::Object(cell)).unwrap();
    assert!(matches!(
        heap.cell_set(cell, Some(Value::Object(foreign_value))),
        Err(RuntimeError::ForeignHeap { .. })
    ));
    assert_eq!(heap.cell_get(cell).unwrap(), Some(Value::from(7)));
    let contents = heap
        .get_attribute(Value::Object(cell), "cell_contents")
        .unwrap();
    assert_eq!(contents.get().unwrap(), Value::from(7));
    heap.set_attribute(Value::Object(cell), "cell_contents", Value::from(8))
        .unwrap();
    assert_eq!(heap.cell_get(cell).unwrap(), Some(Value::from(8)));
    let globals = heap.module("test").unwrap();
    let invalid = heap.tuple(vec![Value::from(1)]).unwrap();
    assert!(matches!(
        heap.function_with_globals(
            NativeFunction {
                code: read,
                environment: None,
                metadata: FunctionMetadata::default()
            },
            globals,
            Some(invalid)
        ),
        Err(RuntimeError::TypeError(_))
    ));
}
