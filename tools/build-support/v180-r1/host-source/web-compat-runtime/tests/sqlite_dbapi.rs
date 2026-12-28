use pyrustc_web_compat_runtime::{
    Argument, BoundCall, CallArgs, FunctionMetadata, Heap, ModuleSpec, NativeFunction,
    ObjectHandle, RuntimeError, RuntimeResult, Signature, Value,
};

fn project_sqlite_module(
    heap: &mut Heap,
    module: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    heap.set_attr(module.unwrap(), "marker", Value::from(42))?;
    Ok(Value::None)
}

#[test]
fn compiled_sqlite_source_registration_precedes_the_native_extension() {
    let mut heap = Heap::new();
    heap.register_module(
        ModuleSpec::source("_sqlite3", "project/_sqlite3.py", ""),
        project_sqlite_module,
    )
    .unwrap();
    let module = heap.import_module("_sqlite3").unwrap().get().unwrap();
    let marker = heap.get_attribute(module, "marker").unwrap();
    assert_eq!(marker.get().unwrap(), Value::from(42));
}

fn call(
    heap: &mut Heap,
    receiver: &Value,
    name: &str,
    arguments: Vec<Value>,
) -> RuntimeResult<pyrustc_web_compat_runtime::RootGuard> {
    let method = heap.get_attribute(receiver.clone(), name)?;
    heap.call_value(
        method.get()?,
        CallArgs {
            arguments: arguments.into_iter().map(Argument::Positional).collect(),
        },
    )
}

fn collect_while_stepping(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    heap.collect()?;
    let Value::Int(number) = &arguments.varargs[0] else {
        panic!("SQLite callback integer argument");
    };
    Ok(Value::Int(number * 2))
}

#[test]
fn sqlite_callbacks_are_traced_during_step_and_released_on_close() {
    let mut heap = Heap::new();
    let module = heap.import_module("_sqlite3").unwrap();
    let connection = call(
        &mut heap,
        &module.get().unwrap(),
        "connect",
        vec![Value::from(":memory:")],
    )
    .unwrap();
    let callable = heap
        .builtin_function(NativeFunction {
            code: collect_while_stepping,
            environment: None,
            metadata: FunctionMetadata {
                name: "double".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    call(
        &mut heap,
        &connection.get().unwrap(),
        "create_function",
        vec![
            Value::from("double"),
            Value::from(1),
            Value::Object(callable),
        ],
    )
    .unwrap();
    heap.collect().unwrap();
    let cursor = call(
        &mut heap,
        &connection.get().unwrap(),
        "execute",
        vec![Value::from("select double(21)")],
    )
    .unwrap();
    let row = call(&mut heap, &cursor.get().unwrap(), "fetchone", vec![]).unwrap();
    assert_eq!(
        heap.tuple_items(row.get().unwrap().object().unwrap())
            .unwrap(),
        vec![Value::from(42)],
    );
    call(&mut heap, &connection.get().unwrap(), "close", vec![]).unwrap();
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(callable),
        Err(RuntimeError::StaleHandle(_))
    ));
}

fn collect_while_converting(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    heap.collect()?;
    Ok(Value::Object(heap.list(arguments.varargs)?))
}

#[test]
fn sqlite_fetchall_keeps_converted_cells_and_rows_live_across_callbacks() {
    let mut heap = Heap::new();
    let module = heap.import_module("_sqlite3").unwrap();
    let module_value = module.get().unwrap();
    let detect_columns = heap
        .get_attribute(module_value.clone(), "PARSE_COLNAMES")
        .unwrap();
    let connection = call(
        &mut heap,
        &module_value,
        "connect",
        vec![
            Value::from(":memory:"),
            Value::Float(5.0),
            detect_columns.get().unwrap(),
        ],
    )
    .unwrap();
    let converter = heap
        .builtin_function(NativeFunction {
            code: collect_while_converting,
            environment: None,
            metadata: FunctionMetadata {
                name: "collect_while_converting".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    call(
        &mut heap,
        &module_value,
        "register_converter",
        vec![Value::from("wrapped"), Value::Object(converter)],
    )
    .unwrap();
    let cursor = call(
        &mut heap,
        &connection.get().unwrap(),
        "execute",
        vec![Value::from(
            "select 'first' as \"a [wrapped]\", 'second' as \"b [wrapped]\" union all select 'third', 'fourth'",
        )],
    )
    .unwrap();
    let result = call(&mut heap, &cursor.get().unwrap(), "fetchall", vec![]).unwrap();
    heap.collect().unwrap();
    let rows = heap
        .list_items(result.get().unwrap().object().unwrap())
        .unwrap();
    assert_eq!(rows.len(), 2);
    let mut cells = Vec::new();
    for row in rows {
        let row = heap.tuple_items(row.object().unwrap()).unwrap();
        assert_eq!(row.len(), 2);
        for cell in row {
            let cell = heap.list_items(cell.object().unwrap()).unwrap();
            assert_eq!(cell.len(), 1);
            cells.push(cell[0].clone());
        }
    }
    assert_eq!(
        cells,
        [b"first".as_slice(), b"second", b"third", b"fourth"]
            .map(|bytes| Value::from(bytes.to_vec())),
    );
}
