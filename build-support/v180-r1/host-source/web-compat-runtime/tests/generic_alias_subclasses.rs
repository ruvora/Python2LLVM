use pyrustc_web_compat_runtime::*;
fn root(heap: &Heap, handle: ObjectHandle) -> RootGuard {
    heap.root(Value::Object(handle)).unwrap()
}
fn handle(value: &RootGuard) -> ObjectHandle {
    value.get().unwrap().object().unwrap()
}
fn subtype(heap: &mut Heap, name: &str, slots: Option<Vec<Value>>) -> RootGuard {
    let namespace = heap.dict().unwrap();
    let _namespace = root(heap, namespace);
    if let Some(slots) = slots {
        let slots = heap.tuple(slots).unwrap();
        heap.dict_set(namespace, Value::from("__slots__"), Value::Object(slots))
            .unwrap();
    }
    let base = heap.builtin_type(BuiltinType::GenericAlias).unwrap();
    heap.type_new(
        name.into(),
        "fixture".into(),
        vec![base],
        namespace,
        None,
        vec![],
    )
    .unwrap()
}
fn origin(heap: &Heap) -> ObjectHandle {
    heap.type_object(TypeMetadata {
        name: "Origin".into(),
        module: "fixture".into(),
        bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
    })
    .unwrap()
}
fn alias(heap: &Heap, class: &RootGuard, origin: ObjectHandle) -> RootGuard {
    let int = heap.builtin_type(BuiltinType::Int).unwrap();
    root(
        heap,
        heap.generic_alias_subtype(
            handle(class),
            Value::Object(origin),
            Value::Object(int),
            false,
        )
        .unwrap(),
    )
}
fn function(
    heap: &Heap,
    code: NativeCode,
    environment: Option<ObjectHandle>,
    names: &[&str],
) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment,
        metadata: FunctionMetadata {
            signature: Signature {
                parameters: names
                    .iter()
                    .map(|name| Parameter::required(name, ParameterKind::PositionalOnly))
                    .collect(),
                ..Default::default()
            },
            ..Default::default()
        },
    })
    .unwrap()
}
fn property_get(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    heap.collect()?;
    Ok(Value::Object(env.unwrap()))
}
fn custom_call(_: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(call.get("value").unwrap().clone())
}

#[test]
fn native_alias_subtypes_keep_forwarded_attributes_separate_from_their_actual_slots_and_dictionary()
{
    let mut heap = Heap::new();
    let class = subtype(&mut heap, "Alias", None);
    let origin = origin(&heap);
    heap.set_attr(origin, "forwarded", Value::from(42)).unwrap();
    let alias = alias(&heap, &class, origin);
    assert_eq!(heap.kind(handle(&alias)).unwrap(), ObjectKind::GenericAlias);
    assert_eq!(heap.type_of(&alias.get().unwrap()).unwrap(), handle(&class));
    assert_eq!(
        heap.get_attribute(alias.get().unwrap(), "forwarded")
            .unwrap()
            .get()
            .unwrap(),
        Value::from(42)
    );
    heap.set_attribute(alias.get().unwrap(), "extra", Value::from(7))
        .unwrap();
    assert!(heap.get_attribute(alias.get().unwrap(), "extra").is_err());
    assert_eq!(
        heap.object_getattribute(alias.get().unwrap(), "extra")
            .unwrap()
            .get()
            .unwrap(),
        Value::from(7)
    );
    let forwarded = heap
        .get_attribute(alias.get().unwrap(), "__dict__")
        .unwrap();
    assert_eq!(
        heap.kind(handle(&forwarded)).unwrap(),
        ObjectKind::MappingProxy
    );
    let dictionary = heap
        .object_getattribute(alias.get().unwrap(), "__dict__")
        .unwrap();
    assert_eq!(heap.kind(handle(&dictionary)).unwrap(), ObjectKind::Dict);
    let replacement = heap.dict().unwrap();
    heap.dict_set(replacement, Value::from("changed"), Value::Bool(true))
        .unwrap();
    heap.set_attribute(alias.get().unwrap(), "__dict__", Value::Object(replacement))
        .unwrap();
    assert_eq!(
        heap.object_getattribute(alias.get().unwrap(), "changed")
            .unwrap()
            .get()
            .unwrap(),
        Value::Bool(true)
    );
    let native = heap.generic_alias_info(handle(&alias)).unwrap();
    assert_eq!(native.origin, Value::Object(origin));
    assert_eq!(
        heap.tuple_items(native.arguments).unwrap(),
        vec![Value::Object(heap.builtin_type(BuiltinType::Int).unwrap())]
    );
}

#[test]
fn native_alias_slot_edges_and_weak_references_keep_real_payloads_alive_then_collect_cycles() {
    let mut heap = Heap::new();
    let class = subtype(&mut heap, "SlotAlias", Some(vec![Value::from("tag")]));
    let origin = origin(&heap);
    let origin_weak = heap.weak_reference(origin).unwrap();
    let alias = alias(&heap, &class, origin);
    let weak = heap.weak_reference(handle(&alias)).unwrap();
    heap.set_attribute(alias.get().unwrap(), "tag", alias.get().unwrap())
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.object_getattribute(alias.get().unwrap(), "tag")
            .unwrap()
            .get()
            .unwrap(),
        alias.get().unwrap()
    );
    assert_eq!(
        heap.weak_reference_target(handle(&origin_weak))
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(origin)
    );
    drop(alias);
    drop(class);
    heap.collect().unwrap();
    assert_eq!(
        heap.weak_reference_target(handle(&weak))
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
    assert_eq!(
        heap.weak_reference_target(handle(&origin_weak))
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
    let base = heap.builtin_type(BuiltinType::GenericAlias).unwrap();
    let exact = heap
        .generic_alias(
            Value::Object(heap.builtin_type(BuiltinType::List).unwrap()),
            Value::Object(base),
            false,
        )
        .unwrap();
    assert!(heap.weak_reference(exact).is_ok());
}

#[test]
fn subclass_data_descriptors_override_native_members_and_survive_reentrant_collection() {
    let mut heap = Heap::new();
    let class = subtype(&mut heap, "PropertyAlias", Some(vec![]));
    let child = origin(&heap);
    let getter = function(&heap, property_get, Some(child), &["self"]);
    let property = heap
        .property(Value::Object(getter), Value::None, Value::None, Value::None)
        .unwrap();
    heap.set_attr(handle(&class), "__args__", Value::Object(property))
        .unwrap();
    let alias = alias(&heap, &class, origin(&heap));
    assert_eq!(
        heap.get_attribute(alias.get().unwrap(), "__args__")
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(child)
    );
    assert_eq!(
        heap.tuple_items(heap.generic_alias_info(handle(&alias)).unwrap().arguments)
            .unwrap()
            .len(),
        1
    );
    assert!(
        heap.object_getattribute(alias.get().unwrap(), "__dict__")
            .is_err()
    );
    let base = heap.builtin_type(BuiltinType::GenericAlias).unwrap();
    for name in ["__origin__", "__args__", "__unpacked__"] {
        assert_eq!(
            heap.kind(
                heap.get_attr(base, name)
                    .unwrap()
                    .unwrap()
                    .object()
                    .unwrap()
            )
            .unwrap(),
            ObjectKind::MemberDescriptor
        );
    }
    assert_eq!(
        heap.kind(
            heap.get_attr(base, "__parameters__")
                .unwrap()
                .unwrap()
                .object()
                .unwrap()
        )
        .unwrap(),
        ObjectKind::GetSetDescriptor
    );
}

#[test]
fn source_call_policy_uses_the_actual_subtype_slot_and_never_allocates_a_fake_instance() {
    let mut heap = Heap::new();
    let class = subtype(&mut heap, "CallableAlias", Some(vec![]));
    let call = function(&heap, custom_call, None, &["self", "value"]);
    heap.set_attr(handle(&class), "__call__", Value::Object(call))
        .unwrap();
    let alias = alias(&heap, &class, origin(&heap));
    assert_eq!(
        heap.call(
            handle(&alias),
            CallArgs {
                arguments: vec![Argument::Positional(Value::from(99))]
            }
        )
        .unwrap()
        .get()
        .unwrap(),
        Value::from(99)
    );
    assert!(matches!(
        heap.instance(handle(&class)),
        Err(RuntimeError::TypeError(_))
    ));
    let old = heap.generic_alias_info(handle(&alias)).unwrap();
    let cache = heap.generic_alias_parameters(handle(&alias)).unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.generic_alias_info(handle(&alias)).unwrap().parameters,
        Some(cache)
    );
    assert_eq!(
        heap.generic_alias_info(handle(&alias)).unwrap().arguments,
        old.arguments
    );
}
