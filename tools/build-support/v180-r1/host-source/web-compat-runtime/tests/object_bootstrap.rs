use pyrustc_web_compat_runtime::*;
fn typ(heap: &Heap, name: &str, bases: Vec<ObjectHandle>) -> ObjectHandle {
    heap.type_object(TypeMetadata {
        name: name.into(),
        module: "__main__".into(),
        bases,
    })
    .unwrap()
}
fn args(values: impl IntoIterator<Item = Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn native(heap: &Heap, code: NativeCode, environment: Option<ObjectHandle>) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment,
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
fn environment(heap: &Heap) -> ObjectHandle {
    let env = heap.module("bootstrap_fixture").unwrap();
    let log = heap.list(vec![]).unwrap();
    heap.set_attr(env, "log", Value::Object(log)).unwrap();
    env
}
fn log(heap: &Heap, env: ObjectHandle, value: &str) -> RuntimeResult<()> {
    heap.list_append(
        heap.get_attr(env, "log")?.unwrap().object().unwrap(),
        Value::from(value),
    )
}
fn logs(heap: &Heap, env: ObjectHandle) -> Vec<String> {
    heap.list_items(
        heap.get_attr(env, "log")
            .unwrap()
            .unwrap()
            .object()
            .unwrap(),
    )
    .unwrap()
    .into_iter()
    .map(|value| {
        let Value::Unicode(value) = value else {
            panic!()
        };
        value.to_string()
    })
    .collect()
}
fn call_object_new(heap: &mut Heap, class: ObjectHandle) -> RuntimeResult<Value> {
    let object = heap.builtin_type(BuiltinType::Object)?;
    let new = heap.get_attr(object, "__new__")?.unwrap().object().unwrap();
    heap.call(new, args([Value::Object(class)]))?.get()
}
fn new(heap: &mut Heap, env: Option<ObjectHandle>, arguments: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "new")?;
    if let Some(value) = heap.get_attr(env, "new_return")? {
        return Ok(value);
    }
    let class = arguments.varargs[0].object().unwrap();
    call_object_new(heap, class)
}
fn init(heap: &mut Heap, env: Option<ObjectHandle>, arguments: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "init")?;
    let instance = arguments.varargs[0].object().unwrap();
    let seen = heap.tuple(arguments.varargs[1..].to_vec())?;
    heap.set_attr(instance, "seen", Value::Object(seen))?;
    let keywords = heap.dict()?;
    for (name, value) in arguments.varkw {
        heap.dict_set(keywords, Value::from(name), value)?;
    }
    heap.set_attr(instance, "keywords", Value::Object(keywords))?;
    heap.collect()?;
    Ok(heap.get_attr(env, "init_return")?.unwrap_or(Value::None))
}

#[test]
fn ordinary_object_and_plain_class_allocate_actual_instances_and_reject_excess_arguments() {
    let mut heap = Heap::new();
    let object = heap.builtin_type(BuiltinType::Object).unwrap();
    let plain = typ(&heap, "Plain", vec![object]);
    let allocated = heap.call(plain, CallArgs::default()).unwrap();
    assert_eq!(
        heap.instance_class(allocated.get().unwrap().object().unwrap())
            .unwrap(),
        plain
    );
    assert!(
        matches!(heap.call(plain,args([Value::from(1i64)])),Err(RuntimeError::TypeError(message))if message=="Plain() takes no arguments")
    );
    assert!(
        matches!(heap.call(object,args([Value::from(1i64)])),Err(RuntimeError::TypeError(message))if message=="object() takes no arguments")
    );
    let featureless = heap.call(object, CallArgs::default()).unwrap();
    let error = heap
        .set_attribute(featureless.get().unwrap(), "field", Value::from(1i64))
        .unwrap_err();
    assert!(
        heap.error_matches(&error, BuiltinType::AttributeError)
            .unwrap()
    );
    let new = heap
        .get_attr(object, "__new__")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    assert!(
        matches!(heap.call(new,CallArgs::default()),Err(RuntimeError::TypeError(message))if message=="object.__new__(): not enough arguments")
    );
    assert!(
        matches!(heap.call(new,args([Value::from(1i64)])),Err(RuntimeError::TypeError(message))if message=="object.__new__(X): X is not a type object (int)")
    );
    for kind in [
        BuiltinType::List,
        BuiltinType::Function,
        BuiltinType::Module,
        BuiltinType::Template,
        BuiltinType::Property,
        BuiltinType::BaseException,
        BuiltinType::Type,
    ] {
        let class = heap.builtin_type(kind).unwrap();
        assert!(
            matches!(heap.call(new,args([Value::Object(class)])),Err(RuntimeError::TypeError(message))if message.contains("is not safe")),
            "{kind:?}"
        );
    }
}
#[test]
fn ordinary_custom_new_init_argument_rules_return_checks_and_gc_match_python() {
    let mut heap = Heap::new();
    let object = heap.builtin_type(BuiltinType::Object).unwrap();
    let generic = heap.builtin_type(BuiltinType::Generic).unwrap();
    for (name, base, has_new, has_init, expected) in [
        ("InitOnly", object, false, true, vec!["init"]),
        ("NewOnly", object, true, false, vec!["new"]),
        ("Both", object, true, true, vec!["new", "init"]),
        ("GenericInit", generic, false, true, vec!["init"]),
    ] {
        let class = typ(&heap, name, vec![base]);
        let env = environment(&heap);
        if has_new {
            let method = native(&heap, new, Some(env));
            heap.set_attr(class, "__new__", Value::Object(method))
                .unwrap();
        }
        if has_init {
            let method = native(&heap, init, Some(env));
            heap.set_attr(class, "__init__", Value::Object(method))
                .unwrap();
        }
        let result = heap
            .call(
                class,
                CallArgs {
                    arguments: vec![
                        Argument::Positional(Value::from(7i64)),
                        Argument::Keyword("flag".into(), Value::from(8i64)),
                    ],
                },
            )
            .unwrap();
        let instance = result.get().unwrap().object().unwrap();
        assert_eq!(heap.instance_class(instance).unwrap(), class);
        assert_eq!(logs(&heap, env), expected);
        if has_init {
            let seen = heap
                .get_attr(instance, "seen")
                .unwrap()
                .unwrap()
                .object()
                .unwrap();
            assert_eq!(heap.tuple_items(seen).unwrap(), vec![Value::from(7i64)]);
            let keywords = heap
                .get_attr(instance, "keywords")
                .unwrap()
                .unwrap()
                .object()
                .unwrap();
            assert_eq!(
                heap.dict_get(keywords, &Value::from("flag")).unwrap(),
                Some(Value::from(8i64))
            );
        }
    }
    let class = typ(&heap, "ForeignReturn", vec![object]);
    let env = environment(&heap);
    heap.set_attr(env, "new_return", Value::from(77i64))
        .unwrap();
    let allocator = native(&heap, new, Some(env));
    let initializer = native(&heap, init, Some(env));
    heap.set_attr(class, "__new__", Value::Object(allocator))
        .unwrap();
    heap.set_attr(class, "__init__", Value::Object(initializer))
        .unwrap();
    assert_eq!(
        heap.call(class, args([Value::from(1i64)]))
            .unwrap()
            .get()
            .unwrap(),
        Value::from(77i64)
    );
    assert_eq!(logs(&heap, env), vec!["new"]);
    let class = typ(&heap, "BadInit", vec![object]);
    let env = environment(&heap);
    heap.set_attr(env, "init_return", Value::from(1i64))
        .unwrap();
    let initializer = native(&heap, init, Some(env));
    heap.set_attr(class, "__init__", Value::Object(initializer))
        .unwrap();
    assert!(
        matches!(heap.call(class,CallArgs::default()),Err(RuntimeError::TypeError(message))if message=="__init__() should return None, not 'int'")
    );
}
#[test]
fn ordinary_object_init_subclass_is_cooperative_bound_and_validates_keywords() {
    fn body(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
        Ok(Value::None)
    }
    let mut heap = Heap::new();
    let object = heap.builtin_type(BuiltinType::Object).unwrap();
    let callback = native(&heap, body, None);
    let made = heap
        .build_class(
            ClassSpec {
                name: "Child".into(),
                module: "__main__".into(),
                bases: vec![object],
                metaclass: None,
                keywords: vec![],
            },
            callback,
        )
        .unwrap();
    assert_eq!(
        heap.kind(made.get().unwrap().object().unwrap()).unwrap(),
        ObjectKind::Type
    );
    assert!(
        matches!(heap.build_class(ClassSpec{name:"Rejected".into(),module:"__main__".into(),bases:vec![object],metaclass:None,keywords:vec![("flag".into(),Value::from(1i64))]},callback),Err(RuntimeError::TypeError(message))if message=="Rejected.__init_subclass__() takes no keyword arguments")
    );
    let hook = heap
        .get_attribute(Value::Object(object), "__init_subclass__")
        .unwrap();
    assert_eq!(
        heap.call(hook.get().unwrap().object().unwrap(), CallArgs::default())
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
    assert!(
        matches!(heap.call(hook.get().unwrap().object().unwrap(),args([Value::from(1i64)])),Err(RuntimeError::TypeError(message))if message=="object.__init_subclass__() takes no arguments (1 given)")
    );
}

#[test]
fn typed_exception_allocators_and_stop_value_use_their_own_native_layout() {
    fn initialize_exception(
        heap: &mut Heap,
        env: Option<ObjectHandle>,
        arguments: BoundCall,
    ) -> RuntimeResult<Value> {
        let env = env.unwrap();
        log(heap, env, "exception_init")?;
        let base = heap.builtin_type(BuiltinType::BaseException)?;
        let init = heap.get_attr(base, "__init__")?.unwrap().object().unwrap();
        heap.call(
            init,
            args([arguments.varargs[0].clone(), Value::from("changed")]),
        )?;
        heap.collect()?;
        Ok(Value::None)
    }
    fn no_init(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
        Ok(Value::None)
    }
    let mut heap = Heap::new();
    let error_type = heap.builtin_type(BuiltinType::ValueError).unwrap();
    let exception = heap
        .call(error_type, args([Value::from("payload")]))
        .unwrap();
    let handle = exception.get().unwrap().object().unwrap();
    assert_eq!(heap.kind(handle).unwrap(), ObjectKind::Exception);
    assert_eq!(heap.exception_info(handle).unwrap().class, Some(error_type));
    assert_eq!(
        string_value(&heap, &exception.get().unwrap()).unwrap(),
        "payload"
    );
    let custom = typ(&heap, "CustomError", vec![error_type]);
    let env = environment(&heap);
    let method = native(&heap, initialize_exception, Some(env));
    heap.set_attr(custom, "__init__", Value::Object(method))
        .unwrap();
    let custom_value = heap
        .call(
            custom,
            CallArgs {
                arguments: vec![Argument::Keyword("flag".into(), Value::from(1i64))],
            },
        )
        .unwrap();
    let custom_handle = custom_value.get().unwrap().object().unwrap();
    assert_eq!(heap.kind(custom_handle).unwrap(), ObjectKind::Exception);
    assert_eq!(
        heap.exception_info(custom_handle).unwrap().class,
        Some(custom)
    );
    assert_eq!(
        heap.exception_info(custom_handle).unwrap().arguments,
        vec![Value::from("changed")]
    );
    assert_eq!(logs(&heap, env), vec!["exception_init"]);
    let stop_type = heap.builtin_type(BuiltinType::StopIteration).unwrap();
    let stop = heap
        .call(stop_type, args([Value::from("original")]))
        .unwrap();
    let stop_handle = stop.get().unwrap().object().unwrap();
    assert_eq!(
        heap.exception_info(stop_handle).unwrap().value,
        Value::from("original")
    );
    let base = heap.builtin_type(BuiltinType::BaseException).unwrap();
    let base_init = heap
        .get_attr(base, "__init__")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    heap.call(
        base_init,
        args([stop.get().unwrap(), Value::from("base init")]),
    )
    .unwrap();
    assert_eq!(
        heap.exception_info(stop_handle).unwrap().value,
        Value::from("original")
    );
    assert_eq!(
        heap.exception_info(stop_handle).unwrap().arguments,
        vec![Value::from("base init")]
    );
    let stop_init = heap
        .get_attr(stop_type, "__init__")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    heap.call(
        stop_init,
        args([stop.get().unwrap(), Value::from("stop init")]),
    )
    .unwrap();
    assert_eq!(
        heap.exception_info(stop_handle).unwrap().value,
        Value::from("stop init")
    );
    let child = typ(&heap, "UninitializedStop", vec![stop_type]);
    let initializer = native(&heap, no_init, None);
    heap.set_attr(child, "__init__", Value::Object(initializer))
        .unwrap();
    let child = heap
        .call(child, args([Value::from("constructor")]))
        .unwrap();
    let info = heap
        .exception_info(child.get().unwrap().object().unwrap())
        .unwrap();
    assert_eq!(info.value, Value::None);
    assert_eq!(info.arguments, vec![Value::from("constructor")]);
}

fn meta_new(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "meta_new")?;
    if let Some(value) = heap.get_attr(env, "meta_return")? {
        return Ok(value);
    }
    let typ = heap.builtin_type(BuiltinType::Type)?;
    let new = heap.get_attr(typ, "__new__")?.unwrap().object().unwrap();
    heap.call(
        new,
        CallArgs {
            arguments: arguments
                .varargs
                .into_iter()
                .map(Argument::Positional)
                .chain(
                    arguments
                        .varkw
                        .into_iter()
                        .map(|(key, value)| Argument::Keyword(key, value)),
                )
                .collect(),
        },
    )?
    .get()
}
fn meta_init(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "meta_init")?;
    heap.collect()?;
    let typ = heap.builtin_type(BuiltinType::Type)?;
    let init = heap.get_attr(typ, "__init__")?.unwrap().object().unwrap();
    heap.call(
        init,
        CallArgs {
            arguments: arguments
                .varargs
                .into_iter()
                .map(Argument::Positional)
                .chain(
                    arguments
                        .varkw
                        .into_iter()
                        .map(|(key, value)| Argument::Keyword(key, value)),
                )
                .collect(),
        },
    )?;
    Ok(heap.get_attr(env, "init_return")?.unwrap_or(Value::None))
}
#[test]
fn metaclass_direct_calls_and_class_builder_initialize_once_and_preserve_non_type_returns() {
    fn body(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
        log(heap, env.unwrap(), "body")?;
        Ok(Value::None)
    }
    let mut heap = Heap::new();
    let builtin_type = heap.builtin_type(BuiltinType::Type).unwrap();
    let object = heap.builtin_type(BuiltinType::Object).unwrap();
    let meta = typ(&heap, "Meta", vec![builtin_type]);
    let env = environment(&heap);
    let allocator = native(&heap, meta_new, Some(env));
    let initializer = native(&heap, meta_init, Some(env));
    heap.set_attr(meta, "__new__", Value::Object(allocator))
        .unwrap();
    heap.set_attr(meta, "__init__", Value::Object(initializer))
        .unwrap();
    let bases = heap.tuple(vec![Value::Object(object)]).unwrap();
    let _bases_root = heap.root(Value::Object(bases)).unwrap();
    let namespace = heap.dict().unwrap();
    let made = heap
        .call(
            meta,
            args([
                Value::from("Made"),
                Value::Object(bases),
                Value::Object(namespace),
            ]),
        )
        .unwrap();
    let class = made.get().unwrap().object().unwrap();
    assert_eq!(heap.kind(class).unwrap(), ObjectKind::Type);
    assert_eq!(heap.type_of(&Value::Object(class)).unwrap(), meta);
    assert_eq!(logs(&heap, env), vec!["meta_new", "meta_init"]);
    let log_list = heap.list(vec![]).unwrap();
    heap.set_attr(env, "log", Value::Object(log_list)).unwrap();
    let callback = native(&heap, body, Some(env));
    heap.build_class(
        ClassSpec {
            name: "Built".into(),
            module: "__main__".into(),
            bases: vec![object],
            metaclass: Some(meta),
            keywords: vec![],
        },
        callback,
    )
    .unwrap();
    assert_eq!(logs(&heap, env), vec!["body", "meta_new", "meta_init"]);
    let log_list = heap.list(vec![]).unwrap();
    heap.set_attr(env, "log", Value::Object(log_list)).unwrap();
    heap.set_attr(env, "meta_return", Value::from(9i64))
        .unwrap();
    let namespace = heap.dict().unwrap();
    assert_eq!(
        heap.call(
            meta,
            args([
                Value::from("Skipped"),
                Value::Object(bases),
                Value::Object(namespace)
            ])
        )
        .unwrap()
        .get()
        .unwrap(),
        Value::from(9i64)
    );
    assert_eq!(logs(&heap, env), vec!["meta_new"]);
}

fn error_json(heap: &Heap, error: RuntimeError) -> serde_json::Value {
    use serde_json::json;
    match error {
        RuntimeError::TypeError(message) => json!({"class":"TypeError","message":message}),
        RuntimeError::Raised(error) => {
            let info = heap.exception_info(error).unwrap();
            let message = string_value(heap, &Value::Object(error)).unwrap();
            heap.clear_exception(error).unwrap();
            json!({"class":info.type_name,"message":message})
        }
        error => {
            let error = heap.prepare_error(error).unwrap();
            if matches!(error, RuntimeError::Raised(_)) {
                error_json(heap, error)
            } else {
                panic!("{error:?}")
            }
        }
    }
}
fn initializer(
    heap: &mut Heap,
    object: ObjectHandle,
    receiver: Value,
    extra: Vec<Value>,
) -> RuntimeResult<RootGuard> {
    let method = heap
        .get_attr(object, "__init__")?
        .unwrap()
        .object()
        .unwrap();
    heap.call(method, args(std::iter::once(receiver).chain(extra)))
}
pub fn observations() -> serde_json::Value {
    use serde_json::json;
    let mut result = serde_json::Map::new();
    let mut heap = Heap::new();
    let object = heap.builtin_type(BuiltinType::Object).unwrap();
    let plain = typ(&heap, "Plain", vec![object]);
    let plain_value = heap.call(plain, CallArgs::default()).unwrap();
    let plain_error = heap.call(plain, args([Value::from(1i64)])).err().unwrap();
    result.insert("plain".into(),json!({"actual_class":heap.instance_class(plain_value.get().unwrap().object().unwrap()).unwrap()==plain,"error":error_json(&heap,plain_error)}));
    let mut classes = Vec::new();
    for (name, has_new, has_init) in [
        ("InitOnly", false, true),
        ("NewOnly", true, false),
        ("Both", true, true),
    ] {
        let class = typ(&heap, name, vec![object]);
        let env = environment(&heap);
        if has_new {
            let f = native(&heap, new, Some(env));
            heap.set_attr(class, "__new__", Value::Object(f)).unwrap();
        }
        if has_init {
            let f = native(&heap, init, Some(env));
            heap.set_attr(class, "__init__", Value::Object(f)).unwrap();
        }
        let value = heap
            .call(
                class,
                CallArgs {
                    arguments: vec![
                        Argument::Positional(Value::from(7i64)),
                        Argument::Keyword("flag".into(), Value::from(8i64)),
                    ],
                },
            )
            .unwrap();
        let instance = value.get().unwrap().object().unwrap();
        result.insert(name.into(),json!({"actual_class":heap.instance_class(instance).unwrap()==class,"events":logs(&heap,env),"payload":if has_init{let seen=heap.get_attr(instance,"seen").unwrap().unwrap().object().unwrap();heap.tuple_items(seen).unwrap()==vec![Value::from(7i64)]&&heap.dict_get(heap.get_attr(instance,"keywords").unwrap().unwrap().object().unwrap(),&Value::from("flag")).unwrap()==Some(Value::from(8i64))}else{true}}));
        classes.push((class, value));
    }
    let object_new = heap
        .get_attr(object, "__new__")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    let mut new_errors = Vec::new();
    for values in [
        vec![],
        vec![Value::from(1i64)],
        vec![Value::Object(plain), Value::from(1i64)],
        vec![Value::Object(classes[1].0), Value::from(1i64)],
    ] {
        let error = heap.call(object_new, args(values)).err().unwrap();
        new_errors.push(error_json(&heap, error));
    }
    result.insert("explicit_new_errors".into(), json!(new_errors));
    let mut init_results = Vec::new();
    for (receiver, extra) in [
        (plain_value.get().unwrap(), vec![Value::from(1i64)]),
        (classes[0].1.get().unwrap(), vec![Value::from(1i64)]),
        (classes[1].1.get().unwrap(), vec![Value::from(1i64)]),
        (Value::from(1i64), vec![Value::from(2i64)]),
        (
            Value::Object(heap.list(vec![]).unwrap()),
            vec![Value::from(1i64)],
        ),
    ] {
        init_results.push(match initializer(&mut heap, object, receiver, extra) {
            Ok(value) => json!({"none":value.get().unwrap()==Value::None}),
            Err(error) => error_json(&heap, error),
        });
    }
    result.insert("explicit_init".into(), json!(init_results));
    let mut unsafe_new = Vec::new();
    for kind in [
        BuiltinType::List,
        BuiltinType::Function,
        BuiltinType::Module,
        BuiltinType::Template,
        BuiltinType::Interpolation,
        BuiltinType::Property,
        BuiltinType::ValueError,
        BuiltinType::Type,
    ] {
        let class = heap.builtin_type(kind).unwrap();
        let error = heap
            .call(object_new, args([Value::Object(class)]))
            .err()
            .unwrap();
        unsafe_new.push(error_json(&heap, error));
    }
    result.insert("unsafe_allocators".into(), json!(unsafe_new));
    let featureless = heap.call(object, CallArgs::default()).unwrap();
    let mut no_attrs = Vec::new();
    for (name, value) in [
        ("field", Value::from(1i64)),
        ("__new__", Value::None),
        ("__class__", Value::Object(plain)),
    ] {
        let error = heap
            .set_attribute(featureless.get().unwrap(), name, value)
            .unwrap_err();
        no_attrs.push(error_json(&heap, error));
    }
    result.insert("object_no_attributes".into(), json!(no_attrs));
    let class = typ(&heap, "BadInit", vec![object]);
    let env = environment(&heap);
    heap.set_attr(env, "init_return", Value::from(1i64))
        .unwrap();
    let f = native(&heap, init, Some(env));
    heap.set_attr(class, "__init__", Value::Object(f)).unwrap();
    let error = heap.call(class, CallArgs::default()).err().unwrap();
    result.insert("bad_init_return".into(), error_json(&heap, error));
    let foreign = typ(&heap, "ForeignReturn", vec![object]);
    let env = environment(&heap);
    heap.set_attr(env, "new_return", Value::from(77i64))
        .unwrap();
    let new = native(&heap, new, Some(env));
    let init = native(&heap, init, Some(env));
    heap.set_attr(foreign, "__new__", Value::Object(new))
        .unwrap();
    heap.set_attr(foreign, "__init__", Value::Object(init))
        .unwrap();
    let returned = heap.call(foreign, args([Value::from(1i64)])).unwrap();
    result.insert(
        "foreign_return".into(),
        json!({"value":returned.get().unwrap()==Value::from(77i64),"events":logs(&heap,env)}),
    );
    let mut immutable = Vec::new();
    for class in [object, heap.builtin_type(BuiltinType::Type).unwrap()] {
        let error = heap
            .set_attribute(Value::Object(class), "injected", Value::from(1i64))
            .unwrap_err();
        immutable.push(error_json(&heap, error));
    }
    result.insert("immutable_types".into(), json!(immutable));
    let hook = heap
        .get_attribute(Value::Object(object), "__init_subclass__")
        .unwrap();
    let none = heap
        .call(hook.get().unwrap().object().unwrap(), CallArgs::default())
        .unwrap()
        .get()
        .unwrap()
        == Value::None;
    let error = heap
        .call(
            hook.get().unwrap().object().unwrap(),
            args([Value::from(1i64)]),
        )
        .err()
        .unwrap();
    let argerror = error_json(&heap, error);
    let error = heap
        .call(
            hook.get().unwrap().object().unwrap(),
            CallArgs {
                arguments: vec![Argument::Keyword("flag".into(), Value::from(1i64))],
            },
        )
        .err()
        .unwrap();
    result.insert(
        "init_subclass".into(),
        json!({"none":none,"positional":argerror,"keyword":error_json(&heap,error)}),
    );
    let error_type = heap.builtin_type(BuiltinType::ValueError).unwrap();
    let exception = heap
        .call(error_type, args([Value::from("payload")]))
        .unwrap();
    let exception_handle = exception.get().unwrap().object().unwrap();
    result.insert("exception_layout".into(),json!({"class":heap.exception_info(exception_handle).unwrap().class==Some(error_type),"text":string_value(&heap,&exception.get().unwrap()).unwrap()}));
    let stop_type = heap.builtin_type(BuiltinType::StopIteration).unwrap();
    let stop = heap
        .call(stop_type, args([Value::from("original")]))
        .unwrap();
    let handle = stop.get().unwrap().object().unwrap();
    let base = heap.builtin_type(BuiltinType::BaseException).unwrap();
    initializer(
        &mut heap,
        base,
        stop.get().unwrap(),
        vec![Value::from("base init")],
    )
    .unwrap();
    let first = heap.exception_info(handle).unwrap().value == Value::from("original");
    initializer(
        &mut heap,
        stop_type,
        stop.get().unwrap(),
        vec![Value::from("stop init")],
    )
    .unwrap();
    let second = heap.exception_info(handle).unwrap().value == Value::from("stop init");
    result.insert("stop_init_independent".into(), json!([first, second]));
    let builtin_type = heap.builtin_type(BuiltinType::Type).unwrap();
    let meta = typ(&heap, "Meta", vec![builtin_type]);
    let env = environment(&heap);
    let allocator = native(&heap, meta_new, Some(env));
    let initializer = native(&heap, meta_init, Some(env));
    heap.set_attr(meta, "__new__", Value::Object(allocator))
        .unwrap();
    heap.set_attr(meta, "__init__", Value::Object(initializer))
        .unwrap();
    let bases = heap.tuple(vec![Value::Object(object)]).unwrap();
    let _bases_root = heap.root(Value::Object(bases)).unwrap();
    let namespace = heap.dict().unwrap();
    let made = heap
        .call(
            meta,
            args([
                Value::from("Made"),
                Value::Object(bases),
                Value::Object(namespace),
            ]),
        )
        .unwrap();
    result.insert("metaclass_direct".into(),json!({"actual_type":heap.type_of(&made.get().unwrap()).unwrap()==meta,"events":logs(&heap,env)}));
    serde_json::Value::Object(result)
}
