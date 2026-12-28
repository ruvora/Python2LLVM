use pyrustc_web_compat_runtime::*;

fn object(value: Value) -> ObjectHandle {
    value.object().unwrap()
}
fn state(heap: &Heap, env: ObjectHandle, name: &str) -> Value {
    heap.get_attr(env, name).unwrap().unwrap()
}
fn log(heap: &Heap, env: ObjectHandle, action: &str, key: Value) -> RuntimeResult<()> {
    let active = heap
        .active_exception()?
        .map(Value::Object)
        .unwrap_or(Value::None);
    let event = heap.tuple(vec![Value::from(action), key, active])?;
    heap.list_append(object(state(heap, env, "events")), Value::Object(event))?;
    heap.collect()?;
    Ok(())
}
fn get(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let namespace = object(call.varargs[0].clone());
    let key = call.varargs[1].clone();
    log(heap, env, "get", key.clone())?;
    if key == Value::from("payload") {
        let value = state(heap, env, "payload");
        heap.set_attr(env, "payload", Value::None)?;
        heap.collect()?;
        heap.validate(&value)?;
        return Ok(value);
    }
    if key == Value::from("missing") {
        return Err(heap.raise(object(state(heap, env, "key_error")))?);
    }
    if key == Value::from("index") {
        return Err(heap.raise(object(state(heap, env, "index_error")))?);
    }
    heap.dict_get(namespace, &key)?
        .ok_or_else(|| RuntimeError::KeyError("missing".into()))
}
fn set(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let namespace = object(call.varargs[0].clone());
    let key = call.varargs[1].clone();
    let value = call.varargs[2].clone();
    log(heap, env, "set", key.clone())?;
    heap.dict_set(namespace, key.clone(), value)?;
    if key == Value::from("fail") {
        return Err(heap.raise(object(state(heap, env, "value_error")))?);
    }
    Ok(Value::from("ignored slot result"))
}
fn delete(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let namespace = object(call.varargs[0].clone());
    let key = call.varargs[1].clone();
    log(heap, env, "del", key.clone())?;
    if key == Value::from("index") {
        return Err(heap.raise(object(state(heap, env, "index_error")))?);
    }
    if key == Value::from("internal") {
        return Err(RuntimeError::Unsupported("test deletion boundary"));
    }
    match heap.dict_remove(namespace, &key)? {
        Some(_) => Ok(Value::from("ignored slot result")),
        None => Err(heap.raise(object(state(heap, env, "key_error")))?),
    }
}
fn fixture() -> (Heap, ObjectHandle, RootGuard, ObjectHandle) {
    let heap = Heap::new();
    let env = heap.module("namespace_callbacks").unwrap();
    let events = heap.list(vec![]).unwrap();
    let payload = heap.list(vec![Value::from("alive")]).unwrap();
    heap.set_attr(env, "events", Value::Object(events)).unwrap();
    heap.set_attr(env, "payload", Value::Object(payload))
        .unwrap();
    for (name, kind) in [
        ("key_error", BuiltinType::KeyError),
        ("index_error", BuiltinType::IndexError),
        ("value_error", BuiltinType::ValueError),
    ] {
        let error = heap
            .builtin_exception(kind, vec![Value::from(name)], None)
            .unwrap();
        heap.set_attr(env, name, Value::Object(error)).unwrap();
    }
    let class = heap
        .type_object(TypeMetadata {
            name: "Prepared".into(),
            module: "fixture".into(),
            bases: vec![heap.builtin_type(BuiltinType::Dict).unwrap()],
        })
        .unwrap();
    for (name, code) in [
        ("__getitem__", get as NativeCode),
        ("__setitem__", set as NativeCode),
        ("__delitem__", delete as NativeCode),
    ] {
        let function = heap
            .function(NativeFunction {
                code,
                environment: Some(env),
                metadata: FunctionMetadata {
                    name: name.into(),
                    qualname: format!("Prepared.{name}"),
                    signature: Signature {
                        varargs: Some("args".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })
            .unwrap();
        heap.set_attr(class, name, Value::Object(function)).unwrap();
    }
    let root = heap.clone().call(class, CallArgs::default()).unwrap();
    let namespace = object(root.get().unwrap());
    (heap, namespace, root, env)
}
fn raised(heap: &Heap, error: RuntimeError, kind: BuiltinType) -> ObjectHandle {
    let RuntimeError::Raised(handle) = error else {
        panic!("expected typed error: {error:?}")
    };
    assert_eq!(
        heap.type_of(&Value::Object(handle)).unwrap(),
        heap.builtin_type(kind).unwrap()
    );
    handle
}
#[test]
fn prepared_mapping_slots_observe_load_store_and_gc_without_changing_raw_storage() {
    let (heap, namespace, _root, env) = fixture();
    heap.class_namespace_store(namespace, "answer", Value::from(42))
        .unwrap();
    assert_eq!(
        heap.class_namespace_load(namespace, "answer").unwrap(),
        Some(Value::from(42))
    );
    assert_eq!(
        heap.class_namespace_load(namespace, "missing").unwrap(),
        None
    );
    let index = object(state(&heap, env, "index_error"));
    assert!(
        matches!(heap.class_namespace_load(namespace,"index"),Err(RuntimeError::Raised(h)) if h==index)
    );
    heap.clear_exception(index).unwrap();
    let payload = heap
        .class_namespace_load(namespace, "payload")
        .unwrap()
        .unwrap();
    assert_eq!(
        heap.list_items(object(payload)).unwrap(),
        vec![Value::from("alive")]
    );
    let marker = object(state(&heap, env, "value_error"));
    assert!(
        matches!(heap.class_namespace_store(namespace,"fail",Value::from(7)),Err(RuntimeError::Raised(h)) if h==marker)
    );
    assert_eq!(
        heap.dict_get(namespace, &Value::from("fail")).unwrap(),
        Some(Value::from(7))
    );
    heap.clear_exception(marker).unwrap();
    // Raw annotation/type construction reads do not invoke prepared-map slots.
    let count = heap
        .list_items(object(state(&heap, env, "events")))
        .unwrap()
        .len();
    assert_eq!(
        heap.dict_get(namespace, &Value::from("answer")).unwrap(),
        Some(Value::from(42))
    );
    assert_eq!(
        heap.list_items(object(state(&heap, env, "events")))
            .unwrap()
            .len(),
        count
    );
    heap.class_namespace_delete(namespace, "answer").unwrap();
    assert_eq!(
        heap.dict_get(namespace, &Value::from("answer")).unwrap(),
        None
    );
}
#[test]
fn delete_name_replaces_python_errors_and_preserves_internal_failures_and_context() {
    let (heap, namespace, _root, env) = fixture();
    let outer = object(state(&heap, env, "value_error"));
    let _active = heap.enter_exception(outer).unwrap();
    for name in ["absent", "index"] {
        let exception = raised(
            &heap,
            heap.class_namespace_delete(namespace, name).unwrap_err(),
            BuiltinType::NameError,
        );
        assert_eq!(
            heap.get_attr(exception, "name").unwrap(),
            Some(Value::from(name))
        );
        assert_eq!(heap.exception_info(exception).unwrap().context, Some(outer));
        heap.clear_exception(exception).unwrap();
    }
    assert!(matches!(
        heap.class_namespace_delete(namespace, "internal"),
        Err(RuntimeError::Unsupported("test deletion boundary"))
    ));
    assert_eq!(heap.active_exception().unwrap(), Some(outer));
    let exact = heap.dict().unwrap();
    let exception = raised(
        &heap,
        heap.class_namespace_delete(exact, "absent").unwrap_err(),
        BuiltinType::NameError,
    );
    assert_eq!(
        heap.get_attr(exception, "name").unwrap(),
        Some(Value::from("absent"))
    );
    heap.clear_exception(exception).unwrap();
}
#[test]
fn normal_handler_cleanup_restores_outer_exception_before_callbacks_and_retains_pending_return() {
    let (heap, namespace, _root, env) = fixture();
    let outer = object(state(&heap, env, "value_error"));
    let inner = object(state(&heap, env, "index_error"));
    let outer_guard = heap.enter_exception(outer).unwrap();
    let inner_guard = Some(heap.enter_exception(inner).unwrap());
    let payload = heap.list(vec![Value::from("pending return")]).unwrap();
    let flow = CapturedFlow::new(&heap, Ok(Flow::Return(Value::Object(payload)))).unwrap();
    heap.class_namespace_store(namespace, "error", Value::Object(inner))
        .unwrap();
    heap.finish_class_handler_cleanup(&inner_guard, &flow)
        .unwrap();
    heap.finish_class_handler_cleanup(&inner_guard, &flow)
        .unwrap();
    assert_eq!(heap.active_exception().unwrap(), Some(outer));
    heap.class_namespace_clear(namespace, "error").unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.list_items(payload).unwrap(),
        vec![Value::from("pending return")]
    );
    let rows = heap
        .list_items(object(state(&heap, env, "events")))
        .unwrap();
    for row in &rows[rows.len() - 2..] {
        assert_eq!(
            heap.tuple_items(object(row.clone())).unwrap()[2],
            Value::Object(outer)
        );
    }
    drop(inner_guard);
    assert_eq!(heap.active_exception().unwrap(), Some(outer));
    outer_guard.finish().unwrap();
    assert_eq!(heap.active_exception().unwrap(), None);
    // The first STORE_NAME recreates the key, so a conforming namespace clears it.
    heap.class_namespace_clear(namespace, "error").unwrap();
    assert_eq!(
        heap.dict_get(namespace, &Value::from("error")).unwrap(),
        None
    );
}
#[test]
fn exceptional_handler_cleanup_retains_matched_context_and_internal_outcomes_fail_closed() {
    let (heap, namespace, _root, env) = fixture();
    let inner = object(state(&heap, env, "index_error"));
    let guard = Some(heap.enter_exception(inner).unwrap());
    let error = object(state(&heap, env, "value_error"));
    let flow = CapturedFlow::new(&heap, Err(RuntimeError::Raised(error))).unwrap();
    heap.finish_class_handler_cleanup(&guard, &flow).unwrap();
    assert_eq!(heap.active_exception().unwrap(), Some(inner));
    heap.class_namespace_store(namespace, "error", Value::Object(inner))
        .unwrap();
    heap.class_namespace_clear(namespace, "error").unwrap();
    let internal =
        CapturedFlow::new(&heap, Err(RuntimeError::Unsupported("test internal flow"))).unwrap();
    assert!(matches!(
        heap.finish_class_handler_cleanup(&guard, &internal),
        Err(RuntimeError::Unsupported("test internal flow"))
    ));
    assert_eq!(heap.active_exception().unwrap(), Some(inner));
}
