use pyrustc_web_compat_runtime::*;
fn args(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn subtype(
    heap: &mut Heap,
    name: &str,
    slots: Option<Vec<Value>>,
    bases: Option<Vec<ObjectHandle>>,
) -> RootGuard {
    let ns = heap.dict().unwrap();
    let _ns = heap.root(Value::Object(ns)).unwrap();
    if let Some(slots) = slots {
        let slots = heap.tuple(slots).unwrap();
        heap.dict_set(ns, Value::from("__slots__"), Value::Object(slots))
            .unwrap();
    }
    let bases = bases.unwrap_or_else(|| vec![heap.builtin_type(BuiltinType::Tuple).unwrap()]);
    heap.type_new(name.into(), "fixture".into(), bases, ns, None, vec![])
        .unwrap()
}
fn h(root: &RootGuard) -> ObjectHandle {
    root.get().unwrap().object().unwrap()
}
fn raw(heap: &Heap, values: Vec<Value>) -> RootGuard {
    heap.root(Value::Object(heap.tuple(values).unwrap()))
        .unwrap()
}

#[test]
fn actual_tuple_payload_preserves_subtype_dictionary_elements_and_collection_edges() {
    let mut heap = Heap::new();
    let c = subtype(&mut heap, "T", None, None);
    let class = h(&c);
    let child = heap.list(vec![Value::from(7)]).unwrap();
    let value = heap
        .tuple_subtype(class, vec![Value::Object(child)])
        .unwrap();
    let value = heap.root(Value::Object(value)).unwrap();
    assert_eq!(heap.kind(h(&value)).unwrap(), ObjectKind::Tuple);
    assert_eq!(heap.type_of(&value.get().unwrap()).unwrap(), class);
    heap.set_attribute(value.get().unwrap(), "owner", value.get().unwrap())
        .unwrap();
    let dict = heap
        .get_attribute(value.get().unwrap(), "__dict__")
        .unwrap();
    assert_eq!(
        heap.dict_get(h(&dict), &Value::from("owner")).unwrap(),
        Some(value.get().unwrap())
    );
    drop(c);
    heap.collect().unwrap();
    assert_eq!(heap.kind(class).unwrap(), ObjectKind::Type);
    assert_eq!(heap.list_items(child).unwrap(), vec![Value::from(7)]);
    let mut snapshot = heap.tuple_items(h(&value)).unwrap();
    assert_eq!(snapshot, vec![Value::Object(child)]);
    snapshot.clear();
    assert_eq!(
        heap.tuple_items(h(&value)).unwrap(),
        vec![Value::Object(child)]
    );
    let target = h(&value);
    drop(value);
    drop(dict);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(target),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        heap.kind(child),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        heap.kind(class),
        Err(RuntimeError::StaleHandle(_))
    ));
}
#[test]
fn tuple_slots_are_physical_and_never_fabricate_an_ordinary_instance() {
    let mut heap = Heap::new();
    let c = subtype(&mut heap, "Empty", Some(vec![]), None);
    let object = heap.tuple_subtype(h(&c), vec![Value::from(3)]).unwrap();
    let object = heap.root(Value::Object(object)).unwrap();
    assert!(
        heap.get_attribute(object.get().unwrap(), "__dict__")
            .is_err()
    );
    assert!(
        heap.set_attribute(object.get().unwrap(), "value", Value::from(1))
            .is_err()
    );
    assert!(matches!(
        heap.instance(h(&c)),
        Err(RuntimeError::TypeError(_))
    ));
    assert!(heap.weak_reference(h(&object)).is_err());
    heap.set_attribute(
        c.get().unwrap(),
        "__slots__",
        Value::Object(heap.tuple(vec![Value::from("late")]).unwrap()),
    )
    .unwrap();
    assert!(
        heap.set_attribute(object.get().unwrap(), "late", Value::from(1))
            .is_err()
    );
    for slot in ["field", "__dict__", "__weakref__"] {
        let ns = heap.dict().unwrap();
        let _ns = heap.root(Value::Object(ns)).unwrap();
        let slots = heap.tuple(vec![Value::from(slot)]).unwrap();
        heap.dict_set(ns, Value::from("__slots__"), Value::Object(slots))
            .unwrap();
        let tuple = heap.builtin_type(BuiltinType::Tuple).unwrap();
        assert!(
            matches!(heap.type_new("Bad".into(),"test".into(),vec![tuple],ns,None,vec![]),Err(RuntimeError::TypeError(message)) if message=="nonempty __slots__ not supported for subtype of 'tuple'")
        );
    }
}
#[test]
fn tuple_construction_slice_numeric_and_structural_key_paths_keep_real_tuple_results() {
    let mut heap = Heap::new();
    let c = subtype(&mut heap, "T", None, None);
    let input = raw(&heap, vec![Value::from(1), Value::from(2)]);
    let value = heap.call(h(&c), args(vec![input.get().unwrap()])).unwrap();
    let exact = heap.builtin_type(BuiltinType::Tuple).unwrap();
    let copied = heap.call(exact, args(vec![value.get().unwrap()])).unwrap();
    assert_ne!(h(&value), h(&copied));
    assert_eq!(heap.type_of(&copied.get().unwrap()).unwrap(), exact);
    assert_eq!(
        heap.call(exact, args(vec![input.get().unwrap()]))
            .unwrap()
            .get()
            .unwrap(),
        input.get().unwrap()
    );
    let slice = get_slice(&heap, value.get().unwrap(), None, None, None).unwrap();
    let _slice = heap.root(slice.clone()).unwrap();
    assert_eq!(heap.type_of(&slice).unwrap(), exact);
    assert_eq!(
        heap.tuple_items(slice.object().unwrap()).unwrap(),
        vec![Value::from(1), Value::from(2)]
    );
    let repeated = binary_operation(
        &heap,
        value.get().unwrap(),
        Value::from(1),
        BinaryOperator::Multiply,
    )
    .unwrap();
    let _repeated = heap.root(repeated.clone()).unwrap();
    assert_ne!(repeated, value.get().unwrap());
    assert_eq!(heap.type_of(&repeated).unwrap(), exact);
    let table = heap.dict().unwrap();
    let _table = heap.root(Value::Object(table)).unwrap();
    heap.dict_set(table, value.get().unwrap(), Value::from(42))
        .unwrap();
    assert_eq!(
        heap.dict_get(table, &input.get().unwrap()).unwrap(),
        Some(Value::from(42))
    );
    assert_eq!(
        heap.dict_get(table, &copied.get().unwrap()).unwrap(),
        Some(Value::from(42))
    );
}
#[test]
fn inherited_tuple_repr_and_comparison_stop_real_container_cycles_without_recursing() {
    let mut heap = Heap::new();
    let c = subtype(&mut heap, "T", Some(vec![]), None);
    let list = heap.list(vec![]).unwrap();
    let value = heap
        .tuple_subtype(h(&c), vec![Value::Object(list)])
        .unwrap();
    let value = heap.root(Value::Object(value)).unwrap();
    heap.list_append(list, value.get().unwrap()).unwrap();
    assert_eq!(
        representation_value(&heap, &value.get().unwrap()).unwrap(),
        "([(...)],)"
    );
    let other_list = heap.list(vec![]).unwrap();
    let other = heap
        .tuple_subtype(h(&c), vec![Value::Object(other_list)])
        .unwrap();
    let other = heap.root(Value::Object(other)).unwrap();
    heap.list_append(other_list, other.get().unwrap()).unwrap();
    assert!(matches!(
        compare_values(
            &heap,
            value.get().unwrap(),
            other.get().unwrap(),
            Comparison::Equal
        ),
        Err(RuntimeError::Unsupported(_))
    ));
}

fn custom_init(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = call.get("self").unwrap().clone();
    let h = value.object().unwrap();
    assert_eq!(heap.kind(h)?, ObjectKind::Tuple);
    heap.set_attribute(value, "initialized", Value::Bool(true))?;
    heap.collect()?;
    assert_eq!(heap.tuple_items(h)?, vec![Value::from(1), Value::from(2)]);
    Ok(Value::None)
}
#[test]
fn class_call_initializes_an_actual_tuple_subtype_and_roots_it_during_callback_gc() {
    let mut heap = Heap::new();
    let c = subtype(&mut heap, "WithInit", None, None);
    let function = heap
        .function(NativeFunction {
            code: custom_init,
            environment: None,
            metadata: FunctionMetadata {
                signature: Signature {
                    parameters: vec![
                        Parameter::required("self", ParameterKind::PositionalOnly),
                        Parameter::required("source", ParameterKind::PositionalOnly),
                    ],
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.set_attribute(c.get().unwrap(), "__init__", Value::Object(function))
        .unwrap();
    let input = raw(&heap, vec![Value::from(1), Value::from(2)]);
    let value = heap.call(h(&c), args(vec![input.get().unwrap()])).unwrap();
    assert_eq!(
        heap.get_attribute(value.get().unwrap(), "initialized")
            .unwrap()
            .get()
            .unwrap(),
        Value::Bool(true)
    );
}
