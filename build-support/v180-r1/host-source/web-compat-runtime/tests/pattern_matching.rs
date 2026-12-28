use pyrustc_web_compat_runtime::*;

fn ephemeral(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.list(vec![Value::from(42)])?))
}
fn collect(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    heap.collect()?;
    Ok(Value::None)
}

#[test]
fn class_fields_survive_later_reentrant_collection_and_release_after_matching() {
    let mut heap = Heap::new();
    let class = heap
        .type_object(TypeMetadata {
            name: "Fields".into(),
            module: "test".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
        })
        .unwrap();
    let class_root = heap.root(Value::Object(class)).unwrap();
    for (name, code) in [("first", ephemeral as NativeCode), ("second", collect)] {
        let function = heap
            .function(NativeFunction {
                code,
                environment: None,
                metadata: FunctionMetadata {
                    signature: Signature {
                        varargs: Some("args".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })
            .unwrap();
        let property = heap
            .property(
                Value::Object(function),
                Value::None,
                Value::None,
                Value::None,
            )
            .unwrap();
        heap.set_attr(class, name, Value::Object(property)).unwrap();
    }
    let subject = heap.instance(class).unwrap();
    let subject_root = heap.root(Value::Object(subject)).unwrap();
    let values = match_class_values(
        &heap,
        Value::Object(subject),
        Value::Object(class),
        0,
        &["first", "second"],
    )
    .unwrap()
    .unwrap();
    heap.collect().unwrap();
    let first = values.value(0).unwrap().object().unwrap();
    assert_eq!(heap.list_items(first).unwrap(), vec![Value::from(42)]);
    assert_eq!(values.value(1).unwrap(), Value::None);
    drop(values);
    heap.collect().unwrap();
    assert!(heap.list_items(first).is_err());
    assert!(class_root.get().is_ok() && subject_root.get().is_ok());
}
