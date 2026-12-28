use pyrustc_web_compat_runtime::*;

fn no_op(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::None)
}
fn get(heap: &mut Heap, object: ObjectHandle, name: &str) -> Value {
    heap.get_attribute(Value::Object(object), name)
        .unwrap()
        .get()
        .unwrap()
}
fn spec(heap: &mut Heap, module: ObjectHandle) -> ObjectHandle {
    get(heap, module, "__spec__").object().unwrap()
}
fn args(values: impl IntoIterator<Item = Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}

#[test]
fn real_spec_properties_share_paths_and_carry_exact_build_provenance() {
    let mut heap = Heap::new();
    let hash = "1234567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef";
    heap.register_module_with_provenance(
        ModuleSpec::source("pkg", "sources/pkg/__init__.py", "pkg")
            .with_search_paths(vec!["sources/pkg".into()]),
        no_op,
        ModuleProvenance::source(hash, "pinned-inventory"),
    )
    .unwrap();
    heap.register_module(
        ModuleSpec::source("pkg.child", "sources/pkg/child.py", "pkg"),
        no_op,
    )
    .unwrap();
    let pkg = heap
        .import_module("pkg")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    let metadata = spec(&mut heap, pkg);
    assert_eq!(
        heap.type_metadata(heap.instance_class(metadata).unwrap())
            .unwrap()
            .name,
        "ModuleSpec"
    );
    assert_eq!(get(&mut heap, metadata, "parent"), Value::from("pkg"));
    assert_eq!(
        get(&mut heap, metadata, "origin"),
        Value::from("sources/pkg/__init__.py")
    );
    assert_eq!(get(&mut heap, metadata, "has_location"), Value::Bool(true));
    assert_eq!(get(&mut heap, metadata, "cached"), Value::None);
    assert_eq!(
        get(&mut heap, metadata, "_pyrustc_source_sha256"),
        Value::from(hash)
    );
    assert_eq!(
        get(&mut heap, metadata, "_pyrustc_source_origin"),
        Value::from("pinned-inventory")
    );
    let path = get(&mut heap, pkg, "__path__");
    assert_eq!(get(&mut heap, metadata, "submodule_search_locations"), path);
    heap.list_append(path.object().unwrap(), Value::from("extra"))
        .unwrap();
    let spec_path = get(&mut heap, metadata, "submodule_search_locations")
        .object()
        .unwrap();
    assert_eq!(
        heap.list_items(spec_path).unwrap(),
        vec![Value::from("sources/pkg"), Value::from("extra")]
    );
    heap.set_attr(pkg, "__path__", Value::None).unwrap();
    assert_eq!(get(&mut heap, metadata, "submodule_search_locations"), path);
    heap.set_attr(pkg, "__path__", path).unwrap();
    let child = heap
        .import_module("pkg.child")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    let child_spec = spec(&mut heap, child);
    assert_eq!(get(&mut heap, child_spec, "parent"), Value::from("pkg"));
    let loader = get(&mut heap, metadata, "loader");
    assert_eq!(get(&mut heap, pkg, "__loader__"), loader);
    let loader = loader.object().unwrap();
    let is_package = get(&mut heap, loader, "is_package").object().unwrap();
    assert_eq!(
        heap.call(is_package, args([Value::from("pkg")]))
            .unwrap()
            .get()
            .unwrap(),
        Value::Bool(true)
    );
    for name in ["get_source", "get_code"] {
        let method = get(&mut heap, loader, name).object().unwrap();
        assert_eq!(
            heap.call(method, args([Value::from("pkg")])).unwrap().get().unwrap(),
            Value::None,
        );
        assert!(matches!(
            heap.call(method, args([Value::from("other")])),
            Err(RuntimeError::ImportError(_))
        ));
    }
    heap.collect().unwrap();
    assert_eq!(
        get(&mut heap, metadata, "_initializing"),
        Value::Bool(false)
    );
    assert!(
        heap.register_module_with_provenance(
            ModuleSpec::source("bad", "bad.py", ""),
            no_op,
            ModuleProvenance::source("not-a-hash", "project")
        )
        .is_err()
    );
}

#[test]
fn standalone_spec_constructor_and_descriptors_follow_mutable_python_properties() {
    let mut heap = Heap::new();
    let class = heap.module_spec_class().unwrap();
    let mut arguments = args([Value::from("a.b"), Value::None]);
    arguments.keyword("is_package", Value::Bool(true));
    arguments.keyword("origin", Value::from("a/b.py"));
    let object = heap.call(class, arguments).unwrap();
    let handle = object.get().unwrap().object().unwrap();
    assert_eq!(get(&mut heap, handle, "parent"), Value::from("a.b"));
    assert_eq!(get(&mut heap, handle, "has_location"), Value::Bool(false));
    assert!(matches!(
        heap.get_attribute(object.get().unwrap(), "_initializing"),
        Err(RuntimeError::AttributeMissing { .. })
    ));
    heap.set_attribute(object.get().unwrap(), "name", Value::from("x.y"))
        .unwrap();
    heap.set_attribute(
        object.get().unwrap(),
        "submodule_search_locations",
        Value::None,
    )
    .unwrap();
    assert_eq!(get(&mut heap, handle, "parent"), Value::from("x"));
    heap.set_attribute(object.get().unwrap(), "has_location", Value::from("truthy"))
        .unwrap();
    assert_eq!(get(&mut heap, handle, "has_location"), Value::Bool(true));
    heap.set_attribute(object.get().unwrap(), "cached", Value::from("assigned"))
        .unwrap();
    assert_eq!(get(&mut heap, handle, "cached"), Value::from("assigned"));
    heap.set_attr(handle, "parent", Value::from("raw shadow"))
        .unwrap();
    assert_eq!(get(&mut heap, handle, "parent"), Value::from("x"));
    let error = heap
        .set_attribute(object.get().unwrap(), "parent", Value::from("bad"))
        .unwrap_err();
    assert!(
        heap.error_matches(&error, BuiltinType::AttributeError)
            .unwrap()
    );
    if let RuntimeError::Raised(exception) = error {
        heap.clear_exception(exception).unwrap();
    }
    heap.set_attribute(
        object.get().unwrap(),
        "_initializing",
        Value::from("user value"),
    )
    .unwrap();
    assert_eq!(
        get(&mut heap, handle, "_initializing"),
        Value::from("user value")
    );
}

fn phase(heap: &mut Heap, module: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = module.unwrap();
    let metadata = heap
        .get_attribute(Value::Object(module), "__spec__")?
        .get()?
        .object()
        .unwrap();
    assert_eq!(
        heap.get_attribute(Value::Object(metadata), "_initializing")?
            .get()?,
        Value::Bool(true)
    );
    let cache = heap.modules_dict()?;
    let first = heap.dict_get(cache, &Value::from("_attempted"))?.is_none();
    if first {
        heap.dict_set(cache, Value::from("_attempted"), Value::Bool(true))?;
        heap.dict_set(cache, Value::from("_old_spec"), Value::Object(metadata))?;
        heap.collect()?;
        return Err(RuntimeError::ValueError("fail first".into()));
    }
    let partial = heap.import_module("flaky")?;
    assert_eq!(partial.get()?, Value::Object(module));
    heap.set_attribute(
        Value::Object(metadata),
        "_initializing",
        Value::from("user mutation"),
    )?;
    Ok(Value::None)
}
#[test]
fn initialization_cell_survives_failed_module_collection_and_is_not_reused_by_retry() {
    let mut heap = Heap::new();
    heap.register_module(ModuleSpec::source("flaky", "flaky.py", ""), phase)
        .unwrap();
    assert!(matches!(
        heap.import_module("flaky"),
        Err(RuntimeError::ValueError(_))
    ));
    let cache = heap.modules_dict().unwrap();
    let old = heap
        .dict_get(cache, &Value::from("_old_spec"))
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(get(&mut heap, old, "_initializing"), Value::Bool(false));
    let module = heap.import_module("flaky").unwrap();
    let new = spec(&mut heap, module.get().unwrap().object().unwrap());
    assert_ne!(old, new);
    assert_eq!(get(&mut heap, new, "_initializing"), Value::Bool(false));
    heap.set_attribute(Value::Object(old), "_initializing", Value::Bool(true))
        .unwrap();
    assert_eq!(get(&mut heap, old, "_initializing"), Value::Bool(true));
    assert_eq!(get(&mut heap, new, "_initializing"), Value::Bool(false));
    heap.collect().unwrap();
    assert_eq!(get(&mut heap, old, "parent"), Value::from(""));
}

#[test]
fn namespace_and_builtin_metadata_is_truthful_and_main_spec_is_none() {
    let mut heap = Heap::new();
    heap.register_namespace(ModuleSpec::namespace("space", vec!["portion".into()]))
        .unwrap();
    heap.register_module(ModuleSpec::source("__main__", "entry.py", ""), no_op)
        .unwrap();
    for name in ["sys", "builtins", "space"] {
        let module = heap
            .import_module(name)
            .unwrap()
            .get()
            .unwrap()
            .object()
            .unwrap();
        let metadata = spec(&mut heap, module);
        assert_eq!(get(&mut heap, metadata, "name"), Value::from(name));
        assert_eq!(
            get(&mut heap, metadata, "origin"),
            if name == "space" {
                Value::None
            } else {
                Value::from("built-in")
            }
        );
        assert_eq!(get(&mut heap, metadata, "has_location"), Value::Bool(false));
    }
    let main = heap
        .import_module("__main__")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(get(&mut heap, main, "__spec__"), Value::None);
    assert_eq!(get(&mut heap, main, "__package__"), Value::None);
}
