use pyrustc_web_compat_runtime::*;

fn owner(heap: &Heap, name: &str, bases: Vec<ObjectHandle>) -> ObjectHandle {
    heap.type_object(TypeMetadata {
        name: name.into(),
        module: "getset_test".into(),
        bases,
    })
    .unwrap()
}
fn get(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    assert!(call.varargs.is_empty());
    let receiver = heap.native_method_receiver(env)?.object().unwrap();
    heap.collect()?;
    Ok(heap.get_attr(receiver, "payload")?.unwrap_or(Value::None))
}
fn set(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let receiver = heap.native_method_receiver(env)?.object().unwrap();
    heap.collect()?;
    if let Some(value) = call.varargs.first() {
        heap.set_attr(receiver, "payload", value.clone())?;
    } else {
        heap.remove_attr(receiver, "payload")?;
    }
    heap.collect()?;
    Ok(Value::from(999i64))
}
fn throws(heap: &mut Heap, env: Option<ObjectHandle>, _call: BoundCall) -> RuntimeResult<Value> {
    let receiver = heap.native_method_receiver(env)?.object().unwrap();
    let error = heap.get_attr(receiver, "error")?.unwrap().object().unwrap();
    heap.collect()?;
    Err(heap.raise(error)?)
}
fn attribute(heap: &Heap, receiver: ObjectHandle, name: &str) -> RuntimeResult<RootGuard> {
    heap.clone().get_attribute(Value::Object(receiver), name)
}
fn stale(heap: &Heap, handle: ObjectHandle) {
    assert!(matches!(heap.kind(handle),Err(RuntimeError::StaleHandle(h))if h==handle));
}

#[test]
fn actual_data_descriptor_beats_instance_storage_and_callbacks_collect_with_none_distinct_from_delete()
 {
    let mut heap = Heap::new();
    let class = owner(&heap, "Owner", vec![]);
    let _class = heap.root(Value::Object(class)).unwrap();
    let descriptor = heap
        .getset_descriptor(class, "managed", Some("native field"), Some(get), Some(set))
        .unwrap();
    heap.set_attr(class, "managed", Value::Object(descriptor))
        .unwrap();
    let instance = heap.instance(class).unwrap();
    let root = heap.root(Value::Object(instance)).unwrap();
    let original = heap.list(vec![Value::from(1i64)]).unwrap();
    heap.set_attr(instance, "payload", Value::Object(original))
        .unwrap();
    heap.set_attr(instance, "managed", Value::from("raw shadow"))
        .unwrap();
    let first = attribute(&heap, instance, "managed").unwrap();
    assert_eq!(first.get().unwrap(), Value::Object(original));
    let replacement = heap.list(vec![Value::from(2i64)]).unwrap();
    heap.set_attribute(
        Value::Object(instance),
        "managed",
        Value::Object(replacement),
    )
    .unwrap();
    assert_eq!(
        heap.get_attr(instance, "managed").unwrap(),
        Some(Value::from("raw shadow"))
    );
    assert_eq!(
        attribute(&heap, instance, "managed")
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(replacement)
    );
    drop(first);
    heap.collect().unwrap();
    stale(&heap, original);
    heap.set_attribute(Value::Object(instance), "managed", Value::None)
        .unwrap();
    assert_eq!(
        heap.get_attr(instance, "payload").unwrap(),
        Some(Value::None)
    );
    heap.delete_attribute(Value::Object(instance), "managed")
        .unwrap();
    assert_eq!(heap.get_attr(instance, "payload").unwrap(), None);
    drop(root);
    heap.collect().unwrap();
    stale(&heap, instance);
    stale(&heap, replacement);
}

#[test]
fn owner_inheritance_readonly_unreadable_receiver_and_lazy_qualname_metadata_are_real() {
    let mut heap = Heap::new();
    let class = owner(&heap, "Owner", vec![]);
    let _class = heap.root(Value::Object(class)).unwrap();
    let descriptor = heap
        .getset_descriptor(class, "x", None, Some(get), None)
        .unwrap();
    let _descriptor = heap.root(Value::Object(descriptor)).unwrap();
    heap.set_attr(class, "x", Value::Object(descriptor))
        .unwrap();
    let child = owner(&heap, "Child", vec![class]);
    let instance = heap.instance(child).unwrap();
    let _instance = heap.root(Value::Object(instance)).unwrap();
    heap.set_attr(instance, "payload", Value::from(42i64))
        .unwrap();
    assert_eq!(
        attribute(&heap, instance, "x").unwrap().get().unwrap(),
        Value::from(42i64)
    );
    assert_eq!(
        attribute(&heap, class, "x").unwrap().get().unwrap(),
        Value::Object(descriptor)
    );
    heap.set_attribute(Value::Object(class), "__qualname__", Value::from("Before"))
        .unwrap();
    assert_eq!(
        attribute(&heap, descriptor, "__qualname__")
            .unwrap()
            .get()
            .unwrap(),
        Value::from("Before.x")
    );
    heap.set_attribute(Value::Object(class), "__qualname__", Value::from("After"))
        .unwrap();
    assert_eq!(
        attribute(&heap, descriptor, "__qualname__")
            .unwrap()
            .get()
            .unwrap(),
        Value::from("Before.x")
    );
    assert!(
        matches!(heap.assign_getset_descriptor(descriptor,Value::None,Some(Value::from(1i64))),Err(RuntimeError::TypeError(message))if message.contains("NoneType"))
    );
    let readonly = heap
        .assign_getset_descriptor(descriptor, Value::Object(instance), Some(Value::None))
        .unwrap_err();
    assert!(
        heap.error_matches(&readonly, BuiltinType::AttributeError)
            .unwrap()
    );
    if let RuntimeError::Raised(h) = readonly {
        heap.clear_exception(h).unwrap();
    }
    let writeonly = heap
        .getset_descriptor(class, "writeonly", None, None, Some(set))
        .unwrap();
    heap.set_attr(class, "writeonly", Value::Object(writeonly))
        .unwrap();
    heap.set_attr(instance, "writeonly", Value::from("hidden shadow"))
        .unwrap();
    let unreadable = attribute(&heap, instance, "writeonly").err().unwrap();
    assert!(
        heap.error_matches(&unreadable, BuiltinType::AttributeError)
            .unwrap()
    );
    if let RuntimeError::Raised(h) = unreadable {
        heap.clear_exception(h).unwrap();
    }
}

#[test]
fn descriptor_keeps_owner_alive_and_propagates_actual_callback_exception_identity() {
    let heap = Heap::new();
    let class = owner(&heap, "Transient", vec![]);
    let descriptor = heap
        .getset_descriptor(class, "raising", None, Some(throws), None)
        .unwrap();
    heap.set_attr(class, "raising", Value::Object(descriptor))
        .unwrap();
    let strong = heap.root(Value::Object(descriptor)).unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.kind(class).unwrap(), ObjectKind::Type);
    let instance = heap.instance(class).unwrap();
    let _instance = heap.root(Value::Object(instance)).unwrap();
    let error = heap
        .builtin_exception(
            BuiltinType::ValueError,
            vec![Value::from("same identity")],
            None,
        )
        .unwrap();
    heap.set_attr(instance, "error", Value::Object(error))
        .unwrap();
    assert!(matches!(attribute(&heap,instance,"raising"),Err(RuntimeError::Raised(h))if h==error));
    heap.clear_exception(error).unwrap();
    drop(_instance);
    drop(strong);
    heap.collect().unwrap();
    stale(&heap, descriptor);
    stale(&heap, class);
    stale(&heap, error);
}

#[test]
fn view_getset_is_identical_in_type_dictionary_and_proxy_owns_only_its_actual_dictionary() {
    let mut heap = Heap::new();
    let dictionary = heap.dict().unwrap();
    heap.dict_set(dictionary, Value::from("x"), Value::from(1i64))
        .unwrap();
    let view = heap
        .dictionary_view(dictionary, DictionaryViewKind::Keys)
        .unwrap();
    let view_class = heap.type_of(&Value::Object(view)).unwrap();
    let descriptor = attribute(&heap, view_class, "mapping").unwrap();
    let descriptor = descriptor.get().unwrap().object().unwrap();
    assert_eq!(heap.kind(descriptor).unwrap(), ObjectKind::GetSetDescriptor);
    assert_eq!(
        heap.type_of(&Value::Object(descriptor)).unwrap(),
        heap.builtin_type(BuiltinType::GetSetDescriptor).unwrap()
    );
    assert_eq!(
        heap.dict_get(
            heap.type_dictionary(view_class).unwrap(),
            &Value::from("mapping")
        )
        .unwrap(),
        Some(Value::Object(descriptor))
    );
    let a = heap
        .getset_descriptor_get(descriptor, Some(Value::Object(view)))
        .unwrap();
    let b = attribute(&heap, view, "mapping").unwrap();
    assert_ne!(a.get().unwrap(), b.get().unwrap());
    drop(b);
    heap.collect().unwrap();
    stale(&heap, view);
    assert_eq!(
        get_item(&heap, a.get().unwrap(), Value::from("x")).unwrap(),
        Value::from(1i64)
    );
    drop(a);
    heap.collect().unwrap();
    stale(&heap, dictionary);
}

#[test]
fn type_dictionary_getsets_read_actual_mro_and_live_namespace() {
    let mut heap = Heap::new();
    let object = heap.builtin_type(BuiltinType::Object).unwrap();
    let typ = heap.builtin_type(BuiltinType::Type).unwrap();
    let base = owner(&heap, "Base", vec![object]);
    let _base = heap.root(Value::Object(base)).unwrap();
    heap.set_metaclass(base, Some(typ)).unwrap();
    heap.set_attr(base, "inherited", Value::from(1)).unwrap();
    let child = owner(&heap, "Child", vec![base]);
    let child_root = heap.root(Value::Object(child)).unwrap();
    heap.set_metaclass(child, Some(typ)).unwrap();
    heap.set_attr(child, "declared", Value::from(2)).unwrap();

    let type_dict = attribute(&heap, typ, "__dict__").unwrap();
    let mro_get = get_item(&heap, type_dict.get().unwrap(), Value::from("__mro__")).unwrap();
    let dict_get = get_item(&heap, type_dict.get().unwrap(), Value::from("__dict__")).unwrap();
    for descriptor in [&mro_get, &dict_get] {
        let class = heap.builtin_type(BuiltinType::GetSetDescriptor).unwrap();
        assert_eq!(heap.type_of(descriptor).unwrap(), class);
        let owner = attribute(&heap, descriptor.object().unwrap(), "__objclass__").unwrap();
        assert_eq!(owner.get().unwrap(), Value::Object(typ));
    }

    let mro_get = attribute(&heap, mro_get.object().unwrap(), "__get__").unwrap();
    let dict_get = attribute(&heap, dict_get.object().unwrap(), "__get__").unwrap();
    let args = |value| CallArgs {
        arguments: vec![Argument::Positional(value)],
    };
    let mro = heap
        .call_value(mro_get.get().unwrap(), args(Value::Object(child)))
        .unwrap();
    let mro_handle = mro.get().unwrap().object().unwrap();
    assert_eq!(
        heap.tuple_items(mro_handle).unwrap(),
        [child, base, object].map(Value::Object),
    );
    drop(mro);
    heap.collect().unwrap();
    assert_eq!(
        attribute(&heap, child, "__mro__").unwrap().get().unwrap(),
        Value::Object(mro_handle),
    );

    let dict = heap
        .call_value(dict_get.get().unwrap(), args(Value::Object(child)))
        .unwrap();
    let ordinary = attribute(&heap, child, "__dict__").unwrap();
    assert_ne!(dict.get().unwrap(), ordinary.get().unwrap());
    assert_eq!(
        get_item(&heap, dict.get().unwrap(), Value::from("declared")).unwrap(),
        Value::from(2),
    );
    let missing = get_item(&heap, dict.get().unwrap(), Value::from("inherited")).unwrap_err();
    assert!(heap.error_matches(&missing, BuiltinType::KeyError).unwrap());
    if let RuntimeError::Raised(exception) = missing {
        heap.clear_exception(exception).unwrap();
    }
    heap.set_attribute(Value::Object(child), "later", Value::from(3)).unwrap();
    assert_eq!(get_item(&heap, dict.get().unwrap(), Value::from("later")).unwrap(), Value::from(3));

    for name in ["__mro__", "__dict__"] {
        let error = heap
            .set_attribute(Value::Object(child), name, Value::None)
            .unwrap_err();
        assert!(heap.error_matches(&error, BuiltinType::AttributeError).unwrap());
        if let RuntimeError::Raised(exception) = error {
            heap.clear_exception(exception).unwrap();
        }
    }
    assert!(matches!(
        heap.call_value(mro_get.get().unwrap(), args(Value::from(3))),
        Err(RuntimeError::TypeError(message))
            if message == "descriptor '__mro__' for 'type' objects doesn't apply to a 'int' object",
    ));
    drop(child_root);
    heap.collect().unwrap();
    stale(&heap, mro_handle);
    stale(&heap, child);
    assert_eq!(get_item(&heap, dict.get().unwrap(), Value::from("later")).unwrap(), Value::from(3));
}
