use pyrustc_web_compat_runtime::*;

fn invoke(heap: &Heap, receiver: Value, name: &str, args: Vec<Value>) -> RuntimeResult<RootGuard> {
    let mut heap = heap.clone();
    let method = heap.get_attribute(receiver, name)?;
    heap.call(
        method.get()?.object().unwrap(),
        CallArgs {
            arguments: args.into_iter().map(Argument::Positional).collect(),
        },
    )
}
fn stale(heap: &Heap, handle: ObjectHandle) {
    assert!(matches!(heap.kind(handle),Err(RuntimeError::StaleHandle(h))if h==handle));
}
fn sequence(heap: &Heap, value: Value) -> Vec<Value> {
    let iterator = get_iterator(heap, value).unwrap();
    let mut result = Vec::new();
    while let Some(value) = iterator_next(heap, &iterator.get().unwrap()).unwrap() {
        result.push(value.get().unwrap());
    }
    result
}

#[test]
fn actual_views_trace_one_live_dictionary_and_release_cycles_without_changing_snapshot_api() {
    let heap = Heap::new();
    let dictionary = heap.dict().unwrap();
    let payload = heap.list(vec![Value::from(10i64)]).unwrap();
    heap.dict_set(dictionary, Value::from("x"), Value::Object(payload))
        .unwrap();
    let snapshot = heap.dict_items(dictionary).unwrap();
    let view = heap
        .dictionary_view(dictionary, DictionaryViewKind::Values)
        .unwrap();
    let view_root = heap.root(Value::Object(view)).unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.kind(dictionary).unwrap(), ObjectKind::Dict);
    assert_eq!(heap.kind(payload).unwrap(), ObjectKind::List);
    heap.dict_set(dictionary, Value::from("x"), Value::from(22i64))
        .unwrap();
    assert_eq!(snapshot[0].1, Value::Object(payload));
    assert_eq!(
        sequence(&heap, Value::Object(view)),
        vec![Value::from(22i64)]
    );
    heap.collect().unwrap();
    stale(&heap, payload);
    heap.dict_set(dictionary, Value::from("cycle"), Value::Object(view))
        .unwrap();
    drop(view_root);
    heap.collect().unwrap();
    stale(&heap, view);
    stale(&heap, dictionary);
}

#[test]
fn values_and_items_iterators_observe_replacements_and_size_failure_is_sticky() {
    let heap = Heap::new();
    let dictionary = heap.dict().unwrap();
    for (key, n) in [("a", 1), ("b", 2)] {
        heap.dict_set(dictionary, Value::from(key), Value::from(n))
            .unwrap();
    }
    for kind in [DictionaryViewKind::Values, DictionaryViewKind::Items] {
        let view = heap.dictionary_view(dictionary, kind).unwrap();
        let _view = heap.root(Value::Object(view)).unwrap();
        let iterator = heap.dictionary_view_iterator(view, false).unwrap();
        let first = next_value(&heap, &iterator.get().unwrap()).unwrap();
        assert_eq!(
            if kind == DictionaryViewKind::Items {
                heap.tuple_items(first.get().unwrap().object().unwrap())
                    .unwrap()[0]
                    .clone()
            } else {
                first.get().unwrap()
            },
            if kind == DictionaryViewKind::Items {
                Value::from("a")
            } else {
                Value::from(1i64)
            }
        );
        heap.dict_set(dictionary, Value::from("b"), Value::from(20i64))
            .unwrap();
        let second = next_value(&heap, &iterator.get().unwrap()).unwrap();
        assert_eq!(
            if kind == DictionaryViewKind::Items {
                heap.tuple_items(second.get().unwrap().object().unwrap())
                    .unwrap()[1]
                    .clone()
            } else {
                second.get().unwrap()
            },
            Value::from(20i64)
        );
        heap.dict_set(dictionary, Value::from("c"), Value::from(30i64))
            .unwrap();
        assert!(
            matches!(next_value(&heap,&iterator.get().unwrap()),Err(RuntimeError::RuntimeError(message))if message=="dictionary changed size during iteration")
        );
        heap.dict_remove(dictionary, &Value::from("c")).unwrap();
        assert!(
            matches!(next_value(&heap,&iterator.get().unwrap()),Err(RuntimeError::RuntimeError(message))if message=="dictionary changed size during iteration")
        );
    }
}

#[test]
fn iterator_owns_dictionary_until_exhaustion_and_mapping_is_a_fresh_live_readonly_proxy() {
    let heap = Heap::new();
    let dictionary = heap.dict().unwrap();
    heap.dict_set(dictionary, Value::from("a"), Value::from(1i64))
        .unwrap();
    let view = heap
        .dictionary_view(dictionary, DictionaryViewKind::Keys)
        .unwrap();
    let iterator = heap.dictionary_view_iterator(view, false).unwrap();
    heap.collect().unwrap();
    stale(&heap, view);
    assert_eq!(heap.kind(dictionary).unwrap(), ObjectKind::Dict);
    assert_eq!(
        next_value(&heap, &iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::from("a")
    );
    assert!(
        iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .is_none()
    );
    heap.collect().unwrap();
    stale(&heap, dictionary);
    let dictionary = heap.dict().unwrap();
    let view = heap
        .dictionary_view(dictionary, DictionaryViewKind::Keys)
        .unwrap();
    let _view = heap.root(Value::Object(view)).unwrap();
    let mut facade = heap.clone();
    let a = facade
        .get_attribute(Value::Object(view), "mapping")
        .unwrap();
    let b = facade
        .get_attribute(Value::Object(view), "mapping")
        .unwrap();
    assert_ne!(a.get().unwrap(), b.get().unwrap());
    heap.dict_set(dictionary, Value::from("x"), Value::from(3i64))
        .unwrap();
    assert_eq!(
        get_item(&heap, a.get().unwrap(), Value::from("x")).unwrap(),
        Value::from(3i64)
    );
    assert!(matches!(
        set_item(&heap, a.get().unwrap(), Value::from("x"), Value::None),
        Err(RuntimeError::TypeError(_))
    ));
}

fn collecting_eq(
    heap: &mut Heap,
    _env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let owner = call.get("self").unwrap().object().unwrap();
    let dictionary = heap
        .get_attr(owner, "dictionary")?
        .unwrap()
        .object()
        .unwrap();
    heap.dict_remove(dictionary, &Value::from("x"))?;
    heap.collect()?;
    assert_eq!(heap.kind(owner)?, ObjectKind::Instance);
    Ok(Value::Bool(true))
}
#[test]
fn item_value_comparison_can_remove_itself_and_collect_without_borrow_or_root_loss() {
    let heap = Heap::new();
    let class = heap
        .type_object(TypeMetadata {
            name: "Collecting".into(),
            module: "view_tests".into(),
            bases: vec![],
        })
        .unwrap();
    let method = heap
        .function(NativeFunction {
            code: collecting_eq,
            environment: None,
            metadata: FunctionMetadata {
                name: "__eq__".into(),
                qualname: "Collecting.__eq__".into(),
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
    heap.set_attr(class, "__eq__", Value::Object(method))
        .unwrap();
    let object = heap.instance(class).unwrap();
    let dictionary = heap.dict().unwrap();
    heap.set_attr(object, "dictionary", Value::Object(dictionary))
        .unwrap();
    heap.dict_set(dictionary, Value::from("x"), Value::Object(object))
        .unwrap();
    let view = heap
        .dictionary_view(dictionary, DictionaryViewKind::Items)
        .unwrap();
    let root = heap.root(Value::Object(view)).unwrap();
    let pair = heap
        .tuple(vec![Value::from("x"), Value::from(2i64)])
        .unwrap();
    assert!(
        heap.dictionary_view_contains(view, &Value::Object(pair))
            .unwrap()
    );
    assert!(heap.dict_items(dictionary).unwrap().is_empty());
    drop(root);
    heap.collect().unwrap();
    stale(&heap, view);
    stale(&heap, object);
    stale(&heap, dictionary);
}

#[test]
fn keys_and_items_are_setlike_while_values_keep_identity_equality_and_hashability() {
    let heap = Heap::new();
    let dictionary = heap.dict().unwrap();
    heap.dict_set(dictionary, Value::from("x"), Value::from(1i64))
        .unwrap();
    let keys = heap
        .dictionary_view(dictionary, DictionaryViewKind::Keys)
        .unwrap();
    let values = heap
        .dictionary_view(dictionary, DictionaryViewKind::Values)
        .unwrap();
    let items = heap
        .dictionary_view(dictionary, DictionaryViewKind::Items)
        .unwrap();
    let _roots = [
        heap.root(Value::Object(keys)).unwrap(),
        heap.root(Value::Object(values)).unwrap(),
        heap.root(Value::Object(items)).unwrap(),
    ];
    let set = heap.set_from_values(vec![Value::from("x")]).unwrap();
    assert_eq!(
        compare_values(
            &heap,
            Value::Object(keys),
            Value::Object(set),
            Comparison::Equal
        )
        .unwrap(),
        Value::Bool(true)
    );
    let new_values = heap
        .dictionary_view(dictionary, DictionaryViewKind::Values)
        .unwrap();
    assert_eq!(
        compare_values(
            &heap,
            Value::Object(values),
            Value::Object(new_values),
            Comparison::Equal
        )
        .unwrap(),
        Value::Bool(false)
    );
    let index = heap.dict().unwrap();
    heap.dict_set(index, Value::Object(values), Value::from(5i64))
        .unwrap();
    assert_eq!(
        heap.dict_get(index, &Value::Object(values)).unwrap(),
        Some(Value::from(5i64))
    );
    for (view, name) in [(keys, "dict_keys"), (items, "dict_items")] {
        assert!(
            matches!(heap.dict_set(index,Value::Object(view),Value::None),Err(RuntimeError::TypeError(message))if message==format!("cannot use '{name}' as a dict key (unhashable type: '{name}')"))
        );
    }
    for view in [keys, values, items] {
        let error = heap.weak_reference(view).err().unwrap();
        assert!(heap.error_matches(&error, BuiltinType::TypeError).unwrap());
        if let RuntimeError::Raised(h) = error {
            heap.clear_exception(h).unwrap();
        }
    }
    let result = invoke(
        &heap,
        Value::Object(keys),
        "__or__",
        vec![Value::Object(heap.list(vec![Value::from("z")]).unwrap())],
    )
    .unwrap();
    assert_eq!(
        heap.set_len(result.get().unwrap().object().unwrap())
            .unwrap(),
        2
    );
}

#[test]
fn view_identity_constructor_finality_weakref_and_hashability_match_cpython314_oracle() {
    let oracle: serde_json::Value =
        serde_json::from_str(include_str!("dictionary_views-python314.json")).unwrap();
    let mut heap = Heap::new();
    let dictionary = heap.dict().unwrap();
    let _dictionary = heap.root(Value::Object(dictionary)).unwrap();
    for (kind, case) in [
        DictionaryViewKind::Keys,
        DictionaryViewKind::Values,
        DictionaryViewKind::Items,
    ]
    .into_iter()
    .zip(oracle["cases"].as_array().unwrap())
    {
        let view = heap.dictionary_view(dictionary, kind).unwrap();
        let _view = heap.root(Value::Object(view)).unwrap();
        let class = heap.type_of(&Value::Object(view)).unwrap();
        let metadata = heap.type_metadata(class).unwrap();
        assert_eq!(metadata.name, case["type"].as_str().unwrap());
        assert_eq!(metadata.module, case["module"].as_str().unwrap());
        let construct = heap.call(class, CallArgs::default()).err().unwrap();
        assert!(
            matches!(construct,RuntimeError::TypeError(message)if message==case["construct"]["message"].as_str().unwrap())
        );
        let subclass = heap
            .type_object(TypeMetadata {
                name: "Child".into(),
                module: "test".into(),
                bases: vec![class],
            })
            .unwrap_err();
        assert!(
            matches!(subclass,RuntimeError::TypeError(message)if message==case["subclass"]["message"].as_str().unwrap())
        );
        let weak = heap.weak_reference(view).err().unwrap();
        assert!(
            matches!(weak,RuntimeError::TypeError(message)if message==case["weakref"]["message"].as_str().unwrap())
        );
        let target = heap.dict().unwrap();
        assert_eq!(
            heap.dict_set(target, Value::Object(view), Value::None)
                .is_ok(),
            case["hashable"].as_bool().unwrap()
        );
    }
}

#[test]
fn native_repr_dispatch_and_reverse_popitem_position_reuse_match_python() {
    let heap = Heap::new();
    let dictionary = heap.dict().unwrap();
    let _dictionary = heap.root(Value::Object(dictionary)).unwrap();
    let view = heap
        .dictionary_view(dictionary, DictionaryViewKind::Values)
        .unwrap();
    let _view = heap.root(Value::Object(view)).unwrap();
    heap.dict_set(dictionary, Value::from("self"), Value::Object(view))
        .unwrap();
    assert_eq!(
        representation_value(&heap, &Value::Object(view)).unwrap(),
        "dict_values([...])"
    );
    assert_eq!(
        invoke(&heap, Value::Object(view), "__repr__", vec![])
            .unwrap()
            .get()
            .unwrap(),
        Value::from("dict_values([...])")
    );
    heap.dict_remove(dictionary, &Value::from("self")).unwrap();
    for (key, n) in [("a", 1), ("b", 2), ("c", 3)] {
        heap.dict_set(dictionary, Value::from(key), Value::from(n))
            .unwrap();
    }
    let iterator = heap.dictionary_view_iterator(view, true).unwrap();
    invoke(&heap, Value::Object(dictionary), "popitem", vec![]).unwrap();
    heap.dict_set(dictionary, Value::from("d"), Value::from(4i64))
        .unwrap();
    assert_eq!(
        sequence(&heap, iterator.get().unwrap()),
        vec![Value::from(4i64), Value::from(2i64), Value::from(1i64)]
    );
}
