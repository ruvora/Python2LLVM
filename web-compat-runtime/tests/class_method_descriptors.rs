use pyrustc_web_compat_runtime::*;
fn body(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let receiver = heap.native_method_receiver(environment)?;
    heap.collect()?;
    Ok(Value::Object(
        heap.tuple(vec![receiver, call.varargs[0].clone()])?,
    ))
}
fn attr(heap: &mut Heap, value: Value, name: &str) -> Value {
    heap.get_attribute(value, name).unwrap().get().unwrap()
}
#[test]
fn class_method_descriptor_has_actual_identity_and_binds_the_accessed_subtype_for_type_and_instance()
 {
    let mut heap = Heap::new();
    let class = heap
        .type_object(TypeMetadata {
            name: "Base".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let descriptor = heap
        .class_method_descriptor(class, "__class_getitem__", Some("test"), body)
        .unwrap();
    heap.set_attr(class, "__class_getitem__", Value::Object(descriptor))
        .unwrap();
    let root = heap.root(Value::Object(descriptor)).unwrap();
    let subtype = heap
        .type_object(TypeMetadata {
            name: "Derived".into(),
            module: "test".into(),
            bases: vec![class],
        })
        .unwrap();
    let _subtype = heap.root(Value::Object(subtype)).unwrap();
    let instance = heap.instance(subtype).unwrap();
    let _instance = heap.root(Value::Object(instance)).unwrap();
    assert_eq!(
        heap.kind(descriptor).unwrap(),
        ObjectKind::ClassMethodDescriptor
    );
    assert_eq!(
        heap.type_metadata(heap.type_of(&Value::Object(descriptor)).unwrap())
            .unwrap()
            .name,
        "classmethod_descriptor"
    );
    for (owner, value) in [
        (class, Value::Object(class)),
        (subtype, Value::Object(subtype)),
        (subtype, Value::Object(instance)),
    ] {
        let method = attr(&mut heap, value, "__class_getitem__");
        assert_eq!(
            heap.type_metadata(heap.type_of(&method).unwrap())
                .unwrap()
                .name,
            "builtin_function_or_method"
        );
        assert_eq!(
            attr(&mut heap, method.clone(), "__self__"),
            Value::Object(owner)
        );
        assert_eq!(attr(&mut heap, method.clone(), "__module__"), Value::None);
        let result = heap
            .call(
                method.object().unwrap(),
                CallArgs {
                    arguments: vec![Argument::Positional(Value::from(7))],
                },
            )
            .unwrap();
        assert_eq!(
            heap.tuple_items(result.get().unwrap().object().unwrap())
                .unwrap(),
            vec![Value::Object(owner), Value::from(7)]
        );
    }
    let direct = heap
        .call(
            descriptor,
            CallArgs {
                arguments: vec![
                    Argument::Positional(Value::Object(subtype)),
                    Argument::Positional(Value::from(9)),
                ],
            },
        )
        .unwrap();
    assert_eq!(
        heap.tuple_items(direct.get().unwrap().object().unwrap())
            .unwrap(),
        vec![Value::Object(subtype), Value::from(9)]
    );
    assert!(
        matches!(heap.bind_method_descriptor(descriptor,Value::from(1)),Err(RuntimeError::TypeError(message))if message=="descriptor '__class_getitem__' for type 'Base' needs a type, not a 'int' as arg 2")
    );
    assert_eq!(
        attr(&mut heap, Value::Object(descriptor), "__objclass__"),
        Value::Object(class)
    );
    heap.collect().unwrap();
    assert!(heap.kind(class).is_ok());
    assert!(
        heap.instance(
            heap.builtin_type(BuiltinType::ClassMethodDescriptor)
                .unwrap()
        )
        .is_err()
    );
    drop(root);
}
