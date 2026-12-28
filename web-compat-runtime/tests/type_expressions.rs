use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};
fn truth(heap: &Heap, value: Value) -> bool {
    truthy(heap, &value).unwrap()
}
fn equal(heap: &Heap, left: Value, right: Value) -> bool {
    truth(
        heap,
        compare_values(heap, left, right, Comparison::Equal).unwrap(),
    )
}
fn scalar(value: Value) -> Json {
    match value {
        Value::None => Json::Null,
        Value::Bool(v) => json!(v),
        Value::Unicode(v) => json!(v.to_string()),
        Value::Int(v) => serde_json::from_str(&v.to_string()).unwrap(),
        v => panic!("unexpected scalar {v:?}"),
    }
}
fn type_name(heap: &Heap, value: &Value) -> String {
    heap.type_metadata(heap.type_of(value).unwrap())
        .unwrap()
        .name
}
fn union(heap: &Heap, a: Value, b: Value) -> Value {
    binary_operation(heap, a, b, BinaryOperator::BitOr).unwrap()
}
fn check(heap: &mut Heap, value: Value, selector: Value) -> RuntimeResult<Value> {
    let function = heap
        .dict_get(heap.builtins()?, &Value::from("isinstance"))?
        .unwrap()
        .object()
        .unwrap();
    heap.call(
        function,
        CallArgs {
            arguments: vec![Argument::Positional(value), Argument::Positional(selector)],
        },
    )?
    .get()
}
fn error(heap: &Heap, error: RuntimeError) -> Json {
    match error {
        RuntimeError::TypeError(message) => json!(["TypeError", message]),
        RuntimeError::Raised(exception) => {
            let info = heap.exception_info(exception).unwrap();
            let result = json!([
                heap.type_metadata(info.class.unwrap()).unwrap().name,
                info.message
            ]);
            heap.clear_exception(exception).unwrap();
            result
        }
        error => panic!("unexpected language error {error:?}"),
    }
}
fn no_op(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::None)
}
pub fn observations() -> Json {
    let mut heap = Heap::new();
    let mut out = serde_json::Map::new();
    let int = Value::Object(heap.builtin_type(BuiltinType::Int).unwrap());
    let string = Value::Object(heap.builtin_type(BuiltinType::Str).unwrap());
    let list = Value::Object(heap.builtin_type(BuiltinType::List).unwrap());
    let dict = Value::Object(heap.builtin_type(BuiltinType::Dict).unwrap());
    let mut subscriptions = Vec::new();
    for kind in [
        BuiltinType::List,
        BuiltinType::Dict,
        BuiltinType::Tuple,
        BuiltinType::Set,
        BuiltinType::FrozenSet,
        BuiltinType::Type,
    ] {
        let origin = Value::Object(heap.builtin_type(kind).unwrap());
        let alias = get_item(&heap, origin.clone(), int.clone()).unwrap();
        let info = heap.generic_alias_info(alias.object().unwrap()).unwrap();
        subscriptions.push(json!([
            representation_value(&heap, &alias).unwrap(),
            type_name(&heap, &alias),
            info.origin == origin,
            heap.tuple_items(info.arguments).unwrap() == vec![int.clone()],
            heap.tuple_items(
                heap.generic_alias_parameters(alias.object().unwrap())
                    .unwrap()
            )
            .unwrap()
            .is_empty()
        ]));
    }
    out.insert("subscriptions".into(), json!(subscriptions));
    let empty_tuple = heap.tuple(vec![]).unwrap();
    let args = Value::Object(heap.tuple(vec![int.clone()]).unwrap());
    let mut constructors = Vec::new();
    for origin in [
        Value::None,
        Value::from(1),
        Value::Object(empty_tuple),
        int.clone(),
    ] {
        let alias = heap
            .generic_alias(origin.clone(), args.clone(), false)
            .unwrap();
        constructors.push(json!([
            heap.generic_alias_repr(alias).unwrap(),
            heap.generic_alias_info(alias).unwrap().origin == origin
        ]));
    }
    out.insert("constructor".into(), json!(constructors));
    let empty = heap
        .generic_alias(list.clone(), Value::Object(empty_tuple), false)
        .unwrap();
    let dictionary = heap
        .generic_alias(
            dict.clone(),
            Value::Object(heap.tuple(vec![string.clone(), int.clone()]).unwrap()),
            false,
        )
        .unwrap();
    let vector = heap
        .generic_alias(
            list.clone(),
            Value::Object(heap.list(vec![int.clone(), string.clone()]).unwrap()),
            false,
        )
        .unwrap();
    let quoted = heap
        .generic_alias(list.clone(), Value::from("X"), false)
        .unwrap();
    out.insert(
        "empty_and_lists".into(),
        json!([
            heap.generic_alias_repr(empty).unwrap(),
            heap.generic_alias_repr(dictionary).unwrap(),
            heap.generic_alias_repr(vector).unwrap(),
            heap.generic_alias_repr(quoted).unwrap()
        ]),
    );
    let a = get_item(&heap, list.clone(), int.clone()).unwrap();
    let _a = heap.root(a.clone()).unwrap();
    let b = get_item(&heap, list.clone(), int.clone()).unwrap();
    let star = iterator_next(
        &heap,
        &get_iterator(&heap, a.clone()).unwrap().get().unwrap(),
    )
    .unwrap()
    .unwrap();
    let other = get_item(&heap, dict, int.clone()).unwrap();
    let parameters = heap.generic_alias_parameters(a.object().unwrap()).unwrap();
    out.insert(
        "alias_equality".into(),
        json!([
            equal(&heap, a.clone(), b.clone()),
            a == b,
            equal(&heap, a.clone(), other),
            equal(&heap, a.clone(), star.get().unwrap()),
            equal(&heap, a.clone(), Value::from(1)),
            parameters == heap.generic_alias_parameters(a.object().unwrap()).unwrap()
        ]),
    );
    let tuple = Value::Object(heap.builtin_type(BuiltinType::Tuple).unwrap());
    let tuple_args = heap
        .tuple(vec![int.clone(), Value::Object(heap.ellipsis().unwrap())])
        .unwrap();
    let alias = get_item(&heap, tuple.clone(), Value::Object(tuple_args)).unwrap();
    let iterator = get_iterator(&heap, alias).unwrap();
    let star = iterator_next(&heap, &iterator.get().unwrap())
        .unwrap()
        .unwrap();
    let starred = star.get().unwrap();
    let info = heap.generic_alias_info(starred.object().unwrap()).unwrap();
    out.insert(
        "iterator".into(),
        json!([
            type_name(&heap, &iterator.get().unwrap()),
            representation_value(&heap, &starred).unwrap(),
            info.unpacked,
            info.origin == tuple,
            heap.tuple_items(info.arguments).unwrap() == heap.tuple_items(tuple_args).unwrap(),
            attr(&mut heap, starred, "__typing_unpacked_tuple_args__") == Value::Object(tuple_args),
            iterator_next(&heap, &iterator.get().unwrap())
                .unwrap()
                .is_none()
        ]),
    );
    let class = list.object().unwrap();
    let descriptor = heap.get_attr(class, "__class_getitem__").unwrap().unwrap();
    let method = attr(&mut heap, list.clone(), "__class_getitem__");
    let objclass = match heap.get_attribute(method.clone(), "__objclass__") {
        Ok(value) => scalar(value.get().unwrap()),
        Err(RuntimeError::AttributeMissing { .. }) => Json::Null,
        error => panic!("unexpected objclass {0}", error.is_err()),
    };
    out.insert(
        "descriptor".into(),
        json!([
            type_name(&heap, &descriptor),
            attr(&mut heap, method.clone(), "__self__") == list,
            scalar(attr(&mut heap, method, "__module__")),
            objclass,
            heap.get_attr(
                heap.builtin_type(BuiltinType::Type).unwrap(),
                "__class_getitem__"
            )
            .unwrap()
            .is_some()
        ]),
    );
    let mut calls = Vec::new();
    for kind in [
        BuiltinType::List,
        BuiltinType::Dict,
        BuiltinType::Tuple,
        BuiltinType::Set,
        BuiltinType::FrozenSet,
    ] {
        let class = heap.builtin_type(kind).unwrap();
        let alias = get_item(&heap, Value::Object(class), int.clone()).unwrap();
        let result = heap
            .call(alias.object().unwrap(), CallArgs::default())
            .unwrap();
        calls.push(match kind {
            BuiltinType::List => heap
                .list_items(result.get().unwrap().object().unwrap())
                .unwrap()
                .is_empty(),
            BuiltinType::Dict => heap
                .dict_items(result.get().unwrap().object().unwrap())
                .unwrap()
                .is_empty(),
            BuiltinType::Tuple => heap
                .tuple_items(result.get().unwrap().object().unwrap())
                .unwrap()
                .is_empty(),
            _ => {
                heap.set_len(result.get().unwrap().object().unwrap())
                    .unwrap()
                    == 0
            }
        });
    }
    out.insert("call".into(), json!(calls));
    let u = union(&heap, int.clone(), string.clone());
    let _u = heap.root(u.clone()).unwrap();
    let reverse = union(&heap, string.clone(), int.clone());
    let optional = union(&heap, int.clone(), Value::None);
    let reversed_optional = union(&heap, Value::None, int.clone());
    let flattened = union(&heap, u.clone(), int.clone());
    let union_class = heap.builtin_type(BuiltinType::Union).unwrap();
    out.insert(
        "union".into(),
        json!([
            representation_value(&heap, &u).unwrap(),
            representation_value(&heap, &reverse).unwrap(),
            equal(&heap, u.clone(), reverse),
            union(&heap, int.clone(), int.clone()) == int,
            representation_value(&heap, &optional).unwrap(),
            representation_value(&heap, &reversed_optional).unwrap(),
            representation_value(&heap, &flattened).unwrap(),
            type_name(&heap, &u),
            heap.type_metadata(heap.type_of(&u).unwrap())
                .unwrap()
                .module,
            attr(&mut heap, u.clone(), "__origin__") == Value::Object(union_class),
            heap.type_of(&u).unwrap() == union_class
        ]),
    );
    let ui = heap.union_info(u.object().unwrap()).unwrap();
    let reverse = union(&heap, string.clone(), int.clone());
    let reverse_args = heap
        .union_info(reverse.object().unwrap())
        .unwrap()
        .arguments;
    let ref_input = Value::Object(heap.tuple(vec![Value::from("X"), int.clone()]).unwrap());
    let refs = get_item(&heap, Value::Object(union_class), ref_input).unwrap();
    let numeric = Value::Object(heap.tuple(vec![Value::from(1), Value::from(2)]).unwrap());
    let numeric = get_item(&heap, Value::Object(union_class), numeric).unwrap();
    out.insert(
        "union_args".into(),
        json!([
            heap.tuple_items(ui.arguments).unwrap() == vec![int.clone(), string.clone()],
            heap.tuple_items(reverse_args).unwrap() == vec![string.clone(), int.clone()],
            heap.tuple_items(heap.union_parameters(u.object().unwrap()).unwrap())
                .unwrap()
                .is_empty(),
            representation_value(&heap, &refs).unwrap(),
            representation_value(&heap, &numeric).unwrap(),
            get_item(&heap, Value::Object(union_class), int.clone()).unwrap() == int
        ]),
    );
    let union_alias = union(&heap, int.clone(), a.clone());
    let empty_list = Value::Object(heap.list(vec![]).unwrap());
    let _empty_list = heap.root(empty_list.clone()).unwrap();
    out.insert(
        "runtime_checks".into(),
        json!([
            scalar(check(&mut heap, Value::from(1), u.clone()).unwrap()),
            scalar(check(&mut heap, Value::from("x"), u.clone()).unwrap()),
            scalar(check(&mut heap, empty_list.clone(), u.clone()).unwrap()),
            scalar(check(&mut heap, Value::from(1), union_alias.clone()).unwrap())
        ]),
    );
    let ga = heap.builtin_type(BuiltinType::GenericAlias).unwrap();
    let mut errors = serde_json::Map::new();
    for (name, values) in [
        ("ga_zero", vec![]),
        ("ga_one", vec![Argument::Positional(list.clone())]),
        (
            "ga_keyword",
            vec![
                Argument::Keyword("origin".into(), list.clone()),
                Argument::Keyword("args".into(), int.clone()),
            ],
        ),
    ] {
        let failure = heap.call(ga, CallArgs { arguments: values }).err().unwrap();
        errors.insert(name.into(), error(&heap, failure));
    }
    for (name, failure) in [
        (
            "ga_index",
            get_item(&heap, a.clone(), string.clone()).unwrap_err(),
        ),
        (
            "union_index",
            get_item(&heap, u.clone(), string.clone()).unwrap_err(),
        ),
        (
            "union_empty",
            get_item(
                &heap,
                Value::Object(union_class),
                Value::Object(empty_tuple),
            )
            .unwrap_err(),
        ),
        (
            "str_subscript",
            get_item(&heap, string, int.clone()).unwrap_err(),
        ),
    ] {
        errors.insert(name.into(), error(&heap, failure));
    }
    let failure = heap.call(union_class, CallArgs::default()).err().unwrap();
    errors.insert("union_call".into(), error(&heap, failure));
    let failure = check(&mut heap, empty_list.clone(), a.clone()).unwrap_err();
    errors.insert("isinstance_parameterized".into(), error(&heap, failure));
    let failure = check(&mut heap, empty_list, union_alias).unwrap_err();
    errors.insert("isinstance_union_error".into(), error(&heap, failure));
    out.insert("errors".into(), Json::Object(errors));
    let mut readonly = serde_json::Map::new();
    for (label, value) in [("alias", a), ("union", u)] {
        for name in ["__args__", "__parameters__", "foo"] {
            let RuntimeError::Raised(exception) = heap
                .set_attribute(value.clone(), name, Value::from(1))
                .unwrap_err()
            else {
                panic!("expected typed attribute error")
            };
            let info = heap.exception_info(exception).unwrap();
            readonly.insert(
                format!("{label}{name}"),
                json!([
                    info.message,
                    info.attribute_name.map(scalar).unwrap_or(Json::Null),
                    info.attribute_obj == Some(value.clone())
                ]),
            );
            heap.clear_exception(exception).unwrap();
        }
    }
    out.insert("readonly".into(), Json::Object(readonly));
    let class = heap
        .type_object(TypeMetadata {
            name: "C".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let alias = heap
        .generic_alias(Value::Object(class), int, false)
        .unwrap();
    let instance = heap.call(alias, CallArgs::default()).unwrap();
    let instance = instance.get().unwrap().object().unwrap();
    out.insert(
        "orig_class".into(),
        json!([
            heap.instance_class(instance).unwrap() == class,
            heap.get_attr(instance, "__orig_class__").unwrap() == Some(Value::Object(alias))
        ]),
    );
    let parameter = heap
        .type_object(TypeMetadata {
            name: "Parameter".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let substituter = heap
        .function(NativeFunction {
            code: no_op,
            environment: None,
            metadata: FunctionMetadata::default(),
        })
        .unwrap();
    heap.set_attr(parameter, "__typing_subst__", Value::Object(substituter))
        .unwrap();
    let parameter = Value::Object(heap.instance(parameter).unwrap());
    let nested = heap
        .type_object(TypeMetadata {
            name: "Nested".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let parameters = heap.tuple(vec![parameter.clone()]).unwrap();
    heap.set_attr(nested, "__parameters__", Value::Object(parameters))
        .unwrap();
    let args = heap
        .list(vec![
            Value::Object(heap.instance(nested).unwrap()),
            parameter.clone(),
            parameter.clone(),
        ])
        .unwrap();
    let arguments = heap
        .tuple(vec![Value::Object(args), Value::Object(nested)])
        .unwrap();
    let alias = heap
        .generic_alias(list, Value::Object(arguments), false)
        .unwrap();
    let parameters = heap.generic_alias_parameters(alias).unwrap();
    let values = heap.tuple_items(parameters).unwrap();
    out.insert(
        "parameters".into(),
        json!([
            values == vec![parameter.clone()],
            values[0] == parameter,
            heap.generic_alias_parameters(alias).unwrap() == parameters
        ]),
    );
    Json::Object(out)
}
#[test]
fn generic_alias_and_union_observations_match_cpython_314() {
    let expected: Json =
        serde_json::from_str(include_str!("fixtures/type_expressions_cpython314.json")).unwrap();
    assert_eq!(observations(), expected);
}
fn shrink_parameter_input(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let input = environment.expect("input");
    heap.list_replace(input, vec![call.varargs[0].clone()])?;
    heap.collect()?;
    Ok(Value::None)
}
#[test]
fn parameter_collection_roots_unvisited_list_snapshot_items_during_descriptor_callbacks() {
    let mut heap = Heap::new();
    let input = heap.list(vec![]).unwrap();
    let first_class = heap
        .type_object(TypeMetadata {
            name: "First".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let getter = heap
        .function(NativeFunction {
            code: shrink_parameter_input,
            environment: Some(input),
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
    heap.set_attr(first_class, "__typing_subst__", Value::Object(property))
        .unwrap();
    let first = heap.instance(first_class).unwrap();
    let second_class = heap
        .type_object(TypeMetadata {
            name: "Second".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    heap.set_attr(second_class, "__typing_subst__", Value::None)
        .unwrap();
    let second = heap.instance(second_class).unwrap();
    heap.list_replace(input, vec![Value::Object(first), Value::Object(second)])
        .unwrap();
    let alias = heap
        .generic_alias(
            Value::Object(heap.builtin_type(BuiltinType::List).unwrap()),
            Value::Object(input),
            false,
        )
        .unwrap();
    let root = heap.root(Value::Object(alias)).unwrap();
    let params = heap.generic_alias_parameters(alias).unwrap();
    assert_eq!(
        heap.tuple_items(params).unwrap(),
        vec![Value::Object(first), Value::Object(second)]
    );
    assert_eq!(heap.list_items(input).unwrap(), vec![Value::Object(first)]);
    heap.collect().unwrap();
    assert!(heap.kind(second).is_ok());
    drop(root);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(second),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        heap.kind(alias),
        Err(RuntimeError::StaleHandle(_))
    ));
}
fn collect_compare(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    heap.collect()?;
    Ok(Value::Bool(false))
}
#[test]
fn union_builder_roots_all_input_arguments_before_user_equality_may_collect() {
    let heap = Heap::new();
    let class = heap
        .type_object(TypeMetadata {
            name: "Unhashable".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let function = heap
        .function(NativeFunction {
            code: collect_compare,
            environment: None,
            metadata: FunctionMetadata {
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.set_attr(class, "__hash__", Value::None).unwrap();
    heap.set_attr(class, "__eq__", Value::Object(function))
        .unwrap();
    let first = heap.instance(class).unwrap();
    let second = heap.instance(class).unwrap();
    let last = heap.list(vec![Value::from(42)]).unwrap();
    let result = heap
        .union_from_values(
            vec![
                Value::Object(first),
                Value::Object(second),
                Value::Object(last),
            ],
            true,
        )
        .unwrap();
    let root = heap.root(result.clone()).unwrap();
    assert_eq!(
        heap.tuple_items(heap.union_info(result.object().unwrap()).unwrap().arguments)
            .unwrap()
            .len(),
        3
    );
    assert_eq!(heap.list_items(last).unwrap(), vec![Value::from(42)]);
    drop(root);
    heap.collect().unwrap();
    assert!(matches!(heap.kind(last), Err(RuntimeError::StaleHandle(_))));
}
fn attr(heap: &mut Heap, value: Value, name: &str) -> Value {
    heap.get_attribute(value, name).unwrap().get().unwrap()
}
#[test]
fn builtin_subscription_creates_real_aliases_and_exact_type_does_not_invent_class_getitem_attribute()
 {
    let mut heap = Heap::new();
    let list = heap.builtin_type(BuiltinType::List).unwrap();
    let int = heap.builtin_type(BuiltinType::Int).unwrap();
    let alias = get_item(&heap, Value::Object(list), Value::Object(int)).unwrap();
    let handle = alias.object().unwrap();
    let _alias = heap.root(alias.clone()).unwrap();
    assert_eq!(heap.kind(handle).unwrap(), ObjectKind::GenericAlias);
    assert_eq!(representation_value(&heap, &alias).unwrap(), "list[int]");
    assert_eq!(
        heap.type_metadata(heap.type_of(&alias).unwrap())
            .unwrap()
            .module,
        "types"
    );
    assert_eq!(
        attr(&mut heap, alias.clone(), "__origin__"),
        Value::Object(list)
    );
    let args = attr(&mut heap, alias.clone(), "__args__").object().unwrap();
    assert_eq!(heap.tuple_items(args).unwrap(), vec![Value::Object(int)]);
    let params = attr(&mut heap, alias.clone(), "__parameters__");
    assert!(
        heap.tuple_items(params.object().unwrap())
            .unwrap()
            .is_empty()
    );
    assert_eq!(attr(&mut heap, alias.clone(), "__parameters__"), params);
    let value = heap.call(handle, CallArgs::default()).unwrap();
    assert_eq!(
        heap.list_items(value.get().unwrap().object().unwrap())
            .unwrap(),
        vec![]
    );
    let typ = heap.builtin_type(BuiltinType::Type).unwrap();
    let result = get_item(&heap, Value::Object(typ), Value::Object(int)).unwrap();
    assert_eq!(representation_value(&heap, &result).unwrap(), "type[int]");
    assert!(matches!(
        heap.get_attribute(Value::Object(typ), "__class_getitem__"),
        Err(RuntimeError::AttributeMissing { .. })
    ));
    let descriptor = heap.get_attr(list, "__class_getitem__").unwrap().unwrap();
    assert_eq!(
        heap.kind(descriptor.object().unwrap()).unwrap(),
        ObjectKind::ClassMethodDescriptor
    );
    let method = attr(&mut heap, Value::Object(list), "__class_getitem__");
    assert_eq!(attr(&mut heap, method, "__self__"), Value::Object(list));
}
#[test]
fn alias_iterator_yields_one_real_unpacked_value_and_releases_original_immediately() {
    let heap = Heap::new();
    let origin = Value::Object(heap.builtin_type(BuiltinType::Tuple).unwrap());
    let args = heap
        .tuple(vec![
            Value::Object(heap.builtin_type(BuiltinType::Int).unwrap()),
            Value::Object(heap.ellipsis().unwrap()),
        ])
        .unwrap();
    let alias = heap
        .generic_alias(origin.clone(), Value::Object(args), false)
        .unwrap();
    let iterator = get_iterator(&heap, Value::Object(alias)).unwrap();
    let yielded = iterator_next(&heap, &iterator.get().unwrap())
        .unwrap()
        .unwrap();
    let starred = yielded.get().unwrap();
    let info = heap.generic_alias_info(starred.object().unwrap()).unwrap();
    assert!(info.unpacked);
    assert_eq!(info.origin, origin);
    assert_eq!(info.arguments, args);
    assert_eq!(
        representation_value(&heap, &starred).unwrap(),
        "*tuple[int, ...]"
    );
    assert_eq!(
        heap.type_metadata(heap.type_of(&iterator.get().unwrap()).unwrap())
            .unwrap()
            .name,
        "generic_alias_iterator"
    );
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(alias),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(
        iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .is_none()
    );
}
#[test]
fn unions_are_actual_flattened_ordered_values_with_order_independent_equality_and_singleton_reduction()
 {
    let mut heap = Heap::new();
    let int = Value::Object(heap.builtin_type(BuiltinType::Int).unwrap());
    let str = Value::Object(heap.builtin_type(BuiltinType::Str).unwrap());
    let left = binary_operation(&heap, int.clone(), str.clone(), BinaryOperator::BitOr).unwrap();
    let _left = heap.root(left.clone()).unwrap();
    assert_eq!(
        heap.kind(left.object().unwrap()).unwrap(),
        ObjectKind::Union
    );
    assert_eq!(
        heap.type_metadata(heap.type_of(&left).unwrap())
            .unwrap()
            .name,
        "Union"
    );
    assert_eq!(
        heap.type_metadata(heap.type_of(&left).unwrap())
            .unwrap()
            .module,
        "typing"
    );
    assert_eq!(representation_value(&heap, &left).unwrap(), "int | str");
    let reverse = binary_operation(&heap, str, int.clone(), BinaryOperator::BitOr).unwrap();
    assert!(
        truthy(
            &heap,
            &compare_values(&heap, left.clone(), reverse, Comparison::Equal).unwrap()
        )
        .unwrap()
    );
    assert_eq!(
        binary_operation(&heap, int.clone(), int.clone(), BinaryOperator::BitOr).unwrap(),
        int
    );
    let optional =
        binary_operation(&heap, left.clone(), Value::None, BinaryOperator::BitOr).unwrap();
    assert_eq!(
        representation_value(&heap, &optional).unwrap(),
        "int | str | None"
    );
    let args = attr(&mut heap, optional.clone(), "__args__")
        .object()
        .unwrap();
    assert_eq!(heap.tuple_items(args).unwrap().len(), 3);
    let cls = heap.builtin_type(BuiltinType::Union).unwrap();
    assert_eq!(attr(&mut heap, left, "__origin__"), Value::Object(cls));
    let input = heap
        .tuple(vec![
            Value::from("X"),
            Value::Object(heap.builtin_type(BuiltinType::Int).unwrap()),
        ])
        .unwrap();
    let checked = get_item(&heap, Value::Object(cls), Value::Object(input)).unwrap();
    assert_eq!(
        representation_value(&heap, &checked).unwrap(),
        "ForwardRef('X') | int"
    );
}
