use pyrustc_web_compat_runtime::*;
fn empty(_heap: &mut Heap, _env: Option<ObjectHandle>, _args: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::None)
}
fn evaluate(heap: &mut Heap, env: Option<ObjectHandle>, _args: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    heap.collect()?;
    let Value::Int(count) = heap.get_attr(env, "calls")?.unwrap() else {
        unreachable!()
    };
    heap.set_attr(env, "calls", Value::Int(count + 1))?;
    let value = heap.get_attr(env, "value")?.unwrap();
    let dictionary = heap.dict()?;
    heap.dict_set(dictionary, Value::from("value"), value)?;
    Ok(Value::Object(dictionary))
}
fn function(
    heap: &Heap,
    code: NativeCode,
    environment: Option<ObjectHandle>,
    annotation: bool,
) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment,
        metadata: FunctionMetadata {
            signature: Signature {
                parameters: if annotation {
                    vec![Parameter::required("format", ParameterKind::PositionalOnly)]
                } else {
                    vec![]
                },
                ..Default::default()
            },
            ..Default::default()
        },
    })
    .unwrap()
}
fn attr(heap: &mut Heap, function: ObjectHandle, name: &str) -> Value {
    heap.get_attribute(Value::Object(function), name)
        .unwrap()
        .get()
        .unwrap()
}
fn context_absent(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    assert_eq!(heap.current_annotation_context()?, None);
    Ok(Value::None)
}
fn read_annotation_cell(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let (_, closure) = heap.closure_parts(environment.unwrap())?;
    let cell = heap.tuple_items(closure)?[0].object().unwrap();
    Ok(heap.cell_get(cell)?.unwrap())
}
fn read_annotation_global(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    heap.source_load_global(environment.unwrap(), "present")
}

#[test]
fn native_annotation_global_reads_use_fake_namespace_and_never_cache_missing_symbols() {
    let mut heap = Heap::new();
    let globals = heap.module("names").unwrap();
    heap.set_attr(globals, "present", Value::from(42)).unwrap();
    let primary = heap
        .source_function(
            NativeFunction {
                code: read_annotation_global,
                environment: Some(globals),
                metadata: FunctionMetadata {
                    signature: Signature {
                        parameters: vec![Parameter::required(
                            "format",
                            ParameterKind::PositionalOnly,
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
    let _primary = heap.root(Value::Object(primary)).unwrap();
    let code = heap
        .native_code(NativeCodeMetadata::new(
            "names.py",
            "__annotate__",
            "f.__annotate__",
            1,
        ))
        .unwrap();
    heap.attach_function_code(primary, code).unwrap();
    let lookup = heap.dict().unwrap();
    let context = heap
        .annotation_context(AnnotationContextSpec {
            mode: AnnotationMode::String,
            allow_evaluation: false,
            owner: Value::Object(primary),
            lookup_dict: lookup,
            origin_globals: Some(heap.module_dict(globals).unwrap()),
            captured_builtins: Value::Object(heap.builtins().unwrap()),
            original_closure: None,
            fake_closure: None,
            override_locals: None,
            type_params: None,
            extra_names: None,
        })
        .unwrap();
    let first = heap.call_annotation_evaluator(primary, context).unwrap();
    let second = heap.call_annotation_evaluator(primary, context).unwrap();
    let first_handle = first.get().unwrap().object().unwrap();
    assert_ne!(first.get().unwrap(), second.get().unwrap());
    assert_eq!(
        heap.annotation_symbol_info(first_handle).unwrap().name,
        "present"
    );
    assert!(heap.dict_items(lookup).unwrap().is_empty());
    let mut arguments = CallArgs::default();
    arguments.positional(Value::from(1));
    assert_eq!(
        heap.call(primary, arguments).unwrap().get().unwrap(),
        Value::from(42)
    );
}

#[test]
fn annotation_companion_uses_fake_cells_without_replacing_original_closure_identity() {
    let mut heap = Heap::new();
    let globals = heap.module("cells").unwrap();
    let real = heap.cell(Some(Value::from(1))).unwrap();
    let fake = heap.cell(Some(Value::from("symbol"))).unwrap();
    let original = heap.tuple(vec![Value::Object(real)]).unwrap();
    let replacement = heap.tuple(vec![Value::Object(fake)]).unwrap();
    let environment = heap.closure_environment(globals, original).unwrap();
    let primary = heap
        .source_function(
            NativeFunction {
                code: read_annotation_cell,
                environment: Some(environment),
                metadata: FunctionMetadata {
                    signature: Signature {
                        parameters: vec![Parameter::required(
                            "format",
                            ParameterKind::PositionalOnly,
                        )],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            },
            globals,
            Some(original),
        )
        .unwrap();
    let _primary = heap.root(Value::Object(primary)).unwrap();
    let mut metadata =
        NativeCodeMetadata::new("annotations.py", "__annotate__", "f.__annotate__", 1);
    metadata.freevars = vec!["value".into()];
    let code = heap.native_code(metadata).unwrap();
    heap.attach_function_code(primary, code).unwrap();
    let lookup = heap.dict().unwrap();
    let context = heap
        .annotation_context(AnnotationContextSpec {
            mode: AnnotationMode::String,
            allow_evaluation: false,
            owner: Value::Object(primary),
            lookup_dict: lookup,
            origin_globals: Some(heap.module_dict(globals).unwrap()),
            captured_builtins: Value::Object(heap.builtins().unwrap()),
            original_closure: Some(original),
            fake_closure: Some(replacement),
            override_locals: None,
            type_params: None,
            extra_names: None,
        })
        .unwrap();
    assert_eq!(
        heap.call_annotation_evaluator(primary, context)
            .unwrap()
            .get()
            .unwrap(),
        Value::from("symbol")
    );
    assert_eq!(
        attr(&mut heap, primary, "__closure__"),
        Value::Object(original)
    );
    assert_eq!(heap.cell_get(real).unwrap(), Some(Value::from(1)));
    heap.cell_set(real, Some(Value::from(2))).unwrap();
    let mut args = CallArgs::default();
    args.positional(Value::from(1));
    assert_eq!(
        heap.call(primary, args).unwrap().get().unwrap(),
        Value::from(2)
    );
    assert_eq!(heap.cell_get(fake).unwrap(), Some(Value::from("symbol")));
}

fn make_context_function(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    assert_eq!(
        arguments.get("format"),
        Some(&Value::Object(heap.annotation_format(2)?))
    );
    let context = heap
        .current_annotation_context()?
        .expect("annotation clone frame context");
    let globals = environment.unwrap();
    assert_eq!(
        heap.source_global_dictionary(globals)?,
        heap.annotation_context_info(context)?.lookup_dict
    );
    heap.source_store_global(globals, "written", Value::from(42))?;
    heap.source_delete_global(globals, "removed")?;
    let internal = heap.function(NativeFunction {
        code: context_absent,
        environment: Some(globals),
        metadata: FunctionMetadata::default(),
    })?;
    heap.call(internal, CallArgs::default())?;
    let adapter = heap.function_with_globals(
        NativeFunction {
            code: context_absent,
            environment: Some(globals),
            metadata: FunctionMetadata::default(),
        },
        globals,
        None,
    )?;
    heap.call(adapter, CallArgs::default())?;
    assert_eq!(heap.current_annotation_context()?, Some(context));
    let function = heap.source_function(
        NativeFunction {
            code: empty,
            environment: Some(globals),
            metadata: FunctionMetadata {
                name: "inner".into(),
                qualname: "inner".into(),
                ..Default::default()
            },
        },
        globals,
        None,
    )?;
    let first_builtins = heap
        .get_attribute(Value::Object(function), "__builtins__")?
        .get()?;
    let replacement = heap.dict()?;
    let lookup = heap.annotation_context_info(context)?.lookup_dict;
    heap.dict_set(
        lookup,
        Value::from("__builtins__"),
        Value::Object(replacement),
    )?;
    let later = heap.source_function(
        NativeFunction {
            code: empty,
            environment: Some(globals),
            metadata: FunctionMetadata::default(),
        },
        globals,
        None,
    )?;
    assert_eq!(
        heap.get_attribute(Value::Object(later), "__builtins__")?
            .get()?,
        Value::Object(replacement)
    );
    assert_eq!(
        heap.get_attribute(Value::Object(function), "__builtins__")?
            .get()?,
        first_builtins
    );
    Ok(Value::Object(function))
}

#[test]
fn native_annotation_clone_preserves_code_defaults_context_and_fake_globals_without_polluting_slots()
 {
    let mut heap = Heap::new();
    let globals = heap.module("origin").unwrap();
    heap.set_attr(globals, "__name__", Value::from("origin"))
        .unwrap();
    heap.set_attr(globals, "removed", Value::from("real"))
        .unwrap();
    let primary = heap
        .function_with_globals(
            NativeFunction {
                code: make_context_function,
                environment: Some(globals),
                metadata: FunctionMetadata {
                    name: "__annotate__".into(),
                    qualname: "f.__annotate__".into(),
                    signature: Signature {
                        parameters: vec![Parameter::required(
                            "format",
                            ParameterKind::PositionalOnly,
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
    let primary_root = heap.root(Value::Object(primary)).unwrap();
    let code = heap
        .native_code(NativeCodeMetadata {
            filename: "annotations.py".into(),
            name: "__annotate__".into(),
            qualname: "f.__annotate__".into(),
            first_lineno: 1,
            argcount: 1,
            posonlyargcount: 1,
            kwonlyargcount: 0,
            flags: 3,
            varnames: vec!["format".into()],
            cellvars: vec![],
            freevars: vec![],
            native_key: "test_annotation_context".into(),
        })
        .unwrap();
    heap.attach_function_code(primary, code).unwrap();
    let defaults = heap.tuple(vec![Value::from(99)]).unwrap();
    heap.set_attribute(
        Value::Object(primary),
        "__defaults__",
        Value::Object(defaults),
    )
    .unwrap();
    let lookup = heap.dict().unwrap();
    heap.dict_set(lookup, Value::from("removed"), Value::from("fake"))
        .unwrap();
    let builtins = heap.builtins().unwrap();
    let context = heap
        .annotation_context(AnnotationContextSpec {
            mode: AnnotationMode::String,
            allow_evaluation: false,
            owner: Value::Object(primary),
            lookup_dict: lookup,
            origin_globals: Some(heap.module_dict(globals).unwrap()),
            captured_builtins: Value::Object(builtins),
            original_closure: None,
            fake_closure: None,
            override_locals: None,
            type_params: None,
            extra_names: None,
        })
        .unwrap();
    let clone = heap
        .clone_annotation_function(primary, context, lookup, Value::Object(builtins), None)
        .unwrap();
    let clone_root = heap.root(Value::Object(clone)).unwrap();
    assert_eq!(attr(&mut heap, clone, "__code__"), Value::Object(code));
    assert_eq!(
        attr(&mut heap, clone, "__defaults__"),
        Value::Object(defaults)
    );
    assert_eq!(attr(&mut heap, clone, "__globals__"), Value::Object(lookup));
    assert_eq!(attr(&mut heap, clone, "__module__"), Value::None);
    let inner = heap.call_annotation_evaluator(primary, context).unwrap();
    let inner_handle = inner.get().unwrap().object().unwrap();
    assert_eq!(
        attr(&mut heap, inner_handle, "__globals__"),
        Value::Object(lookup)
    );
    assert_eq!(attr(&mut heap, inner_handle, "__module__"), Value::None);
    assert_eq!(
        attr(&mut heap, primary, "__globals__"),
        Value::Object(heap.module_dict(globals).unwrap())
    );
    assert_eq!(
        attr(&mut heap, primary, "__module__"),
        Value::from("origin")
    );
    assert_eq!(heap.get_attr(globals, "written").unwrap(), None);
    assert_eq!(
        heap.get_attr(globals, "removed").unwrap(),
        Some(Value::from("real"))
    );
    assert_eq!(
        heap.dict_get(lookup, &Value::from("written")).unwrap(),
        Some(Value::from(42))
    );
    assert_eq!(
        heap.dict_get(lookup, &Value::from("removed")).unwrap(),
        None
    );
    assert_eq!(heap.current_annotation_context().unwrap(), None);
    heap.dict_set(lookup, Value::from("inner"), Value::Object(inner_handle))
        .unwrap();
    drop(clone_root);
    drop(primary_root);
    heap.collect().unwrap();
    assert!(heap.kind(context).is_ok());
    drop(inner);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(context),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        heap.kind(lookup),
        Err(RuntimeError::StaleHandle(_))
    ));
}
#[test]
fn lazy_annotation_callback_releases_arena_borrows_and_traces_callee_environment_and_cache() {
    let mut heap = Heap::new();
    let environment = heap.module("annotations").unwrap();
    let value = heap.list(vec![Value::from(42)]).unwrap();
    heap.set_attr(environment, "value", Value::Object(value))
        .unwrap();
    heap.set_attr(environment, "calls", Value::from(0)).unwrap();
    let annotate = function(&heap, evaluate, Some(environment), true);
    let target = function(&heap, empty, None, false);
    let root = heap.root(Value::Object(target)).unwrap();
    heap.set_attribute(
        Value::Object(target),
        "__annotate__",
        Value::Object(annotate),
    )
    .unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.get_attr(environment, "calls").unwrap(),
        Some(Value::from(0))
    );
    let cache = attr(&mut heap, target, "__annotations__").object().unwrap();
    assert_eq!(
        heap.dict_get(cache, &Value::from("value")).unwrap(),
        Some(Value::Object(value))
    );
    assert_eq!(
        attr(&mut heap, target, "__annotations__"),
        Value::Object(cache)
    );
    assert_eq!(
        heap.get_attr(environment, "calls").unwrap(),
        Some(Value::from(1))
    );
    heap.set_attribute(Value::Object(target), "__annotate__", Value::None)
        .unwrap();
    assert_eq!(
        attr(&mut heap, target, "__annotations__"),
        Value::Object(cache)
    );
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(annotate),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(heap.kind(value).is_ok());
    heap.set_attribute(Value::Object(target), "__annotations__", Value::None)
        .unwrap();
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(value),
        Err(RuntimeError::StaleHandle(_))
    ));
    let empty = attr(&mut heap, target, "__annotations__").object().unwrap();
    assert!(heap.dict_items(empty).unwrap().is_empty());
    drop(root);
}
#[test]
fn builtin_receivers_are_explicit_traced_values_and_never_inferred_from_opaque_environments() {
    let mut heap = Heap::new();
    let marker = heap.tuple(vec![]).unwrap();
    let function = heap
        .builtin_function(NativeFunction {
            code: empty,
            environment: Some(marker),
            metadata: FunctionMetadata::default(),
        })
        .unwrap();
    let _root = heap.root(Value::Object(function)).unwrap();
    assert!(matches!(
        heap.get_attribute(Value::Object(function), "__self__"),
        Err(RuntimeError::AttributeMissing { .. })
    ));
    let receiver = heap.list(vec![Value::from(7)]).unwrap();
    heap.bind_builtin_receiver(function, Value::Object(receiver))
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(
        attr(&mut heap, function, "__self__"),
        Value::Object(receiver)
    );
    let foreign = Heap::new();
    let other = foreign.list(vec![]).unwrap();
    assert!(matches!(
        heap.bind_builtin_receiver(function, Value::Object(other)),
        Err(RuntimeError::ForeignHeap { .. })
    ));
    assert_eq!(
        attr(&mut heap, function, "__self__"),
        Value::Object(receiver)
    );
}
