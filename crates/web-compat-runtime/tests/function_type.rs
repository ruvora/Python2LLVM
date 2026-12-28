use pyrustc_web_compat_runtime::*;
fn call(heap: &Heap, values: Vec<Value>) -> RuntimeResult<RootGuard> {
    heap.clone().call(
        heap.builtin_type(BuiltinType::Function)?,
        CallArgs {
            arguments: values.into_iter().map(Argument::Positional).collect(),
        },
    )
}
fn attr(heap: &Heap, h: ObjectHandle, name: &str) -> Value {
    heap.clone()
        .get_attribute(Value::Object(h), name)
        .unwrap()
        .get()
        .unwrap()
}
fn body(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    add(
        heap,
        call.get("x").unwrap().clone(),
        heap.load_global(env.unwrap(), "token")?,
    )
}
fn source(heap: &Heap) -> (ObjectHandle, ObjectHandle) {
    let globals = heap.module("source").unwrap();
    heap.set_attr(globals, "token", Value::from(1)).unwrap();
    let f = heap
        .function_with_globals(
            NativeFunction {
                code: body,
                environment: Some(globals),
                metadata: FunctionMetadata {
                    name: "source".into(),
                    qualname: "outer.source".into(),
                    module: "source".into(),
                    signature: Signature {
                        parameters: vec![Parameter::defaulted(
                            "x",
                            ParameterKind::PositionalOrKeyword,
                            Value::from(99),
                        )],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            },
            globals,
            None,
        )
        .unwrap();
    let mut code = NativeCodeMetadata::new("function_type.py", "source", "outer.source", 1);
    code.argcount = 1;
    code.varnames = vec!["x".into()];
    code.flags = 0x4000003;
    let code = heap.native_code(code).unwrap();
    heap.attach_function_code(f, code).unwrap();
    heap.clone()
        .set_attribute(Value::Object(f), "__doc__", Value::from("static doc"))
        .unwrap();
    (f, code)
}
#[test]
fn functiontype_rebinds_actual_entry_without_mutating_globals_or_copying_mutable_function_state() {
    let heap = Heap::new();
    let (f, code) = source(&heap);
    let _f = heap.root(Value::Object(f)).unwrap();
    heap.clone()
        .set_attribute(Value::Object(f), "__doc__", Value::from("mutated"))
        .unwrap();
    heap.clone()
        .set_attribute(Value::Object(f), "__name__", Value::from("mutated"))
        .unwrap();
    let globals = heap.dict().unwrap();
    heap.dict_set(globals, Value::from("token"), Value::from(20))
        .unwrap();
    heap.dict_set(globals, Value::from("__name__"), Value::from(17))
        .unwrap();
    let before = heap.dict_items(globals).unwrap();
    let name = Value::from("renamed");
    let defaults = heap.tuple(vec![Value::from(4)]).unwrap();
    let result = call(
        &heap,
        vec![
            Value::Object(code),
            Value::Object(globals),
            name.clone(),
            Value::Object(defaults),
        ],
    )
    .unwrap();
    let h = result.get().unwrap().object().unwrap();
    assert_eq!(heap.dict_items(globals).unwrap(), before);
    assert_eq!(attr(&heap, h, "__globals__"), Value::Object(globals));
    assert_eq!(attr(&heap, h, "__code__"), Value::Object(code));
    assert_eq!(attr(&heap, h, "__module__"), Value::from(17));
    assert_eq!(attr(&heap, h, "__doc__"), Value::from("static doc"));
    assert_eq!(attr(&heap, h, "__qualname__"), Value::from("outer.source"));
    assert_eq!(attr(&heap, h, "__defaults__"), Value::Object(defaults));
    assert_eq!(attr(&heap, h, "__annotate__"), Value::None);
    let (Value::Unicode(got), Value::Unicode(expected)) = (attr(&heap, h, "__name__"), name) else {
        panic!()
    };
    assert!(std::rc::Rc::ptr_eq(&got, &expected));
    assert_eq!(
        heap.clone()
            .call(h, CallArgs::default())
            .unwrap()
            .get()
            .unwrap(),
        Value::from(24)
    );
    heap.dict_set(globals, Value::from("token"), Value::from(30))
        .unwrap();
    assert_eq!(
        heap.clone()
            .call(h, CallArgs::default())
            .unwrap()
            .get()
            .unwrap(),
        Value::from(34)
    );
}
fn closure_body(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let (globals, closure) = heap.closure_parts(env.unwrap())?;
    let cell = heap.tuple_items(closure)?[0].object().unwrap();
    let value = heap.cell_get(cell)?.unwrap();
    let _global = heap.load_global(globals, "token")?;
    heap.collect()?;
    Ok(value)
}
#[test]
fn replacement_closure_cells_keep_aliases_and_code_does_not_retain_old_function_environment() {
    let heap = Heap::new();
    let globals = heap.module("old").unwrap();
    let old_cell = heap.cell(Some(Value::from("old"))).unwrap();
    let old_closure = heap.tuple(vec![Value::Object(old_cell)]).unwrap();
    let env = heap.closure_environment(globals, old_closure).unwrap();
    let f = heap
        .function_with_globals(
            NativeFunction {
                code: closure_body,
                environment: Some(env),
                metadata: FunctionMetadata {
                    name: "nested".into(),
                    qualname: "outer.nested".into(),
                    ..Default::default()
                },
            },
            globals,
            Some(old_closure),
        )
        .unwrap();
    let mut metadata = NativeCodeMetadata::new("function_type.py", "nested", "outer.nested", 2);
    metadata.freevars = vec!["cell".into()];
    let code = heap.native_code(metadata).unwrap();
    heap.attach_function_code(f, code).unwrap();
    let new_globals = heap.dict().unwrap();
    heap.dict_set(new_globals, Value::from("token"), Value::None)
        .unwrap();
    let value = heap.list(vec![Value::from("new")]).unwrap();
    let cell = heap.cell(Some(Value::Object(value))).unwrap();
    let closure = heap.tuple(vec![Value::Object(cell)]).unwrap();
    let clone = call(
        &heap,
        vec![
            Value::Object(code),
            Value::Object(new_globals),
            Value::None,
            Value::None,
            Value::Object(closure),
        ],
    )
    .unwrap();
    let h = clone.get().unwrap().object().unwrap();
    assert_eq!(attr(&heap, h, "__closure__"), Value::Object(closure));
    heap.collect().unwrap();
    for old in [f, globals, old_cell, old_closure, env] {
        assert!(matches!(heap.kind(old), Err(RuntimeError::StaleHandle(_))));
    }
    assert_eq!(
        heap.clone()
            .call(h, CallArgs::default())
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(value)
    );
    heap.cell_set(cell, Some(Value::from("changed"))).unwrap();
    assert_eq!(
        heap.clone()
            .call(h, CallArgs::default())
            .unwrap()
            .get()
            .unwrap(),
        Value::from("changed")
    );
    drop(clone);
    heap.collect().unwrap();
    for h in [h, new_globals, closure, cell, value] {
        assert!(matches!(heap.kind(h), Err(RuntimeError::StaleHandle(_))));
    }
}
#[test]
fn unregistered_code_is_not_an_executable_and_empty_closure_is_distinct_from_none() {
    let heap = Heap::new();
    let globals = heap.dict().unwrap();
    let unknown = heap
        .native_code(NativeCodeMetadata::new(
            "unknown.py",
            "unknown",
            "unknown",
            1,
        ))
        .unwrap();
    assert!(matches!(
        call(&heap, vec![Value::Object(unknown), Value::Object(globals)]),
        Err(RuntimeError::Unsupported(_))
    ));
    let (f, code) = source(&heap);
    let _f = heap.root(Value::Object(f)).unwrap();
    let closure = heap.tuple(vec![]).unwrap();
    let result = call(
        &heap,
        vec![
            Value::Object(code),
            Value::Object(globals),
            Value::None,
            Value::None,
            Value::Object(closure),
        ],
    )
    .unwrap();
    assert_eq!(
        attr(
            &heap,
            result.get().unwrap().object().unwrap(),
            "__closure__"
        ),
        Value::Object(closure)
    );
}
fn sees_context(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Bool(heap.current_annotation_context()?.is_some()))
}
fn construct_in_context(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    bound: BoundCall,
) -> RuntimeResult<Value> {
    assert!(heap.current_annotation_context()?.is_some());
    call(
        heap,
        vec![
            bound.get("code").unwrap().clone(),
            bound.get("globals").unwrap().clone(),
        ],
    )?
    .get()
}
#[test]
fn constructor_does_not_capture_ambient_private_annotation_context() {
    let heap = Heap::new();
    let globals = heap.module("context").unwrap();
    let source = heap
        .function_with_globals(
            NativeFunction {
                code: sees_context,
                environment: Some(globals),
                metadata: FunctionMetadata {
                    name: "context".into(),
                    qualname: "context".into(),
                    ..Default::default()
                },
            },
            globals,
            None,
        )
        .unwrap();
    let code = heap
        .native_code(NativeCodeMetadata::new(
            "context.py",
            "context",
            "context",
            1,
        ))
        .unwrap();
    heap.attach_function_code(source, code).unwrap();
    let _source = heap.root(Value::Object(source)).unwrap();
    let dictionary = heap.dict().unwrap();
    let context = heap
        .annotation_context(AnnotationContextSpec {
            mode: AnnotationMode::String,
            allow_evaluation: false,
            owner: Value::None,
            lookup_dict: dictionary,
            origin_globals: None,
            captured_builtins: Value::Object(heap.builtins().unwrap()),
            original_closure: None,
            fake_closure: None,
            override_locals: None,
            type_params: None,
            extra_names: None,
        })
        .unwrap();
    let maker = heap
        .function_with_globals(
            NativeFunction {
                code: construct_in_context,
                environment: Some(globals),
                metadata: FunctionMetadata {
                    name: "maker".into(),
                    qualname: "maker".into(),
                    signature: Signature {
                        parameters: vec![
                            Parameter::required("code", ParameterKind::PositionalOrKeyword),
                            Parameter::required("globals", ParameterKind::PositionalOrKeyword),
                        ],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            },
            globals,
            None,
        )
        .unwrap();
    let mut maker_code = NativeCodeMetadata::new("context.py", "maker", "maker", 2);
    maker_code.argcount = 2;
    maker_code.varnames = vec!["code".into(), "globals".into()];
    let maker_code = heap.native_code(maker_code).unwrap();
    heap.attach_function_code(maker, maker_code).unwrap();
    let contextual_maker = heap
        .clone_annotation_function(
            maker,
            context,
            dictionary,
            Value::Object(heap.builtins().unwrap()),
            None,
        )
        .unwrap();
    let cloned = heap
        .clone()
        .call(
            contextual_maker,
            CallArgs {
                arguments: vec![
                    Argument::Positional(Value::Object(code)),
                    Argument::Positional(Value::Object(dictionary)),
                ],
            },
        )
        .unwrap();
    assert_eq!(
        heap.clone()
            .call(cloned.get().unwrap().object().unwrap(), CallArgs::default())
            .unwrap()
            .get()
            .unwrap(),
        Value::Bool(false)
    );
}
#[test]
fn required_constructor_parameters_precede_unexpected_or_duplicate_keywords() {
    let heap = Heap::new();
    let (_, code) = source(&heap);
    let class = heap.builtin_type(BuiltinType::Function).unwrap();
    for (arguments, expected) in [
        (
            vec![Argument::Keyword("bad".into(), Value::None)],
            "function() missing required argument 'code' (pos 1)",
        ),
        (
            vec![
                Argument::Positional(Value::Object(code)),
                Argument::Keyword("code".into(), Value::Object(code)),
            ],
            "function() missing required argument 'globals' (pos 2)",
        ),
        (
            vec![
                Argument::Positional(Value::Object(code)),
                Argument::Positional(Value::Object(heap.dict().unwrap())),
                Argument::Keyword("defaults".into(), Value::None),
            ],
            "function() got an unexpected keyword argument 'defaults'. Did you mean 'kwdefaults'?",
        ),
    ] {
        assert!(
            matches!(heap.clone().call(class,CallArgs{arguments}),Err(RuntimeError::TypeError(message))if message==expected)
        );
    }
}

#[test]
fn actual_struct_sequence_defaults_keep_their_tuple_subtype_and_identity() {
    let heap = Heap::new();
    let (f, code) = source(&heap);
    let _source = heap.root(Value::Object(f)).unwrap();
    let globals = heap.dict().unwrap();
    heap.dict_set(globals, Value::from("token"), Value::from(0))
        .unwrap();
    let defaults = os_stat(&heap, Value::from("Cargo.toml"), true).unwrap();
    let values = heap.tuple_items(defaults).unwrap();
    let cloned = call(
        &heap,
        vec![
            Value::Object(code),
            Value::Object(globals),
            Value::None,
            Value::Object(defaults),
        ],
    )
    .unwrap();
    let h = cloned.get().unwrap().object().unwrap();
    assert_eq!(attr(&heap, h, "__defaults__"), Value::Object(defaults));
    assert_eq!(
        heap.clone()
            .call(h, CallArgs::default())
            .unwrap()
            .get()
            .unwrap(),
        *values.last().unwrap()
    );
    heap.clone()
        .set_attribute(Value::Object(h), "__defaults__", Value::Object(defaults))
        .unwrap();
}
