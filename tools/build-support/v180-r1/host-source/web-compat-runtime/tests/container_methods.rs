use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};
fn call(
    heap: &mut Heap,
    receiver: Value,
    name: &str,
    values: Vec<Value>,
    keywords: Vec<(&str, Value)>,
) -> RuntimeResult<Value> {
    let method = heap.get_attribute(receiver, name)?;
    let mut arguments = CallArgs::default();
    for value in values {
        arguments.positional(value);
    }
    for (name, value) in keywords {
        arguments.keyword(name, value);
    }
    heap.call(method.get()?.object().unwrap(), arguments)?.get()
}
fn normalize(heap: &Heap, value: Value) -> Json {
    match value {
        Value::None => Json::Null,
        Value::Bool(value) => json!(value),
        Value::Int(value) => json!(value.to_string().parse::<i64>().unwrap()),
        Value::Unicode(value) => json!(value.as_ref()),
        Value::Object(handle) => match heap.kind(handle).unwrap() {
            ObjectKind::List => {
                json!({"list":heap.list_items(handle).unwrap().into_iter().map(|value|normalize(heap,value)).collect::<Vec<_>>()})
            }
            ObjectKind::Tuple => {
                json!({"tuple":heap.tuple_items(handle).unwrap().into_iter().map(|value|normalize(heap,value)).collect::<Vec<_>>()})
            }
            ObjectKind::Dict => {
                json!({"dict":heap.dict_items(handle).unwrap().into_iter().map(|(key,value)|json!([normalize(heap,key),normalize(heap,value)])).collect::<Vec<_>>()})
            }
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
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
        RuntimeError::ValueError(message) => json!(["ValueError", message]),
        RuntimeError::IndexError(message) => json!(["IndexError", message]),
        RuntimeError::OverflowError(message) => json!(["OverflowError", message]),
        other => panic!("{other:?}"),
    }
}
fn list(heap: &Heap, values: Vec<Value>) -> Value {
    Value::Object(heap.list(values).unwrap())
}
fn dict(heap: &Heap, values: Vec<(&str, Value)>) -> Value {
    let d = heap.dict().unwrap();
    for (key, value) in values {
        heap.dict_set(d, Value::from(key), value).unwrap();
    }
    Value::Object(d)
}
pub fn observations() -> Json {
    let names = [
        "list_ops",
        "dict_ops",
        "tuple_ops",
        "introspection",
        "unbound_noargs",
        "unbound_wrongreceiver",
        "append_missing",
        "append_many",
        "append_kw",
        "insert_missing",
        "pop_many",
        "pop_empty",
        "pop_range",
        "pop_type",
        "pop_huge",
        "index_missing_value",
        "remove_missing_value",
        "clear_many",
        "copy_kw",
        "count_missing",
        "get_missing",
        "get_many",
        "get_kw",
        "setdefault_missing",
        "dict_pop_missing",
        "popitem_empty",
        "dict_clear_many",
        "update_many",
        "update_noiter",
        "update_bad_element",
        "update_bad_pair",
        "tuple_index_missing",
        "tuple_count_many",
        "extend_noiter",
    ];
    let mut output = serde_json::Map::new();
    for name in names {
        let mut heap = Heap::new();
        let result = (|| -> RuntimeResult<Value> {
            if name == "list_ops" {
                let a = list(&heap, vec![Value::from(1), Value::from(2)]);
                let _a = heap.root(a.clone())?;
                let mut values = Vec::new();
                macro_rules! op {
                    ($name:literal,$args:expr) => {
                        values.push(call(&mut heap, a.clone(), $name, $args, vec![])?);
                    };
                }
                op!("append", vec![Value::from(3)]);
                op!("copy", vec![]);
                op!("extend", vec![a.clone()]);
                op!("copy", vec![]);
                op!("insert", vec![Value::from(-100), Value::from(0)]);
                op!("copy", vec![]);
                op!("pop", vec![]);
                op!("pop", vec![Value::from(-2)]);
                op!("copy", vec![]);
                op!("remove", vec![Value::from(1)]);
                op!("copy", vec![]);
                op!("reverse", vec![]);
                op!("copy", vec![]);
                op!("count", vec![Value::from(2)]);
                op!("index", vec![Value::from(2)]);
                op!(
                    "index",
                    vec![Value::from(2), Value::from(-3), Value::from(100)]
                );
                op!("clear", vec![]);
                values.push(a);
                return Ok(list(&heap, values));
            }
            if name == "dict_ops" {
                let d = dict(&heap, vec![("a", Value::None)]);
                let _d = heap.root(d.clone())?;
                let mut values = Vec::new();
                macro_rules! op {
                    ($name:literal,$args:expr) => {
                        values.push(call(&mut heap, d.clone(), $name, $args, vec![])?);
                    };
                }
                op!("get", vec![Value::from("a"), Value::from(9)]);
                op!("get", vec![Value::from("x")]);
                op!("get", vec![Value::from("x"), Value::from(9)]);
                op!("setdefault", vec![Value::from("a"), Value::from(9)]);
                op!("setdefault", vec![Value::from("b")]);
                op!("setdefault", vec![Value::from("c"), Value::from(3)]);
                op!("copy", vec![]);
                op!("pop", vec![Value::from("a")]);
                op!("pop", vec![Value::from("x"), Value::None]);
                op!("popitem", vec![]);
                op!("copy", vec![]);
                let first = Value::Object(heap.tuple(vec![Value::from("c"), Value::from(4)])?);
                let second = Value::Object(heap.tuple(vec![Value::from("d"), Value::from(5)])?);
                let source = list(&heap, vec![first, second]);
                values.push(call(
                    &mut heap,
                    d.clone(),
                    "update",
                    vec![source],
                    vec![("c", Value::from(7)), ("e", Value::from(8))],
                )?);
                op!("copy", vec![]);
                let source = dict(&heap, vec![("b", Value::from(2)), ("x", Value::from(1))]);
                op!("update", vec![source]);
                op!("copy", vec![]);
                op!("clear", vec![]);
                values.push(d);
                return Ok(list(&heap, values));
            }
            if name == "tuple_ops" {
                let t = Value::Object(heap.tuple(vec![
                    Value::from(1),
                    Value::from(2),
                    Value::from(1),
                ])?);
                let _t = heap.root(t.clone())?;
                let mut values = Vec::new();
                for (name, args) in [
                    ("count", vec![Value::from(1)]),
                    ("index", vec![Value::from(1)]),
                    ("index", vec![Value::from(1), Value::from(1)]),
                    ("index", vec![Value::from(1), Value::from(-1)]),
                ] {
                    values.push(call(&mut heap, t.clone(), name, args, vec![])?);
                }
                return Ok(Value::Object(heap.tuple(values)?));
            }
            if name == "introspection" {
                let owner = heap.builtin_type(BuiltinType::List)?;
                let descriptor = heap.get_attribute(Value::Object(owner), "append")?;
                let proxy = heap.get_attribute(Value::Object(owner), "__dict__")?;
                let stored = get_item(&heap, proxy.get()?, Value::from("append"))?;
                let a = list(&heap, vec![]);
                let method = heap.get_attribute(a.clone(), "append")?;
                let descriptor_value = descriptor.get()?;
                let method_value = method.get()?;
                let mut values = vec![
                    Value::Bool(descriptor_value == stored),
                    Value::from(heap.type_metadata(heap.type_of(&descriptor_value)?)?.name),
                    Value::Bool(
                        heap.get_attribute(descriptor_value.clone(), "__objclass__")?
                            .get()?
                            == Value::Object(owner),
                    ),
                    Value::Bool(
                        heap.get_attribute(method_value.clone(), "__self__")?
                            .get()?
                            == a,
                    ),
                ];
                for field in ["__module__", "__name__", "__qualname__", "__doc__"] {
                    values.push(heap.get_attribute(method_value.clone(), field)?.get()?);
                }
                values.push(heap.get_attribute(descriptor_value, "__doc__")?.get()?);
                return Ok(list(&heap, values));
            }
            if name.starts_with("unbound_") {
                let owner = heap.builtin_type(BuiltinType::List)?;
                let method = heap.get_attribute(Value::Object(owner), "append")?;
                let mut arguments = CallArgs::default();
                if name == "unbound_wrongreceiver" {
                    arguments.positional(Value::from(42));
                    arguments.positional(Value::from(1));
                }
                return heap.call(method.get()?.object().unwrap(), arguments)?.get();
            }
            let (receiver,method,args,keywords)=match name {
                "append_missing"=>(list(&heap,vec![]),"append",vec![],vec![]),"append_many"=>(list(&heap,vec![]),"append",vec![Value::from(1),Value::from(2)],vec![]),"append_kw"=>(list(&heap,vec![]),"append",vec![],vec![("x",Value::from(1))]),"insert_missing"=>(list(&heap,vec![]),"insert",vec![Value::from(0)],vec![]),"pop_many"=>(list(&heap,vec![]),"pop",vec![Value::from(1),Value::from(2)],vec![]),"pop_empty"=>(list(&heap,vec![]),"pop",vec![],vec![]),"pop_range"=>(list(&heap,vec![Value::from(1)]),"pop",vec![Value::from(2)],vec![]),"pop_type"=>(list(&heap,vec![Value::from(1)]),"pop",vec![Value::from("x")],vec![]),"pop_huge"=>(list(&heap,vec![Value::from(1)]),"pop",vec![Value::Int("10000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000".parse().unwrap())],vec![]),"index_missing_value"=>(list(&heap,vec![Value::from(1)]),"index",vec![Value::from(2)],vec![]),"remove_missing_value"=>(list(&heap,vec![Value::from(1)]),"remove",vec![Value::from(2)],vec![]),"clear_many"=>(list(&heap,vec![]),"clear",vec![Value::from(1)],vec![]),"copy_kw"=>(list(&heap,vec![]),"copy",vec![],vec![("x",Value::from(1))]),"count_missing"=>(list(&heap,vec![]),"count",vec![],vec![]),"get_missing"=>(dict(&heap,vec![]),"get",vec![],vec![]),"get_many"=>(dict(&heap,vec![]),"get",vec![Value::from(1),Value::from(2),Value::from(3)],vec![]),"get_kw"=>(dict(&heap,vec![]),"get",vec![],vec![("key",Value::from(1))]),"setdefault_missing"=>(dict(&heap,vec![]),"setdefault",vec![],vec![]),"dict_pop_missing"=>(dict(&heap,vec![]),"pop",vec![Value::from("missing")],vec![]),"popitem_empty"=>(dict(&heap,vec![]),"popitem",vec![],vec![]),"dict_clear_many"=>(dict(&heap,vec![]),"clear",vec![Value::from(1)],vec![]),"update_many"=>(dict(&heap,vec![]),"update",vec![dict(&heap,vec![]),dict(&heap,vec![])],vec![]),"update_noiter"=>(dict(&heap,vec![]),"update",vec![Value::from(1)],vec![]),"update_bad_element"=>(dict(&heap,vec![]),"update",vec![list(&heap,vec![Value::from(1)])],vec![]),"update_bad_pair"=>(dict(&heap,vec![]),"update",vec![list(&heap,vec![list(&heap,vec![Value::from("x")])])],vec![]),"tuple_index_missing"=>(Value::Object(heap.tuple(vec![Value::from(1)])?),"index",vec![Value::from(2)],vec![]),"tuple_count_many"=>(Value::Object(heap.tuple(vec![])?),"count",vec![Value::from(1),Value::from(2)],vec![]),"extend_noiter"=>(list(&heap,vec![]),"extend",vec![Value::from(42)],vec![]),_=>panic!()};
            call(&mut heap, receiver, method, args, keywords)
        })();
        output.insert(
            name.into(),
            match result {
                Ok(value) => json!({"result":normalize(&heap,value)}),
                Err(error) => json!({"error":error_json(&heap,error)}),
            },
        );
    }
    Json::Object(output)
}
#[test]
fn container_mutation_unbound_descriptors_metadata_and_errors_match_cpython_314() {
    let expected: Json =
        serde_json::from_str(include_str!("fixtures/container_methods_cpython314.json")).unwrap();
    assert_eq!(observations(), expected);
}
fn native_function(heap: &Heap, code: NativeCode, env: ObjectHandle) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment: Some(env),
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
fn compare_mutating(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let list = heap.get_attr(env, "list")?.unwrap().object().unwrap();
    match heap.get_attr(env, "mode")?.unwrap() {
        Value::Unicode(mode) if mode.as_ref() == "clear" => heap.list_replace(list, vec![])?,
        _ => heap.list_append(list, Value::from("needle"))?,
    }
    heap.collect()?;
    Ok(Value::Bool(
        heap.get_attr(env, "mode")? == Some(Value::from("clear")),
    ))
}
fn partial_iter(
    _heap: &mut Heap,
    _env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    Ok(call.varargs[0].clone())
}
fn partial_next(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    heap.collect()?;
    if heap.get_attr(env, "yielded")? == Some(Value::Bool(true)) {
        return Err(heap.raise(heap.get_attr(env, "error")?.unwrap().object().unwrap())?);
    }
    heap.set_attr(env, "yielded", Value::Bool(true))?;
    Ok(Value::Object(heap.list(vec![Value::from("kept")])?))
}
#[test]
fn list_callbacks_observe_live_mutation_partial_extend_and_error_identity_during_gc() {
    for mode in ["clear", "append"] {
        let mut heap = Heap::new();
        let state = heap.module("state").unwrap();
        let _state = heap.root(Value::Object(state)).unwrap();
        let list = heap.list(vec![]).unwrap();
        heap.set_attr(state, "list", Value::Object(list)).unwrap();
        heap.set_attr(state, "mode", Value::from(mode)).unwrap();
        let class = heap
            .type_object(TypeMetadata {
                name: "Equal".into(),
                module: "test".into(),
                bases: vec![],
            })
            .unwrap();
        heap.set_attr(
            class,
            "__eq__",
            Value::Object(native_function(&heap, compare_mutating, state)),
        )
        .unwrap();
        heap.list_append(list, Value::Object(heap.instance(class).unwrap()))
            .unwrap();
        let result = call(
            &mut heap,
            Value::Object(list),
            if mode == "clear" { "remove" } else { "count" },
            vec![Value::from("needle")],
            vec![],
        )
        .unwrap();
        if mode == "clear" {
            assert_eq!(result, Value::None);
            assert!(heap.list_items(list).unwrap().is_empty());
        } else {
            assert_eq!(result, Value::from(1));
            assert_eq!(heap.list_items(list).unwrap().len(), 2);
        }
    }
    let mut heap = Heap::new();
    let state = heap.module("state").unwrap();
    let _state = heap.root(Value::Object(state)).unwrap();
    let error = heap
        .builtin_exception(
            BuiltinType::ValueError,
            vec![Value::from("iterator body")],
            None,
        )
        .unwrap();
    heap.set_attr(state, "error", Value::Object(error)).unwrap();
    let iterator = heap
        .type_object(TypeMetadata {
            name: "PartialIterator".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    heap.set_attr(
        iterator,
        "__iter__",
        Value::Object(native_function(&heap, partial_iter, state)),
    )
    .unwrap();
    heap.set_attr(
        iterator,
        "__next__",
        Value::Object(native_function(&heap, partial_next, state)),
    )
    .unwrap();
    let source = Value::Object(heap.instance(iterator).unwrap());
    let destination = heap.list(vec![]).unwrap();
    let _destination = heap.root(Value::Object(destination)).unwrap();
    assert!(
        matches!(call(&mut heap,Value::Object(destination),"extend",vec![source],vec![]),Err(RuntimeError::Raised(actual)) if actual==error)
    );
    heap.clear_exception(error).unwrap();
    heap.collect().unwrap();
    let values = heap.list_items(destination).unwrap();
    assert_eq!(values.len(), 1);
    assert_eq!(
        heap.list_items(values[0].object().unwrap()).unwrap(),
        vec![Value::from("kept")]
    );
}
fn keys_getter(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let trace = heap.get_attr(env, "trace")?.unwrap().object().unwrap();
    heap.list_append(trace, Value::from("lookup"))?;
    heap.collect()?;
    Ok(Value::Object(native_function(heap, keys_body, env)))
}
fn keys_body(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let trace = heap.get_attr(env, "trace")?.unwrap().object().unwrap();
    heap.list_append(trace, Value::from("keys"))?;
    heap.collect()?;
    heap.get_attr(env, "keys")?
        .ok_or_else(|| RuntimeError::ValueError("missing test keys".into()))
}
fn update_getitem(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let trace = heap.get_attr(env, "trace")?.unwrap().object().unwrap();
    heap.list_append(trace, call.varargs[1].clone())?;
    heap.collect()?;
    if let Some(Value::Object(error)) = heap.get_attr(env, "update_error")? {
        return Err(heap.raise(error)?);
    }
    Ok(Value::from("value"))
}
#[test]
fn dict_update_resolves_keys_once_and_preserves_partial_pairs_before_failure() {
    let mut heap = Heap::new();
    let state = heap.module("state").unwrap();
    let _state = heap.root(Value::Object(state)).unwrap();
    heap.set_attr(state, "trace", list(&heap, vec![])).unwrap();
    heap.set_attr(
        state,
        "keys",
        list(&heap, vec![Value::from("a"), Value::from("b")]),
    )
    .unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "Mapping".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let getter = native_function(&heap, keys_getter, state);
    let property = heap
        .property(Value::Object(getter), Value::None, Value::None, Value::None)
        .unwrap();
    heap.set_attr(class, "keys", Value::Object(property))
        .unwrap();
    heap.set_attr(
        class,
        "__getitem__",
        Value::Object(native_function(&heap, update_getitem, state)),
    )
    .unwrap();
    let source = Value::Object(heap.instance(class).unwrap());
    let target = heap.dict().unwrap();
    let _target = heap.root(Value::Object(target)).unwrap();
    call(
        &mut heap,
        Value::Object(target),
        "update",
        vec![source],
        vec![("tail", Value::from(9))],
    )
    .unwrap();
    assert_eq!(
        heap.list_items(
            heap.get_attr(state, "trace")
                .unwrap()
                .unwrap()
                .object()
                .unwrap()
        )
        .unwrap(),
        vec![
            Value::from("lookup"),
            Value::from("keys"),
            Value::from("a"),
            Value::from("b")
        ]
    );
    assert_eq!(
        heap.dict_get(target, &Value::from("tail")).unwrap(),
        Some(Value::from(9))
    );
    let first = list(&heap, vec![Value::from("first"), Value::from(1)]);
    let malformed = list(&heap, vec![Value::from("bad")]);
    let source = list(&heap, vec![first, malformed]);
    assert!(matches!(
        call(
            &mut heap,
            Value::Object(target),
            "update",
            vec![source],
            vec![("skipped", Value::from(2))]
        ),
        Err(RuntimeError::ValueError(_))
    ));
    assert_eq!(
        heap.dict_get(target, &Value::from("first")).unwrap(),
        Some(Value::from(1))
    );
    assert_eq!(
        heap.dict_get(target, &Value::from("skipped")).unwrap(),
        None
    );
    for kind in [
        BuiltinType::AttributeError,
        BuiltinType::KeyError,
        BuiltinType::ValueError,
    ] {
        let error = heap
            .builtin_exception(kind, vec![Value::from("body")], None)
            .unwrap();
        heap.set_attr(state, "update_error", Value::Object(error))
            .unwrap();
        let source = Value::Object(heap.instance(class).unwrap());
        assert!(
            matches!(call(&mut heap,Value::Object(target),"update",vec![source],vec![("never",Value::from(1))]),Err(RuntimeError::Raised(actual)) if actual==error)
        );
        heap.clear_exception(error).unwrap();
        assert_eq!(heap.dict_get(target, &Value::from("never")).unwrap(), None);
    }
}
#[test]
fn append_mutates_the_original_list_and_bound_receiver_remains_live() {
    let mut heap = Heap::new();
    let list = heap.list(vec![Value::from(1)]).unwrap();
    let method = builtin_container_attribute(&mut heap, &Value::Object(list), "append")
        .unwrap()
        .unwrap();
    heap.collect().unwrap();
    let receiver = heap
        .get_attribute(method.get().unwrap(), "__self__")
        .unwrap();
    assert_eq!(receiver.get().unwrap(), Value::Object(list));
    let mut arguments = CallArgs::default();
    arguments.positional(Value::from(9));
    let result = heap
        .call(method.get().unwrap().object().unwrap(), arguments)
        .unwrap();
    assert_eq!(result.get().unwrap(), Value::None);
    assert_eq!(
        heap.list_items(list).unwrap(),
        vec![Value::from(1), Value::from(9)]
    );
    assert_eq!(
        heap.get_attribute(method.get().unwrap(), "__module__")
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
}
