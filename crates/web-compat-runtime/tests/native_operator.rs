use pyrustc_web_compat_runtime::*;
fn args(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn method(
    heap: &Heap,
    code: NativeCode,
    environment: Option<ObjectHandle>,
    arity: usize,
) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment,
        metadata: FunctionMetadata {
            signature: Signature {
                parameters: (0..arity)
                    .map(|i| Parameter::required(&format!("p{i}"), ParameterKind::PositionalOnly))
                    .collect(),
                ..Default::default()
            },
            ..Default::default()
        },
    })
    .unwrap()
}
fn class(heap: &Heap, name: &str) -> ObjectHandle {
    heap.type_object(TypeMetadata {
        name: name.into(),
        module: "test".into(),
        bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
    })
    .unwrap()
}
fn call(heap: &mut Heap, name: &str, values: Vec<Value>) -> RuntimeResult<Value> {
    let module = heap.import_module("_operator")?;
    let fun = heap
        .get_attribute(module.get()?, name)?
        .get()?
        .object()
        .unwrap();
    heap.call(fun, args(values))?.get()
}
#[test]
fn scalar_numeric_comparison_container_and_inplace_protocols_are_real() {
    let mut heap = Heap::new();
    assert_eq!(
        call(&mut heap, "index", vec![Value::Bool(true)]).unwrap(),
        Value::from(1)
    );
    let big = Value::Int("1234567890123456789012345678901234567890".parse().unwrap());
    assert_eq!(call(&mut heap, "index", vec![big.clone()]).unwrap(), big);
    for (name, a, b, result) in [
        ("add", 8, 3, 11),
        ("sub", 8, 3, 5),
        ("mul", 8, 3, 24),
        ("floordiv", -8, 3, -3),
        ("mod", -8, 3, 1),
        ("pow", 2, 10, 1024),
        ("and_", 6, 3, 2),
        ("or_", 6, 3, 7),
        ("xor", 6, 3, 5),
        ("lshift", 3, 2, 12),
        ("rshift", 12, 2, 3),
    ] {
        assert_eq!(
            call(&mut heap, name, vec![Value::from(a), Value::from(b)]).unwrap(),
            Value::from(result)
        );
    }
    assert_eq!(
        call(&mut heap, "truediv", vec![Value::from(7), Value::from(2)]).unwrap(),
        Value::Float(3.5)
    );
    let list = heap.list(vec![Value::from(1), Value::from(2)]).unwrap();
    let _list = heap.root(Value::Object(list)).unwrap();
    let tail = heap.tuple(vec![Value::from(3)]).unwrap();
    assert_eq!(
        call(
            &mut heap,
            "iadd",
            vec![Value::Object(list), Value::Object(tail)]
        )
        .unwrap(),
        Value::Object(list)
    );
    assert_eq!(
        call(
            &mut heap,
            "setitem",
            vec![Value::Object(list), Value::from(0), Value::from(9)]
        )
        .unwrap(),
        Value::None
    );
    call(
        &mut heap,
        "delitem",
        vec![Value::Object(list), Value::from(1)],
    )
    .unwrap();
    assert_eq!(
        heap.list_items(list).unwrap(),
        vec![Value::from(9), Value::from(3)]
    );
    assert_eq!(
        call(
            &mut heap,
            "contains",
            vec![Value::Object(list), Value::from(9)]
        )
        .unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn canonical_abs_and_operator_receiver_keep_real_protocol_and_module_identities() {
    let mut heap = Heap::new();
    let abs = heap.lookup_builtin("abs").unwrap().unwrap();
    let abs = abs.get().unwrap().object().unwrap();
    assert_eq!(
        heap.call(abs, args(vec![Value::Bool(true)]))
            .unwrap()
            .get()
            .unwrap(),
        Value::from(1)
    );
    assert_eq!(
        heap.call(abs, args(vec![Value::Float(-0.0)]))
            .unwrap()
            .get()
            .unwrap(),
        Value::Float(0.0)
    );
    let env = heap.module("absolute_result").unwrap();
    let _env = heap.root(Value::Object(env)).unwrap();
    heap.set_attr(env, "result", Value::from("custom absolute"))
        .unwrap();
    let c = class(&heap, "Absolute");
    let _c = heap.root(Value::Object(c)).unwrap();
    heap.set_attr(
        c,
        "__abs__",
        Value::Object(method(&heap, index_gc, Some(env), 1)),
    )
    .unwrap();
    let instance = heap.instance(c).unwrap();
    assert_eq!(
        heap.call(abs, args(vec![Value::Object(instance)]))
            .unwrap()
            .get()
            .unwrap(),
        Value::from("custom absolute")
    );
    let mut keyword = CallArgs::default();
    keyword.keyword("x", Value::from(1));
    assert!(
        matches!(heap.call(abs, keyword), Err(RuntimeError::TypeError(message)) if message == "abs() takes no keyword arguments")
    );
    assert!(
        matches!(heap.call(abs, CallArgs::default()), Err(RuntimeError::TypeError(message)) if message == "abs() takes exactly one argument (0 given)")
    );
    let module = heap.import_module("_operator").unwrap();
    let index = heap.get_attribute(module.get().unwrap(), "index").unwrap();
    assert_eq!(
        heap.get_attribute(index.get().unwrap(), "__self__")
            .unwrap()
            .get()
            .unwrap(),
        module.get().unwrap()
    );
}
fn index_gc(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    heap.collect()?;
    assert_eq!(
        heap.kind(call.get("p0").unwrap().object().unwrap())?,
        ObjectKind::Instance
    );
    heap.get_attr(env.unwrap(), "result")?
        .ok_or_else(|| RuntimeError::RuntimeError("missing result".into()))
}
#[test]
fn index_uses_one_callback_roots_receiver_and_normalizes_result() {
    let mut heap = Heap::new();
    let c = class(&heap, "Index");
    let _c = heap.root(Value::Object(c)).unwrap();
    let env = heap.module("env").unwrap();
    let _env = heap.root(Value::Object(env)).unwrap();
    heap.set_attr(env, "result", Value::from(37)).unwrap();
    heap.set_attr(
        c,
        "__index__",
        Value::Object(method(&heap, index_gc, Some(env), 1)),
    )
    .unwrap();
    let instance = heap.instance(c).unwrap();
    assert_eq!(
        call(&mut heap, "index", vec![Value::Object(instance)]).unwrap(),
        Value::from(37)
    );
    heap.set_attr(env, "result", Value::from("bad")).unwrap();
    assert!(
        matches!(call(&mut heap,"index",vec![Value::Object(instance)]),Err(RuntimeError::TypeError(message)) if message=="__index__ returned non-int (type str)")
    );
    assert!(matches!(
        native_operator_call(&heap, "index", &[]),
        Err(RuntimeError::TypeError(_))
    ));
}
fn hint_error(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Err(heap.raise(env.unwrap())?)
}
fn hint_none(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::None)
}
#[test]
fn length_hint_absorbs_only_protocol_typeerrors_and_rejects_noninteger_results() {
    let mut heap = Heap::new();
    let c = class(&heap, "Hint");
    let _c = heap.root(Value::Object(c)).unwrap();
    let error = heap
        .builtin_exception(BuiltinType::TypeError, vec![Value::from("hint")], None)
        .unwrap();
    let _error = heap.root(Value::Object(error)).unwrap();
    heap.set_attr(
        c,
        "__len__",
        Value::Object(method(&heap, hint_error, Some(error), 1)),
    )
    .unwrap();
    heap.set_attr(
        c,
        "__length_hint__",
        Value::Object(method(&heap, hint_error, Some(error), 1)),
    )
    .unwrap();
    let object = heap.instance(c).unwrap();
    let _object = heap.root(Value::Object(object)).unwrap();
    assert_eq!(
        call(
            &mut heap,
            "length_hint",
            vec![Value::Object(object), Value::from(-7)]
        )
        .unwrap(),
        Value::from(-7)
    );
    heap.set_attr(
        c,
        "__length_hint__",
        Value::Object(method(&heap, hint_none, None, 1)),
    )
    .unwrap();
    assert!(
        matches!(call(&mut heap,"length_hint",vec![Value::Object(object)]),Err(RuntimeError::TypeError(message)) if message=="__length_hint__ must be an integer, not NoneType")
    );
    let error = heap
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("original")], None)
        .unwrap();
    let _error = heap.root(Value::Object(error)).unwrap();
    heap.set_attr(
        c,
        "__length_hint__",
        Value::Object(method(&heap, hint_error, Some(error), 1)),
    )
    .unwrap();
    assert_eq!(
        call(&mut heap, "length_hint", vec![Value::Object(object)]).unwrap_err(),
        RuntimeError::Raised(error)
    );
    heap.clear_exception(error).unwrap();
}
#[test]
fn partial_accelerator_star_preserves_original_python_factory_bindings() {
    let mut heap = Heap::new();
    let module = heap.import_module("_operator").unwrap();
    let original = heap.module("original_operator").unwrap();
    let _original = heap.root(Value::Object(original)).unwrap();
    for name in [
        "attrgetter",
        "itemgetter",
        "methodcaller",
        "concat",
        "iconcat",
    ] {
        heap.set_attr(original, name, Value::from("original Python definition"))
            .unwrap();
    }
    heap.import_star_attributes(module.get().unwrap(), original)
        .unwrap();
    for name in [
        "attrgetter",
        "itemgetter",
        "methodcaller",
        "concat",
        "iconcat",
    ] {
        assert_eq!(
            heap.get_attr(original, name).unwrap(),
            Some(Value::from("original Python definition"))
        );
    }
    assert!(
        heap.get_attr(original, "index")
            .unwrap()
            .unwrap()
            .object()
            .is_some()
    );
    assert!(matches!(
        heap.get_attribute(module.get().unwrap(), "itemgetter"),
        Err(RuntimeError::Unsupported(_))
    ));
    assert_eq!(heap.get_attr(original, "__getattr__").unwrap(), None);
}
fn compare_gc(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    heap.collect()?;
    let lhs = call.get("p0").unwrap().object().unwrap();
    let rhs = call.get("p1").unwrap().object().unwrap();
    assert_eq!(heap.kind(lhs)?, ObjectKind::Instance);
    assert_eq!(heap.kind(rhs)?, ObjectKind::Instance);
    let env = env.unwrap();
    let n = heap.get_attr(env, "calls")?.unwrap_or(Value::from(0));
    heap.set_attr(
        env,
        "calls",
        binary_operation(heap, n, Value::from(1), BinaryOperator::Add)?,
    )?;
    Ok(Value::Bool(false))
}
#[test]
fn search_roots_live_items_through_comparison_callbacks_and_reports_not_found() {
    let mut heap = Heap::new();
    let c = class(&heap, "Item");
    let _c = heap.root(Value::Object(c)).unwrap();
    let env = heap.module("counter").unwrap();
    let _env = heap.root(Value::Object(env)).unwrap();
    heap.set_attr(
        c,
        "__eq__",
        Value::Object(method(&heap, compare_gc, Some(env), 2)),
    )
    .unwrap();
    let a = heap.instance(c).unwrap();
    let b = heap.instance(c).unwrap();
    let source = heap.list(vec![Value::Object(a)]).unwrap();
    let _source = heap.root(Value::Object(source)).unwrap();
    let _b = heap.root(Value::Object(b)).unwrap();
    assert_eq!(
        call(
            &mut heap,
            "countOf",
            vec![Value::Object(source), Value::Object(a)]
        )
        .unwrap(),
        Value::from(1)
    );
    assert_eq!(heap.get_attr(env, "calls").unwrap(), None);
    assert_eq!(
        call(
            &mut heap,
            "countOf",
            vec![Value::Object(source), Value::Object(b)]
        )
        .unwrap(),
        Value::from(0)
    );
    assert_eq!(heap.get_attr(env, "calls").unwrap(), Some(Value::from(1)));
    assert!(
        matches!(call(&mut heap,"indexOf",vec![Value::Object(source),Value::Object(b)]),Err(RuntimeError::ValueError(message)) if message=="sequence.index(x): x not in sequence")
    );
}
