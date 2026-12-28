use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};

fn get(heap: &mut Heap, owner: ObjectHandle, name: &str) -> Value {
    heap.get_attribute(Value::Object(owner), name)
        .unwrap()
        .get()
        .unwrap()
}
fn callback(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    assert_eq!(call.varargs, vec![Value::from(1)]);
    let name = heap.get_attr(environment.unwrap(), "name")?.unwrap();
    heap.collect()?;
    let dictionary = heap.dict()?;
    let _dictionary = heap.root(Value::Object(dictionary))?;
    let (key, value) = match name {
        Value::Unicode(name) if name.as_ref() == "__annotate__" => {
            ("x", Value::Object(heap.builtin_type(BuiltinType::Int)?))
        }
        Value::Unicode(name) if name.as_ref() == "custom" => ("custom", Value::from(1)),
        _ => ("raw_callable", Value::from(1)),
    };
    heap.dict_set(dictionary, Value::from(key), value)?;
    Ok(Value::Object(dictionary))
}
fn function(heap: &Heap, name: &str) -> ObjectHandle {
    let environment = heap.module("callback_environment").unwrap();
    let _environment = heap.root(Value::Object(environment)).unwrap();
    heap.set_attr(environment, "name", Value::from(name))
        .unwrap();
    heap.function(NativeFunction {
        code: callback,
        environment: Some(environment),
        metadata: FunctionMetadata {
            name: name.into(),
            signature: Signature {
                varargs: Some("args".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })
    .unwrap()
}
fn dictionary(heap: &Heap, key: &str, value: Value) -> ObjectHandle {
    let result = heap.dict().unwrap();
    heap.dict_set(result, Value::from(key), value).unwrap();
    result
}
fn normalized(heap: &mut Heap, value: Value) -> Json {
    match value {
        Value::None => Json::Null,
        Value::Bool(value) => json!(value),
        Value::Int(value) => json!(value.to_string().parse::<i64>().unwrap()),
        Value::Unicode(value) => json!(value.as_ref()),
        Value::Object(handle) if heap.kind(handle) == Ok(ObjectKind::Dict) => {
            let mut map = serde_json::Map::new();
            for (key, value) in heap.dict_items(handle).unwrap() {
                let Value::Unicode(key) = key else { panic!() };
                map.insert(key.to_string(), normalized(heap, value));
            }
            json!({"dict":map})
        }
        Value::Object(handle)
            if matches!(
                heap.kind(handle).unwrap(),
                ObjectKind::Function | ObjectKind::Type
            ) =>
        {
            let Value::Unicode(name) = get(heap, handle, "__name__") else {
                panic!()
            };
            json!(format!("callable:{name}"))
        }
        other => panic!("unexpected observed value {other:?}"),
    }
}
fn storage(heap: &mut Heap, owner: ObjectHandle) -> Json {
    let mut result = serde_json::Map::new();
    for key in [
        "__annotations__",
        "__annotations_cache__",
        "__annotate__",
        "__annotate_func__",
    ] {
        if let Some(value) = heap.get_attr(owner, key).unwrap() {
            result.insert(key.into(), normalized(heap, value));
        }
    }
    Json::Object(result)
}
fn error_json(error: RuntimeError) -> Json {
    match error {
        RuntimeError::AttributeMissing { name, .. } => json!(["AttributeError", name]),
        RuntimeError::TypeError(message) => json!(["TypeError", message]),
        other => panic!("unexpected {other:?}"),
    }
}
#[test]
fn module_and_type_annotation_raw_overrides_and_attribute_operations_match_70_cpython_cases() {
    let reference: Json =
        serde_json::from_str(include_str!("fixtures/annotation_owner_cpython314.json")).unwrap();
    for expected in reference["cases"].as_array().unwrap() {
        let mut heap = Heap::new();
        let source = expected["source"].as_str().unwrap();
        let is_type = expected["kind"] == "class";
        let owner = if is_type {
            heap.type_object(TypeMetadata {
                name: "C".into(),
                module: "test".into(),
                bases: vec![],
            })
            .unwrap()
        } else {
            heap.module("test").unwrap()
        };
        let _owner = heap.root(Value::Object(owner)).unwrap();
        let generated = function(&heap, "__annotate__");
        heap.set_attr(
            owner,
            if is_type {
                "__annotate_func__"
            } else {
                "__annotate__"
            },
            Value::Object(generated),
        )
        .unwrap();
        if matches!(source, "raw_annotations" | "both") {
            heap.set_attr(
                owner,
                "__annotations__",
                Value::Object(dictionary(&heap, "raw", Value::from(1))),
            )
            .unwrap();
        }
        if matches!(source, "raw_annotate" | "both") {
            heap.set_attr(
                owner,
                "__annotate__",
                Value::Object(function(&heap, "<lambda>")),
            )
            .unwrap();
        }
        if source == "raw_invalid" {
            heap.set_attr(owner, "__annotate__", Value::from(42))
                .unwrap();
        }
        assert_eq!(
            storage(&mut heap, owner),
            expected["before"],
            "before {expected}"
        );
        let operation = expected["operation"].as_str().unwrap();
        let outcome = match operation {
            "set_annotations_dict" => {
                let value = Value::Object(dictionary(&heap, "set", Value::from(2)));
                heap.set_attribute(Value::Object(owner), "__annotations__", value)
            }
            "set_annotations_int" => {
                heap.set_attribute(Value::Object(owner), "__annotations__", Value::from(42))
            }
            "set_annotations_none" => {
                heap.set_attribute(Value::Object(owner), "__annotations__", Value::None)
            }
            "set_annotate_callable" => {
                let value = Value::Object(function(&heap, "custom"));
                heap.set_attribute(Value::Object(owner), "__annotate__", value)
            }
            "set_annotate_none" => {
                heap.set_attribute(Value::Object(owner), "__annotate__", Value::None)
            }
            "del_annotations" => heap.delete_attribute(Value::Object(owner), "__annotations__"),
            "del_annotate" => heap.delete_attribute(Value::Object(owner), "__annotate__"),
            _ => panic!(),
        };
        match outcome {
            Ok(()) => assert!(expected.get("operation_error").is_none()),
            Err(error) => assert_eq!(
                error_json(error),
                expected["operation_error"],
                "operation {expected}"
            ),
        }
        assert_eq!(
            storage(&mut heap, owner),
            expected["after_operation"],
            "operation store {expected}"
        );
        let annotate = get(&mut heap, owner, "__annotate__");
        assert_eq!(
            normalized(&mut heap, annotate),
            expected["get__annotate__"],
            "annotate {expected}"
        );
        let annotations = get(&mut heap, owner, "__annotations__");
        assert_eq!(
            normalized(&mut heap, annotations),
            expected["get__annotations__"],
            "annotations {expected}"
        );
        assert_eq!(
            storage(&mut heap, owner),
            expected["after_get"],
            "after get {expected}"
        );
    }
}

#[test]
fn real_type_dictionary_proxy_aliases_and_classdict_cell_survive_collection() {
    let mut heap = Heap::new();
    let namespace = heap.dict().unwrap();
    let _namespace = heap.root(Value::Object(namespace)).unwrap();
    let cell = heap.cell(Some(Value::Object(namespace))).unwrap();
    heap.dict_set(
        namespace,
        Value::from("__classdictcell__"),
        Value::Object(cell),
    )
    .unwrap();
    heap.dict_set(namespace, Value::from("x"), Value::from(1))
        .unwrap();
    let class = heap
        .type_new("C".into(), "test".into(), vec![], namespace, None, vec![])
        .unwrap();
    let handle = class.get().unwrap().object().unwrap();
    let dictionary = heap.type_dictionary(handle).unwrap();
    assert_ne!(dictionary, namespace);
    assert_eq!(
        heap.cell_get(cell).unwrap(),
        Some(Value::Object(dictionary))
    );
    assert_eq!(heap.get_attr(handle, "__classdictcell__").unwrap(), None);
    let proxy = get(&mut heap, handle, "__dict__").object().unwrap();
    let _proxy = heap.root(Value::Object(proxy)).unwrap();
    assert_eq!(heap.kind(proxy).unwrap(), ObjectKind::MappingProxy);
    assert_eq!(heap.mapping_proxy_dictionary(proxy).unwrap(), dictionary);
    assert_eq!(
        heap.type_of(&Value::Object(proxy)).unwrap(),
        heap.builtin_type(BuiltinType::MappingProxy).unwrap()
    );
    heap.dict_set(dictionary, Value::from("x"), Value::from(2))
        .unwrap();
    assert_eq!(get(&mut heap, handle, "x"), Value::from(2));
    heap.set_attribute(Value::Object(handle), "y", Value::from(3))
        .unwrap();
    assert_eq!(
        heap.dict_get(dictionary, &Value::from("y")).unwrap(),
        Some(Value::from(3))
    );
    heap.delete_attribute(Value::Object(handle), "y").unwrap();
    assert_eq!(heap.dict_get(dictionary, &Value::from("y")).unwrap(), None);
    let error = heap
        .set_attribute(Value::Object(handle), "__dict__", Value::None)
        .unwrap_err();
    assert!(
        heap.error_matches(&error, BuiltinType::AttributeError)
            .unwrap()
    );
    if let RuntimeError::Raised(exception) = error {
        heap.clear_exception(exception).unwrap();
    }
    assert_eq!(heap.type_dictionary(handle).unwrap(), dictionary);
    let iterator = iter_value(&heap, &Value::Object(proxy)).unwrap();
    let _ = next_value(&heap, &iterator.get().unwrap()).unwrap();
    heap.set_attr(handle, "new", Value::from(4)).unwrap();
    assert!(
        matches!(next_value(&heap,&iterator.get().unwrap()),Err(RuntimeError::RuntimeError(message)) if message=="dictionary changed size during iteration")
    );
    heap.collect().unwrap();
    assert_eq!(
        heap.dict_get(
            heap.mapping_proxy_dictionary(proxy).unwrap(),
            &Value::from("new")
        )
        .unwrap(),
        Some(Value::from(4))
    );
    let method = heap.get_attribute(Value::Object(proxy), "copy").unwrap();
    let copied = heap
        .call(method.get().unwrap().object().unwrap(), CallArgs::default())
        .unwrap();
    let copied = copied.get().unwrap().object().unwrap();
    assert_ne!(copied, dictionary);
    assert_eq!(
        heap.dict_items(copied).unwrap(),
        heap.dict_items(dictionary).unwrap()
    );
}

fn evaluating(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    assert_eq!(call.varargs, vec![Value::from(1)]);
    let environment = environment.unwrap();
    let trace = heap
        .get_attr(environment, "calls")?
        .unwrap()
        .object()
        .unwrap();
    heap.list_append(trace, Value::from("evaluate"))?;
    heap.collect()?;
    match heap.get_attr(environment, "mode")?.unwrap() {
        Value::Unicode(mode) if mode.as_ref() == "invalid" => return Ok(Value::from(42)),
        Value::Unicode(mode) if mode.as_ref() == "error" => {
            return Err(heap.raise(
                heap.get_attr(environment, "error")?
                    .unwrap()
                    .object()
                    .unwrap(),
            )?);
        }
        Value::Unicode(mode)
            if mode.as_ref() == "reentrant" && heap.list_items(trace)?.len() == 1 =>
        {
            let owner = heap.get_attr(environment, "owner")?.unwrap();
            heap.get_attribute(owner, "__annotations__")?;
        }
        Value::Unicode(mode) if mode.as_ref() == "cycle" => {
            let owner = heap.get_attr(environment, "owner")?.unwrap();
            return heap.get_attribute(owner, "__annotations__")?.get();
        }
        _ => {}
    }
    Ok(Value::Object(dictionary(
        heap,
        "count",
        Value::from(heap.list_items(trace)?.len() as i64),
    )))
}
fn evaluator(heap: &Heap, owner: ObjectHandle) -> (ObjectHandle, ObjectHandle) {
    let environment = heap.module("evaluate_environment").unwrap();
    let _environment = heap.root(Value::Object(environment)).unwrap();
    heap.set_attr(environment, "owner", Value::Object(owner))
        .unwrap();
    heap.set_attr(environment, "mode", Value::from("ok"))
        .unwrap();
    heap.set_attr(
        environment,
        "calls",
        Value::Object(heap.list(vec![]).unwrap()),
    )
    .unwrap();
    let function = heap
        .function(NativeFunction {
            code: evaluating,
            environment: Some(environment),
            metadata: FunctionMetadata {
                name: "evaluate".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    (function, environment)
}
#[test]
fn annotation_callbacks_retry_without_caching_errors_and_allow_conditional_reentry() {
    for is_type in [false, true] {
        let mut heap = Heap::new();
        let owner = if is_type {
            heap.type_object(TypeMetadata {
                name: "C".into(),
                module: "test".into(),
                bases: vec![],
            })
            .unwrap()
        } else {
            heap.module("test").unwrap()
        };
        let _owner = heap.root(Value::Object(owner)).unwrap();
        let (function, environment) = evaluator(&heap, owner);
        heap.set_attribute(
            Value::Object(owner),
            "__annotate__",
            Value::Object(function),
        )
        .unwrap();
        heap.set_attr(environment, "mode", Value::from("invalid"))
            .unwrap();
        assert!(
            matches!(heap.get_attribute(Value::Object(owner),"__annotations__"),Err(RuntimeError::TypeError(message)) if message=="__annotate__ returned non-dict of type 'int'")
        );
        let cache = if is_type {
            "__annotations_cache__"
        } else {
            "__annotations__"
        };
        assert!(heap.get_attr(owner, cache).unwrap().is_none());
        let exception = heap
            .builtin_exception(BuiltinType::ValueError, vec![Value::from("failure")], None)
            .unwrap();
        heap.set_attr(environment, "error", Value::Object(exception))
            .unwrap();
        heap.set_attr(environment, "mode", Value::from("error"))
            .unwrap();
        assert!(
            matches!(heap.get_attribute(Value::Object(owner),"__annotations__"),Err(RuntimeError::Raised(value)) if value==exception)
        );
        heap.clear_exception(exception).unwrap();
        assert!(heap.get_attr(owner, cache).unwrap().is_none());
        heap.set_attr(environment, "mode", Value::from("reentrant"))
            .unwrap();
        heap.set_attr(
            environment,
            "calls",
            Value::Object(heap.list(vec![]).unwrap()),
        )
        .unwrap();
        let result = get(&mut heap, owner, "__annotations__");
        assert_eq!(
            normalized(&mut heap, result.clone()),
            json!({"dict":{"count":2}})
        );
        assert_eq!(get(&mut heap, owner, "__annotations__"), result);
        heap.set_attribute(
            Value::Object(owner),
            "__annotate__",
            Value::Object(function),
        )
        .unwrap();
        heap.set_attr(environment, "mode", Value::from("cycle"))
            .unwrap();
        assert!(
            matches!(heap.get_attribute(Value::Object(owner),"__annotations__"),Err(RuntimeError::Unsupported(message)) if message.contains("recursion safety limit"))
        );
        assert!(heap.get_attr(owner, cache).unwrap().is_none());
        heap.set_attr(environment, "mode", Value::from("ok"))
            .unwrap();
        assert!(get(&mut heap, owner, "__annotations__").object().is_some());
    }
}
fn spec_flag(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let trace = heap
        .get_attr(environment.unwrap(), "calls")?
        .unwrap()
        .object()
        .unwrap();
    heap.list_append(trace, Value::from("initializing"))?;
    heap.collect()?;
    let instance = call.varargs[0].object().unwrap();
    if let Some(Value::Object(error)) = heap.get_attr(instance, "error")? {
        return Err(heap.raise(error)?);
    }
    Ok(heap.get_attr(instance, "flag")?.unwrap())
}
#[test]
fn module_initializing_uses_actual_spec_callback_before_evaluation_and_does_not_cache() {
    let mut heap = Heap::new();
    let owner = heap.module("test").unwrap();
    let _owner = heap.root(Value::Object(owner)).unwrap();
    let (function, environment) = evaluator(&heap, owner);
    heap.set_attribute(
        Value::Object(owner),
        "__annotate__",
        Value::Object(function),
    )
    .unwrap();
    let spec_class = heap
        .type_object(TypeMetadata {
            name: "Spec".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let _class = heap.root(Value::Object(spec_class)).unwrap();
    let getter = heap
        .function(NativeFunction {
            code: spec_flag,
            environment: Some(environment),
            metadata: FunctionMetadata {
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    let property = heap
        .property(Value::Object(getter), Value::None, Value::None, Value::None)
        .unwrap();
    heap.set_attr(spec_class, "_initializing", Value::Object(property))
        .unwrap();
    let spec = heap.instance(spec_class).unwrap();
    heap.set_attr(spec, "flag", Value::Bool(true)).unwrap();
    heap.set_attr(owner, "__spec__", Value::Object(spec))
        .unwrap();
    let first = get(&mut heap, owner, "__annotations__");
    let _first = heap.root(first.clone()).unwrap();
    let second = get(&mut heap, owner, "__annotations__");
    assert_ne!(first, second);
    assert!(heap.get_attr(owner, "__annotations__").unwrap().is_none());
    let calls = heap
        .get_attr(environment, "calls")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(
        heap.list_items(calls).unwrap(),
        vec![
            Value::from("initializing"),
            Value::from("evaluate"),
            Value::from("initializing"),
            Value::from("evaluate")
        ]
    );
    heap.set_attr(spec, "flag", Value::Bool(false)).unwrap();
    let cached = get(&mut heap, owner, "__annotations__");
    assert_eq!(get(&mut heap, owner, "__annotations__"), cached);
    heap.delete_attribute(Value::Object(owner), "__annotations__")
        .unwrap();
    heap.set_attribute(
        Value::Object(owner),
        "__annotate__",
        Value::Object(function),
    )
    .unwrap();
    let exception = heap
        .builtin_exception(
            BuiltinType::ValueError,
            vec![Value::from("spec failure")],
            None,
        )
        .unwrap();
    heap.set_attr(spec, "error", Value::Object(exception))
        .unwrap();
    assert!(
        matches!(heap.get_attribute(Value::Object(owner),"__annotations__"),Err(RuntimeError::Raised(value)) if value==exception)
    );
    heap.clear_exception(exception).unwrap();
    assert!(heap.get_attr(owner, "__annotations__").unwrap().is_none());
}
#[test]
fn managed_qualname_is_consumed_and_annotation_storage_is_owned_without_base_fallback() {
    let mut heap = Heap::new();
    let namespace = heap.dict().unwrap();
    let _namespace = heap.root(Value::Object(namespace)).unwrap();
    heap.dict_set(
        namespace,
        Value::from("__qualname__"),
        Value::from("Outer.C"),
    )
    .unwrap();
    heap.dict_set(namespace, Value::from("__name__"), Value::from("raw_name"))
        .unwrap();
    let class = heap
        .type_new("C".into(), "test".into(), vec![], namespace, None, vec![])
        .unwrap();
    let class = class.get().unwrap().object().unwrap();
    let _class = heap.root(Value::Object(class)).unwrap();
    assert_eq!(
        get(&mut heap, class, "__qualname__"),
        Value::from("Outer.C")
    );
    assert_eq!(get(&mut heap, class, "__name__"), Value::from("C"));
    assert_eq!(heap.get_attr(class, "__qualname__").unwrap(), None);
    assert_eq!(
        heap.get_attr(class, "__name__").unwrap(),
        Some(Value::from("raw_name"))
    );
    heap.set_attribute(Value::Object(class), "__qualname__", Value::from("Changed"))
        .unwrap();
    assert_eq!(heap.type_qualname(class).unwrap(), "Changed");
    assert_eq!(
        heap.dict_get(
            heap.type_dictionary(class).unwrap(),
            &Value::from("__qualname__")
        )
        .unwrap(),
        None
    );
    heap.set_attribute(Value::Object(class), "__annotations__", Value::from(42))
        .unwrap();
    let child = heap
        .type_object(TypeMetadata {
            name: "Child".into(),
            module: "test".into(),
            bases: vec![class],
        })
        .unwrap();
    let _child = heap.root(Value::Object(child)).unwrap();
    let value = get(&mut heap, child, "__annotations__");
    assert_eq!(normalized(&mut heap, value), json!({"dict":{}}));
    let int = heap.builtin_type(BuiltinType::Int).unwrap();
    assert!(matches!(
        heap.get_attribute(Value::Object(int), "__annotations__"),
        Err(RuntimeError::AttributeMissing { .. })
    ));
    assert!(
        heap.get_attr(int, "__annotations_cache__")
            .unwrap()
            .is_none()
    );
}
