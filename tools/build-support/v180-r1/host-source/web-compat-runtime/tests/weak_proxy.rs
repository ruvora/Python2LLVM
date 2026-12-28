use pyrustc_web_compat_runtime::*;
fn class(heap: &Heap, name: &str) -> ObjectHandle {
    heap.type_object(TypeMetadata {
        name: name.into(),
        module: "test".into(),
        bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
    })
    .unwrap()
}
fn function(heap: &Heap, code: NativeCode) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment: None,
        metadata: FunctionMetadata {
            signature: Signature {
                varargs: Some("args".into()),
                varkw: Some("kwargs".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })
    .unwrap()
}
fn call(
    heap: &mut Heap,
    receiver: Value,
    name: &str,
    args: Vec<Value>,
) -> RuntimeResult<RootGuard> {
    let method = heap.get_attribute(receiver, name)?;
    heap.call(
        method.get()?.object().unwrap(),
        CallArgs {
            arguments: args.into_iter().map(Argument::Positional).collect(),
        },
    )
}
fn check_error(heap: &Heap, error: RuntimeError, kind: BuiltinType) {
    assert!(heap.error_matches(&error, kind).unwrap(), "{error:?}");
    if let RuntimeError::Raised(h) = error {
        heap.clear_exception(h).unwrap();
    }
}
#[test]
fn proxy_is_cached_actual_type_and_forwards_mutation_without_retaining_referent() {
    let mut heap = Heap::new();
    let class = class(&heap, "Target");
    let _class = heap.root(Value::Object(class)).unwrap();
    let target = heap.instance(class).unwrap();
    let strong = heap.root(Value::Object(target)).unwrap();
    let proxy = heap.weak_proxy(target).unwrap();
    let p = proxy.get().unwrap();
    assert_eq!(heap.weak_proxy(target).unwrap().get().unwrap(), p);
    assert_eq!(
        heap.type_of(&p).unwrap(),
        heap.builtin_type(BuiltinType::ProxyType).unwrap()
    );
    heap.set_attribute(p.clone(), "x", Value::from(8i64))
        .unwrap();
    assert_eq!(heap.get_attr(target, "x").unwrap(), Some(Value::from(8i64)));
    assert_eq!(
        heap.get_attribute(p.clone(), "__class__")
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(class)
    );
    heap.delete_attribute(p.clone(), "x").unwrap();
    assert!(heap.get_attr(target, "x").unwrap().is_none());
    let reference = heap.weak_reference(target).unwrap();
    let refs = heap.weak_references_for(&Value::Object(target)).unwrap();
    assert_eq!(refs, vec![reference.get().unwrap(), p.clone()]);
    let dict = heap.dict().unwrap();
    let _dict = heap.root(Value::Object(dict)).unwrap();
    assert!(matches!(
        heap.dict_set(dict, p.clone(), Value::None),
        Err(RuntimeError::TypeError(_))
    ));
    drop(strong);
    heap.collect().unwrap();
    check_error(
        &heap,
        heap.weak_proxy_target(p.object().unwrap())
            .err()
            .expect("expected error"),
        BuiltinType::ReferenceError,
    );
    let error = heap
        .get_attribute(p.clone(), "x")
        .err()
        .expect("expected error");
    check_error(&heap, error, BuiltinType::ReferenceError);
    assert_eq!(
        heap.type_of(&p).unwrap(),
        heap.builtin_type(BuiltinType::ProxyType).unwrap()
    );
    let replacement = heap.instance(class).unwrap();
    let _replacement = heap.root(Value::Object(replacement)).unwrap();
    check_error(
        &heap,
        heap.weak_proxy_target(p.object().unwrap())
            .err()
            .expect("expected error"),
        BuiltinType::ReferenceError,
    );
}
fn answer(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(42i64))
}
#[test]
fn callability_is_frozen_at_creation_and_cache_never_changes_proxy_type() {
    let mut heap = Heap::new();
    let class = class(&heap, "Target");
    let _class = heap.root(Value::Object(class)).unwrap();
    let target = heap.instance(class).unwrap();
    let _strong = heap.root(Value::Object(target)).unwrap();
    let old = heap.weak_proxy(target).unwrap();
    heap.set_attr(class, "__call__", Value::Object(function(&heap, answer)))
        .unwrap();
    assert_eq!(
        heap.weak_proxy(target).unwrap().get().unwrap(),
        old.get().unwrap()
    );
    assert!(matches!(
        heap.call(old.get().unwrap().object().unwrap(), CallArgs::default()),
        Err(RuntimeError::TypeError(_))
    ));
    let second = heap.instance(class).unwrap();
    let _second = heap.root(Value::Object(second)).unwrap();
    let callable = heap.weak_proxy(second).unwrap();
    assert_eq!(
        heap.type_of(&callable.get().unwrap()).unwrap(),
        heap.builtin_type(BuiltinType::CallableProxyType).unwrap()
    );
    assert_eq!(
        heap.call(
            callable.get().unwrap().object().unwrap(),
            CallArgs::default()
        )
        .unwrap()
        .get()
        .unwrap(),
        Value::from(42i64)
    );
    heap.set_attr(class, "__call__", Value::None).unwrap();
    assert!(matches!(
        heap.call(
            callable.get().unwrap().object().unwrap(),
            CallArgs::default()
        ),
        Err(RuntimeError::TypeError(_))
    ));
}
fn collecting_add(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    heap.collect()?;
    let target = call.varargs[0].object().unwrap();
    assert_eq!(heap.get_attr(target, "alive")?, Some(Value::Bool(true)));
    Ok(call.varargs[1].clone())
}
#[test]
fn operation_owns_referent_during_callback_gc_but_does_not_pin_it_afterwards() {
    let heap = Heap::new();
    let class = class(&heap, "Target");
    let _class = heap.root(Value::Object(class)).unwrap();
    heap.set_attr(
        class,
        "__add__",
        Value::Object(function(&heap, collecting_add)),
    )
    .unwrap();
    let target = heap.instance(class).unwrap();
    heap.set_attr(target, "alive", Value::Bool(true)).unwrap();
    let proxy = heap.weak_proxy(target).unwrap();
    assert_eq!(
        add(&heap, proxy.get().unwrap(), Value::from(9i64)).unwrap(),
        Value::from(9i64)
    );
    heap.collect().unwrap();
    check_error(
        &heap,
        heap.weak_proxy_target(proxy.get().unwrap().object().unwrap())
            .err()
            .expect("expected error"),
        BuiltinType::ReferenceError,
    );
}
fn stop(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let error = heap
        .get_attr(call.varargs[0].object().unwrap(), "stop")?
        .unwrap()
        .object()
        .unwrap();
    Err(heap.raise(error)?)
}
#[test]
fn implicit_next_discards_stopiteration_value_but_explicit_attribute_call_preserves_identity() {
    let mut heap = Heap::new();
    let class = class(&heap, "Iterator");
    let _class = heap.root(Value::Object(class)).unwrap();
    heap.set_attr(class, "__next__", Value::Object(function(&heap, stop)))
        .unwrap();
    let target = heap.instance(class).unwrap();
    let _strong = heap.root(Value::Object(target)).unwrap();
    let original = heap
        .builtin_exception(
            BuiltinType::StopIteration,
            vec![Value::from("payload")],
            None,
        )
        .unwrap();
    heap.set_attr(target, "stop", Value::Object(original))
        .unwrap();
    let proxy = heap.weak_proxy(target).unwrap();
    let RuntimeError::Raised(fresh) = next_value(&heap, &proxy.get().unwrap())
        .err()
        .expect("expected error")
    else {
        panic!()
    };
    assert_ne!(fresh, original);
    assert_eq!(heap.exception_info(fresh).unwrap().value, Value::None);
    heap.clear_exception(fresh).unwrap();
    let RuntimeError::Raised(same) = call(&mut heap, proxy.get().unwrap(), "__next__", vec![])
        .err()
        .expect("expected error")
    else {
        panic!()
    };
    assert_eq!(same, original);
    heap.clear_exception(same).unwrap();
}
#[test]
fn native_provider_is_canonical_and_remove_dead_does_not_invoke_dictionary_overrides() {
    let mut heap = Heap::new();
    let module = heap.import_module("_weakref").unwrap();
    let m = module.get().unwrap().object().unwrap();
    assert_eq!(
        heap.get_attr(m, "ref").unwrap(),
        heap.get_attr(m, "ReferenceType").unwrap()
    );
    let class = class(&heap, "Target");
    let _class = heap.root(Value::Object(class)).unwrap();
    let target = heap.instance(class).unwrap();
    let strong = heap.root(Value::Object(target)).unwrap();
    let p = call(
        &mut heap,
        Value::Object(m),
        "proxy",
        vec![Value::Object(target)],
    )
    .unwrap();
    assert_eq!(
        call(
            &mut heap,
            Value::Object(m),
            "getweakrefcount",
            vec![Value::Object(target)]
        )
        .unwrap()
        .get()
        .unwrap(),
        Value::from(1i64)
    );
    let dict = heap.dict().unwrap();
    let _dict = heap.root(Value::Object(dict)).unwrap();
    heap.dict_set(dict, Value::from("p"), p.get().unwrap())
        .unwrap();
    call(
        &mut heap,
        Value::Object(m),
        "_remove_dead_weakref",
        vec![Value::Object(dict), Value::from("p")],
    )
    .unwrap();
    assert!(heap.dict_get(dict, &Value::from("p")).unwrap().is_some());
    drop(strong);
    heap.collect().unwrap();
    call(
        &mut heap,
        Value::Object(m),
        "_remove_dead_weakref",
        vec![Value::Object(dict), Value::from("p")],
    )
    .unwrap();
    assert!(heap.dict_get(dict, &Value::from("p")).unwrap().is_none());
    let typ = heap.builtin_type(BuiltinType::ProxyType).unwrap();
    assert!(matches!(
        heap.instance(typ),
        Err(RuntimeError::TypeError(_))
    ));
    assert!(
        matches!(heap.call(typ,CallArgs::default()),Err(RuntimeError::TypeError(message)) if message=="cannot create 'weakref.ProxyType' instances")
    );
}
