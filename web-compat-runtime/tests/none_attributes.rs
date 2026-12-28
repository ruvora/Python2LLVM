use pyrustc_web_compat_runtime::*;

#[test]
fn actual_none_missing_attributes_preserve_cpython_payload_and_getattr_default() {
    let mut heap = Heap::new();
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/none-attributes-cpython314.json")).unwrap();
    let builtins = heap.builtins().unwrap();
    let getattr = heap
        .dict_get(builtins, &Value::from("getattr"))
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    let fallback = heap.list(vec![Value::from("fallback")]).unwrap();
    let _fallback = heap.root(Value::Object(fallback)).unwrap();
    for row in fixture["cases"].as_array().unwrap() {
        let name = row["name"].as_str().unwrap();
        let error = heap.get_attribute(Value::None, name).err().unwrap();
        assert!(
            heap.error_matches(&error, BuiltinType::AttributeError)
                .unwrap()
        );
        let RuntimeError::Raised(exception) = error else {
            panic!()
        };
        let info = heap.exception_info(exception).unwrap();
        assert_eq!(
            info.arguments,
            vec![Value::from(row["message"].as_str().unwrap())]
        );
        assert_eq!(
            heap.get_attribute(Value::Object(exception), "name")
                .unwrap()
                .get()
                .unwrap(),
            Value::from(name)
        );
        assert_eq!(
            heap.get_attribute(Value::Object(exception), "obj")
                .unwrap()
                .get()
                .unwrap(),
            Value::None
        );
        heap.clear_exception(exception).unwrap();
        let value = heap
            .call(
                getattr,
                CallArgs {
                    arguments: vec![
                        Argument::Positional(Value::None),
                        Argument::Positional(Value::from(name)),
                        Argument::Positional(Value::Object(fallback)),
                    ],
                },
            )
            .unwrap();
        assert_eq!(value.get().unwrap(), Value::Object(fallback));
    }
    assert_eq!(
        heap.get_attribute(Value::None, "__class__")
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(heap.builtin_type(BuiltinType::NoneType).unwrap())
    );
    assert!(matches!(
        heap.get_attribute(Value::None, "__bool__"),
        Err(RuntimeError::Unsupported(_))
    ));
}
