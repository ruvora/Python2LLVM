use pyrustc_web_compat_runtime::*;

fn args(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn class(
    heap: &mut Heap,
    name: &str,
    base: ObjectHandle,
    slots: Option<Value>,
) -> RuntimeResult<ObjectHandle> {
    let namespace = heap.dict()?;
    if let Some(slots) = slots {
        heap.dict_set(namespace, Value::from("__slots__"), slots)?;
    }
    Ok(heap
        .type_new(
            name.into(),
            "weakref_fixture".into(),
            vec![base],
            namespace,
            None,
            vec![],
        )?
        .get()?
        .object()
        .unwrap())
}
fn invoke(heap: &mut Heap, value: Value, name: &str, values: Vec<Value>) -> RuntimeResult<Value> {
    let method = heap.get_attribute(value, name)?;
    heap.call_value(method.get()?, args(values))?.get()
}
fn function(
    heap: &Heap,
    code: NativeCode,
    env: Option<ObjectHandle>,
) -> RuntimeResult<ObjectHandle> {
    heap.function(NativeFunction {
        code,
        environment: env,
        metadata: FunctionMetadata {
            signature: Signature {
                varargs: Some("args".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })
}

#[test]
fn exact_refs_keep_the_cache_while_subtypes_keep_real_class_dictionary_and_identity() {
    Heap::new()
        .native_host_scope(|heap| {
            let object = heap.builtin_type(BuiltinType::Object)?;
            let target_type = class(heap, "Target", object, None)?;
            let target = heap.instance(target_type)?;
            let base = heap.builtin_type(BuiltinType::ReferenceType)?;
            let exact = heap.call(base, args(vec![Value::Object(target)]))?;
            assert_eq!(
                exact.get()?,
                heap.call(base, args(vec![Value::Object(target)]))?.get()?
            );
            let subtype = class(heap, "Ref", base, None)?;
            let first = heap.call(subtype, args(vec![Value::Object(target)]))?;
            let second = heap.call(subtype, args(vec![Value::Object(target)]))?;
            assert_ne!(first.get()?, second.get()?);
            assert_eq!(
                heap.kind(first.get()?.object().unwrap())?,
                ObjectKind::WeakReference
            );
            assert_eq!(heap.type_of(&first.get()?)?, subtype);
            assert_eq!(
                heap.call_value(first.get()?, CallArgs::default())?.get()?,
                Value::Object(target)
            );
            heap.set_attribute(first.get()?, "marker", Value::from(7))?;
            let dictionary = heap.get_attribute(first.get()?, "__dict__")?;
            assert_eq!(
                heap.dict_get(dictionary.get()?.object().unwrap(), &Value::from("marker"))?,
                Some(Value::from(7))
            );
            let replacement = heap.dict()?;
            heap.dict_set(replacement, Value::from("other"), Value::from(8))?;
            heap.set_attribute(first.get()?, "__dict__", Value::Object(replacement))?;
            assert_eq!(
                heap.get_attribute(first.get()?, "other")?.get()?,
                Value::from(8)
            );
            assert!(heap.weak_reference(first.get()?.object().unwrap()).is_ok());
            assert!(heap.weak_reference(exact.get()?.object().unwrap()).is_err());
            assert!(heap.instance(subtype).is_err());
            Ok(())
        })
        .unwrap();
}

#[test]
fn slotted_keyed_ref_storage_and_reinitialization_do_not_retarget_the_reference() {
    Heap::new()
        .native_host_scope(|heap| {
            let object = heap.builtin_type(BuiltinType::Object)?;
            let target_type = class(heap, "Target", object, None)?;
            let target = heap.instance(target_type)?;
            let other = heap.instance(target_type)?;
            let base = heap.builtin_type(BuiltinType::ReferenceType)?;
            let subtype = class(heap, "KeyedRef", base, Some(Value::from("key")))?;
            let reference = heap.call(subtype, args(vec![Value::Object(target)]))?;
            heap.set_attribute(reference.get()?, "key", Value::from("stored"))?;
            assert_eq!(
                heap.get_attribute(reference.get()?, "key")?.get()?,
                Value::from("stored")
            );
            assert!(heap.get_attribute(reference.get()?, "__dict__").is_err());
            assert!(
                heap.set_attribute(reference.get()?, "unrelated", Value::None)
                    .is_err()
            );
            assert!(
                heap.weak_reference(reference.get()?.object().unwrap())
                    .is_err()
            );
            invoke(
                heap,
                reference.get()?,
                "__init__",
                vec![Value::Object(other)],
            )?;
            assert_eq!(
                heap.call_value(reference.get()?, CallArgs::default())?
                    .get()?,
                Value::Object(target)
            );
            heap.delete_attribute(reference.get()?, "key")?;
            assert!(heap.get_attribute(reference.get()?, "key").is_err());
            Ok(())
        })
        .unwrap();
}

fn callback(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let reference = call.varargs[0].object().unwrap();
    assert_eq!(heap.weak_reference_target(reference)?.get()?, Value::None);
    assert!(heap.weak_reference_info(reference)?.callback.is_none());
    let key = heap.get_attribute(Value::Object(reference), "key")?;
    let log = heap
        .get_attr(env.unwrap(), "log")?
        .unwrap()
        .object()
        .unwrap();
    heap.list_append(log, key.get()?)?;
    heap.collect()?;
    Ok(Value::None)
}
#[test]
fn reachable_subtype_traces_class_slots_and_callback_but_never_keeps_its_target_alive() {
    let heap = Heap::new();
    let (reference, later, target, payload, log, callback_handle, subtype) = heap
        .native_host_scope(|heap| {
            let object = heap.builtin_type(BuiltinType::Object)?;
            let target_type = class(heap, "Target", object, None)?;
            let target = heap.instance(target_type)?;
            let base = heap.builtin_type(BuiltinType::ReferenceType)?;
            let subtype = class(heap, "KeyedRef", base, Some(Value::from("key")))?;
            let payload = heap.list(vec![Value::from("retained slot")])?;
            let env = heap.module("weakref_subtype_callback")?;
            let log = heap.list(vec![])?;
            heap.set_attr(env, "log", Value::Object(log))?;
            let callback_handle = function(heap, callback, Some(env))?;
            let reference = heap.call(
                subtype,
                args(vec![Value::Object(target), Value::Object(callback_handle)]),
            )?;
            heap.set_attribute(reference.get()?, "key", Value::Object(payload))?;
            let later = heap.call(
                subtype,
                args(vec![Value::Object(target), Value::Object(callback_handle)]),
            )?;
            heap.set_attribute(later.get()?, "key", Value::from("newer weakref"))?;
            Ok((
                heap.root(reference.get()?)?,
                later,
                target,
                payload,
                heap.root(Value::Object(log))?,
                callback_handle,
                subtype,
            ))
        })
        .unwrap();
    heap.collect().unwrap();
    assert!(heap.validate(&Value::Object(target)).is_err());
    assert_eq!(
        heap.weak_reference_target(reference.get().unwrap().object().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
    assert_eq!(
        heap.list_items(log.get().unwrap().object().unwrap())
            .unwrap(),
        vec![Value::from("newer weakref"), Value::Object(payload)]
    );
    heap.validate(&Value::Object(payload)).unwrap();
    heap.validate(&Value::Object(subtype)).unwrap();
    heap.collect().unwrap();
    assert!(heap.validate(&Value::Object(callback_handle)).is_err());
    drop(reference);
    drop(later);
    drop(log);
    heap.collect().unwrap();
    assert!(heap.validate(&Value::Object(payload)).is_err());
    assert!(heap.validate(&Value::Object(subtype)).is_err());
}

fn custom_call(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let base = heap.builtin_type(BuiltinType::ReferenceType)?;
    let descriptor = heap.get_attribute(Value::Object(base), "__call__")?;
    let target = heap.call_value(descriptor.get()?, args(vec![call.varargs[0].clone()]))?;
    Ok(Value::Object(
        heap.tuple(vec![target.get()?, Value::from("custom")])?,
    ))
}
#[test]
fn subtype_call_and_callback_shadow_use_real_slots_and_explicit_base_calls_bypass_override() {
    Heap::new()
        .native_host_scope(|heap| {
            let object = heap.builtin_type(BuiltinType::Object)?;
            let target_type = class(heap, "Target", object, None)?;
            let target = heap.instance(target_type)?;
            let base = heap.builtin_type(BuiltinType::ReferenceType)?;
            let subtype = class(heap, "Ref", base, None)?;
            heap.set_attr(
                subtype,
                "__call__",
                Value::Object(function(heap, custom_call, None)?),
            )?;
            heap.set_attr(subtype, "__callback__", Value::from(42))?;
            let reference = heap.call(subtype, args(vec![Value::Object(target)]))?;
            assert_eq!(
                heap.get_attribute(reference.get()?, "__callback__")?
                    .get()?,
                Value::from(42)
            );
            heap.set_attribute(reference.get()?, "__callback__", Value::from(99))?;
            assert_eq!(
                heap.get_attribute(reference.get()?, "__callback__")?
                    .get()?,
                Value::from(99)
            );
            let result = heap.call_value(reference.get()?, CallArgs::default())?;
            assert_eq!(
                heap.tuple_items(result.get()?.object().unwrap())?,
                vec![Value::Object(target), Value::from("custom")]
            );
            Ok(())
        })
        .unwrap();
}
