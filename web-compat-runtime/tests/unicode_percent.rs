use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};
fn value(heap: &Heap, raw: &Json) -> Value {
    match raw {
        Json::Null => Value::None,
        Json::Bool(b) => Value::Bool(*b),
        Json::String(s) => Value::from(s.clone()),
        Json::Number(n) => match n.as_i64() {
            Some(n) => Value::from(n),
            None => Value::Float(n.as_f64().unwrap()),
        },
        Json::Array(a) => Value::Object(
            heap.list(a.iter().map(|v| value(heap, v)).collect())
                .unwrap(),
        ),
        Json::Object(map) => {
            if let Some(n) = map.get("int") {
                Value::Int(n.as_str().unwrap().parse().unwrap())
            } else if let Some(n) = map.get("float") {
                Value::Float(n.as_str().unwrap().parse().unwrap())
            } else if let Some(n) = map.get("bytes") {
                Value::from(
                    n.as_array()
                        .unwrap()
                        .iter()
                        .map(|n| n.as_u64().unwrap() as u8)
                        .collect::<Vec<_>>(),
                )
            } else if let Some(pairs) = map.get("dict") {
                let dict = heap.dict().unwrap();
                for pair in pairs.as_array().unwrap() {
                    heap.dict_set(dict, value(heap, &pair[0]), value(heap, &pair[1]))
                        .unwrap();
                }
                Value::Object(dict)
            } else {
                Value::Object(
                    heap.tuple(
                        map["tuple"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|v| value(heap, v))
                            .collect(),
                    )
                    .unwrap(),
                )
            }
        }
    }
}
fn error_json(heap: &Heap, error: RuntimeError) -> Json {
    if let RuntimeError::Unsupported(message) = error {
        return json!({"unsupported":message});
    }
    let RuntimeError::Raised(h) = heap.prepare_error(error).unwrap() else {
        panic!()
    };
    let row = json!({"error":heap.exception_info(h).unwrap().type_name,"message":string_value(heap,&Value::Object(h)).unwrap()});
    heap.clear_exception(h).unwrap();
    row
}
pub fn observations() -> Json {
    let cases: Vec<Json> =
        serde_json::from_str(include_str!("fixtures/unicode_percent_cases.json")).unwrap();
    let rows: Vec<Json> = cases
        .iter()
        .map(|case| {
            let heap = Heap::new();
            let arguments = value(&heap, &case["args"]);
            match unicode_percent_format(&heap, case["fmt"].as_str().unwrap(), arguments) {
                Ok(s) => json!({"ok":s}),
                Err(e) => error_json(&heap, e),
            }
        })
        .collect();
    json!(rows)
}
#[test]
fn unicode_percent_primitive_mapping_tuple_flags_and_errors_match_cpython() {
    let cases: Vec<Json> =
        serde_json::from_str(include_str!("fixtures/unicode_percent_cases.json")).unwrap();
    let expected: Vec<Json> =
        serde_json::from_str(include_str!("fixtures/unicode_percent_expected.json")).unwrap();
    let actual = observations();
    for (i, ((actual, expected), case)) in actual
        .as_array()
        .unwrap()
        .iter()
        .zip(expected.iter())
        .zip(cases.iter())
        .enumerate()
    {
        if actual.get("unsupported").is_some() {
            assert_eq!(
                case["boundary"], true,
                "unexpected boundary at {i}: {case:?} -> {actual:?}"
            );
        } else {
            assert_eq!(actual, expected, "case {i}: {case:?}");
        }
    }
}

fn callback(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let values = heap.tuple_items(environment.unwrap())?;
    let env = values[0].object().unwrap();
    let Value::Unicode(name) = &values[1] else {
        panic!()
    };
    let log = heap.get_attr(env, "log")?.unwrap().object().unwrap();
    let label = if name.as_ref() == "getitem" {
        let Value::Unicode(key) = &call.varargs[1] else {
            panic!()
        };
        format!("get:{key}")
    } else {
        name.to_string()
    };
    heap.list_append(log, Value::from(label))?;
    if let Some(Value::Object(error)) = heap.get_attr(env, "raise")? {
        return Err(heap.raise(error)?);
    }
    let value = if name.as_ref() == "getitem" {
        let value = heap.get_attr(env, "result")?.unwrap();
        if heap.get_attr(env, "delete_result")? == Some(Value::Bool(true)) {
            heap.remove_attr(env, "result")?;
        }
        value
    } else {
        heap.get_attr(env, name)?.unwrap()
    };
    heap.collect()?;
    Ok(value)
}
fn method(heap: &Heap, env: ObjectHandle, name: &str) -> ObjectHandle {
    let env = heap
        .tuple(vec![Value::Object(env), Value::from(name)])
        .unwrap();
    heap.function(NativeFunction {
        code: callback,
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
fn callback_fixture(heap: &Heap) -> (ObjectHandle, ObjectHandle, ObjectHandle) {
    let env = heap.module("percent_fixture").unwrap();
    heap.set_attr(env, "log", Value::Object(heap.list(vec![]).unwrap()))
        .unwrap();
    for (name, value) in [
        ("str", Value::from("é")),
        ("repr", Value::from("'é'")),
        ("int", Value::from(7i64)),
        ("index", Value::from(65i64)),
        ("float", Value::Float(1.25)),
    ] {
        heap.set_attr(env, name, value).unwrap();
    }
    let make = |name: &str| {
        heap.type_object(TypeMetadata {
            name: name.into(),
            module: "__main__".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
        })
        .unwrap()
    };
    let class = make("Item");
    heap.clone()
        .set_attribute(
            Value::Object(class),
            "__qualname__",
            Value::from("callback_oracle.<locals>.Item"),
        )
        .unwrap();
    for name in ["str", "repr", "int", "index", "float"] {
        let f = method(heap, env, name);
        heap.set_attr(class, &format!("__{name}__"), Value::Object(f))
            .unwrap();
    }
    let item = heap.instance(class).unwrap();
    let class = make("Mapping");
    let f = method(heap, env, "getitem");
    heap.set_attr(class, "__getitem__", Value::Object(f))
        .unwrap();
    let mapping = heap.instance(class).unwrap();
    heap.set_attr(env, "result", Value::Object(item)).unwrap();
    (env, item, mapping)
}
fn callback_logs(heap: &Heap, env: ObjectHandle) -> Json {
    json!(
        heap.list_items(
            heap.get_attr(env, "log")
                .unwrap()
                .unwrap()
                .object()
                .unwrap()
        )
        .unwrap()
        .into_iter()
        .map(|value| {
            let Value::Unicode(s) = value else { panic!() };
            s.to_string()
        })
        .collect::<Vec<_>>()
    )
}
pub fn callback_observations() -> Json {
    let heap = Heap::new();
    let (env, item, mapping) = callback_fixture(&heap);
    let _roots = [
        heap.root(Value::Object(env)).unwrap(),
        heap.root(Value::Object(item)).unwrap(),
        heap.root(Value::Object(mapping)).unwrap(),
    ];
    let mut rows = Vec::new();
    let cases = [
        (
            "%s %r %a",
            Value::Object(heap.tuple(vec![Value::Object(item); 3]).unwrap()),
        ),
        (
            "%d %x %f %c",
            Value::Object(heap.tuple(vec![Value::Object(item); 4]).unwrap()),
        ),
        (
            "%s %*s",
            Value::Object(
                heap.tuple(vec![
                    Value::Object(item),
                    Value::Object(item),
                    Value::from("x"),
                ])
                .unwrap(),
            ),
        ),
        ("%s %", Value::Object(item)),
        ("%(x)..s", Value::Object(mapping)),
        ("%(x)s %(y)s", Value::Object(mapping)),
        ("%(x)*s", Value::Object(mapping)),
    ];
    let _cases = cases
        .iter()
        .map(|(_, value)| heap.root(value.clone()).unwrap())
        .collect::<Vec<_>>();
    for (fmt, args) in cases {
        heap.list_replace(
            heap.get_attr(env, "log")
                .unwrap()
                .unwrap()
                .object()
                .unwrap(),
            vec![],
        )
        .unwrap();
        let result = match unicode_percent_format(&heap, fmt, args) {
            Ok(s) => json!({"ok":s}),
            Err(e) => error_json(&heap, e),
        };
        rows.push(json!({"outcome":result,"log":callback_logs(&heap,env)}));
    }
    for (fmt, kind) in [
        ("%d", BuiltinType::TypeError),
        ("%d", BuiltinType::ValueError),
        ("%f", BuiltinType::TypeError),
        ("%c", BuiltinType::TypeError),
    ] {
        heap.list_replace(
            heap.get_attr(env, "log")
                .unwrap()
                .unwrap()
                .object()
                .unwrap(),
            vec![],
        )
        .unwrap();
        let original = heap
            .builtin_exception(kind, vec![Value::from("original")], None)
            .unwrap();
        heap.set_attr(env, "raise", Value::Object(original))
            .unwrap();
        let e = unicode_percent_format(&heap, fmt, Value::Object(item)).unwrap_err();
        let same = e == RuntimeError::Raised(original);
        let result = error_json(&heap, e);
        rows.push(json!({"outcome":result,"same":same,"log":callback_logs(&heap,env)}));
    }
    heap.remove_attr(env, "raise").unwrap();
    heap.list_replace(
        heap.get_attr(env, "log")
            .unwrap()
            .unwrap()
            .object()
            .unwrap(),
        vec![],
    )
    .unwrap();
    heap.set_attr(env, "delete_result", Value::Bool(true))
        .unwrap();
    let text = unicode_percent_format(&heap, "%(x)s", Value::Object(mapping)).unwrap();
    rows.push(json!({"outcome":{"ok":text},"removed":heap.get_attr(env,"result").unwrap().is_none(),"log":callback_logs(&heap,env)}));
    json!(rows)
}
#[test]
fn percent_callbacks_are_streamed_rooted_and_preserve_or_replace_language_errors_exactly() {
    let rows = callback_observations();
    assert_eq!(
        rows[0],
        json!({"outcome":{"ok":"é 'é' '\\xe9'"},"log":["str","repr","repr"]})
    );
    assert_eq!(
        rows[1],
        json!({"outcome":{"ok":"7 41 1.250000 A"},"log":["int","index","float","index"]})
    );
    assert_eq!(rows[2]["log"], json!(["str"]));
    assert_eq!(rows[3]["log"], json!(["str"]));
    assert_eq!(rows[4]["log"], json!(["get:x"]));
    assert_eq!(rows[5]["log"], json!(["get:x", "str", "get:y", "str"]));
    assert_eq!(rows[6]["log"], json!(["get:x"]));
    assert_eq!(rows[7]["same"], false);
    assert_eq!(rows[8]["same"], true);
    assert_eq!(rows[9]["same"], true);
    assert_eq!(rows[10]["same"], false);
    assert_eq!(
        rows[11],
        json!({"outcome":{"ok":"é"},"removed":true,"log":["get:x","str"]})
    );
}
#[test]
fn percent_allocation_boundary_still_observes_numeric_conversion_and_star_is_not_index_protocol() {
    let heap = Heap::new();
    let (env, item, _) = callback_fixture(&heap);
    let _item = heap.root(Value::Object(item)).unwrap();
    assert!(matches!(
        unicode_percent_format(&heap, "%1000001d", Value::Object(item)),
        Err(RuntimeError::Unsupported(_))
    ));
    assert_eq!(callback_logs(&heap, env), json!(["int"]));
    heap.list_replace(
        heap.get_attr(env, "log")
            .unwrap()
            .unwrap()
            .object()
            .unwrap(),
        vec![],
    )
    .unwrap();
    let args = heap
        .tuple(vec![Value::Object(item), Value::from("x")])
        .unwrap();
    assert!(
        matches!(unicode_percent_format(&heap,"%*s",Value::Object(args)),Err(RuntimeError::TypeError(message))if message=="* wants int")
    );
    assert_eq!(callback_logs(&heap, env), json!([]));
}
