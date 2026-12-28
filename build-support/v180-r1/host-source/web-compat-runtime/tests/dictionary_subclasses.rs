use pyrustc_web_compat_runtime::*;

fn args(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn load(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let Value::Unicode(name) = call.get("name").unwrap() else {
        unreachable!()
    };
    heap.load_global(env.unwrap(), name)
}
fn missing(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let key = call.varargs[1].clone();
    assert!(key != Value::from("__name__") && key != Value::from("__builtins__"));
    let log = heap.get_attr(env, "log")?.unwrap().object().unwrap();
    heap.list_append(log, key.clone())?;
    if key == Value::from("value") {
        let value = heap.get_attr(env, "payload")?.unwrap();
        heap.set_attr(env, "payload", Value::None)?;
        heap.collect()?;
        heap.validate(&value)?;
        return Ok(value);
    }
    let error = heap
        .get_attr(
            env,
            if key == Value::from("fallback") {
                "key_error"
            } else {
                "other_error"
            },
        )?
        .unwrap()
        .object()
        .unwrap();
    heap.collect()?;
    Err(heap.raise(error)?)
}
#[test]
fn globals_subtype_uses_missing_only_for_execution_preserves_errors_and_roots_callback_results() {
    let heap = Heap::new();
    let environment = heap.module("missing_environment").unwrap();
    let log = heap.list(vec![]).unwrap();
    let payload = heap.list(vec![Value::from("callback result")]).unwrap();
    let key_error = heap
        .builtin_exception(
            BuiltinType::KeyError,
            vec![Value::from("original key")],
            None,
        )
        .unwrap();
    let other_error = heap
        .builtin_exception(
            BuiltinType::ValueError,
            vec![Value::from("original error")],
            None,
        )
        .unwrap();
    for (name, value) in [
        ("log", log),
        ("payload", payload),
        ("key_error", key_error),
        ("other_error", other_error),
    ] {
        heap.set_attr(environment, name, Value::Object(value))
            .unwrap();
    }
    let callback = heap
        .function(NativeFunction {
            code: missing,
            environment: Some(environment),
            metadata: FunctionMetadata {
                name: "__missing__".into(),
                qualname: "Globals.__missing__".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "Globals".into(),
            module: "fixture".into(),
            bases: vec![heap.builtin_type(BuiltinType::Dict).unwrap()],
        })
        .unwrap();
    heap.set_attr(class, "__missing__", Value::Object(callback))
        .unwrap();
    let dictionary_root = heap.clone().call(class, CallArgs::default()).unwrap();
    let dictionary = dictionary_root.get().unwrap().object().unwrap();
    assert_eq!(heap.kind(dictionary).unwrap(), ObjectKind::Dict);
    assert_eq!(heap.type_of(&Value::Object(dictionary)).unwrap(), class);
    let builtins = heap.dict().unwrap();
    heap.dict_set(builtins, Value::from("fallback"), Value::from(42))
        .unwrap();
    heap.dict_set(
        dictionary,
        Value::from("__builtins__"),
        Value::Object(builtins),
    )
    .unwrap();
    let original_globals = heap.module("original").unwrap();
    let source = heap
        .function_with_globals(
            NativeFunction {
                code: load,
                environment: Some(original_globals),
                metadata: FunctionMetadata {
                    name: "load".into(),
                    qualname: "load".into(),
                    signature: Signature {
                        parameters: vec![Parameter::required(
                            "name",
                            ParameterKind::PositionalOrKeyword,
                        )],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            },
            original_globals,
            None,
        )
        .unwrap();
    let mut metadata = NativeCodeMetadata::new("globals.py", "load", "load", 1);
    metadata.argcount = 1;
    metadata.varnames = vec!["name".into()];
    let code = heap.native_code(metadata).unwrap();
    heap.attach_function_code(source, code).unwrap();
    let function = heap
        .clone()
        .call(
            heap.builtin_type(BuiltinType::Function).unwrap(),
            args(vec![Value::Object(code), Value::Object(dictionary)]),
        )
        .unwrap();
    let f = function.get().unwrap().object().unwrap();
    assert_eq!(heap.list_items(log).unwrap(), vec![]);
    let result = heap
        .clone()
        .call(f, args(vec![Value::from("value")]))
        .unwrap();
    assert_eq!(result.get().unwrap(), Value::Object(payload));
    assert_eq!(
        heap.list_items(payload).unwrap(),
        vec![Value::from("callback result")]
    );
    assert_eq!(
        heap.clone()
            .call(f, args(vec![Value::from("fallback")]))
            .unwrap()
            .get()
            .unwrap(),
        Value::from(42)
    );
    assert!(
        matches!(heap.clone().call(f,args(vec![Value::from("error")])),Err(RuntimeError::Raised(h))if h==other_error)
    );
    heap.clear_exception(other_error).unwrap();
    assert_eq!(
        heap.list_items(log).unwrap(),
        vec![
            Value::from("value"),
            Value::from("fallback"),
            Value::from("error")
        ]
    );
    let attributes = heap
        .clone()
        .get_attribute(Value::Object(dictionary), "__dict__")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    heap.dict_set(attributes, Value::from("cycle"), Value::Object(dictionary))
        .unwrap();
    drop(result);
    drop(function);
    drop(dictionary_root);
    heap.collect().unwrap();
    for h in [
        dictionary,
        class,
        callback,
        environment,
        log,
        payload,
        key_error,
        other_error,
        attributes,
        f,
        original_globals,
        source,
        builtins,
    ] {
        assert!(
            matches!(heap.kind(h), Err(RuntimeError::StaleHandle(_))),
            "retained {h:?}"
        );
    }
}
