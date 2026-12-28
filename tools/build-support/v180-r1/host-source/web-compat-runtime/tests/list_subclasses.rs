use pyrustc_web_compat_runtime::*;
fn root(heap: &Heap, h: ObjectHandle) -> RootGuard {
    heap.root(Value::Object(h)).unwrap()
}
fn h(root: &RootGuard) -> ObjectHandle {
    root.get().unwrap().object().unwrap()
}
fn subtype(heap: &mut Heap, name: &str, slots: Option<Vec<Value>>) -> RootGuard {
    let ns = heap.dict().unwrap();
    let _ns = root(heap, ns);
    if let Some(slots) = slots {
        let slots = heap.tuple(slots).unwrap();
        heap.dict_set(ns, Value::from("__slots__"), Value::Object(slots))
            .unwrap();
    }
    let base = heap.builtin_type(BuiltinType::List).unwrap();
    heap.type_new(name.into(), "fixture".into(), vec![base], ns, None, vec![])
        .unwrap()
}
fn args(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn method(
    heap: &Heap,
    code: NativeCode,
    env: Option<ObjectHandle>,
    names: &[&str],
) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment: env,
        metadata: FunctionMetadata {
            signature: Signature {
                parameters: names
                    .iter()
                    .map(|n| Parameter::required(n, ParameterKind::PositionalOnly))
                    .collect(),
                ..Default::default()
            },
            ..Default::default()
        },
    })
    .unwrap()
}

#[test]
fn list_slots_dictionary_and_items_are_separate_traced_native_storage() {
    let mut heap = Heap::new();
    let c = subtype(&mut heap, "Slotted", Some(vec![Value::from("cache")]));
    let item_class = heap
        .type_object(TypeMetadata {
            name: "Item".into(),
            module: "fixture".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
        })
        .unwrap();
    let _item_class = root(&heap, item_class);
    let old = heap.instance(item_class).unwrap();
    let cached = heap.instance(item_class).unwrap();
    let weak_old = heap.weak_reference(old).unwrap();
    let weak_cached = heap.weak_reference(cached).unwrap();
    let value = heap.list_subtype(h(&c), vec![Value::Object(old)]).unwrap();
    let value = root(&heap, value);
    assert_eq!(heap.kind(h(&value)).unwrap(), ObjectKind::List);
    assert_eq!(heap.type_of(&value.get().unwrap()).unwrap(), h(&c));
    heap.set_attribute(value.get().unwrap(), "cache", Value::Object(cached))
        .unwrap();
    assert!(
        heap.get_attribute(value.get().unwrap(), "__dict__")
            .is_err()
    );
    heap.list_replace(h(&value), vec![Value::from(4)]).unwrap();
    heap.list_append(h(&value), Value::from(5)).unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.weak_reference_target(h(&weak_old))
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
    assert_eq!(
        heap.weak_reference_target(h(&weak_cached))
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(cached)
    );
    assert_eq!(
        heap.get_attribute(value.get().unwrap(), "cache")
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(cached)
    );
    let mut snapshot = heap.list_items(h(&value)).unwrap();
    snapshot.clear();
    assert_eq!(
        heap.list_items(h(&value)).unwrap(),
        vec![Value::from(4), Value::from(5)]
    );
    let target = h(&value);
    drop(value);
    drop(c);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(target),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert_eq!(
        heap.weak_reference_target(h(&weak_cached))
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
}
#[test]
fn list_init_self_extend_and_inplace_mutation_preserve_actual_subtype_and_dictionary() {
    let mut heap = Heap::new();
    let c = subtype(&mut heap, "L", None);
    let input = heap.tuple(vec![Value::from(1), Value::from(2)]).unwrap();
    let value = heap.call(h(&c), args(vec![Value::Object(input)])).unwrap();
    let owner = h(&value);
    heap.set_attribute(value.get().unwrap(), "label", Value::from(42))
        .unwrap();
    let result = inplace_operation(
        &heap,
        value.get().unwrap(),
        value.get().unwrap(),
        BinaryOperator::Add,
    )
    .unwrap();
    assert_eq!(result, value.get().unwrap());
    assert_eq!(
        heap.list_items(owner).unwrap(),
        vec![
            Value::from(1),
            Value::from(2),
            Value::from(1),
            Value::from(2)
        ]
    );
    let init = heap
        .get_attribute(value.get().unwrap(), "__init__")
        .unwrap();
    heap.call(h(&init), args(vec![value.get().unwrap()]))
        .unwrap();
    assert!(heap.list_items(owner).unwrap().is_empty());
    assert_eq!(
        heap.get_attribute(value.get().unwrap(), "label")
            .unwrap()
            .get()
            .unwrap(),
        Value::from(42)
    );
    let dict = heap
        .get_attribute(value.get().unwrap(), "__dict__")
        .unwrap();
    heap.dict_set(h(&dict), Value::from("cycle"), value.get().unwrap())
        .unwrap();
    let weak = heap.weak_reference(owner).unwrap();
    drop(init);
    drop(dict);
    drop(value);
    drop(c);
    heap.collect().unwrap();
    assert_eq!(
        heap.weak_reference_target(h(&weak)).unwrap().get().unwrap(),
        Value::None
    );
}
fn mutate_index(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let list = env.unwrap();
    heap.list_append(list, Value::from(99))?;
    heap.collect()?;
    Ok(Value::from(0))
}
#[test]
fn index_callback_mutates_before_the_live_payload_is_read_and_no_borrow_spans_gc() {
    let mut heap = Heap::new();
    let c = subtype(&mut heap, "L", Some(vec![]));
    let value = heap.list_subtype(h(&c), vec![]).unwrap();
    let _value = root(&heap, value);
    let index_class = heap
        .type_object(TypeMetadata {
            name: "Index".into(),
            module: "fixture".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
        })
        .unwrap();
    let _index_class = root(&heap, index_class);
    heap.set_attr(
        index_class,
        "__index__",
        Value::Object(method(&heap, mutate_index, Some(value), &["self"])),
    )
    .unwrap();
    let index = heap.instance(index_class).unwrap();
    assert_eq!(
        get_item(&heap, Value::Object(value), Value::Object(index)).unwrap(),
        Value::from(99)
    );
    assert_eq!(heap.list_items(value).unwrap(), vec![Value::from(99)]);
}
#[test]
fn physical_list_slots_and_canonical_cycles_survive_resizing_and_class_attribute_mutation() {
    let mut heap = Heap::new();
    let c = subtype(&mut heap, "Empty", Some(vec![]));
    let value = heap.list_subtype(h(&c), vec![]).unwrap();
    let value = root(&heap, value);
    assert!(
        heap.set_attribute(value.get().unwrap(), "extra", Value::from(1))
            .is_err()
    );
    heap.set_attribute(
        c.get().unwrap(),
        "__slots__",
        Value::Object(heap.tuple(vec![Value::from("late")]).unwrap()),
    )
    .unwrap();
    assert!(
        heap.set_attribute(value.get().unwrap(), "late", Value::from(1))
            .is_err()
    );
    assert!(heap.instance(h(&c)).is_err());
    assert!(heap.weak_reference(h(&value)).is_err());
    heap.list_append(h(&value), value.get().unwrap()).unwrap();
    assert_eq!(
        representation_value(&heap, &value.get().unwrap()).unwrap(),
        "[[...]]"
    );
    let other = heap.list_subtype(h(&c), vec![]).unwrap();
    let other = root(&heap, other);
    heap.list_append(h(&other), other.get().unwrap()).unwrap();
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
