use pyrustc_web_compat_runtime::*;
fn attr(heap: &Heap, h: ObjectHandle, name: &str) -> RuntimeResult<Value> {
    heap.clone().get_attribute(Value::Object(h), name)?.get()
}
fn call(heap: &Heap, h: ObjectHandle, values: Vec<Value>) -> RuntimeResult<RootGuard> {
    heap.clone().call(
        h,
        CallArgs {
            arguments: values.into_iter().map(Argument::Positional).collect(),
        },
    )
}
fn eval(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let calls = heap.get_attr(env, "calls")?.unwrap().object().unwrap();
    heap.list_append(calls, Value::None)?;
    heap.collect()?;
    if heap.get_attr(env, "fail")? == Some(Value::Bool(true)) {
        return Err(heap.raise(heap.get_attr(env, "error")?.unwrap().object().unwrap())?);
    }
    heap.get_attr(env, "value")?
        .ok_or(RuntimeError::Unsupported("fixture value missing"))
}
fn evaluator(heap: &Heap, env: ObjectHandle) -> ObjectHandle {
    heap.function(NativeFunction {
        code: eval,
        environment: Some(env),
        metadata: FunctionMetadata {
            module: "origin".into(),
            ..Default::default()
        },
    })
    .unwrap()
}
#[test]
fn lazy_alias_retries_failure_caches_success_and_keeps_live_module_and_cycle_edges() {
    let heap = Heap::new();
    let env = heap.module("fixture").unwrap();
    let envroot = heap.root(Value::Object(env)).unwrap();
    let calls = heap.list(vec![]).unwrap();
    heap.set_attr(env, "calls", Value::Object(calls)).unwrap();
    let error = heap
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("sentinel")], None)
        .unwrap();
    heap.set_attr(env, "error", Value::Object(error)).unwrap();
    heap.set_attr(env, "fail", Value::Bool(true)).unwrap();
    let value = heap.list(vec![Value::from(42)]).unwrap();
    heap.set_attr(env, "value", Value::Object(value)).unwrap();
    let f = evaluator(&heap, env);
    let params = heap.tuple(vec![]).unwrap();
    let alias = heap.new_type_alias("Alias", params, f).unwrap();
    let h = alias.get().unwrap().object().unwrap();
    assert_eq!(
        attr(&heap, h, "__class__").unwrap(),
        Value::Object(heap.builtin_type(BuiltinType::TypeAliasType).unwrap())
    );
    heap.set_attr(env, "alias", alias.get().unwrap()).unwrap();
    assert!(heap.list_items(calls).unwrap().is_empty());
    assert_eq!(attr(&heap, h, "evaluate_value").unwrap(), Value::Object(f));
    assert_eq!(attr(&heap, h, "__module__").unwrap(), Value::from("origin"));
    heap.clone()
        .set_attribute(Value::Object(f), "__module__", Value::from(17))
        .unwrap();
    assert_eq!(attr(&heap, h, "__module__").unwrap(), Value::from(17));
    assert_eq!(
        attr(&heap, h, "__value__").unwrap_err(),
        RuntimeError::Raised(error)
    );
    heap.clear_exception(error).unwrap();
    heap.set_attr(env, "fail", Value::Bool(false)).unwrap();
    assert_eq!(attr(&heap, h, "__value__").unwrap(), Value::Object(value));
    heap.remove_attr(env, "value").unwrap();
    heap.collect().unwrap();
    assert_eq!(attr(&heap, h, "__value__").unwrap(), Value::Object(value));
    assert_eq!(heap.list_items(calls).unwrap().len(), 2);
    assert_eq!(
        representation_value(&heap, &alias.get().unwrap()).unwrap(),
        "Alias"
    );
    drop(alias);
    drop(envroot);
    heap.collect().unwrap();
    for h in [h, env, f, value, calls] {
        assert!(matches!(heap.kind(h), Err(RuntimeError::StaleHandle(_))));
    }
}
#[test]
fn explicit_alias_constructor_keeps_tuple_name_and_value_identity_and_uses_real_generic_alias() {
    let heap = Heap::new();
    let t = heap
        .new_type_parameter("T", TypeParameterKind::TypeVar, None, None)
        .unwrap();
    let params = heap.tuple(vec![t.get().unwrap()]).unwrap();
    let name = Value::from("Alias");
    let value = heap.list(vec![Value::from(1)]).unwrap();
    let alias = heap
        .clone()
        .call(
            heap.builtin_type(BuiltinType::TypeAliasType).unwrap(),
            CallArgs {
                arguments: vec![
                    Argument::Positional(name.clone()),
                    Argument::Positional(Value::Object(value)),
                    Argument::Keyword("type_params".into(), Value::Object(params)),
                ],
            },
        )
        .unwrap();
    let h = alias.get().unwrap().object().unwrap();
    let (Value::Unicode(original), Value::Unicode(stored)) =
        (name, attr(&heap, h, "__name__").unwrap())
    else {
        panic!()
    };
    assert!(std::rc::Rc::ptr_eq(&original, &stored));
    assert_eq!(
        attr(&heap, h, "__type_params__").unwrap(),
        Value::Object(params)
    );
    assert_eq!(
        attr(&heap, h, "__parameters__").unwrap(),
        Value::Object(params)
    );
    assert_eq!(attr(&heap, h, "__value__").unwrap(), Value::Object(value));
    let eval = attr(&heap, h, "evaluate_value").unwrap().object().unwrap();
    assert_eq!(heap.kind(eval).unwrap(), ObjectKind::ConstEvaluator);
    assert_eq!(
        call(&heap, eval, vec![Value::from(1)])
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(value)
    );
    let specialized = get_item(
        &heap,
        alias.get().unwrap(),
        Value::Object(heap.builtin_type(BuiltinType::Int).unwrap()),
    )
    .unwrap()
    .object()
    .unwrap();
    assert_eq!(heap.kind(specialized).unwrap(), ObjectKind::GenericAlias);
    assert_eq!(
        heap.generic_alias_info(specialized).unwrap().origin,
        alias.get().unwrap()
    );
    assert_eq!(
        heap.tuple_items(heap.generic_alias_parameters(specialized).unwrap())
            .unwrap(),
        vec![]
    );
    let union = heap
        .type_union_or(
            alias.get().unwrap(),
            Value::Object(heap.builtin_type(BuiltinType::Str).unwrap()),
        )
        .unwrap();
    assert_eq!(
        heap.kind(union.object().unwrap()).unwrap(),
        ObjectKind::Union
    );
    assert!(heap
        .clone()
        .set_attribute(alias.get().unwrap(), "__value__", Value::None)
        .is_err());
}
#[test]
fn actual_typing_core_exports_preserve_canonical_identity_and_reserved_core_builtin_priority() {
    let heap = Heap::new();
    let module = heap.clone().import_module("_typing").unwrap();
    let h = module.get().unwrap().object().unwrap();
    for kind in [
        BuiltinType::TypeVar,
        BuiltinType::ParamSpec,
        BuiltinType::TypeVarTuple,
        BuiltinType::ParamSpecArgs,
        BuiltinType::ParamSpecKwargs,
        BuiltinType::TypeAliasType,
        BuiltinType::Generic,
        BuiltinType::Union,
    ] {
        assert_eq!(
            attr(&heap, h, kind.name()).unwrap(),
            Value::Object(heap.builtin_type(kind).unwrap())
        );
    }
    assert_eq!(
        attr(&heap, h, "NoDefault").unwrap(),
        Value::Object(heap.no_default().unwrap())
    );
    let value = heap.list(vec![]).unwrap();
    let id = attr(&heap, h, "_idfunc").unwrap().object().unwrap();
    assert_eq!(
        call(&heap, id, vec![Value::Object(value)])
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(value)
    );
    let other = Heap::new();
    assert!(other
        .register_module(
            ModuleSpec {
                name: "_typing".into(),
                filename: Some("project/_typing.py".into()),
                package: "".into(),
                search_paths: None
            },
            override_module
        )
        .is_err());
}
fn override_module(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    heap.set_attr(env.unwrap(), "project", Value::Bool(true))?;
    Ok(Value::None)
}
