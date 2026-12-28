use pyrustc_web_compat_runtime::*;

fn getter(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let module = env.unwrap();
    let name = call.get("name").unwrap();
    let calls = heap.get_attr(module, "calls")?.unwrap().object().unwrap();
    heap.list_append(calls, name.clone())?;
    heap.collect()?;
    match name {
        Value::Unicode(name) if name.as_ref() == "computed" => {
            heap.set_attr(module, "computed", Value::from(42i64))?;
            Ok(Value::from(42i64))
        }
        Value::Unicode(name) if name.as_ref() == "__all__" => {
            Ok(Value::Object(heap.tuple(vec![Value::from("computed")])?))
        }
        Value::Unicode(name) if name.as_ref() == "problem" => Err(RuntimeError::Raised(
            heap.get_attr(module, "error")?.unwrap().object().unwrap(),
        )),
        _ => {
            let exception = if let Some(class) = heap.get_attr(module, "attribute_error_class")? {
                heap.exception_of(class.object().unwrap(), vec![name.clone()], None)?
            } else {
                heap.builtin_exception(BuiltinType::AttributeError, vec![name.clone()], None)?
            };
            Err(RuntimeError::Raised(exception))
        }
    }
}
fn attach_getter(heap: &Heap, module: ObjectHandle) {
    let calls = heap.list(vec![]).unwrap();
    heap.set_attr(module, "calls", Value::Object(calls))
        .unwrap();
    let function = heap
        .function(NativeFunction {
            code: getter,
            environment: Some(module),
            metadata: FunctionMetadata {
                name: "__getattr__".into(),
                qualname: "__getattr__".into(),
                module: "lazy".into(),
                signature: Signature {
                    parameters: vec![Parameter::required(
                        "name",
                        ParameterKind::PositionalOrKeyword,
                    )],
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.set_attr(module, "__getattr__", Value::Object(function))
        .unwrap();
}
fn no_op(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::None)
}

#[test]
fn dictionary_is_lazy_shared_storage_and_descriptor_wins_over_raw_global_name() {
    let mut heap = Heap::new();
    let module = heap.module("example").unwrap();
    let _module = heap.root(Value::Object(module)).unwrap();
    heap.set_attr(module, "before", Value::from(1i64)).unwrap();
    assert_eq!(heap.collect().unwrap().retained, 1);
    let dictionary = heap.module_dict(module).unwrap();
    assert_eq!(heap.module_dict(module).unwrap(), dictionary);
    assert_eq!(heap.collect().unwrap().retained, 2);
    assert_eq!(
        heap.dict_get(dictionary, &Value::from("before")).unwrap(),
        Some(Value::from(1i64))
    );
    heap.dict_set(dictionary, Value::from("through_dict"), Value::from(2i64))
        .unwrap();
    assert_eq!(
        heap.get_attr(module, "through_dict").unwrap(),
        Some(Value::from(2i64))
    );
    heap.set_attribute(Value::Object(module), "through_attr", Value::from(3i64))
        .unwrap();
    assert_eq!(
        heap.dict_get(dictionary, &Value::from("through_attr"))
            .unwrap(),
        Some(Value::from(3i64))
    );
    heap.set_attr(module, "__dict__", Value::from(99i64))
        .unwrap();
    assert_eq!(
        heap.get_attr(module, "__dict__").unwrap(),
        Some(Value::from(99i64))
    );
    assert_eq!(
        heap.get_attribute(Value::Object(module), "__dict__")
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(dictionary)
    );
    let error = heap
        .set_attribute(Value::Object(module), "__dict__", Value::None)
        .unwrap_err();
    assert!(
        heap.error_matches(&error, BuiltinType::AttributeError)
            .unwrap()
    );
    heap.dict_remove(dictionary, &Value::from("through_dict"))
        .unwrap();
    assert_eq!(heap.get_attr(module, "through_dict").unwrap(), None);
}

#[test]
fn pep562_calls_native_function_without_a_heap_borrow_and_globals_stay_raw() {
    let mut heap = Heap::new();
    let module = heap.module("lazy").unwrap();
    let _module = heap.root(Value::Object(module)).unwrap();
    attach_getter(&heap, module);
    let attribute_error = heap.builtin_type(BuiltinType::AttributeError).unwrap();
    let subclass = heap
        .type_object(TypeMetadata {
            name: "LazyMissing".into(),
            module: "pkg".into(),
            bases: vec![attribute_error],
        })
        .unwrap();
    heap.set_attr(module, "attribute_error_class", Value::Object(subclass))
        .unwrap();
    assert_eq!(heap.get_attr(module, "computed").unwrap(), None);
    assert!(matches!(
        heap.load_global(module, "unknown_global"),
        Err(RuntimeError::NameError(_))
    ));
    assert_eq!(
        heap.get_attribute(Value::Object(module), "computed")
            .unwrap()
            .get()
            .unwrap(),
        Value::from(42i64)
    );
    assert_eq!(
        heap.get_attribute(Value::Object(module), "computed")
            .unwrap()
            .get()
            .unwrap(),
        Value::from(42i64)
    );
    let calls = heap
        .get_attr(module, "calls")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(
        heap.list_items(calls).unwrap(),
        vec![Value::from("computed")]
    );
    let dictionary = heap.module_dict(module).unwrap();
    assert_eq!(
        heap.dict_get(dictionary, &Value::from("computed")).unwrap(),
        Some(Value::from(42i64))
    );
    heap.set_attr(module, "__getattr__", Value::None).unwrap();
    assert!(matches!(
        heap.get_attribute(Value::Object(module), "missing"),
        Err(RuntimeError::TypeError(_))
    ));
}

#[test]
fn from_import_uses_lazy_exports_then_child_and_only_swallows_typed_attribute_errors() {
    let mut heap = Heap::new();
    heap.register_namespace(ModuleSpec::namespace("pkg", vec![]))
        .unwrap();
    heap.register_module(
        ModuleSpec::source("pkg.child", "pkg/child.py", "pkg"),
        no_op,
    )
    .unwrap();
    let module = heap
        .import_module("pkg")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    attach_getter(&heap, module);
    let attribute_error = heap.builtin_type(BuiltinType::AttributeError).unwrap();
    let subclass = heap
        .type_object(TypeMetadata {
            name: "PackageLazyMissing".into(),
            module: "pkg".into(),
            bases: vec![attribute_error],
        })
        .unwrap();
    heap.set_attr(module, "attribute_error_class", Value::Object(subclass))
        .unwrap();
    assert_eq!(
        heap.import_from("pkg", "computed").unwrap().get().unwrap(),
        Value::from(42i64)
    );
    let child = heap.import_from("pkg", "child").unwrap().get().unwrap();
    assert_eq!(heap.get_attr(module, "child").unwrap(), Some(child));
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
    let error = heap
        .builtin_exception(
            BuiltinType::ValueError,
            vec![Value::from("lazy export failure")],
            None,
        )
        .unwrap();
    heap.set_attr(module, "error", Value::Object(error))
        .unwrap();
    assert!(
        matches!(heap.import_from("pkg","problem"),Err(RuntimeError::Raised(actual)) if actual==error)
    );
    assert_eq!(heap.collect().unwrap().pending_errors, 1);
    heap.clear_exception(error).unwrap();
    let RuntimeError::Raised(error) = heap
        .import_from_unavailable(Value::Object(module), "absent", "native adapter pending")
        .err()
        .unwrap()
    else {
        panic!("typed ImportError required")
    };
    let info = heap.exception_info(error).unwrap();
    assert_eq!(
        info.class,
        Some(heap.builtin_type(BuiltinType::ImportError).unwrap())
    );
    assert_eq!(info.arguments, vec![Value::from("native adapter pending")]);
    assert_eq!(
        heap.get_attr(error, "name").unwrap(),
        Some(Value::from("pkg"))
    );
    assert_eq!(heap.get_attr(error, "path").unwrap(), Some(Value::None));
    heap.clear_exception(error).unwrap();
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
}

#[test]
fn builtin_module_is_the_canonical_mapping_and_mutations_preserve_function_type_identity() {
    let mut heap = Heap::new();
    let canonical = heap.builtins().unwrap();
    let builtin = heap.ensure_builtins_module().unwrap();
    let handle = builtin.get().unwrap().object().unwrap();
    assert_eq!(heap.module_dict(handle).unwrap(), canonical);
    assert_eq!(
        heap.get_attribute(builtin.get().unwrap(), "__dict__")
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(canonical)
    );
    let globals = heap.module("globals").unwrap();
    let _globals = heap.root(Value::Object(globals)).unwrap();
    for name in ["print", "len", "int", "str", "AttributeError"] {
        assert_eq!(
            heap.get_attribute(builtin.get().unwrap(), name)
                .unwrap()
                .get()
                .unwrap(),
            heap.load_global(globals, name).unwrap()
        );
    }
    heap.set_attribute(builtin.get().unwrap(), "custom", Value::from(12i64))
        .unwrap();
    assert_eq!(
        heap.dict_get(canonical, &Value::from("custom")).unwrap(),
        Some(Value::from(12i64))
    );
    assert_eq!(
        heap.load_global(globals, "custom").unwrap(),
        Value::from(12i64)
    );
    heap.dict_set(canonical, Value::from("via_mapping"), Value::from(13i64))
        .unwrap();
    assert_eq!(
        heap.get_attribute(builtin.get().unwrap(), "via_mapping")
            .unwrap()
            .get()
            .unwrap(),
        Value::from(13i64)
    );
    heap.collect().unwrap();
    assert_eq!(
        heap.ensure_builtins_module().unwrap().get().unwrap(),
        Value::Object(handle)
    );
    assert!(matches!(
        heap.register_module(ModuleSpec::source("builtins", "builtins.py", ""), no_op),
        Err(RuntimeError::ValueError(_))
    ));
}

#[test]
fn lazy_all_uses_native_iteration_and_namespace_nonstring_keys_keep_partial_binding() {
    let mut heap = Heap::new();
    let module = heap.module("lazy").unwrap();
    let _module = heap.root(Value::Object(module)).unwrap();
    attach_getter(&heap, module);
    let globals = heap.module("globals").unwrap();
    let _globals = heap.root(Value::Object(globals)).unwrap();
    heap.import_star_value(Value::Object(module), globals)
        .unwrap();
    assert_eq!(
        heap.get_attr(globals, "computed").unwrap(),
        Some(Value::from(42i64))
    );
    let plain = heap.module("plain").unwrap();
    let _plain = heap.root(Value::Object(plain)).unwrap();
    heap.set_attr(plain, "public", Value::from(7i64)).unwrap();
    let dictionary = heap.module_dict(plain).unwrap();
    heap.dict_set(dictionary, Value::from(3i64), Value::None)
        .unwrap();
    assert!(matches!(
        heap.import_star_value(Value::Object(plain), globals),
        Err(RuntimeError::TypeError(_))
    ));
    assert_eq!(
        heap.get_attr(globals, "public").unwrap(),
        Some(Value::from(7i64))
    );
}
