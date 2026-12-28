use pyrustc_web_compat_runtime::*;

fn no_op(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::None)
}
fn captured(heap: &Heap, error: RuntimeError, name: Value, path: Value) -> String {
    let RuntimeError::Raised(exception) = error else {
        panic!("import errors must carry real exception payloads")
    };
    let info = heap.exception_info(exception).unwrap();
    assert_eq!(
        info.class,
        Some(heap.builtin_type(BuiltinType::ImportError).unwrap())
    );
    assert_eq!(heap.get_attr(exception, "name").unwrap(), Some(name));
    assert_eq!(heap.get_attr(exception, "path").unwrap(), Some(path));
    let Value::Unicode(message) = &info.arguments[0] else {
        panic!()
    };
    let message = message.to_string();
    assert_eq!(
        heap.get_attr(exception, "msg").unwrap(),
        Some(Value::from(message.clone()))
    );
    heap.clear_exception(exception).unwrap();
    message
}
fn package(heap: &mut Heap) -> ObjectHandle {
    heap.register_module(
        ModuleSpec::source("pkg", "original/pkg/__init__.py", "pkg")
            .with_search_paths(vec!["original/pkg".into()]),
        no_op,
    )
    .unwrap();
    heap.import_module("pkg")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap()
}
fn missing(heap: &mut Heap, module: ObjectHandle) -> RuntimeError {
    heap.import_attribute(Value::Object(module), "absent")
        .err()
        .unwrap()
}

#[test]
fn import_error_uses_actual_spec_origin_over_mutated_file_and_nullable_original_name() {
    let mut heap = Heap::new();
    let module = package(&mut heap);
    heap.set_attr(module, "__name__", Value::from("renamed_package"))
        .unwrap();
    heap.set_attr(module, "__file__", Value::from("virtual.py"))
        .unwrap();
    let error = missing(&mut heap, module);
    assert_eq!(
        captured(
            &heap,
            error,
            Value::from("renamed_package"),
            Value::from("original/pkg/__init__.py")
        ),
        "cannot import name 'absent' from 'renamed_package' (original/pkg/__init__.py)"
    );
    let metadata = heap
        .get_attr(module, "__spec__")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    heap.set_attribute(Value::Object(metadata), "has_location", Value::Bool(false))
        .unwrap();
    let error = missing(&mut heap, module);
    assert!(
        captured(
            &heap,
            error,
            Value::from("renamed_package"),
            Value::from("virtual.py")
        )
        .ends_with("(virtual.py)")
    );
    heap.set_attr(module, "__spec__", Value::None).unwrap();
    heap.set_attr(module, "__name__", Value::from(42i64))
        .unwrap();
    let error = missing(&mut heap, module);
    assert_eq!(
        captured(&heap, error, Value::None, Value::from("virtual.py")),
        "cannot import name 'absent' from '<unknown module name>' (virtual.py)"
    );
    heap.set_attr(module, "__file__", Value::from(42i64))
        .unwrap();
    let error = missing(&mut heap, module);
    assert!(captured(&heap, error, Value::None, Value::None).ends_with("(unknown location)"));
    let dictionary = heap.module_dict(module).unwrap();
    heap.dict_remove(dictionary, &Value::from("__spec__"))
        .unwrap();
    heap.set_attr(module, "__file__", Value::from("ignored-without-spec.py"))
        .unwrap();
    let error = missing(&mut heap, module);
    assert!(captured(&heap, error, Value::None, Value::None).ends_with("(unknown location)"));
}

fn init_child(heap: &mut Heap, module: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    heap.dict_set(
        heap.modules_dict()?,
        Value::from("_child_ran"),
        Value::Bool(true),
    )?;
    heap.set_attr(module.unwrap(), "value", Value::from(1i64))?;
    Ok(Value::None)
}
#[test]
fn aot_lookup_does_not_execute_children_and_cache_none_is_a_value_after_custom_hooks() {
    let mut heap = Heap::new();
    let module = package(&mut heap);
    heap.register_module(
        ModuleSpec::source("pkg.absent", "absent.py", "pkg"),
        init_child,
    )
    .unwrap();
    let error = missing(&mut heap, module);
    captured(
        &heap,
        error,
        Value::from("pkg"),
        Value::from("original/pkg/__init__.py"),
    );
    let cache = heap.modules_dict().unwrap();
    assert!(
        heap.dict_get(cache, &Value::from("_child_ran"))
            .unwrap()
            .is_none()
    );
    heap.dict_set(cache, Value::from("pkg.absent"), Value::None)
        .unwrap();
    assert_eq!(
        heap.import_attribute(Value::Object(module), "absent")
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
    heap.dict_set(cache, Value::from("pkg.absent"), Value::from(42i64))
        .unwrap();
    assert_eq!(
        heap.import_attribute_unavailable(
            Value::Object(module),
            "absent",
            "unavailable native adapter"
        )
        .unwrap()
        .get()
        .unwrap(),
        Value::from(42i64)
    );
    heap.set_attr(module, "absent", Value::from(99i64)).unwrap();
    assert_eq!(
        heap.import_attribute(Value::Object(module), "absent")
            .unwrap()
            .get()
            .unwrap(),
        Value::from(99i64)
    );
    heap.dict_remove(heap.module_dict(module).unwrap(), &Value::from("absent"))
        .unwrap();
    heap.dict_remove(cache, &Value::from("pkg.absent")).unwrap();
    heap.import_from_value(Value::Object(module), "absent")
        .unwrap();
    assert_eq!(
        heap.dict_get(cache, &Value::from("_child_ran")).unwrap(),
        Some(Value::Bool(true))
    );
}

#[test]
fn aot_star_reads_attributes_without_cache_fallback_and_keeps_prior_bindings() {
    let mut heap = Heap::new();
    let module = package(&mut heap);
    let all = heap
        .tuple(vec![Value::from("first"), Value::from("absent")])
        .unwrap();
    heap.set_attr(module, "__all__", Value::Object(all))
        .unwrap();
    heap.set_attr(module, "first", Value::from(1i64)).unwrap();
    heap.dict_set(
        heap.modules_dict().unwrap(),
        Value::from("pkg.absent"),
        Value::from(42i64),
    )
    .unwrap();
    let globals = heap.dict().unwrap();
    assert!(matches!(
        heap.import_star_attributes(Value::Object(module), globals),
        Err(RuntimeError::AttributeMissing { .. })
    ));
    assert_eq!(
        heap.dict_get(globals, &Value::from("first")).unwrap(),
        Some(Value::from(1i64))
    );
    assert!(
        heap.dict_get(globals, &Value::from("absent"))
            .unwrap()
            .is_none()
    );
    heap.import_star_value(Value::Object(module), globals)
        .unwrap();
    assert_eq!(
        heap.dict_get(globals, &Value::from("absent")).unwrap(),
        Some(Value::from(42i64))
    );
}

fn missing_attribute(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let name = call.varargs[0].clone();
    let trace = heap.get_attr(env, "trace")?.unwrap().object().unwrap();
    heap.list_append(trace, name)?;
    heap.collect()?;
    let exception = heap.get_attr(env, "exception")?.unwrap().object().unwrap();
    Err(heap.raise(exception)?)
}
fn install_missing(heap: &Heap, module: ObjectHandle, kind: BuiltinType) -> ObjectHandle {
    let exception = heap
        .builtin_exception(kind, vec![Value::from("getter failure")], None)
        .unwrap();
    heap.set_attr(module, "exception", Value::Object(exception))
        .unwrap();
    let trace = heap.list(vec![]).unwrap();
    heap.set_attr(module, "trace", Value::Object(trace))
        .unwrap();
    let function = heap
        .function(NativeFunction {
            code: missing_attribute,
            environment: Some(module),
            metadata: FunctionMetadata {
                signature: Signature {
                    varargs: Some("arguments".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.set_attr(module, "__getattr__", Value::Object(function))
        .unwrap();
    exception
}
#[test]
fn handled_attributeerror_and_raw_file_fallback_do_not_repeat_getters_or_swallow_other_errors() {
    let mut heap = Heap::new();
    let module = package(&mut heap);
    heap.set_attr(module, "__spec__", Value::None).unwrap();
    heap.dict_remove(heap.module_dict(module).unwrap(), &Value::from("__file__"))
        .unwrap();
    install_missing(&heap, module, BuiltinType::AttributeError);
    let error = missing(&mut heap, module);
    captured(&heap, error, Value::from("pkg"), Value::None);
    let trace = heap
        .get_attr(module, "trace")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(heap.list_items(trace).unwrap(), vec![Value::from("absent")]);
    let expected = install_missing(&heap, module, BuiltinType::ValueError);
    let error = missing(&mut heap, module);
    assert_eq!(error, RuntimeError::Raised(expected));
    heap.clear_exception(expected).unwrap();
    let trace = heap
        .get_attr(module, "trace")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(heap.list_items(trace).unwrap(), vec![Value::from("absent")]);
}

fn circular(heap: &mut Heap, module: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    heap.import_attribute(Value::Object(module.unwrap()), "absent")?;
    Ok(Value::None)
}
#[test]
fn partial_initialization_and_unavailable_boundaries_keep_real_import_payload() {
    let mut heap = Heap::new();
    heap.register_module(
        ModuleSpec::source("circular", "outside/circular.py", ""),
        circular,
    )
    .unwrap();
    let error = heap.import_module("circular").err().unwrap();
    assert!(
        captured(
            &heap,
            error,
            Value::from("circular"),
            Value::from("outside/circular.py")
        )
        .contains("partially initialized module 'circular'")
    );
    let module = package(&mut heap);
    let error = heap
        .import_attribute_unavailable(
            Value::Object(module),
            "absent",
            "input.py:3:1 native adapter pending",
        )
        .err()
        .unwrap();
    assert_eq!(
        captured(
            &heap,
            error,
            Value::from("pkg"),
            Value::from("original/pkg/__init__.py")
        ),
        "input.py:3:1 native adapter pending"
    );
}

fn failing_truth(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = env.unwrap();
    let trace = heap.get_attr(module, "trace")?.unwrap().object().unwrap();
    heap.list_append(trace, Value::from("truth"))?;
    heap.collect()?;
    let error = heap
        .get_attr(module, "exception")?
        .unwrap()
        .object()
        .unwrap();
    Err(heap.raise(error)?)
}
#[test]
fn spec_truth_callbacks_run_outside_borrows_and_propagate_the_same_nonattribute_error() {
    let mut heap = Heap::new();
    let module = package(&mut heap);
    let marker = heap
        .builtin_exception(
            BuiltinType::ValueError,
            vec![Value::from("spec truth failed")],
            None,
        )
        .unwrap();
    heap.set_attr(module, "exception", Value::Object(marker))
        .unwrap();
    let trace = heap.list(vec![]).unwrap();
    heap.set_attr(module, "trace", Value::Object(trace))
        .unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "LocationFlag".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let function = heap
        .function(NativeFunction {
            code: failing_truth,
            environment: Some(module),
            metadata: FunctionMetadata {
                signature: Signature {
                    varargs: Some("values".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.set_attr(class, "__bool__", Value::Object(function))
        .unwrap();
    let flag = heap.instance(class).unwrap();
    let metadata = heap.module("metadata").unwrap();
    heap.set_attr(metadata, "has_location", Value::Object(flag))
        .unwrap();
    heap.set_attr(module, "__spec__", Value::Object(metadata))
        .unwrap();
    assert_eq!(missing(&mut heap, module), RuntimeError::Raised(marker));
    assert_eq!(heap.list_items(trace).unwrap(), vec![Value::from("truth")]);
    heap.clear_exception(marker).unwrap();
}
