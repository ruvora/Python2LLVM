use pyrustc_web_compat_runtime::*;
fn class(heap: &Heap, name: &str, slots: Option<Value>) -> ObjectHandle {
    let ns = heap.dict().unwrap();
    if let Some(slots) = slots {
        heap.dict_set(ns, Value::from("__slots__"), slots).unwrap();
    }
    heap.clone()
        .type_new(
            name.into(),
            "test".into(),
            vec![heap.builtin_type(BuiltinType::Int).unwrap()],
            ns,
            None,
            vec![],
        )
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap()
}
fn make(heap: &Heap, class: ObjectHandle, value: Value) -> RootGuard {
    heap.clone()
        .call(
            class,
            CallArgs {
                arguments: vec![Argument::Positional(value)],
            },
        )
        .unwrap()
}
#[test]
fn actual_int_subtype_payload_dictionary_alias_identity_and_numeric_keys_are_preserved() {
    let heap = Heap::new();
    let class = class(&heap, "Number", None);
    let value = make(&heap, class, Value::from(7));
    let h = value.get().unwrap().object().unwrap();
    assert_eq!(heap.kind(h).unwrap(), ObjectKind::IntSubclass);
    assert_eq!(heap.type_of(&value.get().unwrap()).unwrap(), class);
    assert_eq!(
        heap.native_integer(&value.get().unwrap()).unwrap(),
        Some(7.into())
    );
    heap.clone()
        .set_attribute(value.get().unwrap(), "label", Value::from("shared"))
        .unwrap();
    let dictionary = heap.instance_dictionary(h).unwrap();
    assert_eq!(
        heap.dict_get(dictionary, &Value::from("label")).unwrap(),
        Some(Value::from("shared"))
    );
    assert_eq!(
        add(&heap, value.get().unwrap(), Value::from(1)).unwrap(),
        Value::from(8)
    );
    assert_eq!(
        binary_operation(
            &heap,
            value.get().unwrap(),
            Value::from(3),
            BinaryOperator::BitAnd
        )
        .unwrap(),
        Value::from(3)
    );
    assert_eq!(string_value(&heap, &value.get().unwrap()).unwrap(), "7");
    let map = heap.dict().unwrap();
    let _map = heap.root(Value::Object(map)).unwrap();
    heap.dict_set(map, value.get().unwrap(), Value::from("first"))
        .unwrap();
    heap.dict_set(map, Value::from(7), Value::from("updated"))
        .unwrap();
    assert_eq!(
        heap.dict_items(map).unwrap(),
        vec![(value.get().unwrap(), Value::from("updated"))]
    );
    assert!(heap.weak_reference(h).is_err());
    assert!(heap.instance(class).is_err());
    assert!(
        matches!(heap.clone().call(heap.builtin_type(BuiltinType::Int).unwrap(),CallArgs{arguments:vec![Argument::Keyword("x".into(),Value::from(3))]}),Err(RuntimeError::TypeError(message))if message=="int() got an unexpected keyword argument 'x'")
    );
}
#[test]
fn integer_layout_has_real_empty_slots_nonempty_rejection_and_immutable_integer_payload() {
    let heap = Heap::new();
    let empty = heap.tuple(vec![]).unwrap();
    let class = class(&heap, "Empty", Some(Value::Object(empty)));
    let value = make(&heap, class, Value::from(11));
    let h = value.get().unwrap().object().unwrap();
    assert!(matches!(
        heap.instance_dictionary(h),
        Err(RuntimeError::AttributeMissing { .. })
    ));
    assert!(heap.set_attr(h, "field", Value::from(1)).is_err());
    assert!(heap.weak_reference(h).is_err());
    let slots = heap.tuple(vec![Value::from("field")]).unwrap();
    let ns = heap.dict().unwrap();
    heap.dict_set(ns, Value::from("__slots__"), Value::Object(slots))
        .unwrap();
    assert!(
        matches!(heap.clone().type_new("Invalid".into(),"test".into(),vec![heap.builtin_type(BuiltinType::Int).unwrap()],ns,None,vec![]),Err(RuntimeError::TypeError(message))if message=="nonempty __slots__ not supported for subtype of 'int'")
    );
    assert_eq!(
        heap.native_integer(&value.get().unwrap()).unwrap(),
        Some(11.into())
    );
}
#[test]
fn native_int_descriptors_ignore_dictionary_shadow_and_layout_compatible_class_assignment_is_real()
{
    let heap = Heap::new();
    let first = class(&heap, "First", None);
    let second = class(&heap, "Second", None);
    let value = make(&heap, first, Value::from(5));
    let h = value.get().unwrap().object().unwrap();
    heap.set_attr(h, "real", Value::from(99)).unwrap();
    heap.set_attr(h, "label", Value::from("survives")).unwrap();
    assert_eq!(
        heap.clone()
            .get_attribute(value.get().unwrap(), "real")
            .unwrap()
            .get()
            .unwrap(),
        Value::from(5)
    );
    heap.clone()
        .set_attribute(value.get().unwrap(), "__class__", Value::Object(second))
        .unwrap();
    assert_eq!(heap.type_of(&value.get().unwrap()).unwrap(), second);
    assert_eq!(
        heap.get_attr(h, "label").unwrap(),
        Some(Value::from("survives"))
    );
    assert_eq!(
        heap.native_integer(&value.get().unwrap()).unwrap(),
        Some(5.into())
    );
    let dict = heap.dict().unwrap();
    heap.clone()
        .set_attribute(value.get().unwrap(), "__dict__", Value::Object(dict))
        .unwrap();
    assert_eq!(heap.instance_dictionary(h).unwrap(), dict);
}
#[test]
fn unreachable_integer_dictionary_cycles_are_collected_and_rooted_aliases_survive() {
    let heap = Heap::new();
    let class = class(&heap, "Cyclic", None);
    let value = make(&heap, class, Value::from(23));
    let h = value.get().unwrap().object().unwrap();
    let dictionary = heap.instance_dictionary(h).unwrap();
    heap.dict_set(dictionary, Value::from("self"), value.get().unwrap())
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.kind(h).unwrap(), ObjectKind::IntSubclass);
    drop(value);
    heap.collect().unwrap();
    assert!(matches!(heap.kind(h), Err(RuntimeError::StaleHandle(_))));
    assert!(matches!(
        heap.kind(dictionary),
        Err(RuntimeError::StaleHandle(_))
    ));
}

fn iterator_self(_: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(call.get("self").unwrap().clone())
}
fn pair_and_collect(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let environment = environment.unwrap();
    if let Some(pair) = heap.remove_attr(environment, "pair")? {
        heap.collect()?;
        return Ok(pair);
    }
    heap.collect()?;
    Err(heap.raise(heap.builtin_exception(BuiltinType::StopIteration, vec![], None)?)?)
}
#[test]
fn canonical_dict_constructor_roots_fresh_receiver_and_keeps_collected_pair_payloads() {
    let mut heap = Heap::new();
    let env = heap.module("pairs").unwrap();
    let key_class = heap
        .type_object(TypeMetadata {
            name: "Key".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let key = heap.instance(key_class).unwrap();
    let payload = heap.list(vec![Value::Object(key)]).unwrap();
    let pair = heap
        .tuple(vec![Value::Object(key), Value::Object(payload)])
        .unwrap();
    heap.set_attr(env, "pair", Value::Object(pair)).unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "Pairs".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    for (name, code) in [
        ("__iter__", iterator_self as NativeCode),
        ("__next__", pair_and_collect),
    ] {
        let method = heap
            .function(NativeFunction {
                code,
                environment: Some(env),
                metadata: FunctionMetadata {
                    signature: Signature {
                        parameters: vec![Parameter::required(
                            "self",
                            ParameterKind::PositionalOnly,
                        )],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })
            .unwrap();
        heap.set_attr(class, name, Value::Object(method)).unwrap();
    }
    let iterator = heap.instance(class).unwrap();
    let dict = heap.builtin_type(BuiltinType::Dict).unwrap();
    let result = heap
        .call(
            dict,
            CallArgs {
                arguments: vec![Argument::Positional(Value::Object(iterator))],
            },
        )
        .unwrap();
    heap.collect().unwrap();
    let result = result.get().unwrap().object().unwrap();
    assert_eq!(
        heap.dict_get(result, &Value::Object(key)).unwrap(),
        Some(Value::Object(payload))
    );
    assert_eq!(heap.list_items(payload).unwrap(), vec![Value::Object(key)]);
}
