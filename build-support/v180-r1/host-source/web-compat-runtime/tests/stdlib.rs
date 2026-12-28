use pyrustc_web_compat_runtime::*;

fn no_op(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::None)
}
fn get(heap: &Heap, module: ObjectHandle, name: &str) -> Value {
    heap.get_attr(module, name).unwrap().unwrap()
}
fn import_function(heap: &mut Heap) -> ObjectHandle {
    let module = heap
        .ensure_importlib_module()
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    get(heap, module, "import_module").object().unwrap()
}
fn args(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn fixture(heap: &Heap) {
    heap.register_namespace(ModuleSpec::namespace("pkg", vec![]))
        .unwrap();
    heap.register_namespace(ModuleSpec::namespace("pkg.sub", vec![]))
        .unwrap();
    heap.register_module(
        ModuleSpec::source("pkg.child", "pkg/child.py", "pkg"),
        no_op,
    )
    .unwrap();
}

#[test]
fn sys_uses_actual_target_process_values_and_the_same_mutable_module_cache() {
    let mut heap = Heap::new();
    let sys = heap
        .ensure_sys_module()
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(get(&heap, sys, "platform"), Value::from(native_platform()));
    assert_eq!(
        get(&heap, sys, "byteorder"),
        Value::from(native_byteorder())
    );
    assert_eq!(get(&heap, sys, "maxsize"), Value::from(isize::MAX as i64));
    assert_eq!(
        get(&heap, sys, "modules"),
        Value::Object(heap.modules_dict().unwrap())
    );
    let argv = heap
        .list_items(get(&heap, sys, "argv").object().unwrap())
        .unwrap();
    assert_eq!(
        argv,
        std::env::args_os()
            .map(|arg| Value::from(arg.into_string().unwrap()))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        get(&heap, sys, "executable"),
        Value::from(
            std::env::current_exe()
                .unwrap()
                .into_os_string()
                .into_string()
                .unwrap()
        )
    );
    let cache = heap.modules_dict().unwrap();
    heap.dict_set(cache, Value::from("custom_cached"), Value::from(17i64))
        .unwrap();
    assert_eq!(
        heap.import_module("custom_cached").unwrap().get().unwrap(),
        Value::from(17i64)
    );
    heap.collect().unwrap();
    assert_eq!(
        heap.ensure_sys_module().unwrap().get().unwrap(),
        Value::Object(sys)
    );
    assert!(matches!(
        heap.register_module(ModuleSpec::source("sys", "sys.py", ""), no_op),
        Err(RuntimeError::ValueError(_))
    ));
}

#[test]
fn version_baseline_is_distinct_from_actual_runtime_identity_and_pending_namedtuple_shape() {
    let mut heap = Heap::new();
    let sys = heap
        .ensure_sys_module()
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    let version = get(&heap, sys, "version_info");
    assert_eq!(
        heap.tuple_items(version.object().unwrap()).unwrap(),
        vec![
            Value::from(3i64),
            Value::from(14i64),
            Value::from(8i64),
            Value::from("final"),
            Value::from(0i64)
        ]
    );
    let minimum = Value::Object(
        heap.tuple(vec![Value::from(3i64), Value::from(14i64)])
            .unwrap(),
    );
    assert_eq!(
        compare_values(&heap, version.clone(), minimum, Comparison::GreaterEqual).unwrap(),
        Value::Bool(true)
    );
    assert!(matches!(
        heap.get_attribute(version, "major"),
        Err(RuntimeError::AttributeMissing { .. })
    ));
    let implementation = get(&heap, sys, "implementation").object().unwrap();
    assert_eq!(get(&heap, implementation, "name"), Value::from("pyrustc"));
    assert_eq!(get(&heap, implementation, "cache_tag"), Value::None);
    assert_eq!(
        get(&heap, implementation, "_multiarch"),
        Value::from(env!("PYRUSTC_COMPAT_TARGET"))
    );
    let spec = get(&heap, sys, "__spec__").object().unwrap();
    assert_eq!(get(&heap, spec, "origin"), Value::from("built-in"));
    assert_eq!(get(&heap, spec, "loader"), get(&heap, sys, "__loader__"));
}

#[test]
fn explicit_argv_path_configuration_does_not_fake_filesystem_import_success() {
    let mut heap = Heap::new();
    let sys = heap
        .ensure_sys_module()
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    let original = get(&heap, sys, "orig_argv");
    heap.configure_sys_argv_path(
        vec!["native-app".into(), "user-argument".into()],
        vec!["explicit/path".into()],
    )
    .unwrap();
    assert_eq!(
        heap.list_items(get(&heap, sys, "argv").object().unwrap())
            .unwrap(),
        vec![Value::from("native-app"), Value::from("user-argument")]
    );
    assert_eq!(
        heap.list_items(get(&heap, sys, "path").object().unwrap())
            .unwrap(),
        vec![Value::from("explicit/path")]
    );
    assert_eq!(get(&heap, sys, "orig_argv"), original);
    let error = heap.import_module("not_compiled_from_path").err().unwrap();
    assert!(
        heap.error_matches(&error, BuiltinType::ModuleNotFoundError)
            .unwrap()
    );
    if let RuntimeError::Raised(exception) = error {
        assert_eq!(
            get(&heap, exception, "name"),
            Value::from("not_compiled_from_path")
        );
        assert_eq!(get(&heap, exception, "path"), Value::None);
        heap.clear_exception(exception).unwrap();
    }
}

#[test]
fn unimplemented_sys_operations_fail_explicitly_without_placeholder_values() {
    let mut heap = Heap::new();
    let sys = heap
        .ensure_sys_module()
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    for name in ["getsizeof"] {
        let function = get(&heap, sys, name).object().unwrap();
        assert!(matches!(
            heap.call(function, CallArgs::default()),
            Err(RuntimeError::Unsupported(_))
        ));
    }
    assert!(heap.get_attr(sys, "eval").unwrap().is_none());
}

fn call_sys(heap: &mut Heap, name: &str, values: Vec<Value>) -> RuntimeResult<RootGuard> {
    let module = heap.ensure_sys_module()?.get()?.object().unwrap();
    let function = heap.get_attr(module, name)?.unwrap().object().unwrap();
    heap.call(function, args(values))
}
fn frame_leaf(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = env.unwrap();
    let globals = heap.module_dict(module)?;
    let metadata = NativeCodeMetadata::new("sys_fixture.py", "leaf", "leaf", 8);
    heap.set_frame_code(
        metadata,
        9,
        80,
        Value::Object(globals),
        Value::Object(heap.dict()?),
    )?;
    let error = heap.get_attr(module, "error")?.unwrap().object().unwrap();
    Err(heap.raised_value(Value::Object(error), None)?)
}
fn sys_observer(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = env.unwrap();
    let globals = heap.module_dict(module)?;
    heap.set_frame_code(
        NativeCodeMetadata::new("sys_fixture.py", "<module>", "<module>", 1),
        3,
        10,
        Value::Object(globals),
        Value::Object(globals),
    )?;
    let expected = heap.get_frame(0)?.get()?;
    assert_eq!(call_sys(heap, "_getframe", vec![])?.get()?, expected);
    assert_eq!(
        call_sys(heap, "_getframe", vec![Value::from(-1i64)])?.get()?,
        expected
    );
    assert_eq!(call_sys(heap, "exception", vec![])?.get()?, Value::None);
    let no_exception = call_sys(heap, "exc_info", vec![])?.get()?.object().unwrap();
    assert_eq!(heap.tuple_items(no_exception)?, vec![Value::None; 3]);
    let error = heap.builtin_exception(
        BuiltinType::ValueError,
        vec![Value::from("source failure")],
        None,
    )?;
    heap.set_attr(module, "error", Value::Object(error))?;
    let leaf = heap.function_with_globals(
        NativeFunction {
            code: frame_leaf,
            environment: Some(module),
            metadata: FunctionMetadata::default(),
        },
        module,
        None,
    )?;
    let raised = heap.call(leaf, CallArgs::default()).err().unwrap();
    let RuntimeError::Raised(actual) = heap.contextual_error(raised) else {
        panic!("actual source exception required");
    };
    assert_eq!(actual, error);
    let active = heap.enter_exception(error)?;
    assert_eq!(
        call_sys(heap, "exception", vec![])?.get()?,
        Value::Object(error)
    );
    let information = call_sys(heap, "exc_info", vec![])?.get()?.object().unwrap();
    let tuple = heap.tuple_items(information)?;
    assert_eq!(
        tuple[0],
        Value::Object(heap.builtin_type(BuiltinType::ValueError)?)
    );
    assert_eq!(tuple[1], Value::Object(error));
    let traceback = heap.exception_info(error)?.traceback.unwrap();
    assert_eq!(tuple[2], Value::Object(traceback));
    let head = heap.traceback_info(traceback)?;
    assert_eq!(head.lineno, 3);
    assert_eq!(heap.traceback_info(head.next.unwrap())?.lineno, 9);
    heap.collect()?;
    assert_eq!(
        call_sys(heap, "exc_info", vec![])?
            .get()?
            .object()
            .map(|handle| heap.tuple_items(handle).unwrap()),
        Some(tuple)
    );
    drop(active);
    assert_eq!(call_sys(heap, "exception", vec![])?.get()?, Value::None);
    heap.clear_exception(error)?;
    Ok(Value::None)
}
#[test]
fn sys_frame_and_exception_functions_expose_actual_source_identity_and_traceback() {
    let mut heap = Heap::new();
    heap.register_module(
        ModuleSpec::source("observer", "sys_fixture.py", ""),
        sys_observer,
    )
    .unwrap();
    heap.import_module("observer").unwrap();
}

#[test]
fn sys_getframe_validates_c_int_depth_and_does_not_invent_a_frame() {
    let mut heap = Heap::new();
    assert!(matches!(
        call_sys(&mut heap, "_getframe", vec![]),
        Err(RuntimeError::ValueError(_))
    ));
    for value in [Value::from("x"), Value::Float(1.2)] {
        assert!(matches!(
            call_sys(&mut heap, "_getframe", vec![value]),
            Err(RuntimeError::TypeError(_))
        ));
    }
    assert!(matches!(
        call_sys(&mut heap, "_getframe", vec![Value::from(i64::MAX)]),
        Err(RuntimeError::OverflowError(_))
    ));
    let sys = heap
        .ensure_sys_module()
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    let function = get(&heap, sys, "_getframe").object().unwrap();
    let mut keywords = CallArgs::default();
    keywords.keyword("depth", Value::from(0i64));
    assert!(matches!(
        heap.call(function, keywords),
        Err(RuntimeError::Binding(_))
    ));
    assert_eq!(heap.kind(function).unwrap(), ObjectKind::Function);
    assert_eq!(
        heap.type_metadata(heap.type_of(&Value::Object(function)).unwrap())
            .unwrap()
            .name,
        "builtin_function_or_method"
    );
}

#[test]
fn importlib_function_supports_absolute_relative_keywords_and_returns_full_cached_module() {
    let mut heap = Heap::new();
    fixture(&heap);
    let function = import_function(&mut heap);
    let absolute = heap
        .call(function, args(vec![Value::from("pkg.child")]))
        .unwrap();
    let relative = heap
        .call(
            function,
            args(vec![Value::from(".child"), Value::from("pkg")]),
        )
        .unwrap();
    assert_eq!(absolute.get().unwrap(), relative.get().unwrap());
    assert_eq!(
        absolute.get().unwrap(),
        heap.import_module("pkg.child").unwrap().get().unwrap()
    );
    let mut keywords = CallArgs::default();
    keywords.keyword("package", Value::from("pkg.sub"));
    keywords.keyword("name", Value::from("..child"));
    assert_eq!(
        heap.call(function, keywords).unwrap().get().unwrap(),
        absolute.get().unwrap()
    );
    assert_eq!(
        heap.call(function, args(vec![Value::from("."), Value::from("pkg")]))
            .unwrap()
            .get()
            .unwrap(),
        heap.import_module("pkg").unwrap().get().unwrap()
    );
    assert_eq!(
        heap.call(
            function,
            args(vec![Value::from("pkg.child"), Value::from(123i64)])
        )
        .unwrap()
        .get()
        .unwrap(),
        absolute.get().unwrap()
    );
}

fn hook(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let cache = heap.modules_dict()?;
    heap.dict_set(cache, Value::from("_hook_called"), Value::Bool(true))?;
    Ok(Value::None)
}
#[test]
fn importlib_engine_bypasses_import_statement_hook_even_for_a_new_module() {
    let mut heap = Heap::new();
    fixture(&heap);
    let function = import_function(&mut heap);
    let hook = heap
        .function(NativeFunction {
            code: hook,
            environment: None,
            metadata: FunctionMetadata {
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.dict_set(
        heap.builtins().unwrap(),
        Value::from("__import__"),
        Value::Object(hook),
    )
    .unwrap();
    heap.call(
        function,
        args(vec![Value::from(".child"), Value::from("pkg")]),
    )
    .unwrap();
    assert_eq!(
        heap.dict_get(heap.modules_dict().unwrap(), &Value::from("_hook_called"))
            .unwrap(),
        None
    );
    let empty = heap.tuple(vec![]).unwrap();
    let globals = heap.dict().unwrap();
    assert_eq!(
        heap.import_statement(
            "pkg.child",
            Value::Object(globals),
            Value::None,
            Value::Object(empty),
            0
        )
        .unwrap()
        .get()
        .unwrap(),
        Value::None
    );
    assert_eq!(
        heap.dict_get(heap.modules_dict().unwrap(), &Value::from("_hook_called"))
            .unwrap(),
        Some(Value::Bool(true))
    );
}

#[test]
fn importlib_argument_error_classes_and_common_messages_match_cpython_314() {
    let mut heap = Heap::new();
    fixture(&heap);
    for name in [Value::from(7i64), Value::None] {
        let error = heap
            .importlib_import_module(name, Value::None)
            .err()
            .unwrap();
        assert!(
            heap.error_matches(&error, BuiltinType::AttributeError)
                .unwrap()
        );
        let RuntimeError::Raised(exception) = error else {
            panic!()
        };
        heap.clear_exception(exception).unwrap();
    }
    for package in [Value::None, Value::from("")] {
        let error = heap
            .importlib_import_module(Value::from(".child"), package)
            .err()
            .unwrap();
        assert_eq!(
            error,
            RuntimeError::TypeError(
                "the 'package' argument is required to perform a relative import for '.child'"
                    .into()
            )
        );
    }
    assert!(
        matches!(heap.importlib_import_module(Value::from(".child"),Value::from(1i64)),Err(RuntimeError::TypeError(message)) if message=="__package__ not set to a string")
    );
    assert!(
        matches!(heap.importlib_import_module(Value::from("..child"),Value::from("pkg")),Err(RuntimeError::ImportError(message)) if message=="attempted relative import beyond top-level package")
    );
    assert!(matches!(
        heap.importlib_import_module(Value::from(""), Value::None),
        Err(RuntimeError::ValueError(_))
    ));
}

fn project_importlib(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    heap.set_attr(environment.unwrap(), "project", Value::Bool(true))?;
    Ok(Value::None)
}
#[test]
fn registered_project_importlib_precedes_native_fallback_and_cache_sentinels_still_apply() {
    let mut heap = Heap::new();
    heap.register_module(
        ModuleSpec::source("importlib", "project/importlib.py", ""),
        project_importlib,
    )
    .unwrap();
    let module = heap
        .ensure_importlib_module()
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(get(&heap, module, "project"), Value::Bool(true));
    assert!(heap.get_attr(module, "import_module").unwrap().is_none());
    let cache = heap.modules_dict().unwrap();
    heap.dict_set(cache, Value::from("sys"), Value::None)
        .unwrap();
    let error = heap.ensure_sys_module().err().unwrap();
    assert!(
        heap.error_matches(&error, BuiltinType::ModuleNotFoundError)
            .unwrap()
    );
    if let RuntimeError::Raised(exception) = error {
        assert_eq!(get(&heap, exception, "name"), Value::from("sys"));
        heap.clear_exception(exception).unwrap();
    }
    heap.dict_set(cache, Value::from("sys"), Value::from(42i64))
        .unwrap();
    assert_eq!(
        heap.ensure_sys_module().unwrap().get().unwrap(),
        Value::from(42i64)
    );
}
