use pyrustc_web_compat_runtime::*;
fn class(heap: &Heap, name: &str, bases: Vec<ObjectHandle>, slots: Option<Value>) -> ObjectHandle {
    let namespace = heap.dict().unwrap();
    if let Some(slots) = slots {
        heap.dict_set(namespace, Value::from("__slots__"), slots)
            .unwrap();
    }
    heap.clone()
        .type_new(
            name.into(),
            "slots_fixture".into(),
            bases,
            namespace,
            None,
            vec![],
        )
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap()
}
#[test]
fn empty_slots_physically_deny_dictionary_attributes_and_weak_references_and_subclasses_restore_them(
) {
    let heap = Heap::new();
    let empty = heap.tuple(vec![]).unwrap();
    let base = class(&heap, "Base", vec![], Some(Value::Object(empty)));
    let value = heap.instance(base).unwrap();
    let _value = heap.root(Value::Object(value)).unwrap();
    assert!(matches!(
        heap.instance_dictionary(value),
        Err(RuntimeError::AttributeMissing { .. })
    ));
    assert!(matches!(
        heap.clone()
            .set_attribute(Value::Object(value), "arbitrary", Value::None),
        Err(RuntimeError::AttributeMissing { .. })
    ));
    assert!(matches!(
        heap.weak_reference(value),
        Err(RuntimeError::TypeError(_))
    ));
    heap.clone()
        .set_attribute(Value::Object(base), "__slots__", Value::from("changed"))
        .unwrap();
    assert!(matches!(
        heap.set_attr(value, "arbitrary", Value::None),
        Err(RuntimeError::AttributeMissing { .. })
    ));
    let child = class(&heap, "Child", vec![base], None);
    let child = heap.instance(child).unwrap();
    let _child = heap.root(Value::Object(child)).unwrap();
    heap.clone()
        .set_attribute(Value::Object(child), "value", Value::Object(child))
        .unwrap();
    assert!(heap.weak_reference(child).is_ok());
    assert!(heap.instance_dictionary(child).is_ok());
    let child_empty = class(&heap, "ChildEmpty", vec![base], Some(Value::Object(empty)));
    let child_empty = heap.instance(child_empty).unwrap();
    assert!(heap.instance_dictionary(child_empty).is_err());
    assert!(heap.weak_reference(child_empty).is_err());
    let normal = class(&heap, "Normal", vec![], None);
    let inherited = class(&heap, "Inherited", vec![normal], Some(Value::Object(empty)));
    let inherited = heap.instance(inherited).unwrap();
    assert!(heap.instance_dictionary(inherited).is_ok());
    assert!(heap.weak_reference(inherited).is_ok());
}
fn get(heap: &Heap, h: ObjectHandle, name: &str) -> RuntimeResult<RootGuard> {
    heap.clone().get_attribute(Value::Object(h), name)
}
fn set(heap: &Heap, h: ObjectHandle, name: &str, value: Value) -> RuntimeResult<()> {
    heap.clone().set_attribute(Value::Object(h), name, value)
}
fn descriptor_call(
    heap: &Heap,
    descriptor: ObjectHandle,
    name: &str,
    values: Vec<Value>,
) -> RuntimeResult<RootGuard> {
    let method = get(heap, descriptor, name)?;
    heap.clone().call(
        method.get()?.object().unwrap(),
        CallArgs {
            arguments: values.into_iter().map(Argument::Positional).collect(),
        },
    )
}
#[test]
fn named_slots_are_real_data_descriptors_with_private_and_unicode_identifiers() {
    let heap = Heap::new();
    let names = heap
        .tuple(vec![
            Value::from("z"),
            Value::from("__x"),
            Value::from("é"),
            Value::from("a\u{301}"),
        ])
        .unwrap();
    let owner = class(&heap, "Owner", vec![], Some(Value::Object(names)));
    let instance = heap.instance(owner).unwrap();
    let _root = heap.root(Value::Object(instance)).unwrap();
    for name in ["z", "_Owner__x", "é", "a\u{301}"] {
        let descriptor = heap
            .get_attr(owner, name)
            .unwrap()
            .unwrap()
            .object()
            .unwrap();
        assert_eq!(heap.kind(descriptor).unwrap(), ObjectKind::MemberDescriptor);
        assert_eq!(
            get(&heap, descriptor, "__objclass__")
                .unwrap()
                .get()
                .unwrap(),
            Value::Object(owner)
        );
        assert_eq!(
            get(&heap, descriptor, "__name__").unwrap().get().unwrap(),
            Value::from(name)
        );
        assert!(get(&heap, instance, name).is_err());
        set(&heap, instance, name, Value::None).unwrap();
        assert_eq!(
            get(&heap, instance, name).unwrap().get().unwrap(),
            Value::None
        );
        heap.clone()
            .delete_attribute(Value::Object(instance), name)
            .unwrap();
        assert!(get(&heap, instance, name).is_err());
    }
    assert_eq!(
        heap.type_of(&get(&heap, owner, "z").unwrap().get().unwrap())
            .unwrap(),
        heap.builtin_type(BuiltinType::MemberDescriptor).unwrap()
    );
}
#[test]
fn inherited_duplicate_names_keep_independent_cells_and_saved_descriptors_survive_class_mutation() {
    let heap = Heap::new();
    let slot = heap.tuple(vec![Value::from("x")]).unwrap();
    let base = class(&heap, "Base", vec![], Some(Value::Object(slot)));
    let child = class(&heap, "Child", vec![base], Some(Value::Object(slot)));
    let instance = heap.instance(child).unwrap();
    let _root = heap.root(Value::Object(instance)).unwrap();
    let base_x = heap.get_attr(base, "x").unwrap().unwrap().object().unwrap();
    let child_x = heap
        .get_attr(child, "x")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    descriptor_call(
        &heap,
        base_x,
        "__set__",
        vec![Value::Object(instance), Value::from("base")],
    )
    .unwrap();
    set(&heap, instance, "x", Value::from("child")).unwrap();
    assert_eq!(
        descriptor_call(&heap, base_x, "__get__", vec![Value::Object(instance)])
            .unwrap()
            .get()
            .unwrap(),
        Value::from("base")
    );
    assert_eq!(
        get(&heap, instance, "x").unwrap().get().unwrap(),
        Value::from("child")
    );
    set(&heap, child, "x", Value::from("class")).unwrap();
    assert_eq!(
        get(&heap, instance, "x").unwrap().get().unwrap(),
        Value::from("class")
    );
    assert!(set(&heap, instance, "x", Value::None).is_err());
    assert_eq!(
        descriptor_call(&heap, child_x, "__get__", vec![Value::Object(instance)])
            .unwrap()
            .get()
            .unwrap(),
        Value::from("child")
    );
    let other = class(&heap, "Other", vec![], None);
    let other = heap.instance(other).unwrap();
    assert!(matches!(
        descriptor_call(&heap, base_x, "__get__", vec![Value::Object(other)]),
        Err(RuntimeError::TypeError(_))
    ));
}
#[test]
fn slots_dict_weakref_capabilities_data_precedence_and_cycles_are_real() {
    let heap = Heap::new();
    let names = heap
        .tuple(vec![
            Value::from("x"),
            Value::from("__dict__"),
            Value::from("__weakref__"),
        ])
        .unwrap();
    let owner = class(&heap, "Owner", vec![], Some(Value::Object(names)));
    let instance = heap.instance(owner).unwrap();
    let root = heap.root(Value::Object(instance)).unwrap();
    let dict = heap.instance_dictionary(instance).unwrap();
    heap.dict_set(dict, Value::from("x"), Value::from("dictionary shadow"))
        .unwrap();
    let value = heap.list(vec![Value::Object(instance)]).unwrap();
    set(&heap, instance, "x", Value::Object(value)).unwrap();
    assert_eq!(
        get(&heap, instance, "x").unwrap().get().unwrap(),
        Value::Object(value)
    );
    let weak = heap.weak_reference(instance).unwrap();
    assert_eq!(
        get(&heap, instance, "__weakref__").unwrap().get().unwrap(),
        weak.get().unwrap()
    );
    let saved = get(&heap, instance, "x").unwrap();
    heap.clone()
        .delete_attribute(Value::Object(instance), "x")
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.list_items(value).unwrap(),
        vec![Value::Object(instance)]
    );
    assert!(get(&heap, instance, "x").is_err());
    drop(saved);
    drop(root);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(instance),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        heap.kind(value),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert_eq!(
        heap.weak_reference_target(weak.get().unwrap().object().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
}
#[test]
fn independent_layouts_conflict_but_common_ancestor_and_empty_siblings_share_real_storage() {
    let heap = Heap::new();
    let slot = heap.tuple(vec![Value::from("x")]).unwrap();
    let empty = heap.tuple(vec![]).unwrap();
    let a = class(&heap, "A", vec![], Some(Value::Object(slot)));
    let b = class(&heap, "B", vec![], Some(Value::Object(slot)));
    let ns = heap.dict().unwrap();
    assert!(
        matches!(heap.clone().type_new("Bad".into(),"fixture".into(),vec![a,b],ns,None,vec![]),Err(RuntimeError::TypeError(message))if message=="multiple bases have instance lay-out conflict")
    );
    let left = class(&heap, "Left", vec![a], Some(Value::Object(empty)));
    let right = class(&heap, "Right", vec![a], Some(Value::Object(empty)));
    let joined = class(
        &heap,
        "Joined",
        vec![left, right],
        Some(Value::Object(empty)),
    );
    let instance = heap.instance(joined).unwrap();
    set(&heap, instance, "x", Value::from(17)).unwrap();
    assert_eq!(
        get(&heap, instance, "x").unwrap().get().unwrap(),
        Value::from(17)
    );
}
fn wrapped(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::None)
}
#[test]
fn native_dictionary_property_and_method_decorator_subtypes_keep_real_layout_and_traced_named_slots(
) {
    let heap = Heap::new();
    let function = heap
        .function(NativeFunction {
            code: wrapped,
            environment: None,
            metadata: FunctionMetadata {
                name: "wrapped".into(),
                qualname: "wrapped".into(),
                ..Default::default()
            },
        })
        .unwrap();
    let _f = heap.root(Value::Object(function)).unwrap();
    for (kind, expected) in [
        (BuiltinType::Dict, ObjectKind::Dict),
        (BuiltinType::Property, ObjectKind::Property),
        (BuiltinType::ClassMethod, ObjectKind::ClassMethod),
        (BuiltinType::StaticMethod, ObjectKind::StaticMethod),
    ] {
        let slots = heap.tuple(vec![Value::from("extra")]).unwrap();
        let owner = class(
            &heap,
            "Native",
            vec![heap.builtin_type(kind).unwrap()],
            Some(Value::Object(slots)),
        );
        let args = if matches!(kind, BuiltinType::ClassMethod | BuiltinType::StaticMethod) {
            vec![Argument::Positional(Value::Object(function))]
        } else {
            vec![]
        };
        let value = heap
            .clone()
            .call(owner, CallArgs { arguments: args })
            .unwrap();
        let h = value.get().unwrap().object().unwrap();
        assert_eq!(heap.kind(h).unwrap(), expected);
        assert_eq!(heap.type_of(&value.get().unwrap()).unwrap(), owner);
        let cycle = heap.list(vec![Value::Object(h)]).unwrap();
        set(&heap, h, "extra", Value::Object(cycle)).unwrap();
        heap.collect().unwrap();
        assert_eq!(
            get(&heap, h, "extra").unwrap().get().unwrap(),
            Value::Object(cycle)
        );
        assert_eq!(heap.list_items(cycle).unwrap(), vec![Value::Object(h)]);
        assert!(heap.weak_reference(h).is_err());
        if kind == BuiltinType::Dict {
            heap.dict_set(h, Value::from("extra"), Value::from("table value"))
                .unwrap();
            assert_eq!(
                get(&heap, h, "extra").unwrap().get().unwrap(),
                Value::Object(cycle)
            );
            assert!(get(&heap, h, "__dict__").is_err());
        }
        drop(value);
        heap.collect().unwrap();
        assert!(matches!(heap.kind(h), Err(RuntimeError::StaleHandle(_))));
        assert!(matches!(
            heap.kind(cycle),
            Err(RuntimeError::StaleHandle(_))
        ));
    }
}
fn names_iter(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let log = heap.get_attr(env, "log")?.unwrap().object().unwrap();
    heap.list_append(log, Value::from("iter"))?;
    let values = heap.get_attr(env, "names")?.unwrap();
    let iterator = get_iterator(heap, values)?;
    heap.set_attr(env, "names", Value::None)?;
    heap.collect()?;
    iterator.get()
}
fn names_len(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let log = heap.get_attr(env, "log")?.unwrap().object().unwrap();
    heap.list_append(log, Value::from("len"))?;
    heap.collect()?;
    Ok(Value::from(1))
}
#[test]
fn slot_declaration_callbacks_run_in_order_and_keep_class_namespace_and_iterator_alive_during_gc() {
    let heap = Heap::new();
    let env = heap.module("names").unwrap();
    let log = heap.list(vec![]).unwrap();
    let tuple = heap.tuple(vec![Value::from("field")]).unwrap();
    heap.set_attr(env, "log", Value::Object(log)).unwrap();
    heap.set_attr(env, "names", Value::Object(tuple)).unwrap();
    let names_class = class(&heap, "Names", vec![], None);
    for (name, code) in [
        ("__iter__", names_iter as NativeCode),
        ("__len__", names_len),
    ] {
        let function = heap
            .function(NativeFunction {
                code,
                environment: Some(env),
                metadata: FunctionMetadata {
                    name: name.into(),
                    qualname: name.into(),
                    signature: Signature {
                        varargs: Some("args".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })
            .unwrap();
        heap.set_attr(names_class, name, Value::Object(function))
            .unwrap();
    }
    let names = heap.instance(names_class).unwrap();
    let owner = class(&heap, "Collected", vec![], Some(Value::Object(names)));
    let instance = heap.instance(owner).unwrap();
    set(&heap, instance, "field", Value::from(13)).unwrap();
    assert_eq!(
        get(&heap, instance, "field").unwrap().get().unwrap(),
        Value::from(13)
    );
    assert_eq!(
        heap.list_items(log).unwrap(),
        vec![Value::from("iter")]
    );
}
