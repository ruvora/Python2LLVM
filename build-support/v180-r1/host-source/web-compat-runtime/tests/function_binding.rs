use pyrustc_web_compat_runtime::*;

fn body(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    panic!("a failed binding must not enter the callee body")
}
fn source(heap: &Heap, name: &str, signature: Signature) -> RuntimeResult<ObjectHandle> {
    let module = heap.module("binding_fixture")?;
    let mut code = NativeCodeMetadata::new("binding_fixture.py", name, name, 1);
    code.flags = 3;
    for parameter in &signature.parameters {
        if parameter.kind == ParameterKind::KeywordOnly {
            code.kwonlyargcount += 1;
        } else {
            code.argcount += 1;
        }
        if parameter.kind == ParameterKind::PositionalOnly {
            code.posonlyargcount += 1;
        }
        code.varnames.push(parameter.name.clone());
    }
    if let Some(name) = &signature.varargs {
        code.flags |= 4;
        code.varnames.push(name.clone());
    }
    if let Some(name) = &signature.varkw {
        code.flags |= 8;
        code.varnames.push(name.clone());
    }
    let function = heap.function_with_globals(
        NativeFunction {
            code: body,
            environment: Some(module),
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: name.into(),
                signature,
                ..Default::default()
            },
        },
        module,
        None,
    )?;
    heap.attach_function_code(function, heap.native_code(code)?)?;
    Ok(function)
}
fn positional(values: i64) -> CallArgs {
    CallArgs {
        arguments: (0..values)
            .map(|value| Argument::Positional(Value::from(value)))
            .collect(),
    }
}
fn error(heap: &Heap, function: ObjectHandle, arguments: CallArgs) -> RuntimeError {
    heap.clone().call(function, arguments).err().unwrap()
}
fn required(name: &str) -> Parameter {
    Parameter::required(name, ParameterKind::PositionalOrKeyword)
}

#[test]
fn original_types_helpers_get_python_arity_text_with_live_defaults_and_qualname() {
    Heap::new()
        .native_host_scope(|heap| {
            let empty = Value::Object(heap.tuple(vec![])?);
            let new_class = source(
                heap,
                "new_class",
                Signature {
                    parameters: vec![
                        required("name"),
                        Parameter::defaulted(
                            "bases",
                            ParameterKind::PositionalOrKeyword,
                            empty.clone(),
                        ),
                        Parameter::defaulted(
                            "kwds",
                            ParameterKind::PositionalOrKeyword,
                            Value::None,
                        ),
                        Parameter::defaulted(
                            "exec_body",
                            ParameterKind::PositionalOrKeyword,
                            Value::None,
                        ),
                    ],
                    ..Default::default()
                },
            )?;
            assert_eq!(
                error(heap, new_class, positional(0)),
                RuntimeError::TypeError(
                    "new_class() missing 1 required positional argument: 'name'".into()
                )
            );
            let prepare = source(
                heap,
                "prepare_class",
                Signature {
                    parameters: vec![
                        required("name"),
                        Parameter::defaulted("bases", ParameterKind::PositionalOrKeyword, empty),
                        Parameter::defaulted(
                            "kwds",
                            ParameterKind::PositionalOrKeyword,
                            Value::None,
                        ),
                    ],
                    ..Default::default()
                },
            )?;
            assert_eq!(
                error(heap, prepare, positional(4)),
                RuntimeError::TypeError(
                    "prepare_class() takes from 1 to 3 positional arguments but 4 were given"
                        .into()
                )
            );
            heap.set_attribute(Value::Object(prepare), "__defaults__", Value::None)?;
            assert_eq!(
                error(heap, prepare, positional(4)),
                RuntimeError::TypeError(
                    "prepare_class() takes 3 positional arguments but 4 were given".into()
                )
            );
            heap.set_attribute(
                Value::Object(new_class),
                "__qualname__",
                Value::from("renamed.function"),
            )?;
            assert_eq!(
                error(heap, new_class, positional(0)),
                RuntimeError::TypeError(
                    "renamed.function() missing 1 required positional argument: 'name'".into()
                )
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn missing_argument_lists_and_keyword_only_excess_counts_match_python() {
    Heap::new().native_host_scope(|heap| {
        let many = source(heap, "missing", Signature { parameters: ["a","b","c","d"].into_iter().map(required).collect(), ..Default::default() })?;
        for (given, expected) in [
            (0,"missing() missing 4 required positional arguments: 'a', 'b', 'c', and 'd'"),
            (1,"missing() missing 3 required positional arguments: 'b', 'c', and 'd'"),
            (2,"missing() missing 2 required positional arguments: 'c' and 'd'"),
            (3,"missing() missing 1 required positional argument: 'd'"),
        ] { assert_eq!(error(heap, many, positional(given)), RuntimeError::TypeError(expected.into())); }
        let mixed = source(heap, "mixed", Signature { parameters: vec![required("a"),
            Parameter::defaulted("b", ParameterKind::PositionalOrKeyword, Value::from(2)),
            Parameter::required("c", ParameterKind::KeywordOnly), Parameter::required("d", ParameterKind::KeywordOnly)], ..Default::default() })?;
        assert_eq!(error(heap, mixed, positional(0)), RuntimeError::TypeError("mixed() missing 1 required positional argument: 'a'".into()));
        assert_eq!(error(heap, mixed, positional(1)), RuntimeError::TypeError("mixed() missing 2 required keyword-only arguments: 'c' and 'd'".into()));
        let mut arguments = positional(3);
        arguments.keyword("c", Value::from(4));
        assert_eq!(error(heap, mixed, arguments), RuntimeError::TypeError("mixed() takes from 1 to 2 positional arguments but 3 positional arguments (and 1 keyword-only argument) were given".into()));
        let zero = source(heap, "zero", Signature::default())?;
        assert_eq!(error(heap, zero, positional(1)), RuntimeError::TypeError("zero() takes 0 positional arguments but 1 was given".into()));
        Ok(())
    }).unwrap();
}

#[test]
fn an_oversized_live_defaults_tuple_preserves_cpythons_displayed_negative_minimum() {
    Heap::new()
        .native_host_scope(|heap| {
            let function = source(
                heap,
                "defaulted",
                Signature {
                    parameters: vec![Parameter::defaulted(
                        "a",
                        ParameterKind::PositionalOrKeyword,
                        Value::from(1),
                    )],
                    ..Default::default()
                },
            )?;
            let defaults = heap.tuple(vec![Value::from(1), Value::from(2), Value::from(3)])?;
            heap.set_attribute(
                Value::Object(function),
                "__defaults__",
                Value::Object(defaults),
            )?;
            assert_eq!(
                error(heap, function, positional(2)),
                RuntimeError::TypeError(
                    "defaulted() takes from -2 to 1 positional arguments but 2 were given".into()
                )
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn keyword_conflict_precedence_grouped_positional_only_and_varkw_remain_correct() {
    Heap::new().native_host_scope(|heap| {
        let signature = Signature { parameters: vec![Parameter::required("a", ParameterKind::PositionalOnly),
            Parameter::required("b", ParameterKind::PositionalOnly), required("c"), Parameter::required("d", ParameterKind::KeywordOnly)], ..Default::default() };
        let function = source(heap, "positional", signature.clone())?;
        let mut arguments = positional(0);
        for name in ["unrelated","b","a","c","d"] { arguments.keyword(name, Value::None); }
        assert_eq!(error(heap, function, arguments), RuntimeError::TypeError("positional() got some positional-only arguments passed as keyword arguments: 'a, b'".into()));
        let mut arguments = positional(3);
        arguments.keyword("c", Value::None);
        arguments.keyword("a", Value::None);
        assert_eq!(error(heap, function, arguments), RuntimeError::TypeError("positional() got multiple values for argument 'c'".into()));
        let function = source(heap, "accepting", Signature { parameters: vec![Parameter::required("a", ParameterKind::PositionalOnly)], varkw: Some("kwargs".into()), ..Default::default() })?;
        let mut arguments = positional(0);
        arguments.keyword("a", Value::None);
        assert_eq!(error(heap, function, arguments), RuntimeError::TypeError("accepting() missing 1 required positional argument: 'a'".into()));
        Ok(())
    }).unwrap();
}

#[test]
fn public_binderror_and_opaque_native_and_builtin_wrappers_keep_existing_interfaces() {
    let heap = Heap::new();
    let signature = Signature {
        parameters: vec![required("x")],
        ..Default::default()
    };
    let arguments = CallArgs::default();
    assert_eq!(
        signature.bind(&arguments).err().unwrap(),
        BindError::MissingRequired(vec!["x".into()])
    );
    let native = NativeFunction {
        code: body,
        environment: None,
        metadata: FunctionMetadata {
            name: "opaque".into(),
            qualname: "opaque".into(),
            signature,
            ..Default::default()
        },
    };
    let opaque = heap.function(native.clone()).unwrap();
    assert_eq!(
        error(&heap, opaque, arguments.clone()),
        RuntimeError::Binding(BindError::MissingRequired(vec!["x".into()]))
    );
    let builtin = heap.builtin_function(native).unwrap();
    let mut code = NativeCodeMetadata::new("native", "opaque", "opaque", 1);
    code.argcount = 1;
    code.varnames = vec!["x".into()];
    heap.attach_function_code(builtin, heap.native_code(code).unwrap())
        .unwrap();
    assert_eq!(
        error(&heap, builtin, arguments),
        RuntimeError::Binding(BindError::MissingRequired(vec!["x".into()]))
    );
}
