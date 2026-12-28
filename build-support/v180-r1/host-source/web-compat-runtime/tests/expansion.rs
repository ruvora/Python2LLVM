use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};
fn log(heap: &Heap, env: ObjectHandle, event: impl Into<String>) -> RuntimeResult<()> {
    let trace = heap.get_attr(env, "trace")?.unwrap().object().unwrap();
    heap.list_append(trace, Value::from(event.into()))?;
    heap.collect()?;
    Ok(())
}
fn attribute(heap: &Heap, receiver: &Value, name: &str) -> RuntimeResult<Value> {
    Ok(heap.get_attr(receiver.object().unwrap(), name)?.unwrap())
}
fn function(heap: &Heap, name: &str, code: NativeCode, env: ObjectHandle) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment: Some(env),
        metadata: FunctionMetadata {
            name: name.into(),
            qualname: name.into(),
            module: "__main__".into(),
            signature: Signature {
                varargs: Some("args".into()),
                varkw: Some("kwargs".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })
    .unwrap()
}
fn class(heap: &Heap, name: &str) -> ObjectHandle {
    heap.type_object(TypeMetadata {
        name: name.into(),
        module: "__main__".into(),
        bases: vec![],
    })
    .unwrap()
}
fn sink(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    log(heap, env.unwrap(), "call")?;
    let positional = heap.list(call.varargs)?;
    let _positional = heap.root(Value::Object(positional))?;
    let keywords = heap.dict()?;
    let _keywords = heap.root(Value::Object(keywords))?;
    for (name, value) in call.varkw {
        heap.dict_set(keywords, Value::from(name), value)?;
    }
    Ok(Value::Object(heap.list(vec![
        Value::Object(positional),
        Value::Object(keywords),
    ])?))
}
fn mapping_keys(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    log(heap, env.unwrap(), "keys")?;
    let receiver = call.varargs[0].object().unwrap();
    if heap.get_attr(receiver, "where")? == Some(Value::from("keys")) {
        if let Some(Value::Object(error)) = heap.get_attr(receiver, "error")? {
            return Err(heap.raise(error)?);
        }
    }
    Ok(heap.get_attr(receiver, "key_list")?.unwrap())
}
fn mapping_get(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    log(
        heap,
        env.unwrap(),
        format!("get:{}", string_value(heap, &call.varargs[1])?),
    )?;
    let receiver = call.varargs[0].object().unwrap();
    if call.varargs[1] == Value::from("a") {
        let keys = heap
            .get_attr(receiver, "key_list")?
            .unwrap()
            .object()
            .unwrap();
        match heap.get_attr(receiver, "where")? {
            Some(Value::Unicode(mode)) if mode.as_ref() == "replace" => {
                heap.list_set(keys, 1, Value::from("c"))?
            }
            Some(Value::Unicode(mode)) if mode.as_ref() == "remove" => {
                let mut items = heap.list_items(keys)?;
                items.pop();
                heap.list_replace(keys, items)?;
            }
            Some(Value::Unicode(mode)) if mode.as_ref() == "append" => {
                heap.list_append(keys, Value::from("c"))?
            }
            _ => {}
        }
    }
    if heap.get_attr(receiver, "where")? == Some(Value::from("getitem")) {
        if let Some(Value::Object(error)) = heap.get_attr(receiver, "error")? {
            return Err(heap.raise(error)?);
        }
    }
    Ok(Value::from(format!(
        "{}!",
        string_value(heap, &call.varargs[1])?
    )))
}
fn star_iter(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "star.iter")?;
    let iterator = heap.instance(
        heap.get_attr(env, "iterator_class")?
            .unwrap()
            .object()
            .unwrap(),
    )?;
    heap.set_attr(iterator, "index", Value::from(0))?;
    Ok(Value::Object(iterator))
}
fn star_len(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    log(heap, env.unwrap(), "star.len")?;
    Ok(Value::from(2))
}
fn iterator_iter(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    log(heap, env.unwrap(), "iterator.iter")?;
    Ok(call.varargs[0].clone())
}
fn broken_iter(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "broken.iter")?;
    let error = heap.get_attr(env, "iter_error")?.unwrap().object().unwrap();
    Err(heap.raise(error)?)
}
fn iterator_hint(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    log(heap, env.unwrap(), "iterator.hint")?;
    Ok(Value::from(2))
}
fn iterator_next_native(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let Value::Int(index) = attribute(heap, &call.varargs[0], "index")? else {
        panic!()
    };
    let index = index.to_string().parse::<i64>().unwrap();
    if index == 2 {
        log(heap, env.unwrap(), "stop")?;
        let error = heap.builtin_exception(BuiltinType::StopIteration, vec![], None)?;
        return Err(heap.raise(error)?);
    }
    log(heap, env.unwrap(), format!("next:{index}"))?;
    heap.set_attr(
        call.varargs[0].object().unwrap(),
        "index",
        Value::from(index + 1),
    )?;
    Ok(Value::from(index + 1))
}
fn identity_key_next(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let iterator = call.varargs[0].object().unwrap();
    let Value::Int(index) = heap.get_attr(iterator, "index")?.unwrap() else {
        panic!()
    };
    let index = index.to_string().parse::<i64>().unwrap();
    log(heap, env, format!("produce:{index}"))?;
    if index == 2 {
        let error = heap.builtin_exception(BuiltinType::StopIteration, vec![], None)?;
        return Err(heap.raise(error)?);
    }
    heap.set_attr(iterator, "index", Value::from(index + 1))?;
    let key = heap.instance(heap.get_attr(env, "key_class")?.unwrap().object().unwrap())?;
    heap.set_attr(key, "index", Value::from(index))?;
    Ok(Value::Object(key))
}
fn identity_key_get(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let key = call.varargs[1].clone();
    let index = attribute(heap, &key, "index")?;
    log(heap, env, format!("get:{}", string_value(heap, &index)?))?;
    if index == Value::from(1) {
        if let Some(Value::Object(error)) = heap.get_attr(env, "merge_error")? {
            return Err(heap.raise(error)?);
        }
    }
    Ok(Value::Object(heap.list(vec![key])?))
}
fn normalize(heap: &Heap, value: Value) -> Json {
    match value {
        Value::None => Json::Null,
        Value::Bool(value) => json!(value),
        Value::Int(value) => json!(value.to_string().parse::<i64>().unwrap()),
        Value::Unicode(value) => json!(value.as_ref()),
        Value::Object(handle) => match heap.kind(handle).unwrap() {
            ObjectKind::List | ObjectKind::Tuple => {
                let values = if heap.kind(handle).unwrap() == ObjectKind::List {
                    heap.list_items(handle).unwrap()
                } else {
                    heap.tuple_items(handle).unwrap()
                };
                json!(
                    values
                        .into_iter()
                        .map(|value| normalize(heap, value))
                        .collect::<Vec<_>>()
                )
            }
            ObjectKind::Dict => {
                let mut values = serde_json::Map::new();
                for (key, value) in heap.dict_items(handle).unwrap() {
                    let Value::Unicode(key) = key else { panic!() };
                    values.insert(key.to_string(), normalize(heap, value));
                }
                Json::Object(values)
            }
            kind => panic!("unexpected {kind:?}"),
        },
        value => panic!("unexpected {value:?}"),
    }
}
fn error_json(heap: &Heap, error: RuntimeError) -> Json {
    match error {
        RuntimeError::Raised(exception) => {
            let info = heap.exception_info(exception).unwrap();
            let kind = heap.type_metadata(info.class.unwrap()).unwrap().name;
            let message = string_value(heap, &Value::Object(exception)).unwrap();
            heap.clear_exception(exception).unwrap();
            json!([kind, message])
        }
        RuntimeError::TypeError(message) => json!(["TypeError", message]),
        RuntimeError::KeyError(message) => json!(["KeyError", format!("'{message}'")]),
        other => panic!("unexpected {other:?}"),
    }
}
fn observe(heap: &Heap, env: ObjectHandle, outcome: RuntimeResult<RootGuard>) -> Json {
    let mut result = serde_json::Map::new();
    match outcome {
        Ok(value) => {
            result.insert("result".into(), normalize(heap, value.get().unwrap()));
        }
        Err(error) => {
            result.insert("error".into(), error_json(heap, error));
        }
    }
    result.insert(
        "trace".into(),
        normalize(heap, heap.get_attr(env, "trace").unwrap().unwrap()),
    );
    Json::Object(result)
}
fn setup() -> (Heap, ObjectHandle, ObjectHandle, ObjectHandle, ObjectHandle) {
    let heap = Heap::new();
    let env = heap.module("state").unwrap();
    heap.set_attr(env, "trace", Value::Object(heap.list(vec![]).unwrap()))
        .unwrap();
    let sink = function(&heap, "f", sink, env);
    let mapping = class(&heap, "Mapping");
    heap.set_attr(
        mapping,
        "keys",
        Value::Object(function(&heap, "keys", mapping_keys, env)),
    )
    .unwrap();
    heap.set_attr(
        mapping,
        "__getitem__",
        Value::Object(function(&heap, "__getitem__", mapping_get, env)),
    )
    .unwrap();
    let iterator = class(&heap, "StarIterator");
    for (name, code) in [
        ("__iter__", iterator_iter as NativeCode),
        ("__next__", iterator_next_native),
        ("__length_hint__", iterator_hint),
    ] {
        heap.set_attr(
            iterator,
            name,
            Value::Object(function(&heap, name, code, env)),
        )
        .unwrap();
    }
    heap.set_attr(env, "iterator_class", Value::Object(iterator))
        .unwrap();
    let star = class(&heap, "Star");
    heap.set_attr(
        star,
        "__iter__",
        Value::Object(function(&heap, "__iter__", star_iter, env)),
    )
    .unwrap();
    heap.set_attr(
        star,
        "__len__",
        Value::Object(function(&heap, "__len__", star_len, env)),
    )
    .unwrap();
    (heap, env, sink, mapping, star)
}
fn new_mapping(
    heap: &Heap,
    class: ObjectHandle,
    keys: Value,
    where_: &str,
    error: Option<ObjectHandle>,
) -> Value {
    let instance = heap.instance(class).unwrap();
    heap.set_attr(instance, "key_list", keys).unwrap();
    heap.set_attr(instance, "where", Value::from(where_))
        .unwrap();
    if let Some(error) = error {
        heap.set_attr(instance, "error", Value::Object(error))
            .unwrap();
    }
    Value::Object(instance)
}
pub fn dictionary_observations() -> Json {
    let mut output = serde_json::Map::new();
    for name in [
        "dict_overwrite",
        "nonstr",
        "proxy",
        "mapping",
        "repeated",
        "live_replace",
        "live_append",
        "live_remove",
        "keys_collect",
        "primitive_int",
        "primitive_none",
        "bad_keys_attribute",
        "bad_keys_result",
        "keys_AttributeError",
        "keys_KeyError",
        "keys_ValueError",
        "getitem_AttributeError",
        "getitem_KeyError",
        "getitem_ValueError",
    ] {
        let (heap, env, sink, mapping, star) = setup();
        let _roots = [
            heap.root(Value::Object(env)).unwrap(),
            heap.root(Value::Object(sink)).unwrap(),
            heap.root(Value::Object(mapping)).unwrap(),
            heap.root(Value::Object(star)).unwrap(),
        ];
        let destination = heap.dict().unwrap();
        let _destination = heap.root(Value::Object(destination)).unwrap();
        heap.dict_set(destination, Value::from("before"), Value::from(0))
            .unwrap();
        let source = match name {
            "dict_overwrite" => {
                let value = heap.dict().unwrap();
                heap.dict_set(value, Value::from("before"), Value::from(7))
                    .unwrap();
                heap.dict_set(value, Value::from("x"), Value::from(1))
                    .unwrap();
                Value::Object(value)
            }
            "nonstr" => {
                let value = heap.dict().unwrap();
                heap.dict_set(value, Value::from(1), Value::from(2))
                    .unwrap();
                Value::Object(value)
            }
            "proxy" => {
                let value = heap.dict().unwrap();
                heap.dict_set(value, Value::from("x"), Value::from(3))
                    .unwrap();
                Value::Object(heap.mapping_proxy(value).unwrap())
            }
            "mapping" | "repeated" | "live_replace" | "live_append" | "live_remove" => {
                let keys = match name {
                    "mapping" => vec![Value::from("b"), Value::from("a")],
                    "repeated" => vec![Value::from("a"), Value::from("a")],
                    _ => vec![Value::from("a"), Value::from("b")],
                };
                let mode = match name {
                    "live_replace" => "replace",
                    "live_append" => "append",
                    "live_remove" => "remove",
                    _ => "",
                };
                new_mapping(
                    &heap,
                    mapping,
                    Value::Object(heap.list(keys).unwrap()),
                    mode,
                    None,
                )
            }
            "keys_collect" => new_mapping(
                &heap,
                mapping,
                Value::Object(heap.instance(star).unwrap()),
                "",
                None,
            ),
            "primitive_int" => Value::from(42),
            "primitive_none" => Value::None,
            "bad_keys_attribute" => {
                let class = class(&heap, "BadKeys");
                heap.set_attr(class, "keys", Value::from(42)).unwrap();
                Value::Object(heap.instance(class).unwrap())
            }
            "bad_keys_result" => new_mapping(&heap, mapping, Value::from(42), "", None),
            _ => {
                let parts = name.split('_').collect::<Vec<_>>();
                let kind = match parts[1] {
                    "AttributeError" => BuiltinType::AttributeError,
                    "KeyError" => BuiltinType::KeyError,
                    _ => BuiltinType::ValueError,
                };
                let error = heap
                    .builtin_exception(kind, vec![Value::from("body")], None)
                    .unwrap();
                new_mapping(
                    &heap,
                    mapping,
                    Value::Object(heap.list(vec![Value::from("x")]).unwrap()),
                    parts[0],
                    Some(error),
                )
            }
        };
        let outcome = heap.dictionary_merge_into(destination, source);
        let mut row = serde_json::Map::new();
        match outcome {
            Ok(()) => {
                row.insert(
                    "result".into(),
                    json!(
                        heap.dict_items(destination)
                            .unwrap()
                            .into_iter()
                            .map(|(key, value)| json!([
                                normalize(&heap, key),
                                normalize(&heap, value)
                            ]))
                            .collect::<Vec<_>>()
                    ),
                );
            }
            Err(error) => {
                row.insert("error".into(), error_json(&heap, error));
            }
        }
        row.insert(
            "trace".into(),
            normalize(&heap, heap.get_attr(env, "trace").unwrap().unwrap()),
        );
        output.insert(name.into(), Json::Object(row));
    }
    Json::Object(output)
}
#[test]
fn dictionary_unpack_overwrite_nonstr_keys_live_mapping_and_errors_match_cpython_314() {
    let expected: Json =
        serde_json::from_str(include_str!("fixtures/dictionary_merge_cpython314.json")).unwrap();
    assert_eq!(dictionary_observations(), expected);
}

#[test]
fn dictionary_merge_keeps_fresh_collected_keys_and_partial_values_alive_across_callbacks_and_errors()
 {
    for fail in [false, true] {
        let (heap, env, sink, mapping, _) = setup();
        let _roots = [
            heap.root(Value::Object(env)).unwrap(),
            heap.root(Value::Object(sink)).unwrap(),
            heap.root(Value::Object(mapping)).unwrap(),
        ];
        let key_class = class(&heap, "IdentityKey");
        heap.set_attr(env, "key_class", Value::Object(key_class))
            .unwrap();
        let iterator_class = class(&heap, "FreshKeyIterator");
        for (name, code) in [
            ("__iter__", iterator_iter as NativeCode),
            ("__next__", identity_key_next),
            ("__length_hint__", iterator_hint),
        ] {
            heap.set_attr(
                iterator_class,
                name,
                Value::Object(function(&heap, name, code, env)),
            )
            .unwrap();
        }
        let iterator = heap.instance(iterator_class).unwrap();
        heap.set_attr(iterator, "index", Value::from(0)).unwrap();
        heap.set_attr(
            mapping,
            "__getitem__",
            Value::Object(function(&heap, "__getitem__", identity_key_get, env)),
        )
        .unwrap();
        let error = heap
            .builtin_exception(BuiltinType::KeyError, vec![Value::from("second")], None)
            .unwrap();
        if fail {
            heap.set_attr(env, "merge_error", Value::Object(error))
                .unwrap();
        }
        let source = new_mapping(&heap, mapping, Value::Object(iterator), "", None);
        let destination = heap.dict().unwrap();
        let _destination = heap.root(Value::Object(destination)).unwrap();
        let result = heap.dictionary_merge_into(destination, source);
        if fail {
            assert!(matches!(result,Err(RuntimeError::Raised(actual)) if actual==error));
            heap.clear_exception(error).unwrap();
        } else {
            result.unwrap();
        }
        heap.collect().unwrap();
        let entries = heap.dict_items(destination).unwrap();
        assert_eq!(entries.len(), if fail { 1 } else { 2 });
        for (key, value) in entries {
            assert_eq!(
                heap.kind(key.object().unwrap()).unwrap(),
                ObjectKind::Instance
            );
            assert_eq!(heap.list_items(value.object().unwrap()).unwrap(), vec![key]);
        }
        let trace = heap
            .list_items(
                heap.get_attr(env, "trace")
                    .unwrap()
                    .unwrap()
                    .object()
                    .unwrap(),
            )
            .unwrap();
        let first_get = trace
            .iter()
            .position(|event| event == &Value::from("get:0"))
            .unwrap();
        let final_yield = trace
            .iter()
            .position(|event| event == &Value::from("produce:2"))
            .unwrap();
        assert!(first_get > final_yield);
    }
}
pub fn observations() -> Json {
    let mut result = serde_json::Map::new();
    let names = [
        "single",
        "mixed",
        "mapping_order",
        "keys_collect",
        "nonstr_late",
        "duplicate",
        "explicit_duplicate",
        "keys_live_replace",
        "keys_live_append",
        "keys_live_remove",
        "primitive_mapping",
        "bad_keys_attribute",
        "bad_keys_result",
        "keys_AttributeError_1",
        "keys_KeyError_1",
        "keys_KeyError_0",
        "keys_KeyError_2",
        "getitem_AttributeError_1",
        "getitem_KeyError_1",
        "getitem_KeyError_0",
        "getitem_KeyError_2",
        "single_noiter",
        "mixed_noiter",
        "single_itererror",
        "mixed_itererror",
        "single_blockediter",
        "module_42",
        "module_None",
        "module_",
        "module_builtins",
    ];
    for name in names {
        let (mut heap, env, sink, mapping_class, star_class) = setup();
        let _roots = [
            heap.root(Value::Object(env)).unwrap(),
            heap.root(Value::Object(sink)).unwrap(),
            heap.root(Value::Object(mapping_class)).unwrap(),
            heap.root(Value::Object(star_class)).unwrap(),
        ];
        let mut builder = ExpandedCall::new(&heap, Value::Object(sink)).unwrap();
        let outcome = (|| -> RuntimeResult<RootGuard> {
            match name {
                "single" | "mixed" | "mapping_order" => {
                    let star = Value::Object(heap.instance(star_class)?);
                    let _star = heap.root(star.clone())?;
                    if name == "mixed" {
                        builder.positional(Value::from(0))?;
                        builder.star(star.clone(), false)?;
                    }
                    if name == "mapping_order" {
                        let keys =
                            Value::Object(heap.list(vec![Value::from("b"), Value::from("a")])?);
                        builder.mapping(new_mapping(&heap, mapping_class, keys, "", None))?;
                    }
                    log(&heap, env, "keyword")?;
                    builder.keyword("tail", Value::from(9))?;
                    if name != "mixed" {
                        builder.star(star, true)?;
                    }
                }
                "keys_collect" => {
                    let source = Value::Object(heap.instance(star_class)?);
                    builder.mapping(new_mapping(&heap, mapping_class, source, "", None))?;
                    log(&heap, env, "keyword")?;
                    builder.keyword("tail", Value::from(9))?;
                }
                "single_itererror" | "mixed_itererror" | "single_blockediter" => {
                    let class = class(
                        &heap,
                        if name == "single_blockediter" {
                            "BlockedIterable"
                        } else {
                            "BrokenIterable"
                        },
                    );
                    let _class = heap.root(Value::Object(class))?;
                    if name == "single_blockediter" {
                        heap.set_attr(class, "__iter__", Value::None)?;
                    } else {
                        let error = heap.builtin_exception(
                            BuiltinType::TypeError,
                            vec![Value::from("user iter error")],
                            None,
                        )?;
                        heap.set_attr(env, "iter_error", Value::Object(error))?;
                        heap.set_attr(
                            class,
                            "__iter__",
                            Value::Object(function(&heap, "__iter__", broken_iter, env)),
                        )?;
                    }
                    let single = name != "mixed_itererror";
                    if single {
                        log(&heap, env, "keyword")?;
                        builder.keyword("tail", Value::from(9))?;
                    } else {
                        builder.positional(Value::from(0))?;
                    }
                    builder.star(Value::Object(heap.instance(class)?), single)?;
                }
                "nonstr_late" => {
                    let dictionary = heap.dict()?;
                    heap.dict_set(dictionary, Value::from(1), Value::from(2))?;
                    builder.mapping(Value::Object(dictionary))?;
                    log(&heap, env, "keyword")?;
                    builder.keyword("tail", Value::from(9))?;
                }
                "keys_live_replace" | "keys_live_append" | "keys_live_remove" => {
                    let keys = Value::Object(heap.list(vec![Value::from("a"), Value::from("b")])?);
                    builder.mapping(new_mapping(
                        &heap,
                        mapping_class,
                        keys,
                        match name {
                            "keys_live_replace" => "replace",
                            "keys_live_remove" => "remove",
                            _ => "append",
                        },
                        None,
                    ))?;
                }
                "duplicate" | "explicit_duplicate" => {
                    if name == "explicit_duplicate" {
                        builder.keyword("a", Value::from(1))?;
                    }
                    let keys = Value::Object(heap.list(vec![
                        Value::from("a"),
                        Value::from(if name == "duplicate" { "a" } else { "b" }),
                    ])?);
                    builder.mapping(new_mapping(&heap, mapping_class, keys, "", None))?;
                    log(&heap, env, "keyword")?;
                }
                "primitive_mapping" => builder.mapping(Value::None)?,
                "bad_keys_attribute" => {
                    let bad = class(&heap, "BadKeys");
                    heap.set_attr(bad, "keys", Value::from(42))?;
                    builder.mapping(Value::Object(heap.instance(bad)?))?;
                }
                "bad_keys_result" => {
                    builder.mapping(new_mapping(&heap, mapping_class, Value::from(42), "", None))?
                }
                "single_noiter" | "mixed_noiter" => {
                    if name == "single_noiter" {
                        log(&heap, env, "keyword")?;
                        builder.keyword("tail", Value::from(9))?;
                    } else {
                        builder.positional(Value::from(0))?;
                    }
                    builder.star(Value::from(42), name == "single_noiter")?;
                }
                "module_42" | "module_None" | "module_" | "module_builtins" => {
                    let module = match name {
                        "module_42" => Value::from(42),
                        "module_None" => Value::None,
                        "module_builtins" => Value::from("builtins"),
                        _ => Value::from(""),
                    };
                    heap.set_attribute(Value::Object(sink), "__module__", module)?;
                    builder.keyword("a", Value::from(1))?;
                    let dictionary = heap.dict()?;
                    heap.dict_set(dictionary, Value::from("a"), Value::from(2))?;
                    builder.mapping(Value::Object(dictionary))?;
                }
                _ => {
                    let parts = name.split('_').collect::<Vec<_>>();
                    let kind = if parts[1] == "AttributeError" {
                        BuiltinType::AttributeError
                    } else {
                        BuiltinType::KeyError
                    };
                    let values = match parts[2] {
                        "0" => vec![],
                        "1" => vec![Value::from("body")],
                        _ => vec![Value::from("one"), Value::from("two")],
                    };
                    let exception = heap.builtin_exception(kind, values, None)?;
                    let keys = Value::Object(heap.list(vec![Value::from("x")])?);
                    builder.mapping(new_mapping(
                        &heap,
                        mapping_class,
                        keys,
                        parts[0],
                        Some(exception),
                    ))?;
                }
            }
            builder.invoke()
        })();
        result.insert(name.into(), observe(&heap, env, outcome));
    }
    Json::Object(result)
}
#[test]
fn native_expansion_order_and_error_matrix_matches_cpython_314() {
    let expected: Json =
        serde_json::from_str(include_str!("fixtures/expansion_cpython314.json")).unwrap();
    assert_eq!(observations(), expected);
}

#[test]
fn expanded_builder_roots_callee_and_values_until_invocation_result_owns_them() {
    let (heap, env, sink, _, _) = setup();
    let mut builder = ExpandedCall::new(&heap, Value::Object(sink)).unwrap();
    let positional = heap.list(vec![]).unwrap();
    let keyword = heap.list(vec![]).unwrap();
    builder.positional(Value::Object(positional)).unwrap();
    builder.keyword("held", Value::Object(keyword)).unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.kind(sink).unwrap(), ObjectKind::Function);
    assert_eq!(heap.kind(env).unwrap(), ObjectKind::Module);
    assert_eq!(heap.kind(positional).unwrap(), ObjectKind::List);
    assert_eq!(heap.kind(keyword).unwrap(), ObjectKind::List);
    let result = builder.invoke().unwrap();
    heap.collect().unwrap();
    let pair = heap
        .list_items(result.get().unwrap().object().unwrap())
        .unwrap();
    assert_eq!(
        heap.list_items(pair[0].object().unwrap()).unwrap(),
        vec![Value::Object(positional)]
    );
    assert_eq!(
        heap.dict_get(pair[1].object().unwrap(), &Value::from("held"))
            .unwrap(),
        Some(Value::Object(keyword))
    );
    assert!(matches!(heap.kind(sink), Err(RuntimeError::StaleHandle(_))));
    drop(result);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(positional),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        heap.kind(keyword),
        Err(RuntimeError::StaleHandle(_))
    ));
}

#[test]
fn user_iterator_and_unwrapped_keyerrors_preserve_actual_exception_identity_without_leaking_roots()
{
    for count in [0, 2] {
        let (heap, env, sink, mapping, _) = setup();
        let _roots = [
            heap.root(Value::Object(env)).unwrap(),
            heap.root(Value::Object(mapping)).unwrap(),
        ];
        let values = if count == 0 {
            vec![]
        } else {
            vec![Value::from("one"), Value::from("two")]
        };
        let error = heap
            .builtin_exception(BuiltinType::KeyError, values, None)
            .unwrap();
        let source = new_mapping(
            &heap,
            mapping,
            Value::Object(heap.list(vec![Value::from("x")]).unwrap()),
            "getitem",
            Some(error),
        );
        let mut builder = ExpandedCall::new(&heap, Value::Object(sink)).unwrap();
        assert!(
            matches!(builder.mapping(source),Err(RuntimeError::Raised(actual)) if actual==error)
        );
        heap.clear_exception(error).unwrap();
        drop(builder);
        heap.collect().unwrap();
        assert!(matches!(
            heap.kind(error),
            Err(RuntimeError::StaleHandle(_))
        ));
    }
    let (heap, env, sink, _, _) = setup();
    let mut builder = ExpandedCall::new(&heap, Value::Object(sink)).unwrap();
    let broken = class(&heap, "BrokenIterable");
    let error = heap
        .builtin_exception(BuiltinType::TypeError, vec![Value::from("user")], None)
        .unwrap();
    heap.set_attr(env, "iter_error", Value::Object(error))
        .unwrap();
    heap.set_attr(
        broken,
        "__iter__",
        Value::Object(function(&heap, "__iter__", broken_iter, env)),
    )
    .unwrap();
    assert!(
        matches!(builder.star(Value::Object(heap.instance(broken).unwrap()),true),Err(RuntimeError::Raised(actual)) if actual==error)
    );
    heap.clear_exception(error).unwrap();
    drop(builder);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(error),
        Err(RuntimeError::StaleHandle(_))
    ));
}
