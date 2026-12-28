use pyrustc_web_compat_runtime::*;

#[test]
fn canonical_primitive_documents_are_real_type_attributes_and_instance_aliases() {
    let mut heap = Heap::new();
    let values = [
        Value::None,
        Value::NotImplemented,
        Value::Bool(false),
        Value::from(1i64),
        Value::Float(1.5),
        Value::from("text"),
        Value::from(vec![1u8]),
    ];
    for value in values {
        let class = heap.type_of(&value).unwrap();
        let class_doc = heap.get_attribute(Value::Object(class), "__doc__").unwrap();
        let document = heap.get_attribute(value, "__doc__").unwrap();
        assert_eq!(class_doc.get().unwrap(), document.get().unwrap());
        assert!(matches!(document.get().unwrap(), Value::Unicode(_)));
    }
    assert_eq!(
        heap.get_attribute(Value::None, "__doc__")
            .unwrap()
            .get()
            .unwrap(),
        Value::from("The type of the None singleton.")
    );
    let error=heap.get_attribute(Value::None,"__isabstractmethod__").err().unwrap();
    assert!(heap.error_matches(&error,BuiltinType::AttributeError).unwrap());
    let RuntimeError::Raised(exception)=error else{panic!()};
    assert_eq!(heap.get_attribute(Value::Object(exception),"name").unwrap().get().unwrap(),Value::from("__isabstractmethod__"));
    assert_eq!(heap.get_attribute(Value::Object(exception),"obj").unwrap().get().unwrap(),Value::None);
    heap.clear_exception(exception).unwrap();
}
