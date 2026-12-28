use pyrustc_web_compat_runtime::*;

fn args(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn new_class(heap: &Heap, name: &str, slots: Option<Vec<&str>>) -> RuntimeResult<RootGuard> {
    let namespace = heap.dict()?;
    if let Some(slots) = slots {
        let slots = heap.tuple(slots.into_iter().map(Value::from).collect())?;
        heap.dict_set(namespace, Value::from("__slots__"), Value::Object(slots))?;
    }
    heap.clone().type_new(
        name.into(),
        "unicode_test".into(),
        vec![heap.builtin_type(BuiltinType::Str)?],
        namespace,
        None,
        vec![],
    )
}
fn construct(heap: &Heap, class: Value, text: &str) -> RuntimeResult<RootGuard> {
    heap.clone()
        .call_value(class, args(vec![Value::from(text)]))
}
fn invoke(heap: &Heap, value: Value, name: &str, values: Vec<Value>) -> RuntimeResult<Value> {
    let mut heap = heap.clone();
    let method = heap.get_attribute(value, name)?;
    heap.call_value(method.get()?, args(values))?.get()
}
fn stale(heap: &Heap, object: ObjectHandle) {
    assert!(matches!(
        heap.kind(object),
        Err(RuntimeError::StaleHandle(_))
    ));
}

#[test]
fn unicode_payload_actual_type_lazy_dictionary_keys_and_class_change_preserve_native_storage() {
    let heap = Heap::new();
    let (object, key, dictionary, payload) = heap
        .native_host_scope(|heap| {
            let class = new_class(heap, "S", None)?;
            let object = construct(heap, class.get()?, "한a")?;
            let handle = object.get()?.object().unwrap();
            assert_eq!(heap.kind(handle)?, ObjectKind::UnicodeSubclass);
            assert_eq!(
                heap.type_of(&object.get()?)?,
                class.get()?.object().unwrap()
            );
            assert_eq!(
                heap.native_unicode(&object.get()?)?.unwrap().as_ref(),
                "한a"
            );
            assert_eq!(
                get_slice(heap, object.get()?, None, None, None)?,
                Value::from("한a")
            );
            assert_eq!(
                invoke(heap, object.get()?, "startswith", vec![object.get()?])?,
                Value::Bool(true)
            );
            let parts = invoke(heap, object.get()?, "split", vec![object.get()?])?;
            assert_eq!(
                heap.list_items(parts.object().unwrap())?,
                vec![Value::from(""), Value::from("")]
            );
            let payload = heap.list(vec![Value::from("retained")])?;
            heap.clone()
                .set_attribute(object.get()?, "payload", Value::Object(payload))?;
            let dictionary = heap.clone().get_attribute(object.get()?, "__dict__")?;
            let dictionary_handle = dictionary.get()?.object().unwrap();
            assert_eq!(
                heap.dict_get(dictionary_handle, &Value::from("payload"))?,
                Some(Value::Object(payload))
            );
            let key = heap.dict()?;
            heap.dict_set(key, object.get()?, Value::from(1i64))?;
            heap.dict_set(key, Value::from("한a"), Value::from(2i64))?;
            assert_eq!(
                heap.dict_items(key)?,
                vec![(object.get()?, Value::from(2i64))]
            );
            let other = new_class(heap, "T", None)?;
            heap.clone()
                .set_attribute(object.get()?, "__class__", other.get()?)?;
            assert_eq!(
                heap.type_of(&object.get()?)?,
                other.get()?.object().unwrap()
            );
            assert_eq!(
                heap.clone()
                    .get_attribute(object.get()?, "__dict__")?
                    .get()?,
                dictionary.get()?
            );
            let string = heap.builtin_type(BuiltinType::Str)?;
            assert_eq!(
                invoke(
                    heap,
                    Value::Object(string),
                    "__init__",
                    vec![object.get()?, Value::from("changed")]
                )?,
                Value::None
            );
            assert_eq!(
                heap.native_unicode(&object.get()?)?.unwrap().as_ref(),
                "한a"
            );
            assert_eq!(
                invoke(heap, Value::Object(string), "__str__", vec![object.get()?])?,
                Value::from("한a")
            );
            assert_eq!(
                compare_values(heap, object.get()?, Value::from("한a"), Comparison::Equal)?,
                Value::Bool(true)
            );
            Ok((
                object,
                heap.root(Value::Object(key))?,
                dictionary_handle,
                payload,
            ))
        })
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.kind(payload).unwrap(), ObjectKind::List);
    assert_eq!(heap.kind(dictionary).unwrap(), ObjectKind::Dict);
    let handle = object.get().unwrap().object().unwrap();
    drop(object);
    heap.collect().unwrap();
    assert_eq!(heap.kind(handle).unwrap(), ObjectKind::UnicodeSubclass);
    drop(key);
    heap.collect().unwrap();
    for handle in [handle, dictionary, payload] {
        stale(&heap, handle);
    }
}

#[test]
fn named_unicode_slots_are_traced_and_string_iterators_keep_then_release_original_subtype() {
    let heap = Heap::new();
    let (object, weak, payload) = heap
        .native_host_scope(|heap| {
            let class = new_class(heap, "Named", Some(vec!["field", "__weakref__"]))?;
            let object = construct(heap, class.get()?, "immutable")?;
            let payload = heap.list(vec![Value::from(42i64)])?;
            heap.clone()
                .set_attribute(object.get()?, "field", Value::Object(payload))?;
            assert!(
                heap.clone()
                    .get_attribute(object.get()?, "__dict__")
                    .is_err()
            );
            let weak = heap.weak_reference(object.get()?.object().unwrap())?;
            Ok((object, weak, payload))
        })
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.kind(payload).unwrap(), ObjectKind::List);
    heap.native_host_scope(|heap| heap.clone().delete_attribute(object.get()?, "field"))
        .unwrap();
    heap.collect().unwrap();
    stale(&heap, payload);
    drop(object);
    heap.collect().unwrap();
    assert_eq!(
        heap.weak_reference_target(weak.get().unwrap().object().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );

    let (iterator, weak, original) = heap
        .native_host_scope(|heap| {
            let class = new_class(heap, "Iterable", None)?;
            let value = construct(heap, class.get()?, "한a")?;
            let original = value.get()?.object().unwrap();
            let weak = heap.weak_reference(original)?;
            let iterator = get_iterator(heap, value.get()?)?;
            Ok((iterator, weak, original))
        })
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.kind(original).unwrap(), ObjectKind::UnicodeSubclass);
    heap.native_host_scope(|heap| {
        for expected in ["한", "a"] {
            assert_eq!(
                iterator_next(heap, &iterator.get()?)?.unwrap().get()?,
                Value::from(expected)
            );
        }
        assert!(iterator_next(heap, &iterator.get()?)?.is_none());
        Ok(())
    })
    .unwrap();
    heap.collect().unwrap();
    stale(&heap, original);
    assert_eq!(
        heap.weak_reference_target(weak.get().unwrap().object().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
}

#[test]
fn native_unicode_slot_declarations_are_single_names_and_ascii_lower_is_exact_and_bounded() {
    let heap = Heap::new();
    let mut access = heap.clone();
    let label_class = new_class(&heap, "Label", None).unwrap();
    let label = construct(&heap, label_class.get().unwrap(), "field").unwrap();
    for slots in [
        label.get().unwrap(),
        Value::Object(heap.tuple(vec![label.get().unwrap()]).unwrap()),
    ] {
        let namespace = heap.dict().unwrap();
        heap.dict_set(namespace, Value::from("__slots__"), slots)
            .unwrap();
        let class = access
            .type_new(
                "Slotted".into(),
                "test".into(),
                vec![heap.builtin_type(BuiltinType::Str).unwrap()],
                namespace,
                None,
                vec![],
            )
            .unwrap();
        let object = construct(&heap, class.get().unwrap(), "loaded").unwrap();
        access
            .set_attribute(object.get().unwrap(), "field", Value::from(42i64))
            .unwrap();
        assert_eq!(
            access
                .get_attribute(object.get().unwrap(), "field")
                .unwrap()
                .get()
                .unwrap(),
            Value::from(42i64)
        );
        let descriptor = access.get_attribute(class.get().unwrap(), "field").unwrap();
        assert_eq!(
            access
                .get_attribute(descriptor.get().unwrap(), "__name__")
                .unwrap()
                .get()
                .unwrap(),
            Value::from("field")
        );
    }
    let all_ascii = (0u8..=127).map(char::from).collect::<String>();
    let expected = (0u8..=127)
        .map(|value| char::from(value.to_ascii_lowercase()))
        .collect::<String>();
    let object = construct(&heap, label_class.get().unwrap(), &all_ascii).unwrap();
    assert_eq!(
        invoke(&heap, object.get().unwrap(), "lower", vec![]).unwrap(),
        Value::from(expected)
    );
    assert!(matches!(
        invoke(&heap, Value::from("Σ"), "lower", vec![]),
        Err(RuntimeError::Unsupported(
            "Unicode lowercase outside ASCII is not implemented"
        ))
    ));
}
