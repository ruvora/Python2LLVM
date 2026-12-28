use pyrustc_web_compat_runtime::*;

#[test]
fn numeric_dynamic_module_names_keep_cache_parent_bindings_and_importlib_dispatch() {
    let mut heap=Heap::new();
    heap.register_module(ModuleSpec::source("pkg","pkg/__init__.py","").with_search_paths(vec!["pkg".into()]),no_op).unwrap();
    heap.register_module(source("pkg.0001_initial"),no_op).unwrap();
    let importlib=heap.ensure_importlib_module().unwrap();
    let function=heap.get_attribute(importlib.get().unwrap(),"import_module").unwrap();
    let first=heap.call_value(function.get().unwrap(),CallArgs{arguments:vec![Argument::Positional(Value::from("pkg.0001_initial"))]}).unwrap();
    let direct=heap.import_module("pkg.0001_initial").unwrap();
    assert_eq!(first.get().unwrap(),direct.get().unwrap());
    let parent=heap.import_module("pkg").unwrap();
    assert_eq!(heap.get_attribute(parent.get().unwrap(),"0001_initial").unwrap().get().unwrap(),first.get().unwrap());
    assert_eq!(heap.get_attribute(first.get().unwrap(),"__name__").unwrap().get().unwrap(),Value::from("pkg.0001_initial"));
    for name in ["pkg.0001/escape","pkg.0001\\escape","pkg..0001","../escape","C:drive",""] {
        assert!(matches!(heap.register_module(source(name),no_op),Err(RuntimeError::ValueError(_))),"{name}");
    }
}

fn source(name: &str) -> ModuleSpec {
    ModuleSpec::source(
        name,
        &format!("{name}.py"),
        name.rsplit_once('.')
            .map(|(parent, _)| parent)
            .unwrap_or(""),
    )
}
fn no_op(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::None)
}
fn from_error(heap: &Heap, error: RuntimeError) -> String {
    let RuntimeError::Raised(exception) = error else {
        panic!("from-import requires an actual typed ImportError")
    };
    let info = heap.exception_info(exception).unwrap();
    assert_eq!(
        info.class,
        Some(heap.builtin_type(BuiltinType::ImportError).unwrap())
    );
    let Value::Unicode(message) = &info.arguments[0] else {
        panic!()
    };
    let message = message.to_string();
    heap.clear_exception(exception).unwrap();
    message
}
fn missing(heap: &Heap, error: RuntimeError, name: &str) -> String {
    assert!(
        heap.error_matches(&error, BuiltinType::ModuleNotFoundError)
            .unwrap()
    );
    let RuntimeError::Raised(exception) = error else {
        panic!("import failure must carry a real exception payload");
    };
    assert_eq!(
        heap.get_attr(exception, "name").unwrap(),
        Some(Value::from(name))
    );
    assert_eq!(heap.get_attr(exception, "path").unwrap(), Some(Value::None));
    let info = heap.exception_info(exception).unwrap();
    let Value::Unicode(message) = &info.arguments[0] else {
        panic!("missing message");
    };
    let message = message.to_string();
    heap.clear_exception(exception).unwrap();
    message
}
fn cache_value(heap: &Heap, name: &str) -> RuntimeResult<Option<Value>> {
    heap.dict_get(heap.modules_dict()?, &Value::from(name))
}
fn record(heap: &Heap, message: &str) -> RuntimeResult<()> {
    let trace = cache_value(heap, "_trace")?.unwrap().object().unwrap();
    heap.list_append(trace, Value::from(message))
}
fn trace(heap: &Heap) -> Vec<Value> {
    heap.list_items(
        cache_value(heap, "_trace")
            .unwrap()
            .unwrap()
            .object()
            .unwrap(),
    )
    .unwrap()
}
fn setup() -> Heap {
    let heap = Heap::new();
    let list = heap.list(vec![]).unwrap();
    heap.dict_set(
        heap.modules_dict().unwrap(),
        Value::from("_trace"),
        Value::Object(list),
    )
    .unwrap();
    heap
}
fn count(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    record(heap, "once")?;
    heap.set_attr(env.unwrap(), "answer", Value::from(42i64))?;
    heap.collect()?;
    Ok(Value::None)
}

#[test]
fn registration_is_lazy_cache_is_traced_and_initialization_runs_once() {
    let mut heap = setup();
    heap.register_module(source("once"), count).unwrap();
    assert!(cache_value(&heap, "once").unwrap().is_none());
    assert!(trace(&heap).is_empty());
    let first = heap.import_module("once").unwrap();
    let handle = first.get().unwrap().object().unwrap();
    assert_eq!(
        heap.get_attr(handle, "answer").unwrap(),
        Some(Value::from(42i64))
    );
    assert_eq!(
        heap.module_initialization(handle).unwrap(),
        ModuleInitialization::Initialized
    );
    assert_eq!(heap.module_spec(handle).unwrap(), Some(source("once")));
    drop(first);
    heap.collect().unwrap();
    assert_eq!(
        heap.import_module("once").unwrap().get().unwrap(),
        Value::Object(handle)
    );
    assert_eq!(trace(&heap), vec![Value::from("once")]);
}

fn init_a(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = env.unwrap();
    record(heap, "a")?;
    heap.set_attr(module, "marker", Value::from(7i64))?;
    let b = heap.import_module("b")?;
    heap.set_attr(module, "b", b.get()?)?;
    Ok(Value::None)
}
fn init_b(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    record(heap, "b")?;
    let a = heap.import_module("a")?;
    let a = a.get()?.object().unwrap();
    assert_eq!(
        heap.module_initialization(a)?,
        ModuleInitialization::Initializing
    );
    assert_eq!(heap.get_attr(a, "marker")?, Some(Value::from(7i64)));
    heap.set_attr(env.unwrap(), "a", Value::Object(a))?;
    heap.collect()?;
    Ok(Value::None)
}
#[test]
fn circular_import_reuses_the_actual_partially_initialized_object() {
    let mut heap = setup();
    heap.register_module(source("a"), init_a).unwrap();
    heap.register_module(source("b"), init_b).unwrap();
    let a = heap
        .import_module("a")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    let b = heap.get_attr(a, "b").unwrap().unwrap().object().unwrap();
    assert_eq!(heap.get_attr(b, "a").unwrap(), Some(Value::Object(a)));
    assert_eq!(trace(&heap), vec![Value::from("a"), Value::from("b")]);
}

fn fail_once(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = env.unwrap();
    if cache_value(heap, "_attempted")?.is_none() {
        heap.dict_set(
            heap.modules_dict()?,
            Value::from("_attempted"),
            Value::Bool(true),
        )?;
        heap.dict_set(
            heap.modules_dict()?,
            Value::from("_old"),
            Value::Object(module),
        )?;
        heap.set_attr(module, "partial", Value::from(1i64))?;
        heap.import_module("dependency")?;
        return Err(RuntimeError::ValueError("first attempt".into()));
    }
    heap.set_attr(module, "complete", Value::Bool(true))?;
    Ok(Value::None)
}
#[test]
fn failed_entry_only_is_removed_retry_allocates_new_generation_and_old_refs_stay_valid() {
    let mut heap = setup();
    heap.register_module(source("dependency"), count).unwrap();
    heap.register_module(source("flaky"), fail_once).unwrap();
    assert!(matches!(
        heap.import_module("flaky"),
        Err(RuntimeError::ValueError(_))
    ));
    assert!(cache_value(&heap, "flaky").unwrap().is_none());
    assert!(cache_value(&heap, "dependency").unwrap().is_some());
    let old = cache_value(&heap, "_old")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.module_initialization(old).unwrap(),
        ModuleInitialization::Failed
    );
    assert_eq!(
        heap.get_attr(old, "partial").unwrap(),
        Some(Value::from(1i64))
    );
    let new = heap
        .import_module("flaky")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    assert_ne!(old, new);
    assert_eq!(heap.get_attr(new, "partial").unwrap(), None);
    assert_eq!(
        heap.get_attr(new, "complete").unwrap(),
        Some(Value::Bool(true))
    );
    assert_eq!(trace(&heap), vec![Value::from("once")]);
}

fn replace_none(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    heap.dict_set(
        heap.modules_dict()?,
        Value::from(heap.module_name(env.unwrap())?),
        Value::None,
    )?;
    Ok(Value::None)
}
fn replace_int(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    heap.dict_set(
        heap.modules_dict()?,
        Value::from(heap.module_name(env.unwrap())?),
        Value::from(42i64),
    )?;
    Ok(Value::None)
}
fn delete_self(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    heap.dict_remove(
        heap.modules_dict()?,
        &Value::from(heap.module_name(env.unwrap())?),
    )?;
    Ok(Value::None)
}
#[test]
fn mutable_cache_none_overrides_replacements_and_self_deletion_match_cpython() {
    let mut heap = Heap::new();
    heap.dict_set(
        heap.modules_dict().unwrap(),
        Value::from("blocked"),
        Value::None,
    )
    .unwrap();
    let error = heap.import_module("blocked").err().unwrap();
    assert!(missing(&heap, error, "blocked").contains("None in sys.modules"));
    heap.dict_set(
        heap.modules_dict().unwrap(),
        Value::from("custom"),
        Value::from(99i64),
    )
    .unwrap();
    assert_eq!(
        heap.import_module("custom").unwrap().get().unwrap(),
        Value::from(99i64)
    );
    heap.dict_set(
        heap.modules_dict().unwrap(),
        Value::from("not-an-identifier"),
        Value::from(77i64),
    )
    .unwrap();
    assert_eq!(
        heap.import_module("not-an-identifier")
            .unwrap()
            .get()
            .unwrap(),
        Value::from(77i64)
    );
    let error = heap.import_module("custom.child").err().unwrap();
    assert!(missing(&heap, error, "custom.child").contains("not a package"));
    let failure = heap.import_from("custom", "child").err().unwrap();
    assert!(from_error(&heap, failure).contains("unknown module name"));
    heap.register_module(source("replace_none"), replace_none)
        .unwrap();
    assert_eq!(
        heap.import_module("replace_none").unwrap().get().unwrap(),
        Value::None
    );
    let error = heap.import_module("replace_none").err().unwrap();
    assert!(missing(&heap, error, "replace_none").contains("None in sys.modules"));
    heap.register_module(source("replace_int"), replace_int)
        .unwrap();
    for _ in 0..2 {
        assert_eq!(
            heap.import_module("replace_int").unwrap().get().unwrap(),
            Value::from(42i64)
        );
    }
    heap.register_module(source("delete_self"), delete_self)
        .unwrap();
    assert!(matches!(
        heap.import_module("delete_self"),
        Err(RuntimeError::KeyError(_))
    ));
}

fn init_child(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    heap.set_attr(env.unwrap(), "value", Value::from(3i64))?;
    Ok(Value::None)
}
#[test]
fn packages_namespace_metadata_dotted_binding_and_from_attribute_precedence() {
    let mut heap = Heap::new();
    heap.register_namespace(ModuleSpec::namespace(
        "pkg",
        vec!["one/pkg".into(), "two/pkg".into()],
    ))
    .unwrap();
    heap.register_module(source("pkg.child"), init_child)
        .unwrap();
    let child = heap.import_module("pkg.child").unwrap().get().unwrap();
    let parent = heap
        .import_name("pkg.child")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(heap.get_attr(parent, "child").unwrap(), Some(child.clone()));
    let paths = heap
        .get_attr(parent, "__path__")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(
        heap.list_items(paths).unwrap(),
        vec![Value::from("one/pkg"), Value::from("two/pkg")]
    );
    heap.set_attr(parent, "child", Value::from(41i64)).unwrap();
    assert_eq!(
        heap.import_alias("pkg.child").unwrap().get().unwrap(),
        Value::from(41i64)
    );
    assert_eq!(
        heap.import_module("pkg.child").unwrap().get().unwrap(),
        child
    );
    assert_eq!(
        heap.import_from("pkg", "child").unwrap().get().unwrap(),
        Value::from(41i64)
    );
    assert_eq!(
        heap.import_from_unavailable(Value::Object(parent), "child", "native adapter pending")
            .unwrap()
            .get()
            .unwrap(),
        Value::from(41i64)
    );
    let failure = heap
        .import_from_unavailable(Value::Object(parent), "missing", "native adapter pending")
        .err()
        .unwrap();
    assert_eq!(from_error(&heap, failure), "native adapter pending");
}

fn child_missing_dependency(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    heap.import_module("missing_dependency")?;
    Ok(Value::None)
}
#[test]
fn from_child_dependency_errors_are_not_rewritten_as_missing_attributes() {
    let mut heap = Heap::new();
    heap.register_namespace(ModuleSpec::namespace("pkg", vec![]))
        .unwrap();
    heap.register_module(source("pkg.child"), child_missing_dependency)
        .unwrap();
    let error = heap.import_from("pkg", "child").err().unwrap();
    assert_eq!(
        missing(&heap, error, "missing_dependency"),
        "No module named 'missing_dependency'"
    );
    let failure = heap.import_from("pkg", "absent").err().unwrap();
    assert!(from_error(&heap, failure).contains("cannot import name 'absent'"));
}

#[test]
fn entry_metadata_is_distinct_from_named_module_and_duplicate_registration_is_rejected() {
    let mut heap = Heap::new();
    heap.register_module(source("__main__"), no_op).unwrap();
    let main = heap
        .import_module("__main__")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(
        heap.get_attr(main, "__package__").unwrap(),
        Some(Value::None)
    );
    assert_eq!(heap.get_attr(main, "__spec__").unwrap(), Some(Value::None));
    heap.register_module(source("named"), no_op).unwrap();
    let named = heap
        .import_module("named")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(
        heap.get_attr(named, "__package__").unwrap(),
        Some(Value::from(""))
    );
    assert!(matches!(
        heap.register_module(source("named"), count),
        Err(RuntimeError::ValueError(_))
    ));
}

fn raise_initializer(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let error = heap.exception("ValueError", "module initialization", None)?;
    Err(RuntimeError::Raised(error))
}
#[test]
fn raised_exception_is_rooted_after_failed_initializer_frame_is_removed() {
    let mut heap = Heap::new();
    heap.register_module(source("raised"), raise_initializer)
        .unwrap();
    let Err(RuntimeError::Raised(error)) = heap.import_module("raised") else {
        panic!()
    };
    heap.collect().unwrap();
    assert_eq!(
        heap.exception_info(error).unwrap().message,
        "module initialization"
    );
    assert!(cache_value(&heap, "raised").unwrap().is_none());
    heap.clear_exception(error).unwrap();
    heap.collect().unwrap();
    assert!(matches!(
        heap.exception_info(error),
        Err(RuntimeError::StaleHandle(_))
    ));
}

#[test]
fn star_import_honors_all_and_preserves_prior_bindings_when_a_later_item_is_invalid() {
    let mut heap = Heap::new();
    heap.register_module(source("exports"), no_op).unwrap();
    let module = heap
        .import_module("exports")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    heap.set_attr(module, "public", Value::from(1i64)).unwrap();
    heap.set_attr(module, "_private", Value::from(2i64))
        .unwrap();
    let globals = heap.module("target").unwrap();
    let _globals = heap.root(Value::Object(globals)).unwrap();
    heap.import_star_value(Value::Object(module), globals)
        .unwrap();
    assert_eq!(
        heap.get_attr(globals, "public").unwrap(),
        Some(Value::from(1i64))
    );
    assert_eq!(heap.get_attr(globals, "_private").unwrap(), None);
    let all = heap
        .list(vec![Value::from("_private"), Value::from(3i64)])
        .unwrap();
    heap.set_attr(module, "__all__", Value::Object(all))
        .unwrap();
    assert!(matches!(
        heap.import_star_value(Value::Object(module), globals),
        Err(RuntimeError::TypeError(_))
    ));
    assert_eq!(
        heap.get_attr(globals, "_private").unwrap(),
        Some(Value::from(2i64))
    );
}

fn panic_initializer(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    panic!("initializer panic fixture")
}
#[test]
fn rust_unwind_cleans_only_the_current_cache_entry() {
    let mut heap = Heap::new();
    heap.register_module(source("panics"), panic_initializer)
        .unwrap();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| heap.import_module("panics")))
            .is_err()
    );
    assert!(cache_value(&heap, "panics").unwrap().is_none());
    heap.collect().unwrap();
}

#[test]
fn pending_provider_errors_allocate_no_modules_and_cache_or_real_providers_can_override_them() {
    let mut heap = Heap::new();
    let cache = heap.modules_dict().unwrap();
    heap.register_import_failure(
        "missing",
        ImportFailureKind::Missing,
        "No module named 'missing'",
    )
    .unwrap();
    heap.register_import_failure(
        "native_binary",
        ImportFailureKind::ImportError,
        "native binary adapter pending at input.py:3:1",
    )
    .unwrap();
    heap.builtin_type(BuiltinType::ModuleNotFoundError).unwrap();
    let before = heap.collect().unwrap().retained;
    let error = heap.import_module("missing").err().unwrap();
    assert_eq!(
        missing(&heap, error, "missing"),
        "No module named 'missing'"
    );
    assert!(
        matches!(heap.import_module("native_binary"),Err(RuntimeError::ImportError(message)) if message.contains("adapter pending"))
    );
    assert_eq!(heap.collect().unwrap().retained, before);
    assert!(
        heap.dict_get(cache, &Value::from("missing"))
            .unwrap()
            .is_none()
    );
    heap.dict_set(cache, Value::from("missing"), Value::from(42i64))
        .unwrap();
    assert_eq!(
        heap.import_module("missing").unwrap().get().unwrap(),
        Value::from(42i64)
    );
    heap.register_module(source("native_binary"), no_op)
        .unwrap();
    let actual = heap.import_module("native_binary").unwrap().get().unwrap();
    heap.register_import_failure(
        "native_binary",
        ImportFailureKind::Missing,
        "must not replace a real provider",
    )
    .unwrap();
    assert_eq!(
        heap.import_module("native_binary").unwrap().get().unwrap(),
        actual
    );
}

#[test]
fn fromlist_ignores_pending_absent_children_but_preserves_cache_none_and_dependency_failures() {
    let mut heap = Heap::new();
    heap.register_namespace(ModuleSpec::namespace("pkg", vec![]))
        .unwrap();
    heap.register_import_failure(
        "pkg.absent",
        ImportFailureKind::Missing,
        "input.py:2:1: absent",
    )
    .unwrap();
    let fromlist = Value::Object(heap.tuple(vec![Value::from("absent")]).unwrap());
    let loaded = heap
        .import_statement("pkg", Value::None, Value::None, fromlist.clone(), 0)
        .unwrap();
    assert_eq!(
        loaded.get().unwrap(),
        heap.import_module("pkg").unwrap().get().unwrap()
    );
    let failure = heap
        .import_from_value(loaded.get().unwrap(), "absent")
        .err()
        .unwrap();
    assert!(from_error(&heap, failure).contains("cannot import name 'absent'"));
    let cache = heap.modules_dict().unwrap();
    heap.dict_set(cache, Value::from("pkg.absent"), Value::None)
        .unwrap();
    let error = heap
        .import_statement("pkg", Value::None, Value::None, fromlist, 0)
        .err()
        .unwrap();
    assert!(missing(&heap, error, "pkg.absent").contains("None in sys.modules"));
}
