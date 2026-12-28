use pyrustc_web_compat_runtime::*;
fn invoke(
    h: &mut Heap,
    owner: ObjectHandle,
    name: &str,
    receiver: Value,
    extra: Vec<Value>,
) -> RuntimeResult<RootGuard> {
    let descriptor = h
        .get_attribute(Value::Object(owner), name)?
        .get()?
        .object()
        .unwrap();
    h.call(
        descriptor,
        CallArgs {
            arguments: std::iter::once(receiver)
                .chain(extra)
                .map(Argument::Positional)
                .collect(),
        },
    )
}
fn cls(h: &Heap) -> ObjectHandle {
    h.type_object(TypeMetadata {
        name: "C".into(),
        module: "tests".into(),
        bases: vec![h.builtin_type(BuiltinType::Object).unwrap()],
    })
    .unwrap()
}
fn callback(h: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let state = env.unwrap();
    h.collect()?;
    let events = h.get_attr(state, "events")?.unwrap().object().unwrap();
    h.list_append(events, Value::from("callback"))?;
    Ok(h.get_attr(state, "result")?.unwrap())
}
fn install(h: &Heap, class: ObjectHandle, state: ObjectHandle, name: &str) {
    let f = h
        .function(NativeFunction {
            code: callback,
            environment: Some(state),
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: format!("C.{name}"),
                module: "tests".into(),
                signature: Signature {
                    parameters: if name=="__eq__" {vec![Parameter::required("self",ParameterKind::PositionalOnly),Parameter::required("other",ParameterKind::PositionalOnly)]}else{vec![Parameter::required("self", ParameterKind::PositionalOnly)]},
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    h.set_attr(class, name, Value::Object(f)).unwrap();
}
fn clear(h: &Heap, error: RuntimeError) {
    if let RuntimeError::Raised(exception) = error {
        h.clear_exception(exception).unwrap();
    }
}

#[test]
fn real_base_descriptors_and_lazy_default_repr_preserve_native_container_type_rendering() {
    let mut h = Heap::new();
    let object = h.builtin_type(BuiltinType::Object).unwrap();
    for (name, kind) in [
        ("__repr__", BuiltinType::WrapperDescriptor),
        ("__str__", BuiltinType::WrapperDescriptor),
        ("__format__", BuiltinType::MethodDescriptor),
    ] {
        let value = h
            .get_attribute(Value::Object(object), name)
            .unwrap()
            .get()
            .unwrap();
        assert_eq!(h.type_of(&value).unwrap(), h.builtin_type(kind).unwrap());
        let d = value.object().unwrap();
        assert_eq!(
            h.get_attribute(value.clone(), "__objclass__")
                .unwrap()
                .get()
                .unwrap(),
            Value::Object(object)
        );
        let dictionary = h.type_dictionary(object).unwrap();
        assert_eq!(
            h.dict_get(dictionary, &Value::from(name)).unwrap(),
            Some(Value::Object(d))
        );
    }
    let class = cls(&h);
    let _class = h.root(Value::Object(class)).unwrap();
    let instance = h.instance(class).unwrap();
    let _instance = h.root(Value::Object(instance)).unwrap();
    let address = h.object_address(instance).unwrap();
    let expected = format!("<tests.C object at 0x{address:x}>");
    assert_eq!(
        invoke(&mut h, object, "__repr__", Value::Object(instance), vec![])
            .unwrap()
            .get()
            .unwrap(),
        Value::from(expected.clone())
    );
    assert_eq!(
        representation_value(&h, &Value::Object(instance)).unwrap(),
        expected
    );
    assert_eq!(
        representation_value(&h, &Value::Object(class)).unwrap(),
        "<class 'tests.C'>"
    );
    let list = h.list(vec![Value::from(1i64)]).unwrap();
    assert_eq!(
        representation_value(&h, &Value::Object(list)).unwrap(),
        "[1]"
    );
    let dict = h.dict().unwrap();
    h.dict_set(dict, Value::from("x"), Value::from(2i64))
        .unwrap();
    assert_eq!(
        representation_value(&h, &Value::Object(dict)).unwrap(),
        "{'x': 2}"
    );
    assert!(matches!(
        invoke(&mut h, object, "__repr__", Value::None, vec![]),
        Err(RuntimeError::Unsupported(_))
    ));
    assert!(matches!(
        h.get_attribute(Value::None, "__repr__"),
        Err(RuntimeError::Unsupported(_))
    ));
}

#[test]
fn base_str_preserves_raw_repr_result_format_checks_and_gc_callback_order() {
    let mut h = Heap::new();
    let object = h.builtin_type(BuiltinType::Object).unwrap();
    let class = cls(&h);
    let _class = h.root(Value::Object(class)).unwrap();
    let state = h.module("object_slot_test").unwrap();
    let _state = h.root(Value::Object(state)).unwrap();
    let events = h.list(vec![]).unwrap();
    h.set_attr(state, "events", Value::Object(events)).unwrap();
    h.set_attr(state, "result", Value::from(17i64)).unwrap();
    install(&h, class, state, "__repr__");
    let instance = h.instance(class).unwrap();
    let _instance = h.root(Value::Object(instance)).unwrap();
    let direct = invoke(&mut h, object, "__str__", Value::Object(instance), vec![])
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(direct, Value::from(17i64));
    assert_eq!(h.list_items(events).unwrap(), vec![Value::from("callback")]);
    let base = invoke(&mut h, object, "__repr__", Value::Object(instance), vec![])
        .unwrap()
        .get()
        .unwrap();
    assert!(matches!(base, Value::Unicode(_)));
    assert_eq!(h.list_items(events).unwrap().len(), 1);
    let error = invoke(
        &mut h,
        object,
        "__format__",
        Value::Object(instance),
        vec![Value::from("x")],
    )
    .err()
    .unwrap();
    assert!(h.error_matches(&error, BuiltinType::TypeError).unwrap());
    clear(&h, error);
    assert_eq!(h.list_items(events).unwrap().len(), 1);
    h.set_attr(state, "result", Value::from("custom-str"))
        .unwrap();
    install(&h, class, state, "__str__");
    assert_eq!(
        invoke(
            &mut h,
            object,
            "__format__",
            Value::Object(instance),
            vec![Value::from("")]
        )
        .unwrap()
        .get()
        .unwrap(),
        Value::from("custom-str")
    );
    assert_eq!(h.list_items(events).unwrap().len(), 2);
    h.set_attr(state, "result", Value::from(23i64)).unwrap();
    let error = invoke(
        &mut h,
        object,
        "__format__",
        Value::Object(instance),
        vec![Value::from("")],
    )
    .err()
    .unwrap();
    assert!(h.error_matches(&error, BuiltinType::TypeError).unwrap());
    clear(&h, error);
    assert_eq!(h.list_items(events).unwrap().len(), 3);
}

#[test]
fn true_base_exception_slots_keep_key_os_and_group_overrides_separate() {
    let mut h = Heap::new();
    let base = h.builtin_type(BuiltinType::BaseException).unwrap();
    for arguments in [
        vec![],
        vec![Value::from("message")],
        vec![Value::from("a"), Value::from("b")],
    ] {
        let error = h
            .builtin_exception(BuiltinType::TypeError, arguments.clone(), None)
            .unwrap();
        let _error = h.root(Value::Object(error)).unwrap();
        let expected = match arguments.len() {
            0 => "",
            1 => "message",
            _ => "('a', 'b')",
        };
        assert_eq!(string_value(&h, &Value::Object(error)).unwrap(), expected);
        assert_eq!(
            invoke(&mut h, base, "__str__", Value::Object(error), vec![])
                .unwrap()
                .get()
                .unwrap(),
            Value::from(expected)
        );
    }
    let key = h
        .builtin_exception(BuiltinType::KeyError, vec![Value::from("x")], None)
        .unwrap();
    let _key = h.root(Value::Object(key)).unwrap();
    assert_eq!(string_value(&h, &Value::Object(key)).unwrap(), "'x'");
    assert_eq!(
        invoke(&mut h, base, "__str__", Value::Object(key), vec![])
            .unwrap()
            .get()
            .unwrap(),
        Value::from("x")
    );
    let os = h.builtin_type(BuiltinType::OSError).unwrap();
    let error = h
        .call(
            os,
            CallArgs {
                arguments: vec![
                    Argument::Positional(Value::from(2i64)),
                    Argument::Positional(Value::from("bad")),
                    Argument::Positional(Value::from("x")),
                ],
            },
        )
        .unwrap()
        .get()
        .unwrap();
    let _error = h.root(error.clone()).unwrap();
    assert_eq!(string_value(&h, &error).unwrap(), "[Errno 2] bad: 'x'");
    assert_eq!(
        invoke(&mut h, base, "__str__", error, vec![])
            .unwrap()
            .get()
            .unwrap(),
        Value::from("(2, 'bad')")
    );
    let leaf = h
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("v")], None)
        .unwrap();
    let children = h.list(vec![Value::Object(leaf)]).unwrap();
    let _children = h.root(Value::Object(children)).unwrap();
    let class = h.builtin_type(BuiltinType::ExceptionGroup).unwrap();
    let group = h
        .call(
            class,
            CallArgs {
                arguments: vec![
                    Argument::Positional(Value::from("group")),
                    Argument::Positional(Value::Object(children)),
                ],
            },
        )
        .unwrap()
        .get()
        .unwrap();
    let _group = h.root(group.clone()).unwrap();
    assert_eq!(string_value(&h, &group).unwrap(), "group (1 sub-exception)");
    assert_eq!(
        invoke(&mut h, base, "__str__", group, vec![])
            .unwrap()
            .get()
            .unwrap(),
        Value::from("('group', [ValueError('v')])")
    );
}

#[test]
fn real_reduce_ex_runs_custom_reducer_after_protocol_validation_and_gc() {
    let mut h = Heap::new();
    let object = h.builtin_type(BuiltinType::Object).unwrap();
    let class = cls(&h);
    let _class = h.root(Value::Object(class)).unwrap();
    let state = h.module("reduce_test").unwrap();
    let _state = h.root(Value::Object(state)).unwrap();
    let events = h.list(vec![]).unwrap();
    h.set_attr(state, "events", Value::Object(events)).unwrap();
    h.set_attr(state, "result", Value::from(42i64)).unwrap();
    install(&h, class, state, "__reduce__");
    let instance = h.instance(class).unwrap();
    let _instance = h.root(Value::Object(instance)).unwrap();
    assert_eq!(
        invoke(
            &mut h,
            object,
            "__reduce_ex__",
            Value::Object(instance),
            vec![Value::from(4i64)]
        )
        .unwrap()
        .get()
        .unwrap(),
        Value::from(42i64)
    );
    assert_eq!(h.list_items(events).unwrap().len(), 1);
    let error = invoke(
        &mut h,
        object,
        "__reduce_ex__",
        Value::Object(instance),
        vec![Value::from("bad")],
    )
    .err()
    .unwrap();
    assert!(h.error_matches(&error, BuiltinType::TypeError).unwrap());
    clear(&h, error);
    let huge = num_bigint::BigInt::from(1u8) << 100usize;
    let error = invoke(
        &mut h,
        object,
        "__reduce_ex__",
        Value::Object(instance),
        vec![Value::Int(huge)],
    )
    .err()
    .unwrap();
    assert!(h.error_matches(&error, BuiltinType::OverflowError).unwrap());
    clear(&h, error);
    assert_eq!(h.list_items(events).unwrap().len(), 1);
    h.set_attr(class, "__reduce__", Value::from(17i64)).unwrap();
    let error = invoke(
        &mut h,
        object,
        "__reduce_ex__",
        Value::Object(instance),
        vec![Value::from(4i64)],
    )
    .err()
    .unwrap();
    assert!(h.error_matches(&error, BuiltinType::TypeError).unwrap());
    clear(&h, error);
    // The ordinary source-instance default is implemented. Native list payload
    // reconstruction still requires its own genuine iterator/state reducer.
    let plain = h.list(vec![]).unwrap();
    let _plain = h.root(Value::Object(plain)).unwrap();
    assert!(matches!(
        invoke(
            &mut h,
            object,
            "__reduce_ex__",
            Value::Object(plain),
            vec![Value::from(4i64)]
        ),
        Err(RuntimeError::Unsupported(_))
    ));
}

#[test]
fn genuine_object_ne_delegates_once_and_preserves_notimplemented_without_reflection() {
    let mut h = Heap::new();
    let object = h.builtin_type(BuiltinType::Object).unwrap();
    let class = cls(&h);
    let _class = h.root(Value::Object(class)).unwrap();
    let state = h.module("ne_test").unwrap();
    let _state = h.root(Value::Object(state)).unwrap();
    let events = h.list(vec![]).unwrap();
    h.set_attr(state, "events", Value::Object(events)).unwrap();
    install(&h, class, state, "__eq__");
    let left = h.instance(class).unwrap();
    let _left = h.root(Value::Object(left)).unwrap();
    let right = h.instance(class).unwrap();
    let _right = h.root(Value::Object(right)).unwrap();
    for (result, expected) in [
        (Value::Bool(true), Value::Bool(false)),
        (Value::Bool(false), Value::Bool(true)),
        (Value::from(42i64), Value::Bool(false)),
        (Value::None, Value::Bool(true)),
        (Value::NotImplemented, Value::NotImplemented),
    ] {
        let before = h.list_items(events).unwrap().len();
        h.set_attr(state, "result", result).unwrap();
        assert_eq!(
            invoke(
                &mut h,
                object,
                "__ne__",
                Value::Object(left),
                vec![Value::Object(right)]
            )
            .unwrap()
            .get()
            .unwrap(),
            expected
        );
        assert_eq!(h.list_items(events).unwrap().len(), before + 1);
    }
    let before = h.list_items(events).unwrap().len();
    assert_eq!(
        compare_values(
            &h,
            Value::Object(left),
            Value::Object(right),
            Comparison::NotEqual
        )
        .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(h.list_items(events).unwrap().len(), before + 2);
    let plain_class = cls(&h);
    let _plain_class = h.root(Value::Object(plain_class)).unwrap();
    let plain = h.instance(plain_class).unwrap();
    let _plain = h.root(Value::Object(plain)).unwrap();
    assert_eq!(
        invoke(
            &mut h,
            object,
            "__ne__",
            Value::Object(plain),
            vec![Value::Object(plain)]
        )
        .unwrap()
        .get()
        .unwrap(),
        Value::Bool(false)
    );
    let before = h.list_items(events).unwrap().len();
    assert_eq!(
        invoke(
            &mut h,
            object,
            "__ne__",
            Value::Object(plain),
            vec![Value::Object(right)]
        )
        .unwrap()
        .get()
        .unwrap(),
        Value::NotImplemented
    );
    assert_eq!(h.list_items(events).unwrap().len(), before);
}
