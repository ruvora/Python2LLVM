use pyrustc_web_compat_runtime::*;
fn attr(heap: &Heap, p: ObjectHandle, name: &str) -> RuntimeResult<Value> {
    heap.clone().get_attribute(Value::Object(p), name)?.get()
}
fn native(heap: &Heap, env: ObjectHandle, code: NativeCode) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment: Some(env),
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
fn evaluate(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let log = heap.get_attr(env, "log")?.unwrap().object().unwrap();
    heap.list_append(log, Value::from("evaluate"))?;
    heap.collect()?;
    if heap.get_attr(env, "fail")? == Some(Value::Bool(true)) {
        return Err(heap.raise(heap.get_attr(env, "error")?.unwrap().object().unwrap())?);
    }
    heap.get_attr(env, "value")?
        .ok_or(RuntimeError::Unsupported("test missing value"))
}
#[test]
fn implicit_parameters_have_real_canonical_types_inferred_variance_and_no_default_identity() {
    let heap = Heap::new();
    for kind in [
        TypeParameterKind::TypeVar,
        TypeParameterKind::ParamSpec,
        TypeParameterKind::TypeVarTuple,
    ] {
        let p = heap.new_type_parameter("T", kind, None, None).unwrap();
        let h = p.get().unwrap().object().unwrap();
        assert_eq!(heap.kind(h).unwrap(), ObjectKind::TypeParameter);
        assert_eq!(
            attr(&heap, h, "__class__").unwrap(),
            Value::Object(heap.builtin_type(kind.builtin()).unwrap())
        );
        assert_eq!(attr(&heap, h, "__module__").unwrap(), Value::from("typing"));
        assert_eq!(attr(&heap, h, "__name__").unwrap(), Value::from("T"));
        assert_eq!(representation_value(&heap, &p.get().unwrap()).unwrap(), "T");
        assert_eq!(
            attr(&heap, h, "__default__").unwrap(),
            Value::Object(heap.no_default().unwrap())
        );
        assert_eq!(attr(&heap, h, "evaluate_default").unwrap(), Value::None);
        if kind != TypeParameterKind::TypeVarTuple {
            assert_eq!(
                attr(&heap, h, "__infer_variance__").unwrap(),
                Value::Bool(true)
            );
        }
        assert!(heap
            .clone()
            .set_attribute(p.get().unwrap(), "__name__", Value::from("changed"))
            .is_err());
    }
    let marker = heap.no_default().unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.no_default().unwrap(), marker);
    assert_eq!(
        representation_value(&heap, &Value::Object(marker)).unwrap(),
        "typing.NoDefault"
    );
    let got = heap
        .clone()
        .call(
            heap.builtin_type(BuiltinType::NoDefaultType).unwrap(),
            CallArgs::default(),
        )
        .unwrap();
    assert_eq!(got.get().unwrap(), Value::Object(marker));
}
#[test]
fn lazy_bound_does_not_run_at_creation_retries_failure_caches_success_and_traces_callback_cycles() {
    let heap = Heap::new();
    let env = heap.module("type_parameter_fixture").unwrap();
    let envroot = heap.root(Value::Object(env)).unwrap();
    let log = heap.list(vec![]).unwrap();
    heap.set_attr(env, "log", Value::Object(log)).unwrap();
    let value = heap.list(vec![Value::from("bound")]).unwrap();
    heap.set_attr(env, "value", Value::Object(value)).unwrap();
    heap.set_attr(env, "fail", Value::Bool(true)).unwrap();
    let error = heap
        .builtin_exception(BuiltinType::ValueError, vec![], None)
        .unwrap();
    heap.set_attr(env, "error", Value::Object(error)).unwrap();
    let evaluator = native(&heap, env, evaluate);
    let p = heap
        .new_type_parameter("T", TypeParameterKind::TypeVar, Some(evaluator), None)
        .unwrap();
    let h = p.get().unwrap().object().unwrap();
    heap.set_attr(env, "parameter", p.get().unwrap()).unwrap();
    assert!(heap.list_items(log).unwrap().is_empty());
    assert_eq!(
        attr(&heap, h, "evaluate_bound").unwrap(),
        Value::Object(evaluator)
    );
    assert_eq!(
        attr(&heap, h, "__bound__").err().unwrap(),
        RuntimeError::Raised(error)
    );
    heap.clear_exception(error).unwrap();
    heap.set_attr(env, "fail", Value::Bool(false)).unwrap();
    assert_eq!(attr(&heap, h, "__bound__").unwrap(), Value::Object(value));
    heap.remove_attr(env, "value").unwrap();
    heap.collect().unwrap();
    assert_eq!(attr(&heap, h, "__bound__").unwrap(), Value::Object(value));
    assert_eq!(heap.list_items(log).unwrap().len(), 2);
    drop(envroot);
    drop(p);
    heap.collect().unwrap();
    for h in [h, env, evaluator, value] {
        assert!(matches!(heap.kind(h), Err(RuntimeError::StaleHandle(_))));
    }
}
fn alias_factory(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let module = env.unwrap();
    heap.set_attr(module, "actual_params", call.varargs[1].clone())?;
    let parameters = heap.tuple_items(call.varargs[1].object().unwrap())?;
    assert_eq!(
        call.varargs[0],
        Value::Object(heap.builtin_type(BuiltinType::Generic)?)
    );
    assert_eq!(parameters.len(), 1);
    assert_eq!(
        heap.kind(parameters[0].object().unwrap())?,
        ObjectKind::TypeParameter
    );
    heap.collect()?;
    Ok(heap.get_attr(module, "result")?.unwrap())
}
fn typing_fixture(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = env.unwrap();
    let result = heap.list(vec![Value::from("actual-callback-result")])?;
    heap.set_attr(module, "result", Value::Object(result))?;
    let f = native(heap, module, alias_factory);
    heap.set_attr(module, "_GenericAlias", Value::Object(f))?;
    Ok(Value::None)
}
#[test]
fn implicit_generic_base_invokes_the_registered_original_alias_callback_without_fabricating_aliases(
) {
    let mut heap = Heap::new();
    heap.register_module(
        ModuleSpec::source("typing", "project/typing.py", ""),
        typing_fixture,
    )
    .unwrap();
    let p = heap
        .new_type_parameter("T", TypeParameterKind::TypeVar, None, None)
        .unwrap();
    let params = heap.tuple(vec![p.get().unwrap()]).unwrap();
    let _params = heap.root(Value::Object(params)).unwrap();
    let alias = heap.type_parameter_generic_base(params).unwrap();
    let module = heap
        .import_module("typing")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(
        alias.get().unwrap(),
        heap.get_attr(module, "result").unwrap().unwrap()
    );
    assert_eq!(
        heap.get_attr(module, "actual_params").unwrap(),
        Some(Value::Object(params))
    );
    assert_eq!(
        heap.kind(alias.get().unwrap().object().unwrap()).unwrap(),
        ObjectKind::List
    );
    // A project may replace this real callback; its arbitrary return is retained.
    // This test deliberately does not claim the complete stdlib typing module.
}
