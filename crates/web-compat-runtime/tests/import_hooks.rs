use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};

const PKG: &str = "native_hook_fixture_pkg";
fn function(heap: &Heap, code: NativeCode, environment: Option<ObjectHandle>) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment,
        metadata: FunctionMetadata {
            signature: Signature {
                varargs: Some("args".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })
    .unwrap()
}
fn initializer(
    heap: &mut Heap,
    module: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = module.unwrap();
    let Value::Unicode(name) = heap.get_attr(module, "__name__")?.unwrap() else {
        panic!()
    };
    if name.as_ref() == format!("{PKG}.broken") {
        return heap
            .import_module("missing_native_dependency")
            .and_then(|value| value.get());
    }
    heap.set_attr(module, "value", Value::from(42i64))?;
    if name.as_ref() == PKG {
        let all = heap.list(vec![Value::from("child"), Value::from("missing")])?;
        heap.set_attr(module, "__all__", Value::Object(all))?;
        heap.set_attr(module, "existing", Value::from(7i64))?;
    }
    Ok(Value::None)
}
fn setup() -> Heap {
    let heap = Heap::new();
    for (name, package, is_package) in [
        (PKG, PKG, true),
        (&format!("{PKG}.child"), PKG, false),
        (&format!("{PKG}.sub"), &format!("{PKG}.sub"), true),
        (&format!("{PKG}.sub.leaf"), &format!("{PKG}.sub"), false),
        (&format!("{PKG}.broken"), PKG, false),
        ("native_hook_fixture_plain", "", false),
    ] {
        let mut spec = ModuleSpec::source(name, &format!("{name}.py"), package);
        if is_package {
            spec = spec.with_search_paths(vec![name.into()]);
        }
        heap.register_module(spec, initializer).unwrap();
    }
    heap
}
fn tuple(heap: &Heap, values: &[&str]) -> Value {
    Value::Object(
        heap.tuple(values.iter().map(|value| Value::from(*value)).collect())
            .unwrap(),
    )
}
fn globals(heap: &Heap, package: Option<&str>) -> Value {
    let dict = heap.dict().unwrap();
    heap.dict_set(
        dict,
        Value::from("__name__"),
        Value::from(format!("{PKG}.caller")),
    )
    .unwrap();
    if let Some(package) = package {
        heap.dict_set(dict, Value::from("__package__"), Value::from(package))
            .unwrap();
    }
    Value::Object(dict)
}
fn call_import(
    heap: &mut Heap,
    name: &str,
    globals: Value,
    fromlist: Value,
    level: i64,
    keywords: bool,
) -> RuntimeResult<RootGuard> {
    let function = heap.lookup_builtin("__import__")?.unwrap();
    let mut arguments = CallArgs::default();
    for (key, value) in [
        ("name", Value::from(name)),
        ("globals", globals),
        ("locals", Value::None),
        ("fromlist", fromlist),
        ("level", Value::from(level)),
    ] {
        if keywords {
            arguments.keyword(key, value);
        } else {
            arguments.positional(value);
        }
    }
    heap.call(function.get()?.object().unwrap(), arguments)
}
fn module_name(heap: &Heap, result: RuntimeResult<RootGuard>) -> Json {
    match result {
        Ok(value) => match value.get().unwrap() {
            Value::Object(module) => match heap.get_attr(module, "__name__").unwrap().unwrap() {
                Value::Unicode(name) => json!({"module":name.to_string()}),
                _ => panic!(),
            },
            Value::Int(value) => json!({"value":value.to_string()}),
            _ => panic!(),
        },
        Err(RuntimeError::ImportError(_)) => json!({"error":"ImportError"}),
        Err(RuntimeError::Raised(exception))
            if heap
                .exception_matches(
                    exception,
                    heap.builtin_type(BuiltinType::ModuleNotFoundError).unwrap(),
                )
                .unwrap() =>
        {
            let info = heap.exception_info(exception).unwrap();
            let Value::Unicode(message) = &info.arguments[0] else {
                panic!("missing import error message");
            };
            let name = heap.get_attr(exception, "name").unwrap().unwrap();
            assert!(matches!(name, Value::Unicode(_)));
            assert_eq!(heap.get_attr(exception, "path").unwrap(), Some(Value::None));
            let result = json!({"error":"ModuleNotFoundError","dependency":message.contains("missing_native_dependency")});
            heap.clear_exception(exception).unwrap();
            result
        }
        Err(RuntimeError::ValueError(_)) => json!({"error":"ValueError"}),
        Err(RuntimeError::TypeError(_)) => json!({"error":"TypeError"}),
        Err(RuntimeError::KeyError(_)) => json!({"error":"KeyError"}),
        Err(RuntimeError::OverflowError(_)) => json!({"error":"OverflowError"}),
        Err(error) => panic!("unexpected {error:?}"),
    }
}
fn default_case(mode: &str) -> Json {
    let mut heap = setup();
    let mut name = PKG.to_owned();
    let mut from = Value::None;
    let mut level = 0;
    let mut g = globals(&heap, Some(PKG));
    match mode {
        "absolute_dotted" => name = format!("{PKG}.child"),
        "absolute_from" => {
            name = format!("{PKG}.child");
            from = tuple(&heap, &["value"]);
        }
        "from_child" => from = tuple(&heap, &["child"]),
        "missing_child" => from = tuple(&heap, &["missing"]),
        "broken_child" => from = tuple(&heap, &["broken"]),
        "star" => from = tuple(&heap, &["*"]),
        "relative" => {
            name = "child".into();
            level = 1;
        }
        "relative_empty" => {
            name = "".into();
            from = tuple(&heap, &["child"]);
            level = 1;
        }
        "relative_up" => {
            name = "child".into();
            g = globals(&heap, Some(&format!("{PKG}.sub")));
            level = 2;
        }
        "fallback_name" => {
            name = "child".into();
            g = globals(&heap, None);
            level = 1;
        }
        "fallback_path" => {
            name = "child".into();
            g = globals(&heap, None);
            let dict = g.object().unwrap();
            heap.dict_set(dict, Value::from("__name__"), Value::from(PKG))
                .unwrap();
            heap.dict_set(dict, Value::from("__path__"), Value::None)
                .unwrap();
            level = 1;
        }
        "spec_parent" => {
            name = "child".into();
            g = globals(&heap, None);
            let spec = heap.module("spec").unwrap();
            heap.set_attr(spec, "parent", Value::from(PKG)).unwrap();
            heap.dict_set(
                g.object().unwrap(),
                Value::from("__spec__"),
                Value::Object(spec),
            )
            .unwrap();
            level = 1;
        }
        "invalid_from_package" => {
            from = Value::Object(heap.tuple(vec![Value::from(1i64)]).unwrap())
        }
        "invalid_from_plain" => {
            name = "native_hook_fixture_plain".into();
            from = Value::Object(heap.tuple(vec![Value::from(1i64)]).unwrap());
        }
        "empty_absolute" => name = "".into(),
        "negative_level" => level = -1,
        "relative_no_parent" => {
            g = globals(&heap, Some(""));
            level = 1;
        }
        "relative_beyond" => level = 2,
        "relative_no_globals" => {
            g = Value::None;
            level = 1;
        }
        "relative_omitted_globals" => {
            name = "child".into();
            level = 1;
        }
        "relative_missing_name" => {
            g = Value::Object(heap.dict().unwrap());
            level = 1;
        }
        "keyword_import" => {
            name = "child".into();
            level = 1;
            from = tuple(&heap, &["value"]);
        }
        "none_cache_child" => {
            let cache = heap.modules_dict().unwrap();
            heap.dict_set(cache, Value::from(format!("{PKG}.child")), Value::None)
                .unwrap();
            from = tuple(&heap, &["child"]);
        }
        "primitive_cache" => {
            name = format!("{PKG}.child");
            let cache = heap.modules_dict().unwrap();
            heap.dict_set(cache, Value::from(name.clone()), Value::from(17i64))
                .unwrap();
            from = tuple(&heap, &["value"]);
        }
        _ => panic!("unknown case"),
    }
    let result = if mode == "relative_omitted_globals" {
        let import = heap.lookup_builtin("__import__").unwrap().unwrap();
        let mut args = CallArgs::default();
        args.positional(Value::from(name.as_str()));
        args.keyword("level", Value::from(level));
        heap.call(import.get().unwrap().object().unwrap(), args)
    } else {
        call_import(&mut heap, &name, g, from, level, mode == "keyword_import")
    };
    let result = module_name(&heap, result);
    if mode == "star" || mode == "from_child" || mode == "missing_child" {
        let cache = heap.modules_dict().unwrap();
        json!({"result":result,"child_loaded":heap.dict_get(cache,&Value::from(format!("{PKG}.child"))).unwrap().is_some(),"missing_loaded":heap.dict_get(cache,&Value::from(format!("{PKG}.missing"))).unwrap().is_some()})
    } else {
        result
    }
}

fn hook(heap: &mut Heap, env: Option<ObjectHandle>, arguments: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    assert_eq!(arguments.varargs.len(), 5);
    let a = &arguments.varargs;
    let expected_globals = heap.get_attr(env, "globals")?.unwrap();
    let expected_locals = heap.get_attr(env, "locals")?.unwrap();
    let expected_from = heap.get_attr(env, "fromlist")?.unwrap();
    heap.collect()?;
    let record = heap.tuple(vec![
        heap.get_attr(env, "label")?.unwrap(),
        a[0].clone(),
        Value::Bool(a[1] == expected_globals),
        Value::Bool(a[2] == expected_locals),
        Value::Bool(a[3] == expected_from),
        a[4].clone(),
    ])?;
    let log = heap.get_attr(env, "log")?.unwrap().object().unwrap();
    heap.list_append(log, Value::Object(record))?;
    Ok(Value::from(17i64))
}
fn caller(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    heap.import_statement(
        "original.child",
        heap.get_attr(env, "actual_globals")?.unwrap(),
        heap.get_attr(env, "actual_locals")?.unwrap(),
        heap.get_attr(env, "actual_from")?.unwrap(),
        2,
    )?
    .get()
}
fn hook_case() -> Json {
    let mut heap = Heap::new();
    let globals = heap.module("caller").unwrap();
    let dictionary = heap.dict().unwrap();
    let locals = Value::None;
    let from = tuple(&heap, &["member"]);
    let log = heap.list(vec![]).unwrap();
    let logroot = heap.root(Value::Object(log)).unwrap();
    heap.set_attr(globals, "actual_globals", Value::Object(dictionary))
        .unwrap();
    heap.set_attr(globals, "actual_locals", locals.clone())
        .unwrap();
    heap.set_attr(globals, "actual_from", from.clone()).unwrap();
    heap.set_attr(globals, "__import__", Value::None).unwrap();
    let make_hook = |label: &str| {
        let env = heap.module(label).unwrap();
        for (name, value) in [
            ("label", Value::from(label)),
            ("globals", Value::Object(dictionary)),
            ("locals", locals.clone()),
            ("fromlist", from.clone()),
            ("log", Value::Object(log)),
        ] {
            heap.set_attr(env, name, value).unwrap();
        }
        function(&heap, hook, Some(env))
    };
    let one = make_hook("old");
    let two = make_hook("new");
    let three = heap.root(Value::Object(make_hook("mutated"))).unwrap();
    let first = heap.dict().unwrap();
    heap.dict_set(first, Value::from("__import__"), Value::Object(one))
        .unwrap();
    heap.set_attr(globals, "__builtins__", Value::Object(first))
        .unwrap();
    let old = function(&heap, caller, Some(globals));
    let old = heap.root(Value::Object(old)).unwrap();
    let second = heap.dict().unwrap();
    heap.dict_set(second, Value::from("__import__"), Value::Object(two))
        .unwrap();
    heap.set_attr(globals, "__builtins__", Value::Object(second))
        .unwrap();
    let new = function(&heap, caller, Some(globals));
    let new = heap.root(Value::Object(new)).unwrap();
    heap.call(old.get().unwrap().object().unwrap(), CallArgs::default())
        .unwrap();
    heap.call(new.get().unwrap().object().unwrap(), CallArgs::default())
        .unwrap();
    heap.dict_set(first, Value::from("__import__"), three.get().unwrap())
        .unwrap();
    heap.call(old.get().unwrap().object().unwrap(), CallArgs::default())
        .unwrap();
    let rows = heap
        .list_items(logroot.get().unwrap().object().unwrap())
        .unwrap()
        .into_iter()
        .map(|record| {
            heap.tuple_items(record.object().unwrap())
                .unwrap()
                .into_iter()
                .map(|value| match value {
                    Value::Unicode(value) => json!(value.to_string()),
                    Value::Bool(value) => json!(value),
                    Value::Int(value) => json!(value.to_string()),
                    _ => panic!(),
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    json!(rows)
}

fn scope_case() -> Json {
    let mut heap = Heap::new();
    let log = heap.list(vec![]).unwrap();
    let logroot = heap.root(Value::Object(log)).unwrap();
    for scope in ["module", "class", "function"] {
        let globals = Value::Object(heap.dict().unwrap());
        let locals = match scope {
            "module" => globals.clone(),
            "class" => Value::Object(heap.dict().unwrap()),
            _ => Value::None,
        };
        let env = heap.module(scope).unwrap();
        for (name, value) in [
            ("label", Value::from(scope)),
            ("globals", globals.clone()),
            ("locals", locals.clone()),
            ("fromlist", Value::None),
            ("log", Value::Object(log)),
        ] {
            heap.set_attr(env, name, value).unwrap();
        }
        let hook = function(&heap, hook, Some(env));
        let mapping = heap.dict().unwrap();
        heap.dict_set(mapping, Value::from("__import__"), Value::Object(hook))
            .unwrap();
        let result = heap
            .import_statement_with_builtins(
                Value::Object(mapping),
                "plain",
                globals,
                locals,
                Value::None,
                0,
            )
            .unwrap();
        assert_eq!(result.get().unwrap(), Value::from(17i64));
    }
    let rows = heap
        .list_items(logroot.get().unwrap().object().unwrap())
        .unwrap()
        .into_iter()
        .map(|row| {
            heap.tuple_items(row.object().unwrap())
                .unwrap()
                .into_iter()
                .map(|value| match value {
                    Value::Unicode(value) => json!(value.to_string()),
                    Value::Bool(value) => json!(value),
                    Value::Int(value) => json!(value.to_string()),
                    _ => panic!(),
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    json!(rows)
}

#[test]
fn statement_hook_keeps_argument_identity_and_function_mapping_snapshots() {
    assert_eq!(
        hook_case(),
        json!([
            ["old", "original.child", true, true, true, "2"],
            ["new", "original.child", true, true, true, "2"],
            ["mutated", "original.child", true, true, true, "2"]
        ])
    );
}
#[test]
fn default_hook_relative_keywords_fromlist_and_dependency_errors() {
    assert_eq!(
        default_case("relative"),
        json!({"module":format!("{PKG}.child")})
    );
    assert_eq!(default_case("keyword_import"), default_case("relative"));
    assert_eq!(
        default_case("missing_child"),
        json!({"result":{"module":PKG},"child_loaded":false,"missing_loaded":false})
    );
    assert_eq!(
        default_case("broken_child"),
        json!({"error":"ModuleNotFoundError","dependency":true})
    );
    assert_eq!(default_case("primitive_cache"), json!({"value":"17"}));
}
#[test]
fn missing_hook_never_uses_global_import_name_and_plain_none_is_preserved() {
    let mut heap = Heap::new();
    let builtins = heap.dict().unwrap();
    let globals = heap.dict().unwrap();
    let function = function(&heap, hook, None);
    heap.dict_set(globals, Value::from("__import__"), Value::Object(function))
        .unwrap();
    assert!(matches!(
        heap.import_statement_with_builtins(
            Value::Object(builtins),
            "x",
            Value::Object(globals),
            Value::Object(globals),
            Value::None,
            0
        ),
        Err(RuntimeError::ImportError(_))
    ));
    heap.dict_set(builtins, Value::from("__import__"), Value::None)
        .unwrap();
    assert!(matches!(
        heap.import_statement_with_builtins(
            Value::Object(builtins),
            "x",
            Value::Object(globals),
            Value::Object(globals),
            Value::None,
            0
        ),
        Err(RuntimeError::TypeError(_))
    ));
}

#[test]
fn statement_preserves_module_class_function_locals_and_arbitrary_hook_return() {
    assert_eq!(
        scope_case(),
        json!([
            ["module", "plain", true, true, true, "0"],
            ["class", "plain", true, true, true, "0"],
            ["function", "plain", true, true, true, "0"]
        ])
    );
}
#[cfg(test)]
fn level_index(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    heap.collect()?;
    Ok(Value::from(1i64))
}
#[test]
fn builtin_hook_binds_keywords_and_validates_c_int_index_level() {
    let mut heap = setup();
    let class = heap
        .type_object(TypeMetadata {
            name: "Level".into(),
            module: "tests".into(),
            bases: vec![],
        })
        .unwrap();
    let method = function(&heap, level_index, None);
    heap.set_attr(class, "__index__", Value::Object(method))
        .unwrap();
    let level = heap.instance(class).unwrap();
    let globals = globals(&heap, Some(PKG));
    let from = tuple(&heap, &["value"]);
    let import = heap.lookup_builtin("__import__").unwrap().unwrap();
    let mut args = CallArgs::default();
    args.keyword("name", Value::from("child"));
    args.keyword("globals", globals);
    args.keyword("fromlist", from);
    args.keyword("level", Value::Object(level));
    let result = heap
        .call(import.get().unwrap().object().unwrap(), args)
        .unwrap();
    assert_eq!(
        heap.get_attr(result.get().unwrap().object().unwrap(), "__name__")
            .unwrap(),
        Some(Value::from(format!("{PKG}.child")))
    );
    let mut args = CallArgs::default();
    args.keyword("name", Value::from(PKG));
    args.keyword("level", Value::Int(num_bigint::BigInt::from(1u8) << 100));
    assert!(matches!(
        heap.call(import.get().unwrap().object().unwrap(), args),
        Err(RuntimeError::OverflowError(_))
    ));
}

#[cfg(test)]
fn missing_module_attribute(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    heap.collect()?;
    let exception = heap
        .get_attr(env.unwrap(), "error")?
        .unwrap()
        .object()
        .unwrap();
    Err(heap.raise(exception)?)
}
#[test]
fn fromlist_handles_pep562_attributeerror_but_preserves_other_exception_identity() {
    let mut heap = setup();
    let package = heap.import_module(PKG).unwrap();
    let env = heap.module("attribute_error").unwrap();
    let error = heap
        .builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from("missing")],
            None,
        )
        .unwrap();
    heap.set_attr(env, "error", Value::Object(error)).unwrap();
    let getter = function(&heap, missing_module_attribute, Some(env));
    heap.set_attr(
        package.get().unwrap().object().unwrap(),
        "__getattr__",
        Value::Object(getter),
    )
    .unwrap();
    let g = globals(&heap, Some(PKG));
    let from = tuple(&heap, &["child"]);
    let result = call_import(&mut heap, PKG, g, from, 0, false).unwrap();
    assert_eq!(result.get().unwrap(), package.get().unwrap());
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
    let error = heap
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("identity")], None)
        .unwrap();
    heap.set_attr(env, "error", Value::Object(error)).unwrap();
    let g = globals(&heap, Some(PKG));
    let from = tuple(&heap, &["missing"]);
    assert!(
        matches!(call_import(&mut heap,PKG,g,from,0,false),Err(RuntimeError::Raised(caught)) if caught==error)
    );
    heap.collect().unwrap();
    assert_eq!(
        heap.exception_info(error).unwrap().arguments,
        vec![Value::from("identity")]
    );
    heap.clear_exception(error).unwrap();
}

pub fn observations() -> Json {
    let mut values = serde_json::Map::new();
    for mode in [
        "absolute_dotted",
        "absolute_from",
        "from_child",
        "missing_child",
        "broken_child",
        "star",
        "relative",
        "relative_empty",
        "relative_up",
        "fallback_name",
        "fallback_path",
        "spec_parent",
        "invalid_from_package",
        "invalid_from_plain",
        "empty_absolute",
        "negative_level",
        "relative_no_parent",
        "relative_beyond",
        "relative_no_globals",
        "relative_omitted_globals",
        "relative_missing_name",
        "keyword_import",
        "none_cache_child",
        "primitive_cache",
    ] {
        values.insert(mode.into(), default_case(mode));
    }
    values.insert("hook_snapshot_identity".into(), hook_case());
    values.insert("scope_locals_identity".into(), scope_case());
    Json::Object(values)
}
