use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};
fn value(heap: &Heap, raw: &Json) -> Value {
    match raw {
        Json::Null => Value::None,
        Json::Bool(b) => Value::Bool(*b),
        Json::String(s) => Value::from(s.clone()),
        Json::Number(n) => Value::from(n.as_i64().unwrap()),
        Json::Array(values) => Value::Object(
            heap.list(values.iter().map(|v| value(heap, v)).collect())
                .unwrap(),
        ),
        Json::Object(map) => {
            if let Some(n) = map.get("int") {
                Value::Int(n.as_str().unwrap().parse().unwrap())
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
fn output(heap: &Heap, v: Value) -> Json {
    match v {
        Value::None => Json::Null,
        Value::Bool(b) => json!(b),
        Value::Int(n) => n.to_string().parse().unwrap(),
        Value::Unicode(s) => json!(s.as_ref()),
        Value::Object(h) => json!(
            if heap.kind(h).unwrap() == ObjectKind::List {
                heap.list_items(h).unwrap()
            } else {
                heap.tuple_items(h).unwrap()
            }
            .into_iter()
            .map(|v| output(heap, v))
            .collect::<Vec<_>>()
        ),
        other => panic!("{other:?}"),
    }
}
pub fn observations() -> Json {
    let cases: Vec<Json> =
        serde_json::from_str(include_str!("fixtures/unicode_methods_cases.json")).unwrap();
    let mut rows = Vec::new();
    for case in cases {
        let mut heap = Heap::new();
        let method = heap
            .get_attribute(
                Value::from(case["text"].as_str().unwrap()),
                case["method"].as_str().unwrap(),
            )
            .unwrap();
        let arguments = case["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|raw| Argument::Positional(value(&heap, raw)))
            .chain(
                case["kwargs"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(name, raw)| Argument::Keyword(name.clone(), value(&heap, raw))),
            )
            .collect();
        match heap.call(
            method.get().unwrap().object().unwrap(),
            CallArgs { arguments },
        ) {
            Ok(v) => rows.push(json!({"ok":output(&heap,v.get().unwrap())})),
            Err(error) => {
                let error = heap.prepare_error(error).unwrap();
                let RuntimeError::Raised(h) = error else {
                    panic!("{error:?}")
                };
                rows.push(json!({"error":heap.exception_info(h).unwrap().type_name,"message":string_value(&heap,&Value::Object(h)).unwrap()}));
                heap.clear_exception(h).unwrap();
            }
        }
    }
    json!(rows)
}
#[test]
fn unicode_substring_matrix_matches_cpython_314() {
    let expected: Json =
        serde_json::from_str(include_str!("fixtures/unicode_methods_expected.json")).unwrap();
    assert_eq!(observations(), expected);
}

fn indexed(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let label = heap.get_attr(env, "label")?.unwrap();
    let log = heap.get_attr(env, "log")?.unwrap().object().unwrap();
    heap.list_append(log, label)?;
    heap.collect()?;
    if let Some(Value::Object(error)) = heap.get_attr(env, "raise")? {
        return Err(heap.raise(error)?);
    }
    Ok(heap.get_attr(env, "result")?.unwrap())
}
fn index_object(
    heap: &Heap,
    log: ObjectHandle,
    label: &str,
    result: Value,
    raised: Option<ObjectHandle>,
) -> ObjectHandle {
    let env = heap.module("unicode_index_fixture").unwrap();
    heap.set_attr(env, "label", Value::from(label)).unwrap();
    heap.set_attr(env, "log", Value::Object(log)).unwrap();
    heap.set_attr(env, "result", result).unwrap();
    if let Some(error) = raised {
        heap.set_attr(env, "raise", Value::Object(error)).unwrap();
    }
    let class = heap
        .type_object(TypeMetadata {
            name: "Index".into(),
            module: "__main__".into(),
            bases: vec![],
        })
        .unwrap();
    let function = heap
        .function(NativeFunction {
            code: indexed,
            environment: Some(env),
            metadata: FunctionMetadata {
                signature: Signature {
                    parameters: vec![Parameter::required("self", ParameterKind::PositionalOnly)],
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.set_attr(class, "__index__", Value::Object(function))
        .unwrap();
    heap.instance(class).unwrap()
}
pub fn callback_observations() -> Json {
    let mut heap = Heap::new();
    let log = heap.list(vec![]).unwrap();
    let _log = heap.root(Value::Object(log)).unwrap();
    let start = index_object(&heap, log, "start", Value::from(0i64), None);
    let _start = heap.root(Value::Object(start)).unwrap();
    let end = index_object(&heap, log, "end", Value::from(4i64), None);
    let _end = heap.root(Value::Object(end)).unwrap();
    let mut rows = Vec::new();
    for (name, args) in [
        (
            "startswith",
            vec![Value::from(1i64), Value::Object(start), Value::Object(end)],
        ),
        (
            "find",
            vec![Value::from(1i64), Value::Object(start), Value::Object(end)],
        ),
        (
            "replace",
            vec![Value::from(1i64), Value::from("x"), Value::Object(start)],
        ),
        ("split", vec![Value::from(1i64), Value::Object(start)]),
        (
            "find",
            vec![Value::from("🙂"), Value::Object(start), Value::Object(end)],
        ),
    ] {
        heap.list_replace(log, vec![]).unwrap();
        let function = heap.get_attribute(Value::from("한🙂ab"), name).unwrap();
        let outcome = heap.call(
            function.get().unwrap().object().unwrap(),
            CallArgs {
                arguments: args.into_iter().map(Argument::Positional).collect(),
            },
        );
        let actual = match outcome {
            Ok(value) => json!({"ok":output(&heap,value.get().unwrap())}),
            Err(error) => {
                let RuntimeError::Raised(error) = heap.prepare_error(error).unwrap() else {
                    panic!()
                };
                let row = json!({"error":heap.exception_info(error).unwrap().type_name,"message":string_value(&heap,&Value::Object(error)).unwrap()});
                heap.clear_exception(error).unwrap();
                row
            }
        };
        rows.push(json!({"outcome":actual,"log":heap.list_items(log).unwrap().into_iter().map(|v|output(&heap,v)).collect::<Vec<_>>()}));
    }
    json!(rows)
}
#[test]
fn unicode_index_callbacks_preserve_order_exception_identity_and_gc_roots() {
    let callbacks = callback_observations();
    assert_eq!(callbacks[0]["log"], json!(["start", "end"]));
    assert_eq!(callbacks[1]["log"], json!([]));
    assert_eq!(callbacks[2]["log"], json!([]));
    assert_eq!(callbacks[3]["log"], json!(["start"]));
    assert_eq!(callbacks[4]["outcome"], json!({"ok":1}));
    let mut heap = Heap::new();
    let log = heap.list(vec![]).unwrap();
    let _log = heap.root(Value::Object(log)).unwrap();
    let original = heap
        .builtin_exception(BuiltinType::IndexError, vec![Value::from("exact")], None)
        .unwrap();
    let _error = heap.root(Value::Object(original)).unwrap();
    let index = index_object(&heap, log, "raised", Value::None, Some(original));
    let method = heap.get_attribute(Value::from("abc"), "find").unwrap();
    let error = heap
        .call(
            method.get().unwrap().object().unwrap(),
            CallArgs {
                arguments: vec![
                    Argument::Positional(Value::from("a")),
                    Argument::Positional(Value::Object(index)),
                ],
            },
        )
        .err()
        .unwrap();
    assert_eq!(error, RuntimeError::Raised(original));
    heap.collect().unwrap();
    assert_eq!(
        heap.exception_info(original).unwrap().arguments,
        vec![Value::from("exact")]
    );
    heap.clear_exception(original).unwrap();
}
