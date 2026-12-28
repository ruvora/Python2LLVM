use pyrustc_web_compat_runtime::*;
fn body(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::None)
}
fn source(heap: &Heap) -> ObjectHandle {
    heap.function(NativeFunction {
        code: body,
        environment: None,
        metadata: FunctionMetadata {
            name: "f".into(),
            ..Default::default()
        },
    })
    .unwrap()
}
#[test]
fn managed_type_parameter_tuple_is_an_actual_alias_independent_of_the_public_dictionary() {
    let mut heap = Heap::new();
    let f = source(&heap);
    let _f = heap.root(Value::Object(f)).unwrap();
    let empty = heap.function_type_parameters(f).unwrap();
    let _empty = heap.root(Value::Object(empty)).unwrap();
    assert!(heap.tuple_items(empty).unwrap().is_empty());
    assert_eq!(heap.function_type_parameters(f).unwrap(), empty);
    let public = heap.function_dictionary(f).unwrap();
    let fake = heap.tuple(vec![Value::from("public")]).unwrap();
    heap.dict_set(public, Value::from("__type_params__"), Value::Object(fake))
        .unwrap();
    assert_eq!(
        heap.get_attribute(Value::Object(f), "__type_params__")
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(empty)
    );
    let sentinel = heap.list(vec![Value::from(1)]).unwrap();
    let parameters = heap.tuple(vec![Value::Object(sentinel)]).unwrap();
    heap.set_attribute(
        Value::Object(f),
        "__type_params__",
        Value::Object(parameters),
    )
    .unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.kind(sentinel).unwrap(), ObjectKind::List);
    assert_eq!(
        heap.get_attribute(Value::Object(f), "__type_params__")
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(parameters)
    );
    assert_eq!(
        heap.dict_get(public, &Value::from("__type_params__"))
            .unwrap(),
        Some(Value::Object(fake))
    );
    for value in [Value::None, Value::from(42), Value::Object(sentinel)] {
        assert_eq!(
            heap.set_attribute(Value::Object(f), "__type_params__", value)
                .unwrap_err(),
            RuntimeError::TypeError("__type_params__ must be set to a tuple".into())
        );
    }
    assert_eq!(
        heap.delete_attribute(Value::Object(f), "__type_params__")
            .unwrap_err(),
        RuntimeError::TypeError("__type_params__ must be set to a tuple".into())
    );
    heap.set_attribute(Value::Object(f), "__type_params__", Value::Object(empty))
        .unwrap();
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(sentinel),
        Err(RuntimeError::StaleHandle(_))
    ));
}
#[test]
fn builtin_functions_do_not_acquire_a_fabricated_type_parameter_slot() {
    let mut heap = Heap::new();
    let f = heap
        .builtin_function(NativeFunction {
            code: body,
            environment: None,
            metadata: FunctionMetadata {
                name: "native".into(),
                ..Default::default()
            },
        })
        .unwrap();
    let _f = heap.root(Value::Object(f)).unwrap();
    assert!(
        heap.get_attribute(Value::Object(f), "__type_params__")
            .is_err()
    );
    let tuple = heap.tuple(vec![]).unwrap();
    assert!(
        heap.set_attribute(Value::Object(f), "__type_params__", Value::Object(tuple))
            .is_err()
    );
}
