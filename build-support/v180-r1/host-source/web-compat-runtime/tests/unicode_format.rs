use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};
fn value(heap: &Heap, raw: &Json) -> Value {
    match raw {
        Json::Null => Value::None,
        Json::Bool(b) => Value::Bool(*b),
        Json::String(s) => Value::from(s.clone()),
        Json::Number(n) => Value::from(n.as_i64().unwrap()),
        Json::Array(a) => Value::Object(
            heap.list(a.iter().map(|v| value(heap, v)).collect())
                .unwrap(),
        ),
        Json::Object(map) => {
            if let Some(pairs) = map.get("dict") {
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
pub fn observations() -> Json {
    let cases: Vec<Json> =
        serde_json::from_str(include_str!("fixtures/unicode_format_cases.json")).unwrap();
    let mut rows = Vec::new();
    for case in cases {
        let heap = Heap::new();
        let args = case["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| value(&heap, v))
            .collect::<Vec<_>>();
        let kwargs = case["kwargs"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), value(&heap, v)))
            .collect::<Vec<_>>();
        match unicode_format(&heap, case["fmt"].as_str().unwrap(), &args, &kwargs) {
            Ok(text) => rows.push(json!({"ok":text})),
            Err(error) => {
                let error = heap.prepare_error(error).unwrap();
                if let RuntimeError::Unsupported(message) = error {
                    rows.push(json!({"unsupported":message}));
                    continue;
                }
                let RuntimeError::Raised(handle) = error else {
                    panic!("{error:?}")
                };
                rows.push(json!({"error":heap.exception_info(handle).unwrap().type_name,"message":string_value(&heap,&Value::Object(handle)).unwrap()}));
                heap.clear_exception(handle).unwrap();
            }
        }
    }
    json!(rows)
}
#[test]
fn native_format_fields_numbering_unicode_decimals_braces_and_errors_match_python() {
    let expected: Json =
        serde_json::from_str(include_str!("fixtures/unicode_format_expected.json")).unwrap();
    let actual = observations();
    let unsupported = actual
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row.get("unsupported").is_some())
        .count();
    assert_eq!(
        unsupported, 1,
        "underlying primitive attribute support boundary changed"
    );
    // String attribute absence is now a genuine AttributeError, while the
    // separately unported primitive int.real getter keeps its boundary.
    assert_eq!(actual[34],expected[34]);
    assert!(actual[33].get("unsupported").is_some());
    for (actual, expected) in actual
        .as_array()
        .unwrap()
        .iter()
        .zip(expected.as_array().unwrap())
    {
        if actual.get("unsupported").is_none() {
            assert_eq!(actual, expected);
        }
    }
}

fn log(heap: &Heap, env: ObjectHandle, text: &str) -> RuntimeResult<()> {
    heap.list_append(
        heap.get_attr(env, "log")?.unwrap().object().unwrap(),
        Value::from(text),
    )
}
fn get_field(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "get")?;
    heap.collect()?;
    Ok(call.varargs[0].clone())
}
fn to_string(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    log(heap, env.unwrap(), "str")?;
    heap.collect()?;
    Ok(Value::from("X"))
}
fn object_format(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let Value::Unicode(spec) = &call.varargs[1] else {
        panic!()
    };
    log(heap, env, &format!("format:{spec}"))?;
    heap.collect()?;
    if let Some(Value::Object(error)) = heap.get_attr(env, "raise")? {
        return Err(heap.raise(error)?);
    }
    Ok(Value::from(format!("O{spec}")))
}
fn width_format(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    log(heap, env.unwrap(), "width")?;
    heap.collect()?;
    Ok(Value::from("4"))
}
fn function(heap: &Heap, code: NativeCode, env: ObjectHandle) -> ObjectHandle {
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
fn callback_fixture(heap: &mut Heap) -> (ObjectHandle, ObjectHandle, ObjectHandle, ObjectHandle) {
    let env = heap.module("format_fixture").unwrap();
    let log = heap.list(vec![]).unwrap();
    heap.set_attr(env, "log", Value::Object(log)).unwrap();
    let object = heap.builtin_type(BuiltinType::Object).unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "Item".into(),
            module: "__main__".into(),
            bases: vec![object],
        })
        .unwrap();
    for (name, code) in [
        ("__str__", to_string as NativeCode),
        ("__format__", object_format),
    ] {
        let f = function(heap, code, env);
        heap.set_attr(class, name, Value::Object(f)).unwrap();
    }
    let getter = function(heap, get_field, env);
    let property = heap
        .property(Value::Object(getter), Value::None, Value::None, Value::None)
        .unwrap();
    heap.set_attr(class, "field", Value::Object(property))
        .unwrap();
    let item = heap.instance(class).unwrap();
    let width_class = heap
        .type_object(TypeMetadata {
            name: "Width".into(),
            module: "__main__".into(),
            bases: vec![object],
        })
        .unwrap();
    let f = function(heap, width_format, env);
    heap.set_attr(width_class, "__format__", Value::Object(f))
        .unwrap();
    (env, log, item, heap.instance(width_class).unwrap())
}
pub fn callback_observations() -> Json {
    let mut heap = Heap::new();
    let (env, log, item, width) = callback_fixture(&mut heap);
    let _roots = [
        heap.root(Value::Object(env)).unwrap(),
        heap.root(Value::Object(item)).unwrap(),
        heap.root(Value::Object(width)).unwrap(),
    ];
    let mut rows = Vec::new();
    for template in [
        "{x.field!s:>{width}}",
        "{x.field:>{width}}",
        "{x}{",
        "{missing} {x}",
        "{x.field!z:{width}}",
    ] {
        heap.list_replace(log, vec![]).unwrap();
        let outcome = match unicode_format(
            &heap,
            template,
            &[],
            &[
                ("x".into(), Value::Object(item)),
                ("width".into(), Value::Object(width)),
            ],
        ) {
            Ok(text) => json!({"ok":text}),
            Err(error) => {
                let error = heap.prepare_error(error).unwrap();
                let RuntimeError::Raised(handle) = error else {
                    panic!("{error:?}")
                };
                let row = json!({"error":heap.exception_info(handle).unwrap().type_name,"message":string_value(&heap,&Value::Object(handle)).unwrap()});
                heap.clear_exception(handle).unwrap();
                row
            }
        };
        rows.push(json!({"outcome":outcome,"log":heap.list_items(log).unwrap().into_iter().map(|v|{let Value::Unicode(v)=v else{panic!()};v.to_string()}).collect::<Vec<_>>()}));
    }
    json!(rows)
}
#[test]
fn format_callbacks_stream_fields_conversion_specs_and_preserve_error_identity_under_gc() {
    let rows = callback_observations();
    assert_eq!(rows[0]["log"], json!(["get", "str", "width"]));
    assert_eq!(rows[0]["outcome"], json!({"ok":"   X"}));
    assert_eq!(rows[1]["log"], json!(["get", "width", "format:>4"]));
    assert_eq!(rows[2]["log"], json!(["format:"]));
    assert_eq!(rows[3]["log"], json!([]));
    assert_eq!(rows[4]["log"], json!(["get"]));
    let mut heap = Heap::new();
    let (env, _, item, _) = callback_fixture(&mut heap);
    let _item = heap.root(Value::Object(item)).unwrap();
    let original = heap
        .builtin_exception(BuiltinType::IndexError, vec![Value::from("identity")], None)
        .unwrap();
    heap.set_attr(env, "raise", Value::Object(original))
        .unwrap();
    assert_eq!(
        unicode_format(&heap, "{}", &[Value::Object(item)], &[]).unwrap_err(),
        RuntimeError::Raised(original)
    );
    heap.collect().unwrap();
    assert_eq!(
        heap.exception_info(original).unwrap().arguments,
        vec![Value::from("identity")]
    );
    heap.clear_exception(original).unwrap();
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
}
