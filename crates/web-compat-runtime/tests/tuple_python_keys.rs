use pyrustc_web_compat_runtime::*;

fn function(
    heap: &Heap,
    code: NativeCode,
    environment: ObjectHandle,
    name: &str,
    parameters: &[&str],
) -> RuntimeResult<ObjectHandle> {
    heap.function(NativeFunction {
        code,
        environment: Some(environment),
        metadata: FunctionMetadata {
            name: name.into(),
            signature: Signature {
                parameters: parameters
                    .iter()
                    .map(|name| Parameter::required(name, ParameterKind::PositionalOnly))
                    .collect(),
                ..Default::default()
            },
            ..Default::default()
        },
    })
}
fn event(
    heap: &Heap,
    environment: ObjectHandle,
    name: &str,
    key: ObjectHandle,
) -> RuntimeResult<()> {
    let log = heap
        .get_attr(environment, "log")?
        .unwrap()
        .object()
        .unwrap();
    let label = heap.get_attr(key, "name")?.unwrap();
    let value = heap.tuple(vec![Value::from(name), label])?;
    heap.list_append(log, Value::Object(value))
}
fn hash(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let key = call.get("self").unwrap().object().unwrap();
    event(heap, env, "hash", key)?;
    heap.collect()?;
    if let Some(Value::Object(error)) = heap.get_attr(env, "hash_error")? {
        return Err(heap.raise(error)?);
    }
    Ok(heap.get_attr(key, "value")?.unwrap())
}
fn equal(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let key = call.get("self").unwrap().object().unwrap();
    event(heap, env, "eq", key)?;
    heap.collect()?;
    if let Some(Value::Object(error)) = heap.get_attr(env, "eq_error")? {
        return Err(heap.raise(error)?);
    }
    if let Some(Value::Unicode(action)) = heap.get_attr(env, "action")? {
        heap.set_attr(env, "action", Value::None)?;
        let dictionary = heap.get_attr(env, "dictionary")?.unwrap().object().unwrap();
        let original = heap.get_attr(env, "original")?.unwrap();
        match action.as_ref() {
            "update" => heap.dict_set(dictionary, original, Value::from("updated"))?,
            "pop-reinsert" => {
                let pop = heap.get_attribute(Value::Object(dictionary), "popitem")?;
                heap.call_value(pop.get()?, CallArgs::default())?;
                heap.dict_set(dictionary, original, Value::from("reinserted"))?;
            }
            "remove-replace" => {
                heap.dict_remove(dictionary, &original)?;
                let replacement = heap.tuple(vec![Value::from(13)])?;
                heap.dict_set(dictionary, Value::Object(replacement), Value::from("plain"))?;
            }
            "remove-reinsert" => {
                heap.dict_remove(dictionary, &original)?;
                heap.dict_set(dictionary, original, Value::from("reinserted"))?;
            }
            _ => unreachable!(),
        }
    }
    let other = call.get("other").unwrap();
    let other = match other.object() {
        Some(other) if heap.kind(other)? == ObjectKind::Instance => {
            heap.get_attr(other, "value")?.unwrap()
        }
        _ => other.clone(),
    };
    compare_values(
        heap,
        heap.get_attr(key, "value")?.unwrap(),
        other,
        Comparison::Equal,
    )
}
fn setup(heap: &Heap) -> RuntimeResult<(ObjectHandle, ObjectHandle, ObjectHandle)> {
    let env = heap.module("tuple_key_protocol")?;
    let log = heap.list(vec![])?;
    heap.set_attr(env, "log", Value::Object(log))?;
    let class = heap.type_object(TypeMetadata {
        name: "Key".into(),
        module: "fixture".into(),
        bases: vec![heap.builtin_type(BuiltinType::Object)?],
    })?;
    heap.set_attr(
        class,
        "__hash__",
        Value::Object(function(heap, hash, env, "__hash__", &["self"])?),
    )?;
    heap.set_attr(
        class,
        "__eq__",
        Value::Object(function(heap, equal, env, "__eq__", &["self", "other"])?),
    )?;
    Ok((env, class, log))
}
fn key(heap: &Heap, class: ObjectHandle, name: &str, value: i64) -> RuntimeResult<ObjectHandle> {
    let key = heap.instance(class)?;
    heap.set_attr(key, "name", Value::from(name))?;
    heap.set_attr(key, "value", Value::from(value))?;
    heap.tuple(vec![Value::Object(key)])
}
fn logs(heap: &Heap, log: ObjectHandle) -> RuntimeResult<Vec<Vec<Value>>> {
    heap.list_items(log)?
        .into_iter()
        .map(|value| heap.tuple_items(value.object().unwrap()))
        .collect()
}

#[test]
fn cross_lane_lookup_update_remove_preserves_the_original_key_and_callback_roots() {
    for custom_first in [false, true] {
        Heap::new()
            .native_host_scope(|heap| {
                let (_, class, log) = setup(heap)?;
                let custom = key(heap, class, "custom", 1)?;
                let ordinary = heap.tuple(vec![Value::from(1)])?;
                let (first, probe) = if custom_first {
                    (custom, ordinary)
                } else {
                    (ordinary, custom)
                };
                let dictionary = heap.dict()?;
                heap.dict_set(dictionary, Value::Object(first), Value::from("first"))?;
                assert_eq!(
                    heap.dict_get(dictionary, &Value::Object(probe))?,
                    Some(Value::from("first"))
                );
                heap.dict_set(dictionary, Value::Object(probe), Value::from("updated"))?;
                assert_eq!(
                    heap.dict_items(dictionary)?,
                    vec![(Value::Object(first), Value::from("updated"))]
                );
                assert_eq!(
                    heap.dict_remove(dictionary, &Value::Object(probe))?,
                    Some(Value::from("updated"))
                );
                assert_eq!(heap.dict_items(dictionary)?, vec![]);
                let records = logs(heap, log)?;
                assert_eq!(records.len(), 4);
                assert_eq!(records[0], vec![Value::from("hash"), Value::from("custom")]);
                assert!(
                    records[1..]
                        .iter()
                        .all(|record| *record == vec![Value::from("eq"), Value::from("custom")])
                );
                Ok(())
            })
            .unwrap();
    }
}

#[test]
fn callback_collection_retains_dictionary_pending_value_and_recursive_tuple_elements() {
    // No ambient host frame pins: the operation itself must root these values
    // before __hash__ runs its collector, including the not-yet-inserted value.
    let heap = Heap::new();
    let (_, class, _) = setup(&heap).unwrap();
    let inner = key(&heap, class, "nested", 3).unwrap();
    let outer = heap
        .tuple(vec![Value::from("field"), Value::Object(inner)])
        .unwrap();
    let dictionary = heap.dict().unwrap();
    let payload = heap.module("pending_payload").unwrap();
    heap.dict_set(dictionary, Value::Object(outer), Value::Object(payload))
        .unwrap();
    let _dictionary = heap.root(Value::Object(dictionary)).unwrap();
    heap.collect().unwrap();
    heap.validate(&Value::Object(payload)).unwrap();
    let ordinary = heap.tuple(vec![Value::from(3)]).unwrap();
    let probe = heap
        .tuple(vec![Value::from("field"), Value::Object(ordinary)])
        .unwrap();
    assert_eq!(
        heap.dict_get(dictionary, &Value::Object(probe)).unwrap(),
        Some(Value::Object(payload))
    );
}

#[test]
fn cached_hash_and_element_identity_skip_changed_hash_slots_and_equality() {
    Heap::new()
        .native_host_scope(|heap| {
            let (_, class, log) = setup(heap)?;
            let original = key(heap, class, "identity", 4)?;
            let object = heap.tuple_items(original)?[0].clone();
            let dictionary = heap.dict()?;
            heap.dict_set(dictionary, Value::Object(original), Value::from("stored"))?;
            let query = heap.tuple(vec![object])?;
            assert_eq!(
                heap.dict_get(dictionary, &Value::Object(query))?,
                Some(Value::from("stored"))
            );
            assert!(
                logs(heap, log)?
                    .iter()
                    .all(|event| event[0] == Value::from("hash"))
            );
            heap.set_attr(class, "__hash__", Value::None)?;
            assert_eq!(
                heap.dict_get(dictionary, &Value::Object(original))?,
                Some(Value::from("stored"))
            );
            assert_eq!(
                heap.dict_get(dictionary, &Value::Object(query))?,
                Some(Value::from("stored"))
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn mutation_returns_current_value_and_distinguishes_tail_reuse_from_normal_reinsertion() {
    for (action, expected, calls) in [
        ("update", "updated", 1),
        ("pop-reinsert", "reinserted", 1),
        ("remove-reinsert", "reinserted", 2),
        ("remove-replace", "plain", 2),
    ] {
        Heap::new()
            .native_host_scope(|heap| {
                let (env, class, log) = setup(heap)?;
                let stored = key(heap, class, "stored", 13)?;
                let probe = key(heap, class, "probe", 13)?;
                let dictionary = heap.dict()?;
                heap.dict_set(dictionary, Value::Object(stored), Value::from("before"))?;
                heap.set_attr(env, "dictionary", Value::Object(dictionary))?;
                heap.set_attr(env, "original", Value::Object(stored))?;
                heap.set_attr(env, "action", Value::from(action))?;
                assert_eq!(
                    heap.dict_get(dictionary, &Value::Object(probe))?,
                    Some(Value::from(expected)),
                    "{action}"
                );
                assert_eq!(
                    logs(heap, log)?
                        .iter()
                        .filter(|event| event[0] == Value::from("eq"))
                        .count(),
                    calls,
                    "{action}"
                );
                Ok(())
            })
            .unwrap();
    }
}

#[test]
fn user_hash_and_equality_errors_keep_identity_and_nested_unhashability_keeps_order() {
    Heap::new().native_host_scope(|heap| {
        let (env, class, log) = setup(heap)?;
        let original = key(heap, class, "error", 7)?;
        let dictionary = heap.dict()?;
        let failure = heap.builtin_exception(BuiltinType::ValueError, vec![Value::from("same hash error")], None)?;
        heap.set_attr(env, "hash_error", Value::Object(failure))?;
        assert_eq!(heap.dict_set(dictionary, Value::Object(original), Value::None).err().unwrap(), RuntimeError::Raised(failure));
        heap.clear_exception(failure)?;
        heap.set_attr(env, "hash_error", Value::None)?;
        heap.dict_set(dictionary, Value::Object(original), Value::None)?;
        let failure = heap.builtin_exception(BuiltinType::TypeError, vec![Value::from("same equality error")], None)?;
        heap.set_attr(env, "eq_error", Value::Object(failure))?;
        let probe = key(heap, class, "probe", 7)?;
        assert_eq!(heap.dict_get(dictionary, &Value::Object(probe)).err().unwrap(), RuntimeError::Raised(failure));
        heap.clear_exception(failure)?;
        heap.set_attr(env, "eq_error", Value::None)?;
        let value = heap.tuple_items(original)?[0].clone();
        let list = heap.list(vec![])?;
        let before = logs(heap, log)?.len();
        let unhashable = heap.tuple(vec![value.clone(), Value::Object(list)])?;
        let error = heap.dict_set(dictionary, Value::Object(unhashable), Value::None).err().unwrap();
        assert!(matches!(error, RuntimeError::TypeError(ref message) if message == "cannot use 'tuple' as a dict key (unhashable type: 'list')"));
        assert_eq!(logs(heap, log)?.len(), before + 1);
        let unhashable_first = heap.tuple(vec![Value::Object(list), value])?;
        let error = heap.dict_set(dictionary, Value::Object(unhashable_first), Value::None).err().unwrap();
        assert!(matches!(error, RuntimeError::TypeError(_)));
        assert_eq!(logs(heap, log)?.len(), before + 1);
        heap.set_attr(env, "hash_error", Value::Object(failure))?;
        let fresh = key(heap, class, "exact type error", 8)?;
        let error = heap.dict_set(dictionary, Value::Object(fresh), Value::None).err().unwrap();
        assert!(matches!(error, RuntimeError::TypeError(ref message) if message == "cannot use 'tuple' as a dict key (same equality error)"));
        Ok(())
    }).unwrap();
}
