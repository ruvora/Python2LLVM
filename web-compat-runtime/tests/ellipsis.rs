use pyrustc_web_compat_runtime::*;
#[test]
fn ellipsis_is_a_per_heap_strong_singleton_with_actual_type_constructor_and_builtin_identity() {
    let mut heap = Heap::new();
    let value = heap.ellipsis().unwrap();
    assert_eq!(heap.ellipsis().unwrap(), value);
    heap.collect().unwrap();
    assert_eq!(heap.kind(value).unwrap(), ObjectKind::Ellipsis);
    let class = heap.builtin_type(BuiltinType::EllipsisType).unwrap();
    assert_eq!(heap.type_of(&Value::Object(value)).unwrap(), class);
    assert_eq!(heap.type_metadata(class).unwrap().name, "ellipsis");
    assert_eq!(heap.type_metadata(class).unwrap().module, "builtins");
    assert_eq!(
        heap.call(class, CallArgs::default())
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(value)
    );
    assert_eq!(
        heap.dict_get(heap.builtins().unwrap(), &Value::from("Ellipsis"))
            .unwrap(),
        Some(Value::Object(value))
    );
    assert!(truthy(&heap, &Value::Object(value)).unwrap());
    assert_eq!(
        heap.get_attribute(Value::Object(value), "__class__")
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(class)
    );
    assert_eq!(
        heap.get_attribute(Value::Object(value), "__doc__")
            .unwrap()
            .get()
            .unwrap(),
        Value::from("The type of the Ellipsis singleton.")
    );
    let mut arguments = CallArgs::default();
    arguments.positional(Value::from(1));
    assert!(
        matches!(heap.call(class,arguments),Err(RuntimeError::TypeError(message)) if message=="EllipsisType takes no arguments")
    );
    let mut arguments = CallArgs::default();
    arguments.keyword("x", Value::from(1));
    assert!(
        matches!(heap.call(class,arguments),Err(RuntimeError::TypeError(message)) if message=="EllipsisType takes no arguments")
    );
    assert!(matches!(
        heap.get_attribute(Value::Object(value), "__dict__"),
        Err(RuntimeError::AttributeMissing { .. })
    ));
    let error = heap
        .set_attribute(Value::Object(value), "value", Value::from(1))
        .unwrap_err();
    let RuntimeError::Raised(exception) = error else {
        panic!("{error:?}")
    };
    let info = heap.exception_info(exception).unwrap();
    assert_eq!(
        info.arguments,
        vec![Value::from(
            "'ellipsis' object has no attribute 'value' and no __dict__ for setting new attributes"
        )]
    );
    assert_eq!(info.attribute_name, Some(Value::from("value")));
    assert_eq!(info.attribute_obj, Some(Value::Object(value)));
    heap.clear_exception(exception).unwrap();
    assert!(matches!(
        heap.delete_attribute(Value::Object(value), "x"),
        Err(RuntimeError::AttributeMissing { .. })
    ));
    assert!(heap.instance(class).is_err());
    assert!(
        matches!(heap.type_object(TypeMetadata{name:"Derived".into(),module:"test".into(),bases:vec![class]}),Err(RuntimeError::TypeError(message)) if message=="type 'ellipsis' is not an acceptable base type")
    );
}
