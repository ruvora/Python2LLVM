use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};
fn tag(value: Value) -> Json {
    match value {
        Value::None => Json::Null,
        Value::Bool(v) => json!(v),
        Value::Int(v) => serde_json::from_str(&v.to_string()).unwrap(),
        Value::Float(v) => json!(v),
        Value::Unicode(v) => json!(v.to_string()),
        value => panic!("unexpected corpus scalar {value:?}"),
    }
}
fn call_attribute(heap: &mut Heap, receiver: Value, name: &str, values: Vec<Value>) -> Value {
    let method = attribute(heap, receiver, name).object().unwrap();
    heap.call(
        method,
        CallArgs {
            arguments: values.into_iter().map(Argument::Positional).collect(),
        },
    )
    .unwrap()
    .get()
    .unwrap()
}
pub fn observations() -> Json {
    let mut heap = Heap::new();
    let class = heap.annotation_format_type().unwrap();
    let base = heap.native_int_enum_type().unwrap();
    let int = heap.builtin_type(BuiltinType::Int).unwrap();
    let first = Value::Object(heap.annotation_format(1).unwrap());
    assert_eq!(
        heap.call(
            int,
            CallArgs {
                arguments: vec![Argument::Positional(first.clone())]
            }
        )
        .unwrap()
        .get()
        .unwrap(),
        Value::from(1)
    );
    let mut out = serde_json::Map::new();
    out.insert(
        "metadata".into(),
        json!([
            heap.type_metadata(class).unwrap().name,
            heap.type_metadata(class).unwrap().module,
            heap.type_metadata(heap.type_of(&Value::Object(class)).unwrap())
                .unwrap()
                .name,
            heap.is_subclass(class, int).unwrap(),
            heap.is_subclass(heap.type_of(&first).unwrap(), int)
                .unwrap(),
            heap.type_mro(class)
                .unwrap()
                .into_iter()
                .map(|h| heap.type_metadata(h).unwrap().name)
                .collect::<Vec<_>>()
        ]),
    );
    let mut members = Vec::new();
    for i in 1..=4 {
        let v = Value::Object(heap.annotation_format(i).unwrap());
        members.push(json!([
            tag(attribute(&mut heap, v.clone(), "name")),
            tag(attribute(&mut heap, v.clone(), "value")),
            string_value(&heap, &v).unwrap(),
            representation_value(&heap, &v).unwrap(),
            format_value(&heap, &v, "04d").unwrap(),
            heap.type_metadata(heap.type_of(&v).unwrap()).unwrap().name
        ]));
    }
    out.insert("members".into(), json!(members));
    let v = Value::Object(heap.annotation_format(3).unwrap());
    use BinaryOperator::*;
    let mut arithmetic = Vec::new();
    for (op, right) in [
        (Add, 2),
        (Subtract, 2),
        (Multiply, 2),
        (TrueDivide, 2),
        (FloorDivide, 2),
        (Modulo, 2),
        (Power, 2),
        (LeftShift, 2),
        (RightShift, 2),
        (BitOr, 4),
        (BitAnd, 2),
        (BitXor, 1),
    ] {
        arithmetic.push(tag(binary_operation(
            &heap,
            v.clone(),
            Value::from(right),
            op,
        )
        .unwrap()));
        let lhs = if matches!(op, RightShift) { 16 } else { right };
        arithmetic.push(tag(binary_operation(
            &heap,
            Value::from(lhs),
            v.clone(),
            op,
        )
        .unwrap()));
    }
    arithmetic.extend([
        tag(positive(&heap, v.clone()).unwrap()),
        tag(negate(&heap, v.clone()).unwrap()),
        tag(invert(&heap, v.clone()).unwrap()),
        json!(truthy(&heap, &v).unwrap()),
        tag(call_attribute(&mut heap, v.clone(), "__int__", vec![])),
        tag(call_attribute(&mut heap, v.clone(), "__float__", vec![])),
        tag(call_attribute(&mut heap, v.clone(), "__hash__", vec![])),
    ]);
    out.insert("arithmetic".into(), json!(arithmetic));
    use Comparison::*;
    let comparisons = [
        (v.clone(), Value::from(3), Equal),
        (Value::from(3), v.clone(), Equal),
        (v.clone(), Value::Float(3.0), Equal),
        (Value::Bool(true), first.clone(), Equal),
        (v.clone(), Value::None, NotEqual),
        (v.clone(), Value::from(4), Less),
        (Value::from(2), v.clone(), Less),
        (v.clone(), Value::from(3), LessEqual),
        (Value::from(3), v.clone(), GreaterEqual),
        (v.clone(), Value::from(1), Greater),
        (v.clone(), Value::from(3), GreaterEqual),
        (v.clone(), Value::from("3"), Equal),
    ]
    .into_iter()
    .map(|(a, b, op)| tag(compare_values(&heap, a, b, op).unwrap()))
    .collect::<Vec<_>>();
    out.insert("comparison".into(), json!(comparisons));
    let mut constructors = Vec::new();
    for input in [
        Value::from(1),
        Value::Float(1.0),
        Value::Bool(true),
        first.clone(),
    ] {
        constructors.push(
            heap.call(
                class,
                CallArgs {
                    arguments: vec![Argument::Positional(input)],
                },
            )
            .unwrap()
            .get()
            .unwrap()
                == first,
        );
    }
    constructors.push(
        heap.call(
            class,
            CallArgs {
                arguments: vec![Argument::Keyword("value".into(), Value::from(4))],
            },
        )
        .unwrap()
        .get()
        .unwrap()
            == Value::Object(heap.annotation_format(4).unwrap()),
    );
    constructors
        .push(get_item(&heap, Value::Object(class), Value::from("VALUE")).unwrap() == first);
    out.insert("constructor".into(), json!(constructors));
    let dict = heap.dict().unwrap();
    let _dict = heap.root(Value::Object(dict)).unwrap();
    for (key, value) in [
        (first.clone(), "enum"),
        (Value::from(1), "int"),
        (Value::Bool(true), "bool"),
        (Value::Float(1.0), "float"),
    ] {
        heap.dict_set(dict, key, Value::from(value)).unwrap();
    }
    let items = heap.dict_items(dict).unwrap();
    out.insert(
        "dictionary".into(),
        json!([
            items.len(),
            heap.type_metadata(heap.type_of(&items[0].0).unwrap())
                .unwrap()
                .name,
            items[0].0 == first,
            tag(heap.dict_get(dict, &first).unwrap().unwrap()),
            tag(heap.dict_get(dict, &Value::from(1)).unwrap().unwrap()),
            tag(heap.dict_get(dict, &Value::Bool(true)).unwrap().unwrap()),
            tag(heap.dict_get(dict, &Value::Float(1.0)).unwrap().unwrap())
        ]),
    );
    let dict = heap.dict().unwrap();
    heap.dict_set(dict, Value::from(1), Value::from(0)).unwrap();
    heap.dict_set(dict, first.clone(), Value::from(4)).unwrap();
    let items = heap.dict_items(dict).unwrap();
    out.insert(
        "first_int_key".into(),
        json!([
            items.len(),
            heap.type_metadata(heap.type_of(&items[0].0).unwrap())
                .unwrap()
                .name,
            tag(items[0].1.clone())
        ]),
    );
    let set = heap
        .set_from_values(vec![
            first.clone(),
            Value::from(1),
            Value::Bool(true),
            Value::Float(1.0),
        ])
        .unwrap();
    let intset = heap.set_from_values(vec![Value::from(1)]).unwrap();
    let enumset = heap.set_from_values(vec![first.clone()]).unwrap();
    out.insert(
        "set_alias".into(),
        json!([
            heap.set_len(set).unwrap(),
            heap.set_contains(intset, &first).unwrap(),
            heap.set_contains(enumset, &Value::from(1)).unwrap()
        ]),
    );
    let descriptor = heap.get_attr(int, "__add__").unwrap().unwrap();
    let method = attribute(&mut heap, first.clone(), "__add__");
    out.insert(
        "descriptor".into(),
        json!([
            heap.type_metadata(heap.type_of(&descriptor).unwrap())
                .unwrap()
                .name,
            heap.type_metadata(heap.type_of(&method).unwrap())
                .unwrap()
                .name,
            attribute(&mut heap, method.clone(), "__self__") == first,
            attribute(&mut heap, method, "__objclass__") == Value::Object(int),
            tag(call_attribute(
                &mut heap,
                first.clone(),
                "__add__",
                vec![Value::from(9)]
            )),
            heap.get_attr(base, "__format__").unwrap() == heap.get_attr(int, "__format__").unwrap()
        ]),
    );
    let proxy = attribute(&mut heap, Value::Object(class), "__members__");
    let map = heap
        .mapping_proxy_dictionary(proxy.object().unwrap())
        .unwrap();
    out.insert(
        "members_proxy".into(),
        json!([
            heap.type_metadata(heap.type_of(&proxy).unwrap())
                .unwrap()
                .name,
            heap.dict_items(map)
                .unwrap()
                .into_iter()
                .map(|(key, _)| tag(key))
                .collect::<Vec<_>>(),
            get_item(&heap, proxy, Value::from("STRING")).unwrap()
                == Value::Object(heap.annotation_format(4).unwrap())
        ]),
    );
    let alias = heap
        .int_enum_type(
            "test",
            "Alias",
            vec![
                ("FIRST".into(), 1.into()),
                ("SAME".into(), 1.into()),
                ("NEXT".into(), 2.into()),
            ],
        )
        .unwrap();
    let _alias = heap.root(Value::Object(alias)).unwrap();
    let same = heap.get_attr(alias, "SAME").unwrap().unwrap();
    let member_names = heap
        .get_attr(alias, "_member_names_")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    let member_map = heap
        .get_attr(alias, "_member_map_")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    out.insert(
        "alias".into(),
        json!([
            same == heap.get_attr(alias, "FIRST").unwrap().unwrap(),
            tag(attribute(&mut heap, same.clone(), "name")),
            heap.list_items(member_names)
                .unwrap()
                .into_iter()
                .map(tag)
                .collect::<Vec<_>>(),
            heap.dict_items(member_map)
                .unwrap()
                .into_iter()
                .map(|(key, _)| tag(key))
                .collect::<Vec<_>>(),
            representation_value(&heap, &same).unwrap()
        ]),
    );
    let info = heap.int_enum_info(first.object().unwrap()).unwrap();
    out.insert(
        "member_dict".into(),
        json!([
            heap.dict_items(info.dictionary)
                .unwrap()
                .into_iter()
                .map(|(key, _)| tag(key))
                .collect::<Vec<_>>(),
            tag(heap
                .dict_get(info.dictionary, &Value::from("_name_"))
                .unwrap()
                .unwrap()),
            tag(heap
                .dict_get(info.dictionary, &Value::from("_value_"))
                .unwrap()
                .unwrap()),
            heap.dict_get(info.dictionary, &Value::from("__objclass__"))
                .unwrap()
                == Some(Value::Object(class)),
            tag(heap
                .dict_get(info.dictionary, &Value::from("_sort_order_"))
                .unwrap()
                .unwrap())
        ]),
    );
    let mut invalid = serde_json::Map::new();
    for value in [
        Value::from(0),
        Value::from(5),
        Value::from("1"),
        Value::None,
    ] {
        let key = representation_value(&heap, &value).unwrap();
        let error = heap
            .call(
                class,
                CallArgs {
                    arguments: vec![Argument::Positional(value)],
                },
            )
            .err()
            .unwrap();
        let RuntimeError::ValueError(message) = error else {
            panic!("{error:?}")
        };
        invalid.insert(key, json!(["ValueError", message]));
    }
    out.insert("invalid".into(), Json::Object(invalid));
    Json::Object(out)
}
#[test]
fn finite_enum_observations_match_independent_cpython_314() {
    let expected: Json =
        serde_json::from_str(include_str!("fixtures/native_enums_cpython314.json")).unwrap();
    assert_eq!(observations(), expected);
}
fn attribute(heap: &mut Heap, receiver: Value, name: &str) -> Value {
    heap.get_attribute(receiver, name).unwrap().get().unwrap()
}
#[test]
fn format_members_are_actual_integer_objects_with_canonical_type_mro_constructor_and_descriptors() {
    let mut heap = Heap::new();
    let class = heap.annotation_format_type().unwrap();
    let member = heap.annotation_format(1).unwrap();
    let value = Value::Object(member);
    assert_eq!(heap.kind(member).unwrap(), ObjectKind::IntEnumMember);
    assert_eq!(heap.type_of(&value).unwrap(), class);
    let mro = heap
        .type_mro(class)
        .unwrap()
        .into_iter()
        .map(|t| heap.type_metadata(t).unwrap().name)
        .collect::<Vec<_>>();
    assert_eq!(
        mro,
        vec!["Format", "IntEnum", "int", "ReprEnum", "Enum", "object"]
    );
    assert_eq!(
        attribute(&mut heap, value.clone(), "name"),
        Value::from("VALUE")
    );
    assert_eq!(attribute(&mut heap, value.clone(), "value"), Value::from(1));
    assert_eq!(string_value(&heap, &value).unwrap(), "1");
    assert_eq!(
        representation_value(&heap, &value).unwrap(),
        "<Format.VALUE: 1>"
    );
    assert_eq!(format_value(&heap, &value, "04d").unwrap(), "0001");
    let int = heap.builtin_type(BuiltinType::Int).unwrap();
    let inherited = attribute(&mut heap, value.clone(), "__add__")
        .object()
        .unwrap();
    assert_eq!(heap.kind(inherited).unwrap(), ObjectKind::MethodWrapper);
    assert_eq!(
        attribute(&mut heap, Value::Object(inherited), "__self__"),
        value
    );
    assert_eq!(
        heap.call(
            inherited,
            CallArgs {
                arguments: vec![Argument::Positional(Value::from(9))]
            }
        )
        .unwrap()
        .get()
        .unwrap(),
        Value::from(10)
    );
    assert_eq!(
        attribute(&mut heap, Value::Object(inherited), "__objclass__"),
        Value::Object(int)
    );
    for input in [
        Value::from(1),
        Value::Float(1.0),
        Value::Bool(true),
        value.clone(),
    ] {
        assert_eq!(
            heap.call(
                class,
                CallArgs {
                    arguments: vec![Argument::Positional(input)]
                }
            )
            .unwrap()
            .get()
            .unwrap(),
            value
        );
    }
    assert_eq!(
        get_item(&heap, Value::Object(class), Value::from("VALUE")).unwrap(),
        value
    );
    let members = attribute(&mut heap, Value::Object(class), "__members__")
        .object()
        .unwrap();
    assert_eq!(heap.kind(members).unwrap(), ObjectKind::MappingProxy);
    assert_eq!(
        get_item(&heap, Value::Object(members), Value::from("STRING")).unwrap(),
        Value::Object(heap.annotation_format(4).unwrap())
    );
}
#[test]
fn integer_alias_dictionary_retains_original_key_and_member_state_is_not_numeric_payload() {
    let mut heap = Heap::new();
    let member = heap.annotation_format(1).unwrap();
    let value = Value::Object(member);
    let dict = heap.dict().unwrap();
    let _dict = heap.root(Value::Object(dict)).unwrap();
    heap.dict_set(dict, value.clone(), Value::from("first"))
        .unwrap();
    heap.dict_set(dict, Value::from(1), Value::from("int"))
        .unwrap();
    heap.dict_set(dict, Value::Bool(true), Value::from("bool"))
        .unwrap();
    heap.dict_set(dict, Value::Float(1.0), Value::from("float"))
        .unwrap();
    assert_eq!(
        heap.dict_items(dict).unwrap(),
        vec![(value.clone(), Value::from("float"))]
    );
    assert_eq!(
        heap.dict_get(dict, &value).unwrap(),
        Some(Value::from("float"))
    );
    let first_int = heap.dict().unwrap();
    let _first = heap.root(Value::Object(first_int)).unwrap();
    heap.dict_set(first_int, Value::from(1), Value::from(1))
        .unwrap();
    heap.dict_set(first_int, value.clone(), Value::from(2))
        .unwrap();
    assert_eq!(
        heap.dict_items(first_int).unwrap(),
        vec![(Value::from(1), Value::from(2))]
    );
    heap.set_attribute(value.clone(), "_value_", Value::from(99))
        .unwrap();
    assert_eq!(heap.native_integer(&value).unwrap(), Some(1.into()));
    assert_eq!(
        attribute(&mut heap, value.clone(), "value"),
        Value::from(99)
    );
    assert_eq!(
        binary_operation(&heap, value.clone(), Value::from(2), BinaryOperator::Add).unwrap(),
        Value::from(3)
    );
    assert_eq!(
        heap.dict_get(dict, &value).unwrap(),
        Some(Value::from("float"))
    );
    heap.collect().unwrap();
    assert_eq!(
        heap.dict_remove(dict, &Value::from(1)).unwrap(),
        Some(Value::from("float"))
    );
    assert!(heap.dict_items(dict).unwrap().is_empty());
}
#[test]
fn aliases_use_the_same_actual_member_and_custom_hash_eq_remain_explicit_boundaries() {
    let heap = Heap::new();
    let class = heap
        .int_enum_type(
            "test",
            "Alias",
            vec![
                ("FIRST".into(), 1.into()),
                ("SAME".into(), 1.into()),
                ("NEXT".into(), 2.into()),
            ],
        )
        .unwrap();
    let _class = heap.root(Value::Object(class)).unwrap();
    let first = heap.get_attr(class, "FIRST").unwrap().unwrap();
    assert_eq!(heap.get_attr(class, "SAME").unwrap(), Some(first.clone()));
    let map = heap
        .get_attr(class, "_member_map_")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(heap.dict_items(map).unwrap().len(), 3);
    let names = heap
        .get_attr(class, "_member_names_")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(
        heap.list_items(names).unwrap(),
        vec![Value::from("FIRST"), Value::from("NEXT")]
    );
    let dict = heap.dict().unwrap();
    heap.dict_set(dict, first.clone(), Value::from(1)).unwrap();
    heap.set_attr(class, "__hash__", Value::None).unwrap();
    assert!(matches!(
        heap.dict_get(dict, &first),
        Err(RuntimeError::Unsupported(_))
    ));
    assert!(matches!(
        heap.instance(class),
        Err(RuntimeError::Unsupported(_))
    ));
}
