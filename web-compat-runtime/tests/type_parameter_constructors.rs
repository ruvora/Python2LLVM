use pyrustc_web_compat_runtime::*;
fn attr(heap: &Heap, p: ObjectHandle, name: &str) -> RuntimeResult<Value> {
    heap.clone().get_attribute(Value::Object(p), name)?.get()
}
fn construct(
    heap: &Heap,
    kind: BuiltinType,
    values: Vec<Value>,
    keywords: Vec<(&str, Value)>,
) -> RuntimeResult<RootGuard> {
    heap.clone().call(
        heap.builtin_type(kind)?,
        CallArgs {
            arguments: values
                .into_iter()
                .map(Argument::Positional)
                .chain(
                    keywords
                        .into_iter()
                        .map(|(k, v)| Argument::Keyword(k.into(), v)),
                )
                .collect(),
        },
    )
}
fn native(heap: &Heap, env: ObjectHandle, code: NativeCode) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment: Some(env),
        metadata: FunctionMetadata {
            signature: Signature::default(),
            ..Default::default()
        },
    })
    .unwrap()
}
#[test]
fn explicit_parameters_keep_name_identity_variance_defaults_and_real_const_evaluator() {
    let heap = Heap::new();
    let name = Value::from("T_name");
    let default = heap.list(vec![]).unwrap();
    let p = construct(
        &heap,
        BuiltinType::TypeVar,
        vec![name.clone()],
        vec![
            ("default", Value::Object(default)),
            ("covariant", Value::Bool(true)),
        ],
    )
    .unwrap();
    let h = p.get().unwrap().object().unwrap();
    let (Value::Unicode(original), Value::Unicode(stored)) =
        (name, attr(&heap, h, "__name__").unwrap())
    else {
        panic!()
    };
    assert!(std::rc::Rc::ptr_eq(&original, &stored));
    assert_eq!(attr(&heap, h, "__module__").unwrap(), Value::None);
    assert_eq!(
        representation_value(&heap, &p.get().unwrap()).unwrap(),
        "+T_name"
    );
    assert_eq!(
        attr(&heap, h, "__default__").unwrap(),
        Value::Object(default)
    );
    let evaluator = attr(&heap, h, "evaluate_default")
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(heap.kind(evaluator).unwrap(), ObjectKind::ConstEvaluator);
    let _eval = heap.root(Value::Object(evaluator)).unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.clone()
            .call(
                evaluator,
                CallArgs {
                    arguments: vec![Argument::Positional(Value::from(1i64))]
                }
            )
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(default)
    );
    assert_eq!(attr(&heap, h, "evaluate_bound").unwrap(), Value::None);
    assert!(
        matches!(construct(&heap,BuiltinType::TypeVar,vec![Value::from("T"),Value::from(1i64)],vec![]),Err(RuntimeError::TypeError(s))if s=="A single constraint is not allowed")
    );
    let ps = construct(
        &heap,
        BuiltinType::ParamSpec,
        vec![Value::from("P")],
        vec![],
    )
    .unwrap();
    let h = ps.get().unwrap().object().unwrap();
    let a = attr(&heap, h, "args").unwrap();
    let b = attr(&heap, h, "args").unwrap();
    let _a = heap.root(a.clone()).unwrap();
    let _b = heap.root(b.clone()).unwrap();
    assert_ne!(a.object(), b.object());
    assert_eq!(
        compare_values(&heap, a.clone(), b, Comparison::Equal).unwrap(),
        Value::Bool(true)
    );
    let dict = heap.dict().unwrap();
    assert!(matches!(
        heap.dict_set(dict, a, Value::None),
        Err(RuntimeError::Unhashable("ParamSpecArgs"))
    ));
}
fn source_constructor(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = env.unwrap();
    let code = NativeCodeMetadata::new("type_parameter_fixture.py", "source", "source", 1);
    let locals = heap.locals_storage(vec![])?;
    heap.set_frame_code(code, 1, 0, Value::Object(module), Value::Object(locals))?;
    construct(heap, BuiltinType::TypeVar, vec![Value::from("T")], vec![])?.get()
}
#[test]
fn explicit_constructor_uses_live_caller_function_module_instead_of_mutable_globals_name() {
    let heap = Heap::new();
    let module = heap.module("type_parameter_fixture").unwrap();
    let f = native(&heap, module, source_constructor);
    let froot = heap.root(Value::Object(f)).unwrap();
    let marker = heap.list(vec![Value::from("module")]).unwrap();
    heap.clone()
        .set_attribute(Value::Object(f), "__module__", Value::Object(marker))
        .unwrap();
    heap.set_attr(module, "__name__", Value::from("different_globals_name"))
        .unwrap();
    let p = heap.clone().call(f, CallArgs::default()).unwrap();
    let h = p.get().unwrap().object().unwrap();
    assert_eq!(attr(&heap, h, "__module__").unwrap(), Value::Object(marker));
    drop(froot);
}
fn caller_generator_resume(
    heap: &mut Heap,
    g: ObjectHandle,
    input: ResumeInput,
) -> RuntimeResult<ResumeOutcome> {
    resume_input_value(heap, input)?;
    if heap.resumable_pc(g)? == 0 {
        heap.resumable_set_pc(g, 1)?;
        return Ok(ResumeOutcome::Yield(
            construct(heap, BuiltinType::TypeVar, vec![Value::from("T")], vec![])?.get()?,
        ));
    }
    Ok(ResumeOutcome::Return(Value::None))
}
fn generator_code(genexpr: bool) -> NativeCodeMetadata {
    let mut code = NativeCodeMetadata::new(
        "type_parameter_fixture.py",
        if genexpr { "<genexpr>" } else { "named" },
        "named",
        1,
    );
    code.flags = 35;
    code
}
fn caller_generator_factory(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = env.unwrap();
    let genexpr = heap.get_attr(module, "genexpr")? == Some(Value::Bool(true));
    let locals = heap.locals_storage(vec![])?;
    Ok(Value::Object(heap.generator_new_resumable(
        caller_generator_resume,
        generator_code(genexpr),
        module,
        locals,
        0,
        0,
    )?))
}
#[test]
fn persistent_named_frame_keeps_live_callee_module_while_genexpr_uses_its_own_creation_module() {
    for genexpr in [false, true] {
        let heap = Heap::new();
        let module = heap.module("type_parameter_fixture").unwrap();
        heap.set_attr(module, "__name__", Value::from("initial"))
            .unwrap();
        heap.set_attr(module, "genexpr", Value::Bool(genexpr))
            .unwrap();
        let f = native(&heap, module, caller_generator_factory);
        let froot = heap.root(Value::Object(f)).unwrap();
        let code = if genexpr {
            NativeCodeMetadata::new("type_parameter_fixture.py", "factory", "factory", 1)
        } else {
            generator_code(false)
        };
        let code = heap.native_code(code).unwrap();
        heap.attach_function_code(f, code).unwrap();
        let g = heap.clone().call(f, CallArgs::default()).unwrap();
        let h = g.get().unwrap().object().unwrap();
        heap.clone()
            .set_attribute(Value::Object(f), "__module__", Value::from(17i64))
            .unwrap();
        heap.set_attr(module, "__name__", Value::from("changed"))
            .unwrap();
        drop(froot);
        heap.collect().unwrap();
        let p = heap.generator_next(h).unwrap();
        let p = p.get().unwrap().object().unwrap();
        assert_eq!(
            attr(&heap, p, "__module__").unwrap(),
            if genexpr {
                Value::from("initial")
            } else {
                Value::from(17i64)
            }
        );
        heap.generator_close(h).unwrap();
    }
}

#[test]
fn native_typevar_default_preparation_preserves_existing_args_or_appends_the_original_default() {
    let heap = Heap::new();
    let default = heap.list(vec![Value::from("default")]).unwrap();
    let t = construct(
        &heap,
        BuiltinType::TypeVar,
        vec![Value::from("T")],
        vec![("default", Value::Object(default))],
    )
    .unwrap();
    let u = construct(&heap, BuiltinType::TypeVar, vec![Value::from("U")], vec![]).unwrap();
    let alias = heap
        .generic_alias(
            Value::Object(heap.builtin_type(BuiltinType::List).unwrap()),
            Value::Object(
                heap.tuple(vec![u.get().unwrap(), t.get().unwrap()])
                    .unwrap(),
            ),
            false,
        )
        .unwrap();
    let _alias = heap.root(Value::Object(alias)).unwrap();
    let args = heap
        .tuple(vec![Value::Object(
            heap.builtin_type(BuiltinType::Int).unwrap(),
        )])
        .unwrap();
    let method = attr(
        &heap,
        t.get().unwrap().object().unwrap(),
        "__typing_prepare_subst__",
    )
    .unwrap();
    let result = heap
        .clone()
        .call(
            method.object().unwrap(),
            CallArgs {
                arguments: vec![
                    Argument::Positional(Value::Object(alias)),
                    Argument::Positional(Value::Object(args)),
                ],
            },
        )
        .unwrap();
    let values = heap
        .tuple_items(result.get().unwrap().object().unwrap())
        .unwrap();
    assert_eq!(values[1], Value::Object(default));
    let method = attr(
        &heap,
        u.get().unwrap().object().unwrap(),
        "__typing_prepare_subst__",
    )
    .unwrap();
    let result = heap
        .clone()
        .call(
            method.object().unwrap(),
            CallArgs {
                arguments: vec![
                    Argument::Positional(Value::Object(alias)),
                    Argument::Positional(Value::Object(args)),
                ],
            },
        )
        .unwrap();
    assert_eq!(result.get().unwrap(), Value::Object(args));
    let result = heap.clone().call(
        method.object().unwrap(),
        CallArgs {
            arguments: vec![
                Argument::Positional(Value::Object(alias)),
                Argument::Positional(Value::Object(heap.tuple(vec![]).unwrap())),
            ],
        },
    );
    assert!(
        matches!(result,Err(RuntimeError::TypeError(message))if message=="Too few arguments for list[~U, ~T]; actual 0, expected at least 1")
    );
}

#[test]
fn default_type_representation_preserves_qualified_name_and_live_module_slot() {
    let heap = Heap::new();
    let builtin = heap.builtin_type(BuiltinType::Int).unwrap();
    assert_eq!(
        representation_value(&heap, &Value::Object(builtin)).unwrap(),
        "<class 'int'>"
    );
    let class = heap
        .type_object(TypeMetadata {
            name: "C".into(),
            module: "original".into(),
            bases: vec![],
        })
        .unwrap();
    assert_eq!(
        representation_value(&heap, &Value::Object(class)).unwrap(),
        "<class 'original.C'>"
    );
    heap.set_attr(class, "__module__", Value::from("changed"))
        .unwrap();
    assert_eq!(
        representation_value(&heap, &Value::Object(class)).unwrap(),
        "<class 'changed.C'>"
    );
    heap.set_attr(class, "__module__", Value::None).unwrap();
    assert_eq!(
        representation_value(&heap, &Value::Object(class)).unwrap(),
        "<class 'C'>"
    );
}
