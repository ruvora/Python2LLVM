use pyrustc_web_compat_runtime::*;

#[test]
fn format_mini_language_matches_cpython314() {
    let reference: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/format-python314.json")).unwrap();
    assert!(
        reference["reference_version"]
            .as_str()
            .unwrap()
            .starts_with("3.14.")
    );
    let heap = Heap::new();
    let mut differences = Vec::new();
    for row in reference["cases"].as_array().unwrap() {
        let text = row["value"].as_str().unwrap();
        let value = match row["kind"].as_str().unwrap() {
            "str" => Value::from(text),
            "int" => Value::Int(text.parse().unwrap()),
            "float" => Value::Float(text.parse().unwrap()),
            "bool" => Value::Bool(text == "True"),
            _ => unreachable!(),
        };
        let output = format_value(&heap, &value, row["spec"].as_str().unwrap());
        let matches = if let Some(expected) = row["output"].as_str() {
            output.as_ref().is_ok_and(|actual| actual == expected)
        } else {
            match &output {
                Err(RuntimeError::ValueError(message)) => {
                    row["error"] == "ValueError" && row["message"] == message.as_str()
                }
                Err(RuntimeError::TypeError(message)) => {
                    row["error"] == "TypeError" && row["message"] == message.as_str()
                }
                Err(RuntimeError::OverflowError(message)) => {
                    row["error"] == "OverflowError" && row["message"] == message.as_str()
                }
                _ => false,
            }
        };
        if !matches {
            differences.push(format!("{row}: {output:?}"));
        }
    }
    assert!(
        differences.is_empty(),
        "{} differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
}

#[test]
fn unsupported_numeric_formats_fail_explicitly_instead_of_changing_the_result() {
    let heap = Heap::new();
    for spec in ["z.2f", ".2_f", "2147483648f"] {
        assert!(matches!(
            format_value(&heap, &Value::Float(-0.0), spec),
            Err(RuntimeError::Unsupported(_))
        ));
    }
}

fn collect_during_format(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    heap.collect()?;
    let receiver = arguments.get("self").unwrap().object().unwrap();
    let child = heap.get_attr(receiver, "child")?.unwrap().object().unwrap();
    let number = heap.tuple_items(child)?[0].clone();
    Ok(Value::from(format!(
        "{}:{}",
        representation_value(heap, &number)?,
        string_value(heap, arguments.get("spec").unwrap())?
    )))
}

#[test]
fn custom_format_callbacks_keep_receiver_graph_alive_during_collection() {
    let heap = Heap::new();
    let function = heap
        .function(NativeFunction {
            code: collect_during_format,
            environment: None,
            metadata: FunctionMetadata {
                signature: Signature {
                    parameters: vec![
                        Parameter::required("self", ParameterKind::PositionalOnly),
                        Parameter::required("spec", ParameterKind::PositionalOnly),
                    ],
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "CustomFormat".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    heap.set_attr(class, "__format__", Value::Object(function))
        .unwrap();
    let receiver = heap.instance(class).unwrap();
    let child = heap.tuple(vec![Value::from(7)]).unwrap();
    heap.set_attr(receiver, "child", Value::Object(child))
        .unwrap();
    assert_eq!(
        format_value(&heap, &Value::Object(receiver), "payload").unwrap(),
        "7:payload"
    );
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(receiver),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        heap.kind(child),
        Err(RuntimeError::StaleHandle(_))
    ));
}

fn append_during_repr(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let container = heap
        .get_attr(environment.unwrap(), "container")?
        .unwrap()
        .object()
        .unwrap();
    match heap.kind(container)? {
        ObjectKind::List => heap.list_append(container, Value::from("later"))?,
        ObjectKind::Dict => heap.dict_set(container, Value::from("later"), Value::from(2))?,
        _ => unreachable!(),
    }
    heap.collect()?;
    Ok(Value::from("item"))
}

#[test]
fn container_repr_observes_callback_appends_and_dictionary_growth() {
    for dictionary in [false, true] {
        let heap = Heap::new();
        let environment = heap.module("environment").unwrap();
        let function = heap
            .function(NativeFunction {
                code: append_during_repr,
                environment: Some(environment),
                metadata: FunctionMetadata {
                    signature: Signature {
                        parameters: vec![Parameter::required(
                            "self",
                            ParameterKind::PositionalOnly,
                        )],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })
            .unwrap();
        let class = heap
            .type_object(TypeMetadata {
                name: "ReprItem".into(),
                module: "test".into(),
                bases: vec![],
            })
            .unwrap();
        heap.set_attr(class, "__repr__", Value::Object(function))
            .unwrap();
        let item = heap.instance(class).unwrap();
        let container = if dictionary {
            let dict = heap.dict().unwrap();
            heap.dict_set(dict, Value::from("first"), Value::Object(item))
                .unwrap();
            dict
        } else {
            heap.list(vec![Value::Object(item)]).unwrap()
        };
        heap.set_attr(environment, "container", Value::Object(container))
            .unwrap();
        assert_eq!(
            representation_value(&heap, &Value::Object(container)).unwrap(),
            if dictionary {
                "{'first': item, 'later': 2}"
            } else {
                "[item, 'later']"
            }
        );
    }
}
