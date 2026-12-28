use num_bigint::BigInt;
use pyrustc_web_compat_runtime::*;

fn cmp(heap: &Heap, a: Value, b: Value, op: Comparison) -> bool {
    match compare_values(heap, a, b, op).unwrap() {
        Value::Bool(v) => v,
        other => panic!("{other:?}"),
    }
}

fn compared_kind(
    heap: &mut Heap,
    _environment: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::from(
        heap.type_metadata(heap.type_of(arguments.get("other").unwrap())?)?
            .name,
    ))
}

#[test]
fn mapping_proxy_is_live_readonly_and_forwards_only_its_own_comparison() {
    let heap = Heap::new();
    let dictionary = heap.dict().unwrap();
    let proxy = heap.mapping_proxy(dictionary).unwrap();
    let _proxy = heap.root(Value::Object(proxy)).unwrap();
    assert!(!truthy(&heap, &Value::Object(proxy)).unwrap());
    heap.dict_set(dictionary, Value::from("x"), Value::from(2))
        .unwrap();
    assert_eq!(length(&heap, &Value::Object(proxy)).unwrap(), 1);
    assert!(truthy(&heap, &Value::Object(proxy)).unwrap());
    assert!(contains_value(&heap, &Value::Object(proxy), &Value::from("x")).unwrap());
    assert_eq!(
        get_item(&heap, Value::Object(proxy), Value::from("x")).unwrap(),
        Value::from(2)
    );
    assert!(
        matches!(set_item(&heap,Value::Object(proxy),Value::from("x"),Value::from(3)),Err(RuntimeError::TypeError(message)) if message=="'mappingproxy' object does not support item assignment")
    );
    assert!(cmp(
        &heap,
        Value::Object(proxy),
        Value::Object(dictionary),
        Comparison::Equal
    ));
    assert!(cmp(
        &heap,
        Value::Object(dictionary),
        Value::Object(proxy),
        Comparison::Equal
    ));
    let function = heap
        .function(NativeFunction {
            code: compared_kind,
            environment: None,
            metadata: FunctionMetadata {
                signature: Signature {
                    parameters: vec![
                        Parameter::required("self", ParameterKind::PositionalOnly),
                        Parameter::required("other", ParameterKind::PositionalOnly),
                    ],
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "Other".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    heap.set_attr(class, "__eq__", Value::Object(function))
        .unwrap();
    let instance = heap.instance(class).unwrap();
    let _instance = heap.root(Value::Object(instance)).unwrap();
    assert_eq!(
        compare_values(
            &heap,
            Value::Object(proxy),
            Value::Object(instance),
            Comparison::Equal
        )
        .unwrap(),
        Value::from("dict")
    );
    assert_eq!(
        compare_values(
            &heap,
            Value::Object(instance),
            Value::Object(proxy),
            Comparison::Equal
        )
        .unwrap(),
        Value::from("mappingproxy")
    );
    heap.collect().unwrap();
    assert_eq!(
        heap.dict_get(dictionary, &Value::from("x")).unwrap(),
        Some(Value::from(2))
    );
}
#[test]
fn integer_float_order_does_not_round_large_integers() {
    let heap = Heap::new();
    assert!(cmp(
        &heap,
        Value::Int((BigInt::from(1) << 53usize) + 1),
        Value::Float(9007199254740992.0),
        Comparison::Greater
    ));
    assert!(cmp(
        &heap,
        Value::from(-1),
        Value::Float(-1.5),
        Comparison::Greater
    ));
    assert!(cmp(
        &heap,
        Value::from(-1),
        Value::Float(-0.5),
        Comparison::Less
    ));
    assert!(cmp(
        &heap,
        Value::Float(f64::NAN),
        Value::Float(f64::NAN),
        Comparison::NotEqual
    ));
    assert!(!cmp(
        &heap,
        Value::Float(f64::NAN),
        Value::from(1),
        Comparison::Less
    ));
    assert!(cmp(
        &heap,
        Value::Int(BigInt::from(1) << 1000usize),
        Value::Float(1e300),
        Comparison::Greater
    ));
}

#[test]
fn cells_compare_contents_and_empty_state_without_an_identity_shortcut() {
    let heap = Heap::new();
    let empty = heap.cell(None).unwrap();
    let full = heap.cell(Some(Value::from(7))).unwrap();
    let other = heap.cell(Some(Value::from(7))).unwrap();
    for (operation, empty_full, full_empty, empty_empty) in [
        (Comparison::Equal, false, false, true),
        (Comparison::NotEqual, true, true, false),
        (Comparison::Less, true, false, false),
        (Comparison::LessEqual, true, false, true),
        (Comparison::Greater, false, true, false),
        (Comparison::GreaterEqual, false, true, true),
    ] {
        assert_eq!(
            cmp(&heap, Value::Object(empty), Value::Object(full), operation),
            empty_full
        );
        assert_eq!(
            cmp(&heap, Value::Object(full), Value::Object(empty), operation),
            full_empty
        );
        assert_eq!(
            cmp(&heap, Value::Object(empty), Value::Object(empty), operation),
            empty_empty
        );
    }
    assert!(cmp(
        &heap,
        Value::Object(full),
        Value::Object(other),
        Comparison::Equal
    ));
    let nan = heap.cell(Some(Value::Float(f64::NAN))).unwrap();
    assert!(!cmp(
        &heap,
        Value::Object(nan),
        Value::Object(nan),
        Comparison::Equal
    ));
    assert!(cmp(
        &heap,
        Value::Object(nan),
        Value::Object(nan),
        Comparison::NotEqual
    ));
    heap.cell_set(full, Some(Value::Object(full))).unwrap();
    heap.cell_set(other, Some(Value::Object(other))).unwrap();
    assert!(matches!(
        compare_values(
            &heap,
            Value::Object(full),
            Value::Object(other),
            Comparison::Equal
        ),
        Err(RuntimeError::Unsupported(_))
    ));
}
#[test]
fn sequence_index_slice_and_mutation_keep_aliases() {
    let heap = Heap::new();
    let list = heap
        .list(vec![Value::from(1), Value::from(2), Value::from(3)])
        .unwrap();
    let root = heap.root(Value::Object(list)).unwrap();
    assert_eq!(
        get_item(&heap, root.get().unwrap(), Value::from(-1)).unwrap(),
        Value::from(3)
    );
    set_item(&heap, root.get().unwrap(), Value::from(-1), Value::from(9)).unwrap();
    assert_eq!(
        heap.list_items(list).unwrap(),
        vec![Value::from(1), Value::from(2), Value::from(9)]
    );
    let reverse = get_slice(
        &heap,
        root.get().unwrap(),
        None,
        None,
        Some(Value::from(-1)),
    )
    .unwrap();
    assert_eq!(
        heap.list_items(reverse.object().unwrap()).unwrap(),
        vec![Value::from(9), Value::from(2), Value::from(1)]
    );
    assert_eq!(
        get_slice(
            &heap,
            Value::from("a한🙂z"),
            None,
            None,
            Some(Value::from(-2))
        )
        .unwrap(),
        Value::from("z한")
    );
    assert!(matches!(
        get_item(
            &heap,
            root.get().unwrap(),
            Value::Int(BigInt::from(1) << 100usize)
        ),
        Err(RuntimeError::IndexError(_))
    ));
    assert!(matches!(
        get_slice(&heap, root.get().unwrap(), None, None, Some(Value::from(0))),
        Err(RuntimeError::ValueError(_))
    ));
}
fn mutate_index(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let list = heap
        .get_attr(environment.unwrap(), "list")?
        .unwrap()
        .object()
        .unwrap();
    heap.list_append(list, Value::from(9))?;
    heap.collect()?;
    Ok(Value::from(-1))
}
#[test]
fn index_callback_runs_before_sequence_size_is_observed() {
    let heap = Heap::new();
    let list = heap.list(vec![Value::from(1)]).unwrap();
    let list_root = heap.root(Value::Object(list)).unwrap();
    let environment = heap.module("env").unwrap();
    heap.set_attr(environment, "list", Value::Object(list))
        .unwrap();
    let function = heap
        .function(NativeFunction {
            code: mutate_index,
            environment: Some(environment),
            metadata: FunctionMetadata {
                signature: Signature {
                    parameters: vec![Parameter::required("self", ParameterKind::PositionalOnly)],
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "Index".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    heap.set_attr(class, "__index__", Value::Object(function))
        .unwrap();
    let index = heap.instance(class).unwrap();
    let index_root = heap.root(Value::Object(index)).unwrap();
    assert_eq!(
        get_item(&heap, list_root.get().unwrap(), index_root.get().unwrap()).unwrap(),
        Value::from(9)
    );
    heap.collect().unwrap();
    assert!(heap.kind(list).is_ok());
}
#[test]
fn container_equality_and_membership_use_values_and_order() {
    let heap = Heap::new();
    let a = heap.list(vec![Value::from(1), Value::from("x")]).unwrap();
    let b = heap
        .list(vec![Value::from(true), Value::from("x")])
        .unwrap();
    assert!(cmp(
        &heap,
        Value::Object(a),
        Value::Object(b),
        Comparison::Equal
    ));
    assert!(contains_value(&heap, &Value::Object(a), &Value::from(true)).unwrap());
    let a = heap.dict().unwrap();
    let b = heap.dict().unwrap();
    heap.dict_set(a, Value::from("key"), Value::from(1))
        .unwrap();
    heap.dict_set(b, Value::from("key"), Value::from(true))
        .unwrap();
    assert!(cmp(
        &heap,
        Value::Object(a),
        Value::Object(b),
        Comparison::Equal
    ));
    assert!(
        contains_value(
            &heap,
            &Value::from(vec![0, 255, 128]),
            &Value::from(vec![255, 128])
        )
        .unwrap()
    );
    assert!(matches!(
        contains_value(&heap, &Value::from(vec![0]), &Value::from(256)),
        Err(RuntimeError::ValueError(_))
    ));
}
