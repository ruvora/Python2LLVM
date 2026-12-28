use pyrustc_web_compat_runtime::*;

fn typ(heap: &Heap, name: &str, bases: Vec<ObjectHandle>) -> ObjectHandle {
    heap.type_object(TypeMetadata {
        name: name.into(),
        module: "__main__".into(),
        bases,
    })
    .unwrap()
}
fn native(heap: &Heap, code: NativeCode, environment: Option<ObjectHandle>) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment,
        metadata: FunctionMetadata {
            signature: Signature {
                varargs: Some("args".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })
    .unwrap()
}
fn args(values: impl IntoIterator<Item = Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn sup(heap: &Heap, class: ObjectHandle, receiver: Option<Value>) -> RootGuard {
    heap.construct_super(&args(std::iter::once(Value::Object(class)).chain(receiver)))
        .unwrap()
}
fn attr(heap: &mut Heap, value: Value, name: &str) -> Value {
    heap.get_attribute(value, name).unwrap().get().unwrap()
}
fn handle(value: Value) -> ObjectHandle {
    value.object().unwrap()
}
fn returns_first(
    _: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    Ok(arguments.varargs[0].clone())
}
fn descriptor(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    let env = environment.unwrap();
    let log = heap.get_attr(env, "log")?.unwrap().object().unwrap();
    let observation = heap.tuple(vec![
        arguments.varargs[1].clone(),
        arguments.varargs[2].clone(),
    ])?;
    heap.list_append(log, Value::Object(observation))?;
    heap.collect()?;
    if let Some(Value::Object(error)) = heap.get_attr(env, "error")? {
        return Err(heap.raise(error)?);
    }
    Ok(Value::from(7i64))
}
fn make_descriptor(heap: &Heap) -> (ObjectHandle, ObjectHandle) {
    let env = heap.module("super_descriptor").unwrap();
    let log = heap.list(vec![]).unwrap();
    heap.set_attr(env, "log", Value::Object(log)).unwrap();
    let class = typ(
        heap,
        "Descriptor",
        vec![heap.builtin_type(BuiltinType::Object).unwrap()],
    );
    let get = native(heap, descriptor, Some(env));
    heap.set_attr(class, "__get__", Value::Object(get)).unwrap();
    (heap.instance(class).unwrap(), env)
}
fn hierarchy(
    heap: &Heap,
) -> (
    ObjectHandle,
    ObjectHandle,
    ObjectHandle,
    ObjectHandle,
    ObjectHandle,
) {
    let root = typ(
        heap,
        "Root",
        vec![heap.builtin_type(BuiltinType::Object).unwrap()],
    );
    let left = typ(heap, "Left", vec![root]);
    let right = typ(heap, "Right", vec![root]);
    let leaf = typ(heap, "Leaf", vec![left, right]);
    let instance = heap.instance(leaf).unwrap();
    (root, left, right, leaf, instance)
}
#[test]
fn dynamic_diamond_lookup_preserves_original_receiver_and_class_binding() {
    let mut heap = Heap::new();
    let (root, left, right, leaf, instance) = hierarchy(&heap);
    for (class, value) in [(root, "root"), (left, "left"), (right, "right")] {
        heap.set_attr(class, "mark", Value::from(value)).unwrap();
    }
    heap.set_attr(instance, "mark", Value::from("instance"))
        .unwrap();
    let first = sup(&heap, leaf, Some(Value::Object(instance)));
    let next = sup(&heap, left, Some(Value::Object(instance)));
    assert_eq!(
        attr(&mut heap, first.get().unwrap(), "mark"),
        Value::from("left")
    );
    assert_eq!(
        attr(&mut heap, next.get().unwrap(), "mark"),
        Value::from("right")
    );
    heap.set_attr(right, "mark", Value::from("mutated"))
        .unwrap();
    assert_eq!(
        attr(&mut heap, next.get().unwrap(), "mark"),
        Value::from("mutated")
    );
    let method = native(&heap, returns_first, None);
    heap.set_attr(root, "method", Value::Object(method))
        .unwrap();
    let bound = heap.get_attribute(first.get().unwrap(), "method").unwrap();
    assert_eq!(
        heap.call(handle(bound.get().unwrap()), CallArgs::default())
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(instance)
    );
    let class_bound = sup(&heap, leaf, Some(Value::Object(leaf)));
    assert_eq!(
        attr(&mut heap, class_bound.get().unwrap(), "method"),
        Value::Object(method)
    );
    let cm = heap.class_method(method).unwrap();
    heap.set_attr(root, "cm", Value::Object(cm)).unwrap();
    let bound = heap.get_attribute(first.get().unwrap(), "cm").unwrap();
    assert_eq!(
        heap.call(handle(bound.get().unwrap()), CallArgs::default())
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(leaf)
    );
    let sm = heap.static_method(method).unwrap();
    heap.set_attr(root, "sm", Value::Object(sm)).unwrap();
    let bound = heap.get_attribute(first.get().unwrap(), "sm").unwrap();
    assert_eq!(
        heap.call(handle(bound.get().unwrap()), args([Value::from(42i64)]))
            .unwrap()
            .get()
            .unwrap(),
        Value::from(42i64)
    );
    assert_eq!(
        heap.type_of(&first.get().unwrap()).unwrap(),
        heap.builtin_type(BuiltinType::Super).unwrap()
    );
    assert_eq!(
        heap.super_info(handle(first.get().unwrap()))
            .unwrap()
            .receiver,
        Some(Value::Object(instance))
    );
}
#[test]
fn descriptor_owner_instance_mode_proxy_and_metaclass_mode_match_actual_mro() {
    let mut heap = Heap::new();
    let (root, _, _, leaf, instance) = hierarchy(&heap);
    let (desc, env) = make_descriptor(&heap);
    heap.set_attr(root, "field", Value::Object(desc)).unwrap();
    let bound = sup(&heap, leaf, Some(Value::Object(instance)));
    assert_eq!(
        attr(&mut heap, bound.get().unwrap(), "field"),
        Value::from(7i64)
    );
    let class_bound = sup(&heap, leaf, Some(Value::Object(leaf)));
    assert_eq!(
        attr(&mut heap, class_bound.get().unwrap(), "field"),
        Value::from(7i64)
    );
    let log = handle(heap.get_attr(env, "log").unwrap().unwrap());
    let events = heap.list_items(log).unwrap();
    assert_eq!(
        heap.tuple_items(handle(events[0].clone())).unwrap(),
        vec![Value::Object(instance), Value::Object(leaf)]
    );
    assert_eq!(
        heap.tuple_items(handle(events[1].clone())).unwrap(),
        vec![Value::None, Value::Object(leaf)]
    );
    let proxy_class = typ(
        &heap,
        "Proxy",
        vec![heap.builtin_type(BuiltinType::Object).unwrap()],
    );
    heap.set_attr(proxy_class, "__class__", Value::Object(leaf))
        .unwrap();
    let proxy = heap.instance(proxy_class).unwrap();
    let through_proxy = sup(&heap, leaf, Some(Value::Object(proxy)));
    assert_eq!(
        heap.super_info(handle(through_proxy.get().unwrap()))
            .unwrap()
            .receiver,
        Some(Value::Object(proxy))
    );
    assert_eq!(
        attr(&mut heap, through_proxy.get().unwrap(), "field"),
        Value::from(7i64)
    );
    let meta_base = typ(
        &heap,
        "MetaBase",
        vec![heap.builtin_type(BuiltinType::Type).unwrap()],
    );
    let meta = typ(&heap, "Meta", vec![meta_base]);
    let class = typ(
        &heap,
        "C",
        vec![heap.builtin_type(BuiltinType::Object).unwrap()],
    );
    heap.set_metaclass(class, Some(meta)).unwrap();
    heap.set_attr(meta_base, "field", Value::Object(desc))
        .unwrap();
    let metaclass_super = sup(&heap, meta, Some(Value::Object(class)));
    assert_eq!(
        attr(&mut heap, metaclass_super.get().unwrap(), "field"),
        Value::from(7i64)
    );
    let events = heap.list_items(log).unwrap();
    assert_eq!(
        heap.tuple_items(handle(events.last().unwrap().clone()))
            .unwrap(),
        vec![Value::Object(class), Value::Object(meta)]
    );
    let error = heap
        .builtin_exception(
            BuiltinType::IndexError,
            vec![Value::from("descriptor identity")],
            None,
        )
        .unwrap();
    heap.set_attr(env, "error", Value::Object(error)).unwrap();
    assert!(
        matches!(heap.get_attribute(bound.get().unwrap(),"field"),Err(RuntimeError::Raised(caught))if caught==error)
    );
    heap.clear_exception(error).unwrap();
}
#[test]
fn unbound_descriptor_binds_new_super_bound_descriptor_keeps_identity_and_fields_are_readonly() {
    let mut heap = Heap::new();
    let (root, _, _, leaf, instance) = hierarchy(&heap);
    let unbound = sup(&heap, leaf, None);
    let unbound_handle = handle(unbound.get().unwrap());
    assert_eq!(
        attr(&mut heap, unbound.get().unwrap(), "__self__"),
        Value::None
    );
    assert_eq!(
        attr(&mut heap, unbound.get().unwrap(), "__self_class__"),
        Value::None
    );
    heap.set_attr(leaf, "parent", unbound.get().unwrap())
        .unwrap();
    assert_eq!(
        attr(&mut heap, Value::Object(leaf), "parent"),
        unbound.get().unwrap()
    );
    let bound = heap
        .get_attribute(Value::Object(instance), "parent")
        .unwrap();
    let bound_handle = handle(bound.get().unwrap());
    assert_ne!(unbound_handle, bound_handle);
    assert_eq!(
        heap.super_info(bound_handle).unwrap().receiver,
        Some(Value::Object(instance))
    );
    assert_eq!(
        heap.super_bind(bound_handle, Some(Value::from(42i64)))
            .unwrap()
            .get()
            .unwrap(),
        bound.get().unwrap()
    );
    heap.set_attr(root, "__self__", Value::from("MRO precedes super member"))
        .unwrap();
    assert_eq!(
        attr(&mut heap, bound.get().unwrap(), "__self__"),
        Value::from("MRO precedes super member")
    );
    heap.set_attr(
        root,
        "__class__",
        Value::from("must not shadow super class"),
    )
    .unwrap();
    assert_eq!(
        attr(&mut heap, bound.get().unwrap(), "__class__"),
        Value::Object(heap.builtin_type(BuiltinType::Super).unwrap())
    );
    for name in ["__thisclass__", "__self__", "__self_class__"] {
        let error = heap
            .set_attribute(unbound.get().unwrap(), name, Value::None)
            .unwrap_err();
        assert!(
            heap.error_matches(&error, BuiltinType::AttributeError)
                .unwrap()
        );
        let RuntimeError::Raised(error) = error else {
            panic!()
        };
        assert_eq!(
            heap.exception_info(error).unwrap().arguments,
            vec![Value::from("readonly attribute")]
        );
        heap.clear_exception(error).unwrap();
    }
    assert!(matches!(
        heap.type_object(TypeMetadata {
            name: "NoFakeLayout".into(),
            module: "tests".into(),
            bases: vec![heap.builtin_type(BuiltinType::Super).unwrap()]
        }),
        Err(RuntimeError::Unsupported(_))
    ));
}

fn zero_source(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let Value::Unicode(mode) = heap.get_attr(env, "mode")?.unwrap() else {
        panic!()
    };
    let mut names = vec!["self".to_string()];
    if mode.as_ref() != "bad" {
        names.push("__class__".into());
    }
    let locals = heap.locals_storage(names)?;
    if mode.as_ref() != "deleted" {
        heap.locals_set(locals, Value::from("self"), arguments.varargs[0].clone())?;
    }
    if mode.as_ref() != "bad" {
        let classcell = handle(heap.get_attr(env, "classcell")?.unwrap());
        heap.locals_bind_cell(locals, "__class__", classcell)?;
    }
    let mut code = NativeCodeMetadata::new("super_fixture.py", "zero", "zero", 1);
    code.flags = 3;
    code.argcount = if mode.as_ref() == "noargs" { 0 } else { 1 };
    code.varnames = vec!["self".into()];
    if mode.as_ref() != "missing" {
        code.freevars = vec!["__class__".into()];
    }
    heap.set_frame_code(
        code,
        2,
        10,
        Value::Object(heap.module_dict(env)?),
        Value::Object(locals),
    )?;
    heap.construct_super(&CallArgs::default())?.get()
}
#[test]
fn zero_argument_super_reads_real_free_cell_and_parameter_cell_with_exact_failure_priority() {
    let mut heap = Heap::new();
    let (_, _, _, leaf, instance) = hierarchy(&heap);
    let env = heap.module("zero").unwrap();
    let cell = heap.cell(Some(Value::Object(leaf))).unwrap();
    heap.set_attr(env, "classcell", Value::Object(cell))
        .unwrap();
    let function = native(&heap, zero_source, Some(env));
    for (mode, message) in [
        ("noargs", "super(): no arguments"),
        ("deleted", "super(): arg[0] deleted"),
        ("missing", "super(): __class__ cell not found"),
        ("bad", "super(): bad __class__ cell"),
    ] {
        heap.set_attr(env, "mode", Value::from(mode)).unwrap();
        let error = heap
            .call(function, args([Value::Object(instance)]))
            .err()
            .unwrap();
        assert!(
            heap.error_matches(&error, BuiltinType::RuntimeError)
                .unwrap()
        );
        let RuntimeError::Raised(error) = error else {
            panic!()
        };
        assert_eq!(
            heap.exception_info(error).unwrap().arguments,
            vec![Value::from(message)]
        );
        heap.clear_exception(error).unwrap();
    }
    heap.set_attr(env, "mode", Value::from("normal")).unwrap();
    heap.cell_set(cell, None).unwrap();
    let error = heap
        .call(function, args([Value::Object(instance)]))
        .err()
        .unwrap();
    let RuntimeError::Raised(error) = error else {
        panic!()
    };
    assert_eq!(
        heap.exception_info(error).unwrap().arguments,
        vec![Value::from("super(): empty __class__ cell")]
    );
    heap.clear_exception(error).unwrap();
    heap.cell_set(cell, Some(Value::from(42i64))).unwrap();
    let error = heap
        .call(function, args([Value::Object(instance)]))
        .err()
        .unwrap();
    let RuntimeError::Raised(error) = error else {
        panic!()
    };
    assert_eq!(
        heap.exception_info(error).unwrap().arguments,
        vec![Value::from("super(): __class__ is not a type (int)")]
    );
    heap.clear_exception(error).unwrap();
    heap.cell_set(cell, Some(Value::Object(leaf))).unwrap();
    let result = heap
        .call(function, args([Value::Object(instance)]))
        .unwrap();
    let info = heap.super_info(handle(result.get().unwrap())).unwrap();
    assert_eq!(info.thisclass, leaf);
    assert_eq!(info.receiver, Some(Value::Object(instance)));
    heap.collect().unwrap();
    assert_eq!(heap.kind(instance).unwrap(), ObjectKind::Instance);
}

#[test]
fn super_root_traces_type_receiver_and_shared_cycles_until_released() {
    let heap = Heap::new();
    let (_, _, _, leaf, instance) = hierarchy(&heap);
    let bound = sup(&heap, leaf, Some(Value::Object(instance)));
    let handle = handle(bound.get().unwrap());
    heap.set_attr(instance, "cycle", bound.get().unwrap())
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.kind(instance).unwrap(), ObjectKind::Instance);
    assert_eq!(heap.kind(handle).unwrap(), ObjectKind::Super);
    drop(bound);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(instance),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        heap.kind(handle),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(heap.kind(leaf), Err(RuntimeError::StaleHandle(_))));
}

fn error_observation(heap: &Heap, error: RuntimeError) -> serde_json::Value {
    use serde_json::json;
    match error {
        RuntimeError::TypeError(message) => json!({"class":"TypeError","message":message}),
        RuntimeError::RuntimeError(message) => json!({"class":"RuntimeError","message":message}),
        RuntimeError::Raised(error) => {
            let info = heap.exception_info(error).unwrap();
            let message = string_value(heap, &Value::Object(error)).unwrap();
            heap.clear_exception(error).unwrap();
            json!({"class":info.type_name,"message":message})
        }
        error => panic!("unexpected {error:?}"),
    }
}
pub fn observations() -> serde_json::Value {
    use serde_json::json;
    let mut result = serde_json::Map::new();
    let mut heap = Heap::new();
    let (root, left, right, leaf, instance) = hierarchy(&heap);
    for (class, value) in [(root, "root"), (left, "left"), (right, "right")] {
        heap.set_attr(class, "mark", Value::from(value)).unwrap();
    }
    heap.set_attr(instance, "mark", Value::from("instance"))
        .unwrap();
    let first = sup(&heap, leaf, Some(Value::Object(instance)));
    let next = sup(&heap, left, Some(Value::Object(instance)));
    let mut diamond = vec![
        representation_value(
            &heap,
            &attr(&mut heap.clone(), first.get().unwrap(), "mark"),
        )
        .unwrap(),
        representation_value(&heap, &attr(&mut heap.clone(), next.get().unwrap(), "mark")).unwrap(),
    ];
    heap.set_attr(right, "mark", Value::from("mutated"))
        .unwrap();
    diamond.push(
        representation_value(&heap, &attr(&mut heap.clone(), next.get().unwrap(), "mark")).unwrap(),
    );
    result.insert("diamond".into(), json!(diamond));
    let method = native(&heap, returns_first, None);
    heap.set_attr(root, "method", Value::Object(method))
        .unwrap();
    let method_value = heap.get_attribute(first.get().unwrap(), "method").unwrap();
    let instance_bound = heap
        .call(handle(method_value.get().unwrap()), CallArgs::default())
        .unwrap()
        .get()
        .unwrap()
        == Value::Object(instance);
    let class_bound = sup(&heap, leaf, Some(Value::Object(leaf)));
    let plain = attr(&mut heap, class_bound.get().unwrap(), "method") == Value::Object(method);
    let cm = heap.class_method(method).unwrap();
    heap.set_attr(root, "cm", Value::Object(cm)).unwrap();
    let bound = heap.get_attribute(first.get().unwrap(), "cm").unwrap();
    let classmethod = heap
        .call(handle(bound.get().unwrap()), CallArgs::default())
        .unwrap()
        .get()
        .unwrap()
        == Value::Object(leaf);
    let sm = heap.static_method(method).unwrap();
    heap.set_attr(root, "sm", Value::Object(sm)).unwrap();
    let bound = heap.get_attribute(first.get().unwrap(), "sm").unwrap();
    let staticmethod = heap
        .call(handle(bound.get().unwrap()), args([Value::from(42i64)]))
        .unwrap()
        .get()
        .unwrap()
        == Value::from(42i64);
    result.insert("binding".into(),json!({"instance":instance_bound,"class_unbound":plain,"classmethod":classmethod,"staticmethod":staticmethod}));
    result.insert("members".into(),json!({"thisclass":attr(&mut heap,first.get().unwrap(),"__thisclass__")==Value::Object(leaf),"self":attr(&mut heap,first.get().unwrap(),"__self__")==Value::Object(instance),"selfclass":attr(&mut heap,first.get().unwrap(),"__self_class__")==Value::Object(leaf),"class":attr(&mut heap,first.get().unwrap(),"__class__")==Value::Object(heap.builtin_type(BuiltinType::Super).unwrap())}));
    let unbound = sup(&heap, leaf, None);
    let explicit_none = sup(&heap, leaf, Some(Value::None));
    result.insert(
        "repr".into(),
        json!([
            representation_value(&heap, &first.get().unwrap()).unwrap(),
            representation_value(&heap, &class_bound.get().unwrap()).unwrap(),
            representation_value(&heap, &unbound.get().unwrap()).unwrap()
        ]),
    );
    result.insert(
        "none_unbound".into(),
        json!(
            heap.super_info(handle(explicit_none.get().unwrap()))
                .unwrap()
                .receiver
                .is_none()
        ),
    );
    heap.set_attr(leaf, "parent", unbound.get().unwrap())
        .unwrap();
    let class_same = attr(&mut heap, Value::Object(leaf), "parent") == unbound.get().unwrap();
    let bound = heap
        .get_attribute(Value::Object(instance), "parent")
        .unwrap();
    result.insert("unbound_descriptor".into(),json!({"class_same":class_same,"instance_new":bound.get().unwrap()!=unbound.get().unwrap(),"self":heap.super_info(handle(bound.get().unwrap())).unwrap().receiver==Some(Value::Object(instance)),"bound_keeps_identity":heap.super_bind(handle(bound.get().unwrap()),Some(Value::from(42i64))).unwrap().get().unwrap()==bound.get().unwrap()}));
    let (desc, env) = make_descriptor(&heap);
    heap.set_attr(root, "field", Value::Object(desc)).unwrap();
    assert_eq!(
        attr(&mut heap, first.get().unwrap(), "field"),
        Value::from(7i64)
    );
    assert_eq!(
        attr(&mut heap, class_bound.get().unwrap(), "field"),
        Value::from(7i64)
    );
    let proxy_class = typ(
        &heap,
        "Proxy",
        vec![heap.builtin_type(BuiltinType::Object).unwrap()],
    );
    heap.set_attr(proxy_class, "__class__", Value::Object(leaf))
        .unwrap();
    let proxy = heap.instance(proxy_class).unwrap();
    let proxied = sup(&heap, leaf, Some(Value::Object(proxy)));
    assert_eq!(
        attr(&mut heap, proxied.get().unwrap(), "field"),
        Value::from(7i64)
    );
    let meta_base = typ(
        &heap,
        "MetaBase",
        vec![heap.builtin_type(BuiltinType::Type).unwrap()],
    );
    let meta = typ(&heap, "Meta", vec![meta_base]);
    let class = typ(
        &heap,
        "C",
        vec![heap.builtin_type(BuiltinType::Object).unwrap()],
    );
    heap.set_metaclass(class, Some(meta)).unwrap();
    heap.set_attr(meta_base, "field", Value::Object(desc))
        .unwrap();
    let meta_super = sup(&heap, meta, Some(Value::Object(class)));
    assert_eq!(
        attr(&mut heap, meta_super.get().unwrap(), "field"),
        Value::from(7i64)
    );
    let events = heap
        .list_items(handle(heap.get_attr(env, "log").unwrap().unwrap()))
        .unwrap()
        .iter()
        .map(|event| {
            let values = heap.tuple_items(handle(event.clone())).unwrap();
            json!([
                if values[0] == Value::None {
                    "none"
                } else if values[0] == Value::Object(instance) {
                    "instance"
                } else if values[0] == Value::Object(proxy) {
                    "proxy"
                } else if values[0] == Value::Object(class) {
                    "type"
                } else {
                    panic!()
                },
                heap.type_metadata(handle(values[1].clone())).unwrap().name
            ])
        })
        .collect::<Vec<_>>();
    result.insert("descriptor_modes".into(), json!(events));
    let error = heap
        .builtin_exception(BuiltinType::IndexError, vec![Value::from("identity")], None)
        .unwrap();
    heap.set_attr(env, "error", Value::Object(error)).unwrap();
    let same = matches!(heap.get_attribute(first.get().unwrap(),"field"),Err(RuntimeError::Raised(caught))if caught==error);
    heap.clear_exception(error).unwrap();
    result.insert("descriptor_exception_identity".into(), json!(same));
    let missing = heap
        .get_attribute(first.get().unwrap(), "absent")
        .err()
        .unwrap();
    result.insert("missing".into(), error_observation(&heap, missing));
    let mut readonly = Vec::new();
    for name in ["__thisclass__", "__self__", "__self_class__"] {
        let error = heap
            .set_attribute(unbound.get().unwrap(), name, Value::None)
            .unwrap_err();
        readonly.push(error_observation(&heap, error));
    }
    result.insert("readonly".into(), json!(readonly));
    let other = heap.instance(root).unwrap();
    let mut errors = Vec::new();
    for values in [
        vec![Value::from(1i64), Value::Object(instance)],
        vec![Value::Object(leaf), Value::Object(other)],
        vec![Value::Object(leaf), Value::Object(root)],
        vec![Value::Object(leaf), Value::Object(instance), Value::None],
    ] {
        errors.push(error_observation(
            &heap,
            heap.construct_super(&args(values)).err().unwrap(),
        ));
    }
    errors.push(error_observation(
        &heap,
        heap.construct_super(&CallArgs {
            arguments: vec![Argument::Keyword("type".into(), Value::Object(leaf))],
        })
        .err()
        .unwrap(),
    ));
    result.insert("constructor_errors".into(), json!(errors));
    let get = heap
        .get_attribute(unbound.get().unwrap(), "__get__")
        .unwrap();
    let mut get_errors = Vec::new();
    for values in [vec![], vec![Value::None, Value::None, Value::None]] {
        let error = heap
            .call(handle(get.get().unwrap()), args(values))
            .err()
            .unwrap();
        get_errors.push(error_observation(&heap, error));
    }
    result.insert("descriptor_arity".into(), json!(get_errors));
    let initializer = heap
        .get_attribute(unbound.get().unwrap(), "__init__")
        .unwrap();
    heap.call(
        handle(initializer.get().unwrap()),
        args([Value::Object(leaf), Value::Object(instance)]),
    )
    .unwrap();
    let now_bound = heap
        .super_info(handle(unbound.get().unwrap()))
        .unwrap()
        .receiver
        == Some(Value::Object(instance));
    let error = heap
        .call(
            handle(initializer.get().unwrap()),
            args([Value::from(1i64), Value::Object(instance)]),
        )
        .err()
        .unwrap();
    result.insert("reinit".into(),json!({"bound":now_bound,"error":error_observation(&heap,error),"atomic":heap.super_info(handle(unbound.get().unwrap())).unwrap().receiver==Some(Value::Object(instance))}));
    let zero_env = heap.module("zero_oracle").unwrap();
    let cell = heap.cell(Some(Value::Object(leaf))).unwrap();
    heap.set_attr(zero_env, "classcell", Value::Object(cell))
        .unwrap();
    let zero = native(&heap, zero_source, Some(zero_env));
    let mut zero_errors = Vec::new();
    for mode in ["noargs", "deleted", "missing"] {
        heap.set_attr(zero_env, "mode", Value::from(mode)).unwrap();
        let error = heap
            .call(zero, args([Value::Object(instance)]))
            .err()
            .unwrap();
        zero_errors.push(error_observation(&heap, error));
    }
    heap.set_attr(zero_env, "mode", Value::from("normal"))
        .unwrap();
    for value in [None, Some(Value::from(42i64))] {
        heap.cell_set(cell, value).unwrap();
        let error = heap
            .call(zero, args([Value::Object(instance)]))
            .err()
            .unwrap();
        zero_errors.push(error_observation(&heap, error));
    }
    result.insert("zero_errors".into(), json!(zero_errors));
    heap.cell_set(cell, Some(Value::Object(leaf))).unwrap();
    let before = heap.call(zero, args([Value::Object(instance)])).unwrap();
    heap.cell_set(cell, Some(Value::Object(left))).unwrap();
    let after = heap.call(zero, args([Value::Object(instance)])).unwrap();
    result.insert("class_cell_live".into(),json!({"before":heap.super_info(handle(before.get().unwrap())).unwrap().thisclass==leaf,"after":heap.super_info(handle(after.get().unwrap())).unwrap().thisclass==left,"same_receiver":heap.super_info(handle(after.get().unwrap())).unwrap().receiver==Some(Value::Object(instance))}));
    serde_json::Value::Object(result)
}
