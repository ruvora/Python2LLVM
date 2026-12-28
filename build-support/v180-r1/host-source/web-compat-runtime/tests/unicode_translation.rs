use num_bigint::BigInt;
use num_traits::ToPrimitive;
use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};

fn args(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn decode(heap: &Heap, data: &Json) -> Value {
    match data["kind"].as_str().unwrap() {
        "none" => Value::None,
        "bool" => Value::Bool(data["value"].as_bool().unwrap()),
        "int" => Value::Int(data["value"].as_str().unwrap().parse::<BigInt>().unwrap()),
        "float" => Value::Float(data["value"].as_f64().unwrap()),
        "str" => Value::from(data["value"].as_str().unwrap()),
        "bytes" => Value::from(
            data["value"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n.as_u64().unwrap() as u8)
                .collect::<Vec<_>>(),
        ),
        "list" | "tuple" => {
            let values = data["value"]
                .as_array()
                .unwrap()
                .iter()
                .map(|value| decode(heap, value))
                .collect();
            Value::Object(if data["kind"] == "list" {
                heap.list(values).unwrap()
            } else {
                heap.tuple(values).unwrap()
            })
        }
        "dict" => {
            let dictionary = heap.dict().unwrap();
            for pair in data["value"].as_array().unwrap() {
                heap.dict_set(dictionary, decode(heap, &pair[0]), decode(heap, &pair[1]))
                    .unwrap();
            }
            Value::Object(dictionary)
        }
        _ => panic!("unrecognized tagged value: {data}"),
    }
}
fn encode(value: Value) -> Json {
    match value {
        Value::None => json!({"kind":"none"}),
        Value::Bool(value) => json!({"kind":"bool","value":value}),
        Value::Int(value) => json!({"kind":"int","value":value.to_string()}),
        Value::Float(value) => json!({"kind":"float","value":value}),
        Value::Unicode(value) => json!({"kind":"str","value":value.as_ref()}),
        other => panic!("unrecognized returned value: {other:?}"),
    }
}
fn observe(heap: &Heap, result: RuntimeResult<Value>) -> Json {
    match result {
        Ok(Value::Unicode(text)) => json!({"value":text.as_ref()}),
        Ok(Value::Object(dictionary)) if heap.kind(dictionary) == Ok(ObjectKind::Dict) => {
            json!({"dict_entries":heap.dict_items(dictionary).unwrap().into_iter().map(|(k,v)|json!([encode(k),encode(v)])).collect::<Vec<_>>()})
        }
        Ok(other) => panic!("unexpected result: {other:?}"),
        Err(error) => {
            let RuntimeError::Raised(exception) = heap.prepare_error(error).unwrap() else {
                panic!("expected typed error")
            };
            let class = heap.type_of(&Value::Object(exception)).unwrap();
            let result = json!({"error":heap.type_metadata(class).unwrap().name,"message":string_value(heap,&Value::Object(exception)).unwrap()});
            heap.clear_exception(exception).unwrap();
            result
        }
    }
}
fn invoke(heap: &Heap, receiver: Value, name: &str, values: Vec<Value>) -> RuntimeResult<Value> {
    let mut heap = heap.clone();
    let function = heap.get_attribute(receiver, name)?;
    heap.call_value(function.get()?, args(values))?.get()
}
fn mapping_get(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let state = environment.unwrap();
    let key = call.get("key").unwrap().clone();
    let events = heap.get_attr(state, "events")?.unwrap().object().unwrap();
    heap.list_append(events, key.clone())?;
    heap.collect()?;
    let mode = heap.get_attr(state, "mode")?.unwrap();
    if mode == Value::from("changing") {
        return Ok(if heap.list_items(events)?.len() == 1 {
            Value::from("XY")
        } else {
            Value::from("Z")
        });
    }
    if mode == Value::from("delete-lookahead") {
        return Ok(if key == Value::from(97i64) {
            Value::None
        } else {
            Value::from("Z")
        });
    }
    let table = heap.get_attr(state, "table")?.unwrap().object().unwrap();
    if let Some(value) = heap.dict_get(table, &key)? {
        return Ok(value);
    }
    let Value::Unicode(missing) = heap.get_attr(state, "missing")?.unwrap() else {
        unreachable!()
    };
    let class = match missing.as_ref() {
        "KeyError" => BuiltinType::KeyError,
        "IndexError" => BuiltinType::IndexError,
        "LookupError" => BuiltinType::LookupError,
        "AttributeError" => BuiltinType::AttributeError,
        "ValueError" => BuiltinType::ValueError,
        _ => unreachable!(),
    };
    let value = match class {
        BuiltinType::KeyError => key,
        BuiltinType::IndexError | BuiltinType::LookupError => Value::from("missing"),
        _ => Value::from("callback"),
    };
    let exception = heap.builtin_exception(class, vec![value], None)?;
    Err(heap.raise(exception)?)
}
fn mapping(heap: &Heap, row: &Json) -> (RootGuard, ObjectHandle) {
    let state = heap.module("translation_callback_state").unwrap();
    let state_root = heap.root(Value::Object(state)).unwrap();
    let events = heap.list(vec![]).unwrap();
    heap.set_attr(state, "events", Value::Object(events))
        .unwrap();
    heap.set_attr(
        state,
        "mode",
        Value::from(row["operation"].as_str().unwrap()),
    )
    .unwrap();
    if row["operation"] == "translate" {
        let table = heap.dict().unwrap();
        for pair in row["table"].as_array().unwrap() {
            heap.dict_set(
                table,
                Value::from(pair[0].as_i64().unwrap()),
                decode(heap, &pair[1]),
            )
            .unwrap();
        }
        heap.set_attr(state, "table", Value::Object(table)).unwrap();
        heap.set_attr(
            state,
            "missing",
            Value::from(row["missing"].as_str().unwrap()),
        )
        .unwrap();
    }
    let class = heap
        .type_object(TypeMetadata {
            name: "Mapping".into(),
            module: "translation_test".into(),
            bases: vec![],
        })
        .unwrap();
    let function = heap
        .function(NativeFunction {
            code: mapping_get,
            environment: Some(state),
            metadata: FunctionMetadata {
                name: "__getitem__".into(),
                signature: Signature {
                    parameters: vec![
                        Parameter::required("self", ParameterKind::PositionalOnly),
                        Parameter::required("key", ParameterKind::PositionalOnly),
                    ],
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.set_attr(class, "__getitem__", Value::Object(function))
        .unwrap();
    let receiver = heap.instance(class).unwrap();
    let receiver = heap.root(Value::Object(receiver)).unwrap();
    drop(state_root);
    (receiver, events)
}
#[test]
fn unicode_translation_matches_476_cpython_cases_with_callback_gc_and_exact_lookup_order() {
    let reference: Json =
        serde_json::from_str(include_str!("fixtures/unicode_translation_cpython314.json")).unwrap();
    let mut count = 0;
    for row in reference["cases"].as_array().unwrap() {
        let operation = row["operation"].as_str().unwrap_or("");
        if !matches!(
            operation,
            "translate" | "changing" | "delete-lookahead" | "nonmapping" | "maketrans-reference"
        ) {
            continue;
        }
        let heap = Heap::new();
        let mut expected = row.clone();
        let mut events = None;
        let result = if operation == "maketrans-reference" {
            let tuple = decode(&heap, &row["args"]);
            let values = heap.tuple_items(tuple.object().unwrap()).unwrap();
            let class = heap.builtin_type(BuiltinType::Str).unwrap();
            invoke(&heap, Value::Object(class), "maketrans", values)
        } else if operation == "nonmapping" {
            heap.unicode_translate("a", decode(&heap, &row["table"]))
                .map(Value::from)
        } else {
            let (table, event_list) = mapping(&heap, row);
            events = Some(event_list);
            heap.unicode_translate(row["text"].as_str().unwrap(), table.get().unwrap())
                .map(Value::from)
        };
        let actual = observe(&heap, result);
        for key in ["value", "dict_entries", "error", "message"] {
            if let Some(value) = actual.get(key) {
                assert_eq!(&expected[key], value, "{}: {key}", row["case"]);
                expected.as_object_mut().unwrap().remove(key);
            }
        }
        assert!(
            expected.get("value").is_none()
                && expected.get("dict_entries").is_none()
                && expected.get("error").is_none()
                && expected.get("message").is_none(),
            "incomplete observation: {row}"
        );
        let observed = events
            .map(|events| {
                heap.list_items(events)
                    .unwrap()
                    .into_iter()
                    .map(|v| match v {
                        Value::Int(n) => n.to_i64().unwrap(),
                        _ => unreachable!(),
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        assert_eq!(
            json!(observed),
            row["events"],
            "{}: event order",
            row["case"]
        );
        count += 1;
    }
    assert_eq!(count, 476);
}

#[test]
fn actual_staticmethod_and_method_descriptor_identity_keyword_errors_and_exact_dict_gate() {
    let heap = Heap::new();
    let class = heap.builtin_type(BuiltinType::Str).unwrap();
    let raw = heap.get_attr(class, "maketrans").unwrap().unwrap();
    assert_eq!(
        heap.kind(raw.object().unwrap()).unwrap(),
        ObjectKind::StaticMethod
    );
    let mut access = heap.clone();
    let function = access
        .get_attribute(Value::Object(class), "maketrans")
        .unwrap();
    let bound = access
        .get_attribute(Value::from("abc"), "maketrans")
        .unwrap();
    assert_eq!(function.get().unwrap(), bound.get().unwrap());
    for name in ["__self__", "__module__"] {
        assert_eq!(
            access
                .get_attribute(function.get().unwrap(), name)
                .unwrap()
                .get()
                .unwrap(),
            Value::None
        );
    }
    let translate = access
        .get_attribute(Value::Object(class), "translate")
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(
        heap.kind(translate.object().unwrap()).unwrap(),
        ObjectKind::MethodDescriptor
    );
    assert_eq!(heap.get_attr(class, "translate").unwrap(), Some(translate));
    for (receiver, name, keyword) in [
        (Value::Object(class), "maketrans", "x"),
        (Value::from("a"), "translate", "table"),
    ] {
        let function = access.get_attribute(receiver, name).unwrap();
        let dictionary = heap.dict().unwrap();
        let result = access
            .call_value(
                function.get().unwrap(),
                CallArgs {
                    arguments: vec![Argument::Keyword(keyword.into(), Value::Object(dictionary))],
                },
            )
            .and_then(|v| v.get());
        assert_eq!(
            observe(&heap, result),
            json!({"error":"TypeError","message":format!("str.{name}() takes no keyword arguments")})
        );
    }
    let namespace = heap.dict().unwrap();
    let subclass = access
        .type_new(
            "D".into(),
            "test".into(),
            vec![heap.builtin_type(BuiltinType::Dict).unwrap()],
            namespace,
            None,
            vec![],
        )
        .unwrap();
    let dictionary = access
        .call_value(subclass.get().unwrap(), CallArgs::default())
        .unwrap();
    assert_eq!(
        observe(
            &heap,
            invoke(
                &heap,
                Value::Object(class),
                "maketrans",
                vec![dictionary.get().unwrap()]
            )
        ),
        json!({"error":"TypeError","message":"if you give only one argument to maketrans it must be a dict"})
    );
}

#[test]
fn translation_callbacks_and_original_integer_keys_have_finite_actual_gc_ownership() {
    let heap = Heap::new();
    let weak = heap
        .native_host_scope(|heap| {
            let row = json!({"operation":"changing"});
            let (mapping, _) = mapping(heap, &row);
            let weak = heap.weak_reference(mapping.get()?.object().unwrap())?;
            assert_eq!(heap.unicode_translate("aba", mapping.get()?)?, "ZZZ");
            Ok(weak)
        })
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.weak_reference_target(weak.get().unwrap().object().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );

    let (table, key, payload) = heap
        .native_host_scope(|heap| {
            let mut access = heap.clone();
            let namespace = heap.dict()?;
            let integer = access.type_new(
                "I".into(),
                "test".into(),
                vec![heap.builtin_type(BuiltinType::Int)?],
                namespace,
                None,
                vec![],
            )?;
            let key = access.call_value(integer.get()?, args(vec![Value::from(97i64)]))?;
            let key_handle = key.get()?.object().unwrap();
            let payload = heap.list(vec![Value::from("unchecked value")])?;
            let source = heap.dict()?;
            heap.dict_set(source, key.get()?, Value::Object(payload))?;
            let table = invoke(
                heap,
                Value::Object(heap.builtin_type(BuiltinType::Str)?),
                "maketrans",
                vec![Value::Object(source)],
            )?;
            let table = heap.root(table)?;
            assert_eq!(
                heap.dict_items(table.get()?.object().unwrap())?,
                vec![(key.get()?, Value::Object(payload))]
            );
            Ok((table, key_handle, payload))
        })
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.kind(key).unwrap(), ObjectKind::IntSubclass);
    assert_eq!(heap.kind(payload).unwrap(), ObjectKind::List);
    drop(table);
    heap.collect().unwrap();
    for value in [key, payload] {
        assert!(matches!(
            heap.kind(value),
            Err(RuntimeError::StaleHandle(_))
        ));
    }
    let table = heap.dict().unwrap();
    heap.dict_set(table, Value::from(97i64), Value::from(0xd800i64))
        .unwrap();
    assert!(matches!(
        heap.unicode_translate("a", Value::Object(table)),
        Err(RuntimeError::Unsupported(
            "lone-surrogate Unicode translation output is not representable"
        ))
    ));
}
