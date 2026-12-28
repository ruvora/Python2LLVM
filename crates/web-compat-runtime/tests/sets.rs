use pyrustc_web_compat_runtime::*;

fn call(
    heap: &Heap,
    receiver: ObjectHandle,
    name: &str,
    values: Vec<Value>,
) -> RuntimeResult<RootGuard> {
    let mut view = heap.clone();
    let method = view.get_attribute(Value::Object(receiver), name)?;
    view.call(
        method.get()?.object().unwrap(),
        CallArgs {
            arguments: values.into_iter().map(Argument::Positional).collect(),
        },
    )
}
fn numbers(heap: &Heap, set: ObjectHandle) -> Vec<String> {
    let mut values = heap
        .set_items(set)
        .unwrap()
        .into_iter()
        .map(|v| match v {
            Value::Int(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            other => panic!("{other:?}"),
        })
        .collect::<Vec<_>>();
    values.sort();
    values
}

#[test]
fn indexed_numeric_keys_keep_equivalence_and_survive_ordered_mutation() -> RuntimeResult<()> {
    let heap = Heap::new();
    let dictionary = heap.dict()?;
    let _dictionary = heap.root(Value::Object(dictionary))?;
    let set = heap.set_from_values((0..64_i64).map(Value::from).collect())?;
    let _set = heap.root(Value::Object(set))?;
    for key in 0..64_i64 {
        heap.dict_set(dictionary, Value::from(key), Value::from(key + 1))?;
    }
    heap.dict_set(dictionary, Value::Float(-0.0), Value::from(99))?;
    assert_eq!(heap.dict_get(dictionary, &Value::Bool(false))?, Some(Value::from(99)));
    heap.dict_remove(dictionary, &Value::from(2))?;
    heap.set_discard(set, &Value::Float(2.0))?;
    assert!(!heap.set_contains(set, &Value::from(2))?);
    let wide = Value::Int(num_bigint::BigInt::from(i64::MAX) + 1);
    heap.dict_set(dictionary, Value::from(i64::MAX), Value::from(80))?;
    heap.dict_set(dictionary, wide.clone(), Value::from(81))?;
    heap.set_add(set, wide.clone())?;
    assert_eq!(heap.dict_get(dictionary, &Value::Float(2_f64.powi(63)))?, Some(Value::from(81)));
    assert_eq!(heap.dict_get(dictionary, &Value::from(i64::MAX))?, Some(Value::from(80)));
    assert!(heap.set_contains(set, &Value::Float(2_f64.powi(63)))?);
    let pairs = heap.dict_items(dictionary)?;
    assert_eq!(pairs[0].0, Value::from(0));
    assert_eq!(pairs[2].0, Value::from(3));
    assert_eq!(heap.dict_get(dictionary, &Value::Float(63.0))?, Some(Value::from(64)));
    let popped = call(&heap, dictionary, "popitem", vec![])?;
    let popped = heap.tuple_items(popped.get()?.object().unwrap())?;
    assert_eq!(popped[0], wide);
    assert_eq!(heap.dict_get(dictionary, &Value::Float(2_f64.powi(63)))?, None);
    let copied = heap.set_from_values(vec![])?;
    let _copied = heap.root(Value::Object(copied))?;
    heap.set_update(copied, Value::Object(set))?;
    assert!(heap.set_contains(copied, &wide)?);
    assert!(!heap.set_contains(copied, &Value::from(2))?);
    heap.set_clear(copied)?;
    heap.set_add(copied, Value::Bool(true))?;
    assert_eq!(heap.set_len(copied)?, 1);
    assert!(heap.set_contains(copied, &Value::Float(1.0))?);
    Ok(())
}

#[test]
fn actual_set_layout_deduplicates_primitive_numeric_equality_and_preserves_first_key() {
    let heap = Heap::new();
    let set = heap
        .set_from_values(vec![
            Value::Bool(true),
            Value::from(1i64),
            Value::Float(1.0),
            Value::from("one"),
            Value::from(vec![1u8]),
        ])
        .unwrap();
    let _root = heap.root(Value::Object(set)).unwrap();
    assert_eq!(heap.kind(set).unwrap(), ObjectKind::Set);
    assert_eq!(
        heap.type_of(&Value::Object(set)).unwrap(),
        heap.builtin_type(BuiltinType::Set).unwrap()
    );
    assert_eq!(heap.set_len(set).unwrap(), 3);
    assert_eq!(heap.set_items(set).unwrap()[0], Value::Bool(true));
    assert!(heap.set_contains(set, &Value::Float(1.0)).unwrap());
    let alias = set;
    heap.set_add(set, Value::from(2i64)).unwrap();
    assert!(heap.set_contains(alias, &Value::from(2i64)).unwrap());
    heap.set_discard(set, &Value::from("absent")).unwrap();
    heap.set_remove(set, &Value::from(2i64)).unwrap();
    assert_eq!(heap.set_len(set).unwrap(), 3);
    let error = heap.set_remove(set, &Value::from(99i64)).unwrap_err();
    let RuntimeError::Raised(error) = error else {
        panic!()
    };
    let info = heap.exception_info(error).unwrap();
    assert_eq!(info.arguments, vec![Value::from(99i64)]);
    assert!(
        heap.exception_matches(error, heap.builtin_type(BuiltinType::KeyError).unwrap())
            .unwrap()
    );
    heap.clear_exception(error).unwrap();
    heap.set_clear(set).unwrap();
    let error = heap.set_pop(set).unwrap_err();
    let RuntimeError::Raised(error) = error else {
        panic!()
    };
    assert_eq!(
        heap.exception_info(error).unwrap().arguments,
        vec![Value::from("pop from an empty set")]
    );
    heap.clear_exception(error).unwrap();
    assert!(matches!(
        heap.dict_items(set),
        Err(RuntimeError::TypeError(_))
    ));
    assert!(!truthy(&heap, &Value::Object(set)).unwrap());
    assert_eq!(length(&heap, &Value::Object(set)).unwrap(), 0);
}
#[test]
fn frozen_set_is_actual_immutable_value_with_exact_constructor_and_copy_identity() {
    let mut heap = Heap::new();
    let frozen = heap
        .frozenset_from_values(vec![Value::from(1i64), Value::from(2i64)])
        .unwrap();
    let _root = heap.root(Value::Object(frozen)).unwrap();
    let class = heap.builtin_type(BuiltinType::FrozenSet).unwrap();
    assert_eq!(heap.kind(frozen).unwrap(), ObjectKind::FrozenSet);
    assert_eq!(heap.type_of(&Value::Object(frozen)).unwrap(), class);
    let constructor = heap
        .call(
            class,
            CallArgs {
                arguments: vec![Argument::Positional(Value::Object(frozen))],
            },
        )
        .unwrap();
    assert_eq!(constructor.get().unwrap(), Value::Object(frozen));
    assert_eq!(
        call(&heap, frozen, "copy", vec![]).unwrap().get().unwrap(),
        Value::Object(frozen)
    );
    assert!(matches!(
        heap.set_add(frozen, Value::from(3i64)),
        Err(RuntimeError::TypeError(_))
    ));
    let error = heap
        .get_attribute(Value::Object(frozen), "add")
        .err()
        .unwrap();
    assert!(
        heap.error_matches(&error, BuiltinType::AttributeError)
            .unwrap()
    );
    if let RuntimeError::Raised(error) = error {
        heap.clear_exception(error).unwrap();
    }
    let empty1 = heap.call(class, CallArgs::default()).unwrap();
    let empty2 = heap.call(class, CallArgs::default()).unwrap();
    assert_ne!(empty1.get().unwrap(), empty2.get().unwrap());
    let set = heap
        .set_from_values(vec![Value::from(1i64), Value::from(2i64)])
        .unwrap();
    let _set = heap.root(Value::Object(set)).unwrap();
    assert_eq!(
        compare_values(
            &heap,
            Value::Object(set),
            Value::Object(frozen),
            Comparison::Equal
        )
        .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        compare_values(
            &heap,
            Value::Object(set),
            Value::Object(frozen),
            Comparison::Less
        )
        .unwrap(),
        Value::Bool(false)
    );
    assert!(matches!(
        heap.instance(class),
        Err(RuntimeError::TypeError(_))
    ));
    let subtype = heap.type_object(TypeMetadata {
        name: "NativeFrozenSet".into(),
        module: "x".into(),
        bases: vec![class],
    }).unwrap();
    let instance = heap.call(subtype, CallArgs::default()).unwrap();
    assert_eq!(heap.kind(instance.get().unwrap().object().unwrap()).unwrap(), ObjectKind::FrozenSet);
    assert_eq!(heap.type_of(&instance.get().unwrap()).unwrap(), subtype);
}
#[test]
fn set_iteration_retains_source_detects_size_change_stickily_and_allows_same_size_mutation() {
    let heap = Heap::new();
    let set = heap
        .set_from_values(vec![Value::from(1i64), Value::from(2i64)])
        .unwrap();
    let iterator = get_iterator(&heap, Value::Object(set)).unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.type_metadata(heap.type_of(&iterator.get().unwrap()).unwrap())
            .unwrap()
            .name,
        "set_iterator"
    );
    assert_eq!(
        next_value(&heap, &iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::from(1i64)
    );
    heap.set_discard(set, &Value::from(2i64)).unwrap();
    heap.set_add(set, Value::from(3i64)).unwrap();
    assert_eq!(
        next_value(&heap, &iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::from(3i64)
    );
    assert!(
        iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .is_none()
    );
    let iterator = get_iterator(&heap, Value::Object(set)).unwrap();
    heap.set_add(set, Value::from(4i64)).unwrap();
    for _ in 0..2 {
        assert!(
            matches!(next_value(&heap,&iterator.get().unwrap()),Err(RuntimeError::RuntimeError(message))if message=="Set changed size during iteration")
        );
    }
    heap.set_discard(set, &Value::from(4i64)).unwrap();
    assert!(
        matches!(next_value(&heap,&iterator.get().unwrap()),Err(RuntimeError::RuntimeError(message))if message=="Set changed size during iteration")
    );
}
#[test]
fn set_methods_accept_iterables_preserve_left_kind_and_compare_by_subset() {
    let heap = Heap::new();
    let set = heap
        .set_from_values(vec![Value::from(1i64), Value::from(2i64)])
        .unwrap();
    let _root = heap.root(Value::Object(set)).unwrap();
    let other = heap
        .list(vec![
            Value::from(2i64),
            Value::from(3i64),
            Value::from(3i64),
        ])
        .unwrap();
    let _other = heap.root(Value::Object(other)).unwrap();
    for (method, expected) in [
        ("union", vec!["1", "2", "3"]),
        ("intersection", vec!["2"]),
        ("difference", vec!["1"]),
        ("symmetric_difference", vec!["1", "3"]),
    ] {
        let result = call(&heap, set, method, vec![Value::Object(other)]).unwrap();
        assert_eq!(
            numbers(&heap, result.get().unwrap().object().unwrap()),
            expected
        );
    }
    assert_eq!(
        call(&heap, set, "isdisjoint", vec![Value::Object(other)])
            .unwrap()
            .get()
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        call(&heap, set, "issubset", vec![Value::Object(other)])
            .unwrap()
            .get()
            .unwrap(),
        Value::Bool(false)
    );
    let frozen = heap.frozenset_from_values(vec![Value::from(1i64)]).unwrap();
    let _frozen = heap.root(Value::Object(frozen)).unwrap();
    let result = call(&heap, frozen, "union", vec![Value::Object(other)]).unwrap();
    assert_eq!(
        heap.kind(result.get().unwrap().object().unwrap()).unwrap(),
        ObjectKind::FrozenSet
    );
    assert_eq!(
        compare_values(
            &heap,
            Value::Object(frozen),
            Value::Object(set),
            Comparison::Less
        )
        .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        compare_values(
            &heap,
            Value::Object(set),
            Value::Object(frozen),
            Comparison::GreaterEqual
        )
        .unwrap(),
        Value::Bool(true)
    );
    let copy = call(&heap, set, "copy", vec![]).unwrap();
    assert_ne!(copy.get().unwrap(), Value::Object(set));
    assert_eq!(
        compare_values(
            &heap,
            copy.get().unwrap(),
            Value::Object(set),
            Comparison::Equal
        )
        .unwrap(),
        Value::Bool(true)
    );
}
#[test]
fn unsupported_hashing_is_explicit_and_set_dictionary_gc_edges_preserve_identity_keys() {
    let heap = Heap::new();
    let set = heap.set_from_values(vec![]).unwrap();
    let _root = heap.root(Value::Object(set)).unwrap();
    let list = heap.list(vec![]).unwrap();
    assert!(
        matches!(heap.set_add(set,Value::Object(list)),Err(RuntimeError::TypeError(message))if message=="cannot use 'list' as a set element (unhashable type: 'list')")
    );
    assert!(matches!(
        heap.set_add(set, Value::Object(set)),
        Err(RuntimeError::TypeError(_))
    ));
    let tuple = heap.tuple(vec![Value::from(1i64)]).unwrap();
    heap.set_add(set, Value::Object(tuple)).unwrap();
    assert!(heap.set_contains(set, &Value::Object(tuple)).unwrap());
    heap.set_discard(set, &Value::Object(tuple)).unwrap();
    assert!(matches!(
        heap.set_add(set, Value::Float(f64::NAN)),
        Err(RuntimeError::Unsupported(_))
    ));
    let frozen = heap.frozenset_from_values(vec![]).unwrap();
    heap.set_add(set, Value::Object(frozen)).unwrap();
    let equal_frozen = heap.frozenset_from_values(vec![]).unwrap();
    assert!(heap.set_contains(set, &Value::Object(equal_frozen)).unwrap());
    assert!(matches!(
        heap.set_contains(set, &Value::Object(set)),
        Err(RuntimeError::Unsupported(_))
    ));
    let dictionary = heap.dict().unwrap();
    assert!(matches!(
        heap.dict_set(dictionary, Value::Object(set), Value::None),
        Err(RuntimeError::Unhashable("set"))
    ));
    heap.dict_set(dictionary, Value::Object(frozen), Value::None).unwrap();
    assert_eq!(heap.dict_get(dictionary, &Value::Object(equal_frozen)).unwrap(), Some(Value::None));
    let object = heap.builtin_type(BuiltinType::Object).unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "Key".into(),
            module: "__main__".into(),
            bases: vec![object],
        })
        .unwrap();
    let item = heap.instance(class).unwrap();
    heap.set_attr(item, "cycle", Value::Object(set)).unwrap();
    heap.set_add(set, Value::Object(item)).unwrap();
    heap.collect().unwrap();
    assert!(heap.set_contains(set, &Value::Object(item)).unwrap());
    heap.set_attr(class, "__hash__", Value::None).unwrap();
    assert!(matches!(
        heap.set_contains(set, &Value::Object(item)),
        Err(RuntimeError::TypeError(_))
    ));
    drop(_root);
    heap.collect().unwrap();
    assert!(matches!(heap.kind(set), Err(RuntimeError::StaleHandle(_))));
    assert!(matches!(heap.kind(item), Err(RuntimeError::StaleHandle(_))));
}

fn dynamic_set_slot(
    heap: &Heap,
    environment: ObjectHandle,
    name: &str,
    code: NativeCode,
    parameters: &[&str],
) -> RuntimeResult<ObjectHandle> {
    heap.function(NativeFunction {
        code,
        environment: Some(environment),
        metadata: FunctionMetadata {
            name: name.into(),
            signature: Signature {
                parameters: parameters.iter().map(|name| {
                    Parameter::required(name, ParameterKind::PositionalOnly)
                }).collect(),
                ..Default::default()
            },
            ..Default::default()
        },
    })
}

fn dynamic_set_log(heap: &Heap, env: ObjectHandle, event: &str) -> RuntimeResult<()> {
    let log = heap.get_attr(env, "log")?.unwrap().object().unwrap();
    heap.list_append(log, Value::from(event))
}

fn dynamic_set_hash(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    dynamic_set_log(heap, env.unwrap(), "hash")?;
    heap.collect()?;
    let key = call.get("self").unwrap().object().unwrap();
    Ok(heap.get_attr(key, "number")?.unwrap())
}

fn dynamic_set_eq(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    dynamic_set_log(heap, env, "eq")?;
    let stored = call.get("self").unwrap().object().unwrap();
    if let Some(Value::Object(set)) = heap.get_attr(env, "remove_from")? {
        heap.set_attr(env, "remove_from", Value::None)?;
        heap.set_discard(set, &Value::Object(stored))?;
        heap.collect()?;
        assert_eq!(heap.kind(stored)?, ObjectKind::Instance);
    }
    let other = call.get("other").unwrap();
    let other = match other.object() {
        Some(other) if heap.kind(other)? == ObjectKind::Instance => heap.get_attr(other, "number")?.unwrap(),
        _ => other.clone(),
    };
    compare_values(heap, heap.get_attr(stored, "number")?.unwrap(), other, Comparison::Equal)
}

fn dynamic_set_fixture(heap: &Heap) -> RuntimeResult<(ObjectHandle, ObjectHandle, ObjectHandle)> {
    let env = heap.module("test_set_callback")?;
    let log = heap.list(Vec::new())?;
    heap.set_attr(env, "log", Value::Object(log))?;
    let class = heap.type_object(TypeMetadata {
        name: "Key".into(), module: "test_set_callback".into(),
        bases: vec![heap.builtin_type(BuiltinType::Object)?],
    })?;
    let hash = dynamic_set_slot(heap, env, "__hash__", dynamic_set_hash, &["self"])?;
    let eq = dynamic_set_slot(heap, env, "__eq__", dynamic_set_eq, &["self", "other"])?;
    heap.set_attr(class, "__hash__", Value::Object(hash))?;
    heap.set_attr(class, "__eq__", Value::Object(eq))?;
    Ok((env, log, class))
}

#[test]
fn custom_set_keys_match_colliding_native_values_without_rehashing_stored_members() -> RuntimeResult<()> {
    let heap = Heap::new();
    let (_, log, class) = dynamic_set_fixture(&heap)?;
    let key = heap.instance(class)?;
    let _key = heap.root(Value::Object(key))?;
    heap.set_attr(key, "number", Value::from(7))?;
    let value = Value::Object(key);
    let set = heap.set_from_values(vec![value.clone()])?;
    let _set = heap.root(Value::Object(set))?;
    assert!(heap.set_contains(set, &value)?);
    assert!(heap.set_contains(set, &Value::from(7))?);
    heap.set_add(set, Value::from(7))?;
    assert_eq!(heap.set_items(set)?, vec![value.clone()]);
    let copy = call(&heap, set, "copy", vec![])?;
    let copy = copy.get()?.object().unwrap();
    assert_eq!(heap.list_items(log)?, ["hash", "hash", "eq", "eq"].map(Value::from));

    // Copy, comparison and pop retain the stored hash after the class changes.
    heap.set_attr(class, "__hash__", Value::None)?;
    assert_eq!(compare_values(&heap, Value::Object(copy), Value::Object(set), Comparison::Equal)?, Value::Bool(true));
    assert_eq!(heap.set_pop(copy)?, value);
    assert_eq!(heap.set_len(copy)?, 0);
    heap.set_clear(set)?;
    assert_eq!(heap.list_items(log)?, ["hash", "hash", "eq", "eq"].map(Value::from));
    Ok(())
}

#[test]
fn custom_set_lookup_rechecks_its_candidate_after_removal_and_collection() -> RuntimeResult<()> {
    let heap = Heap::new();
    let (env, log, class) = dynamic_set_fixture(&heap)?;
    let key = heap.instance(class)?;
    heap.set_attr(key, "number", Value::from(7))?;
    let set = heap.set_from_values(vec![Value::Object(key)])?;
    let _set = heap.root(Value::Object(set))?;
    heap.set_attr(env, "remove_from", Value::Object(set))?;
    assert!(!heap.set_contains(set, &Value::from(7))?);
    assert_eq!(heap.set_len(set)?, 0);
    assert_eq!(heap.list_items(log)?, ["hash", "eq", "hash"].map(Value::from));
    heap.collect()?;
    assert!(matches!(heap.kind(key), Err(RuntimeError::StaleHandle(_))));
    Ok(())
}

fn observed_step(heap: &mut Heap, generator: ObjectHandle) -> RuntimeResult<Option<Value>> {
    let info = heap.generator_info(generator)?;
    let module = info.globals.unwrap();
    let iterator = info.iterator.unwrap();
    let Some(value) = iterator_next(heap, &iterator)? else {
        if heap.get_attr(module, "fail")? == Some(Value::Bool(true)) {
            return Err(RuntimeError::ValueError("iterator failed".into()));
        }
        return Ok(None);
    };
    let owner = heap.get_attr(module, "owner")?.unwrap().object().unwrap();
    let log = heap.get_attr(module, "log")?.unwrap().object().unwrap();
    heap.list_append(log, Value::Int(heap.set_len(owner)?.into()))?;
    heap.collect()?;
    Ok(Some(value.get()?))
}
fn observed_iterator(
    heap: &Heap,
    owner: ObjectHandle,
    values: Vec<Value>,
    fail: bool,
) -> (ObjectHandle, ObjectHandle) {
    let module = heap.module("set_iterator_fixture").unwrap();
    let log = heap.list(vec![]).unwrap();
    heap.set_attr(module, "owner", Value::Object(owner))
        .unwrap();
    heap.set_attr(module, "log", Value::Object(log)).unwrap();
    heap.set_attr(module, "fail", Value::Bool(fail)).unwrap();
    let locals = heap.locals_storage(vec![".0".into()]).unwrap();
    let list = heap.list(values).unwrap();
    let iterator = get_iterator(heap, Value::Object(list)).unwrap();
    heap.locals_set(locals, Value::from(".0"), iterator.get().unwrap())
        .unwrap();
    let mut metadata =
        NativeCodeMetadata::new("set_iterator_fixture.py", "<genexpr>", "<genexpr>", 1);
    metadata.flags = 0x23;
    metadata.argcount = 1;
    metadata.varnames = vec![".0".into()];
    (
        heap.generator_new(
            observed_step,
            metadata,
            module,
            locals,
            iterator.get().unwrap(),
            0,
        )
        .unwrap(),
        log,
    )
}
#[test]
fn set_iterable_callback_order_short_circuits_and_partial_failure_match_python() {
    let heap = Heap::new();
    for (method, expected) in [
        (
            "difference_update",
            vec![Value::from(3i64), Value::from(2i64)],
        ),
        (
            "intersection_update",
            vec![Value::from(3i64), Value::from(3i64)],
        ),
        (
            "symmetric_difference_update",
            vec![Value::from(3i64), Value::from(3i64)],
        ),
    ] {
        let set = heap
            .set_from_values(vec![
                Value::from(1i64),
                Value::from(2i64),
                Value::from(3i64),
            ])
            .unwrap();
        let _set = heap.root(Value::Object(set)).unwrap();
        let (iterator, log) = observed_iterator(
            &heap,
            set,
            vec![Value::from(1i64), Value::from(2i64)],
            false,
        );
        let _log = heap.root(Value::Object(log)).unwrap();
        call(&heap, set, method, vec![Value::Object(iterator)]).unwrap();
        assert_eq!(heap.list_items(log).unwrap(), expected);
    }
    for (method, expected_count) in [("intersection", 1), ("issuperset", 2), ("isdisjoint", 1)] {
        let set = heap.set_from_values(vec![Value::from(1i64)]).unwrap();
        let _set = heap.root(Value::Object(set)).unwrap();
        let (iterator, log) = observed_iterator(
            &heap,
            set,
            vec![Value::from(1i64), Value::from(2i64), Value::from(3i64)],
            false,
        );
        let _log = heap.root(Value::Object(log)).unwrap();
        call(&heap, set, method, vec![Value::Object(iterator)]).unwrap();
        assert_eq!(heap.list_items(log).unwrap().len(), expected_count);
    }
    for (method, expected) in [
        ("difference_update", vec!["3"]),
        ("intersection_update", vec!["1", "2", "3"]),
    ] {
        let set = heap
            .set_from_values(vec![
                Value::from(1i64),
                Value::from(2i64),
                Value::from(3i64),
            ])
            .unwrap();
        let _set = heap.root(Value::Object(set)).unwrap();
        let (iterator, _) = observed_iterator(&heap, set, vec![Value::from(1i64)], true);
        let first = heap
            .list(vec![Value::from(1i64), Value::from(2i64)])
            .unwrap();
        let error = call(
            &heap,
            set,
            method,
            vec![Value::Object(first), Value::Object(iterator)],
        )
        .err()
        .unwrap();
        assert!(heap.error_matches(&error, BuiltinType::ValueError).unwrap());
        if let RuntimeError::Raised(error) = error {
            heap.clear_exception(error).unwrap();
        }
        assert_eq!(numbers(&heap, set), expected);
    }
}

fn error_json(heap: &Heap, error: RuntimeError) -> serde_json::Value {
    let error = heap.prepare_error(error).unwrap();
    let RuntimeError::Raised(handle) = error else {
        panic!("{error:?}")
    };
    let info = heap.exception_info(handle).unwrap();
    let message = string_value(heap, &Value::Object(handle)).unwrap();
    heap.clear_exception(handle).unwrap();
    serde_json::json!({"class":info.type_name,"message":message})
}
pub fn observations() -> serde_json::Value {
    use serde_json::json;
    let mut heap = Heap::new();
    let mut result = serde_json::Map::new();
    let set = heap
        .set_from_values(vec![
            Value::Bool(true),
            Value::from(1i64),
            Value::Float(1.0),
        ])
        .unwrap();
    let _root = heap.root(Value::Object(set)).unwrap();
    result.insert(
        "numeric_dedup".into(),
        json!([
            heap.set_len(set).unwrap() == 1,
            matches!(heap.set_items(set).unwrap()[0], Value::Bool(true)),
            heap.set_contains(set, &Value::from(1i64)).unwrap()
        ]),
    );
    let set = heap
        .set_from_values(vec![Value::from(1i64), Value::from(2i64)])
        .unwrap();
    let _root = heap.root(Value::Object(set)).unwrap();
    let other = heap
        .list(vec![
            Value::from(2i64),
            Value::from(3i64),
            Value::from(3i64),
        ])
        .unwrap();
    let _other = heap.root(Value::Object(other)).unwrap();
    let frozen = heap.frozenset_from_values(vec![Value::from(1i64)]).unwrap();
    let _frozen = heap.root(Value::Object(frozen)).unwrap();
    let mut operations = Vec::new();
    for owner in [set, frozen] {
        for method in [
            "union",
            "intersection",
            "difference",
            "symmetric_difference",
        ] {
            let value = call(&heap, owner, method, vec![Value::Object(other)]).unwrap();
            let handle = value.get().unwrap().object().unwrap();
            operations.push(json!({"kind":heap.type_metadata(heap.type_of(&Value::Object(handle)).unwrap()).unwrap().name,"items":numbers(&heap,handle)}));
        }
    }
    result.insert("operations".into(), json!(operations));
    result.insert(
        "comparisons".into(),
        json!(
            [
                Comparison::Equal,
                Comparison::NotEqual,
                Comparison::Less,
                Comparison::LessEqual,
                Comparison::Greater,
                Comparison::GreaterEqual
            ]
            .into_iter()
            .map(
                |op| compare_values(&heap, Value::Object(frozen), Value::Object(set), op).unwrap()
                    == Value::Bool(true)
            )
            .collect::<Vec<_>>()
        ),
    );
    let class = heap.builtin_type(BuiltinType::FrozenSet).unwrap();
    let same = heap
        .call(
            class,
            CallArgs {
                arguments: vec![Argument::Positional(Value::Object(frozen))],
            },
        )
        .unwrap();
    let empty1 = heap.call(class, CallArgs::default()).unwrap();
    let empty2 = heap.call(class, CallArgs::default()).unwrap();
    result.insert(
        "copy_identity".into(),
        json!([
            same.get().unwrap() == Value::Object(frozen),
            call(&heap, frozen, "copy", vec![]).unwrap().get().unwrap() == Value::Object(frozen),
            call(&heap, set, "copy", vec![]).unwrap().get().unwrap() != Value::Object(set),
            empty1.get().unwrap() != empty2.get().unwrap()
        ]),
    );
    let iterator = get_iterator(&heap, Value::Object(set)).unwrap();
    heap.set_add(set, Value::from(4i64)).unwrap();
    let mut sticky = Vec::new();
    for _ in 0..2 {
        let error = next_value(&heap, &iterator.get().unwrap()).err().unwrap();
        sticky.push(error_json(&heap, error));
    }
    heap.set_discard(set, &Value::from(4i64)).unwrap();
    let error = next_value(&heap, &iterator.get().unwrap()).err().unwrap();
    sticky.push(error_json(&heap, error));
    result.insert("iterator_sticky".into(), json!(sticky));
    let iterator = get_iterator(&heap, Value::Object(set)).unwrap();
    let _first = next_value(&heap, &iterator.get().unwrap()).unwrap();
    heap.set_discard(set, &Value::from(2i64)).unwrap();
    heap.set_add(set, Value::from(3i64)).unwrap();
    let replacement = next_value(&heap, &iterator.get().unwrap()).unwrap();
    result.insert(
        "same_size".into(),
        json!([
            replacement.get().unwrap() == Value::from(3i64),
            iterator_next(&heap, &iterator.get().unwrap())
                .unwrap()
                .is_none()
        ]),
    );
    let mut callback_logs = Vec::new();
    for method in [
        "difference_update",
        "intersection_update",
        "symmetric_difference_update",
    ] {
        let set = heap
            .set_from_values(vec![
                Value::from(1i64),
                Value::from(2i64),
                Value::from(3i64),
            ])
            .unwrap();
        let _set = heap.root(Value::Object(set)).unwrap();
        let (iterator, log) = observed_iterator(
            &heap,
            set,
            vec![Value::from(1i64), Value::from(2i64)],
            false,
        );
        let _log = heap.root(Value::Object(log)).unwrap();
        call(&heap, set, method, vec![Value::Object(iterator)]).unwrap();
        callback_logs.push(json!(
            heap.list_items(log)
                .unwrap()
                .into_iter()
                .map(|v| {
                    let Value::Int(n) = v else { panic!() };
                    n.to_string()
                })
                .collect::<Vec<_>>()
        ));
    }
    result.insert("callback_logs".into(), json!(callback_logs));
    let mut early = Vec::new();
    for method in ["intersection", "issuperset", "isdisjoint"] {
        let set = heap.set_from_values(vec![Value::from(1i64)]).unwrap();
        let _set = heap.root(Value::Object(set)).unwrap();
        let (iterator, log) = observed_iterator(
            &heap,
            set,
            vec![Value::from(1i64), Value::from(2i64), Value::from(3i64)],
            false,
        );
        let _log = heap.root(Value::Object(log)).unwrap();
        call(&heap, set, method, vec![Value::Object(iterator)]).unwrap();
        early.push(heap.list_items(log).unwrap().len());
    }
    result.insert("early_stop".into(), json!(early));
    let mut partial = Vec::new();
    for method in ["difference_update", "intersection_update"] {
        let set = heap
            .set_from_values(vec![
                Value::from(1i64),
                Value::from(2i64),
                Value::from(3i64),
            ])
            .unwrap();
        let _set = heap.root(Value::Object(set)).unwrap();
        let (iterator, _) = observed_iterator(&heap, set, vec![Value::from(1i64)], true);
        let first = heap
            .list(vec![Value::from(1i64), Value::from(2i64)])
            .unwrap();
        let error = call(
            &heap,
            set,
            method,
            vec![Value::Object(first), Value::Object(iterator)],
        )
        .err()
        .unwrap();
        partial.push(json!({"error":error_json(&heap,error),"items":numbers(&heap,set)}));
    }
    result.insert("failure_commit".into(), json!(partial));
    let mut constructor_errors = Vec::new();
    for kind in [BuiltinType::Set, BuiltinType::FrozenSet] {
        let class = heap.builtin_type(kind).unwrap();
        for arguments in [
            vec![
                Argument::Positional(Value::None),
                Argument::Positional(Value::None),
            ],
            vec![Argument::Keyword("iterable".into(), Value::None)],
            vec![Argument::Positional(Value::from(1i64))],
        ] {
            let error = heap.call(class, CallArgs { arguments }).err().unwrap();
            constructor_errors.push(error_json(&heap, error));
        }
    }
    result.insert("constructor_errors".into(), json!(constructor_errors));
    let empty = heap.set_from_values(vec![]).unwrap();
    let _empty = heap.root(Value::Object(empty)).unwrap();
    let list = heap.list(vec![]).unwrap();
    let dict = heap.dict().unwrap();
    let cell = heap.cell(None).unwrap();
    let mut hash_errors = Vec::new();
    for value in [
        Value::Object(list),
        Value::Object(dict),
        Value::Object(empty),
        Value::Object(cell),
    ] {
        hash_errors.push(error_json(&heap, heap.set_add(empty, value).unwrap_err()));
    }
    result.insert("unhashable".into(), json!(hash_errors));
    let error = heap.set_pop(empty).unwrap_err();
    result.insert("empty_pop".into(), error_json(&heap, error));
    let single = heap.set_from_values(vec![Value::from(1i64)]).unwrap();
    let _single = heap.root(Value::Object(single)).unwrap();
    let frozen_empty = heap.frozenset_from_values(vec![]).unwrap();
    result.insert(
        "repr".into(),
        json!([
            representation_value(&heap, &Value::Object(empty)).unwrap(),
            representation_value(&heap, &Value::Object(single)).unwrap(),
            representation_value(&heap, &Value::Object(frozen)).unwrap(),
            representation_value(&heap, &Value::Object(frozen_empty)).unwrap()
        ]),
    );
    serde_json::Value::Object(result)
}
