use pyrustc_web_compat_runtime::*;
use serde_json::{Map, Value as Json};
fn construct(
    heap: &Heap,
    kind: BuiltinType,
    values: Vec<Value>,
    keywords: Vec<(&str, Value)>,
) -> RuntimeResult<Value> {
    heap.clone()
        .call(
            heap.builtin_type(kind)?,
            CallArgs {
                arguments: values
                    .into_iter()
                    .map(Argument::Positional)
                    .chain(
                        keywords
                            .into_iter()
                            .map(|(k, v)| Argument::Keyword(k.into(), v)),
                    )
                    .collect(),
            },
        )?
        .get()
}
fn record(heap: &Heap, rows: &mut Map<String, Json>, name: String, result: RuntimeResult<Value>) {
    let text = match result {
        Ok(value) => format!("ok:{}", representation_value(heap, &value).unwrap()),
        Err(error) => {
            let error = heap.prepare_error(error).unwrap();
            let value = heap.exception_value(&error).unwrap();
            let name = heap
                .type_metadata(heap.type_of(&value).unwrap())
                .unwrap()
                .name;
            let message = string_value(heap, &value).unwrap();
            if let RuntimeError::Raised(h) = error {
                heap.clear_exception(h).unwrap();
            }
            format!("{name}:{message}")
        }
    };
    rows.insert(name, Json::String(text));
}
fn main() {
    let heap = Heap::new();
    let mut rows = Map::new();
    for kind in [
        BuiltinType::TypeVar,
        BuiltinType::ParamSpec,
        BuiltinType::TypeVarTuple,
    ] {
        let name = kind.name();
        for (i, value) in [
            Value::None,
            Value::from(12),
            Value::Unicode("".into()),
            Value::from("T"),
        ]
        .into_iter()
        .enumerate()
        {
            record(
                &heap,
                &mut rows,
                format!("{name}.name.{i}"),
                construct(&heap, kind, vec![value], vec![]),
            );
        }
        for cov in [false, true] {
            for contra in [false, true] {
                for infer in [false, true] {
                    record(
                        &heap,
                        &mut rows,
                        format!("{name}.variance.{cov}.{contra}.{infer}"),
                        construct(
                            &heap,
                            kind,
                            vec![Value::from("T")],
                            vec![
                                ("covariant", Value::Bool(cov)),
                                ("contravariant", Value::Bool(contra)),
                                ("infer_variance", Value::Bool(infer)),
                            ],
                        ),
                    );
                }
            }
        }
        record(
            &heap,
            &mut rows,
            format!("{name}.missing"),
            construct(&heap, kind, vec![], vec![]),
        );
        record(
            &heap,
            &mut rows,
            format!("{name}.extra"),
            construct(&heap, kind, vec![Value::from("T"), Value::from(1)], vec![]),
        );
        record(
            &heap,
            &mut rows,
            format!("{name}.duplicate"),
            construct(
                &heap,
                kind,
                vec![Value::from("T")],
                vec![("name", Value::from("U"))],
            ),
        );
        record(
            &heap,
            &mut rows,
            format!("{name}.unknown"),
            construct(
                &heap,
                kind,
                vec![Value::from("T")],
                vec![("unknown", Value::None)],
            ),
        );
    }
    let alias = BuiltinType::TypeAliasType;
    for (i, value) in [
        Value::None,
        Value::from(12),
        Value::from("str"),
        Value::Object(heap.list(vec![]).unwrap()),
    ]
    .into_iter()
    .enumerate()
    {
        record(
            &heap,
            &mut rows,
            format!("Alias.value.{i}"),
            construct(&heap, alias, vec![Value::from("Alias"), value], vec![]),
        );
    }
    for (i, params) in [
        Value::None,
        Value::Object(heap.list(vec![]).unwrap()),
        Value::Object(heap.tuple(vec![Value::from(1)]).unwrap()),
    ]
    .into_iter()
    .enumerate()
    {
        record(
            &heap,
            &mut rows,
            format!("Alias.params.{i}"),
            construct(
                &heap,
                alias,
                vec![Value::from("Alias"), Value::None],
                vec![("type_params", params)],
            ),
        );
    }
    for (i, values) in [
        vec![],
        vec![Value::from("Alias")],
        vec![Value::None, Value::from(1)],
        vec![Value::from("Alias"), Value::None, Value::None],
    ]
    .into_iter()
    .enumerate()
    {
        record(
            &heap,
            &mut rows,
            format!("Alias.arguments.{i}"),
            construct(&heap, alias, values, vec![]),
        );
    }
    for value in [
        Value::from(0),
        Value::Object(heap.builtin_type(BuiltinType::Int).unwrap()),
        Value::Object(
            heap.tuple(vec![
                Value::Object(heap.builtin_type(BuiltinType::Int).unwrap()),
                Value::Object(heap.builtin_type(BuiltinType::Str).unwrap()),
            ])
            .unwrap(),
        ),
    ] {
        let label = representation_value(&heap, &value).unwrap();
        let parameter = construct(
            &heap,
            BuiltinType::TypeVar,
            vec![Value::from("T")],
            vec![("default", value)],
        )
        .unwrap();
        let _p = heap.root(parameter.clone()).unwrap();
        let evaluator = heap
            .clone()
            .get_attribute(parameter, "evaluate_default")
            .unwrap();
        for format in [-1i64, 0, 1, 2, 3, 4, 2147483647, 2147483648, -2147483649] {
            let result = heap
                .clone()
                .call(
                    evaluator.get().unwrap().object().unwrap(),
                    CallArgs {
                        arguments: vec![Argument::Positional(Value::from(format))],
                    },
                )
                .and_then(|r| r.get());
            record(
                &heap,
                &mut rows,
                format!("Evaluator.{label}.{format}"),
                result,
            );
        }
    }
    let class = heap
        .type_object(TypeMetadata {
            name: "C".into(),
            module: "__main__".into(),
            bases: vec![],
        })
        .unwrap();
    for (i, module) in [
        Value::from("__main__"),
        Value::from("builtins"),
        Value::from("changed"),
        Value::None,
        Value::from(17),
    ]
    .into_iter()
    .enumerate()
    {
        heap.set_attr(class, "__module__", module).unwrap();
        record(
            &heap,
            &mut rows,
            format!("Type.repr.{i}"),
            Ok(Value::Object(class)),
        );
        let parameter = construct(
            &heap,
            BuiltinType::TypeVar,
            vec![Value::from("T")],
            vec![("default", Value::Object(class))],
        )
        .unwrap();
        let _parameter = heap.root(parameter.clone()).unwrap();
        let evaluator = heap
            .clone()
            .get_attribute(parameter, "evaluate_default")
            .unwrap();
        let result = heap
            .clone()
            .call(
                evaluator.get().unwrap().object().unwrap(),
                CallArgs {
                    arguments: vec![Argument::Positional(Value::from(4))],
                },
            )
            .and_then(|r| r.get());
        record(&heap, &mut rows, format!("Type.format.{i}"), result);
    }
    println!(
        "{}",
        serde_json::json!({"Abi":ABI_FINGERPRINT,"Observed":rows})
    );
}
