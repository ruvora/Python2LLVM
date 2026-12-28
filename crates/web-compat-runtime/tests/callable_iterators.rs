use pyrustc_web_compat_runtime::*;

fn function(heap: &Heap, code: NativeCode, env: ObjectHandle, variadic: bool) -> RootGuard {
    let function = heap
        .function(NativeFunction {
            code,
            environment: Some(env),
            metadata: FunctionMetadata {
                signature: Signature {
                    varargs: variadic.then(|| "args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.root(Value::Object(function)).unwrap()
}
fn new_state(heap: &Heap, values: Vec<Value>) -> RootGuard {
    let state = heap.module("callable_iterator_test").unwrap();
    let root = heap.root(Value::Object(state)).unwrap();
    heap.set_attr(state, "values", Value::Object(heap.list(values).unwrap()))
        .unwrap();
    heap.set_attr(state, "index", Value::from(0)).unwrap();
    heap.set_attr(state, "compares", Value::from(0)).unwrap();
    root
}
fn counter(heap: &Heap, state: ObjectHandle, name: &str) -> i64 {
    let Value::Int(value) = heap.get_attr(state, name).unwrap().unwrap() else {
        panic!("counter")
    };
    value.to_string().parse().unwrap()
}
fn pull(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let state = env.unwrap();
    let index = counter(heap, state, "index");
    heap.set_attr(state, "index", Value::from(index + 1))?;
    let values = heap.get_attr(state, "values")?.unwrap().object().unwrap();
    let value = heap
        .list_items(values)?
        .get(index as usize)
        .cloned()
        .unwrap_or(Value::from(999));
    let _value = heap.root(value.clone())?;
    heap.collect()?;
    if let Some(h) = value
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Exception))
    {
        return Err(heap.raise(h)?);
    }
    Ok(value)
}
fn iter(heap: &mut Heap, values: Vec<Value>) -> RuntimeResult<RootGuard> {
    let builtin = heap.lookup_builtin("iter")?.unwrap();
    let mut args = CallArgs::default();
    for value in values {
        args.positional(value);
    }
    heap.call_value(builtin.get()?, args)
}
fn class(heap: &mut Heap, name: &str, methods: &[(&str, Value)]) -> RootGuard {
    let namespace = heap.dict().unwrap();
    let _namespace = heap.root(Value::Object(namespace)).unwrap();
    for (name, value) in methods {
        heap.dict_set(namespace, Value::from(*name), value.clone())
            .unwrap();
    }
    heap.type_new(name.into(), "test".into(), vec![], namespace, None, vec![])
        .unwrap()
}

#[test]
fn callable_iter_is_lazy_canonical_and_preserves_one_argument_path() {
    let mut heap = Heap::new();
    let state = new_state(
        &heap,
        vec![
            Value::from(1),
            Value::from(2),
            Value::from(3),
            Value::from(4),
        ],
    );
    let state_handle = state.get().unwrap().object().unwrap();
    let callback = function(&heap, pull, state_handle, false);
    let iterator = iter(&mut heap, vec![callback.get().unwrap(), Value::from(3)]).unwrap();
    assert_eq!(counter(&heap, state_handle, "index"), 0);
    assert_eq!(
        heap.type_of(&iterator.get().unwrap()).unwrap(),
        heap.builtin_type(BuiltinType::CallableIterator).unwrap()
    );
    assert_eq!(
        get_iterator(&heap, iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        iterator.get().unwrap()
    );
    for expected in [1, 2] {
        assert_eq!(
            next_value(&heap, &iterator.get().unwrap())
                .unwrap()
                .get()
                .unwrap(),
            Value::from(expected)
        );
    }
    assert_eq!(
        next_or_default(&heap, &iterator.get().unwrap(), &Value::from("done"))
            .unwrap()
            .get()
            .unwrap(),
        Value::from("done")
    );
    assert_eq!(
        next_or_default(&heap, &iterator.get().unwrap(), &Value::from("done"))
            .unwrap()
            .get()
            .unwrap(),
        Value::from("done")
    );
    assert_eq!(counter(&heap, state_handle, "index"), 3);
    let error = heap
        .get_attribute(iterator.get().unwrap(), "__length_hint__")
        .err()
        .unwrap();
    assert!(
        heap.error_matches(&error, BuiltinType::AttributeError)
            .unwrap()
    );
    if let RuntimeError::Raised(h) = error {
        heap.clear_exception(h).unwrap();
    }
    let list = heap.list(vec![Value::None, Value::from(9)]).unwrap();
    let one = iter(&mut heap, vec![Value::Object(list)]).unwrap();
    assert_eq!(
        next_value(&heap, &one.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
    heap.list_append(list, Value::from(10)).unwrap();
    for expected in [9, 10] {
        assert_eq!(
            next_value(&heap, &one.get().unwrap())
                .unwrap()
                .get()
                .unwrap(),
            Value::from(expected)
        );
    }
    assert!(iterator_next(&heap, &one.get().unwrap()).unwrap().is_none());
    let error = iter(&mut heap, vec![Value::from(0), Value::None])
        .err()
        .unwrap();
    assert!(
        matches!(error,RuntimeError::TypeError(ref text) if text=="iter(v, w): v must be callable")
    );
    let mut args = CallArgs::default();
    args.keyword("object", Value::None);
    let builtin = heap.lookup_builtin("iter").unwrap().unwrap();
    let error = heap.call_value(builtin.get().unwrap(), args).err().unwrap();
    assert!(
        matches!(error,RuntimeError::TypeError(ref text) if text=="iter() takes no keyword arguments")
    );
}

#[test]
fn callable_errors_resume_but_callable_stop_is_consumed_and_closes() {
    let mut heap = Heap::new();
    let error = heap
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("once")], None)
        .unwrap();
    let _error = heap.root(Value::Object(error)).unwrap();
    let stop = heap
        .builtin_exception(
            BuiltinType::StopIteration,
            vec![Value::from("payload")],
            None,
        )
        .unwrap();
    let _stop = heap.root(Value::Object(stop)).unwrap();
    let state = new_state(
        &heap,
        vec![
            Value::Object(error),
            Value::from(1),
            Value::Object(stop),
            Value::from(4),
        ],
    );
    let state_handle = state.get().unwrap().object().unwrap();
    let callback = function(&heap, pull, state_handle, false);
    let iterator = iter(&mut heap, vec![callback.get().unwrap(), Value::from(0)]).unwrap();
    assert!(
        matches!(next_value(&heap,&iterator.get().unwrap()),Err(RuntimeError::Raised(handle)) if handle==error)
    );
    heap.clear_exception(error).unwrap();
    assert_eq!(
        next_value(&heap, &iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::from(1)
    );
    let RuntimeError::Raised(ended) = next_value(&heap, &iterator.get().unwrap()).err().unwrap()
    else {
        panic!("StopIteration")
    };
    assert_ne!(ended, stop);
    assert!(heap.exception_info(ended).unwrap().arguments.is_empty());
    heap.clear_exception(ended).unwrap();
    assert!(
        iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .is_none()
    );
    assert_eq!(counter(&heap, state_handle, "index"), 3);
}

fn compare(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let state = env.unwrap();
    let count = counter(heap, state, "compares");
    heap.set_attr(state, "compares", Value::from(count + 1))?;
    heap.collect()?;
    if count == 0 {
        let error = heap.builtin_exception(
            BuiltinType::StopIteration,
            vec![Value::from("comparison")],
            None,
        )?;
        return Err(heap.raise(error)?);
    }
    Ok(Value::Bool(count >= 2))
}
#[test]
fn sentinel_comparison_stop_does_not_close_and_identity_bypasses_eq() {
    let mut heap = Heap::new();
    let state = new_state(&heap, vec![Value::from(1), Value::from(2), Value::from(3)]);
    let state_handle = state.get().unwrap().object().unwrap();
    let eq = function(&heap, compare, state_handle, true);
    let sentinel_class = class(&mut heap, "Sentinel", &[("__eq__", eq.get().unwrap())]);
    let sentinel = heap
        .instance(sentinel_class.get().unwrap().object().unwrap())
        .unwrap();
    let _sentinel = heap.root(Value::Object(sentinel)).unwrap();
    let callback = function(&heap, pull, state_handle, false);
    let iterator = iter(
        &mut heap,
        vec![callback.get().unwrap(), Value::Object(sentinel)],
    )
    .unwrap();
    assert_eq!(
        next_or_default(&heap, &iterator.get().unwrap(), &Value::from("default"))
            .unwrap()
            .get()
            .unwrap(),
        Value::from("default")
    );
    assert_eq!(
        next_value(&heap, &iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::from(2)
    );
    assert!(
        iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .is_none()
    );
    assert_eq!(counter(&heap, state_handle, "index"), 3);
    assert_eq!(counter(&heap, state_handle, "compares"), 3);
    let source = new_state(&heap, vec![Value::Object(sentinel)]);
    let callback = function(&heap, pull, source.get().unwrap().object().unwrap(), false);
    let iterator = iter(
        &mut heap,
        vec![callback.get().unwrap(), Value::Object(sentinel)],
    )
    .unwrap();
    assert!(
        iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .is_none()
    );
    assert_eq!(
        counter(&heap, state_handle, "compares"),
        3,
        "identity must not invoke user equality"
    );
}

fn recurse(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let state = env.unwrap();
    let count = counter(heap, state, "index");
    heap.set_attr(state, "index", Value::from(count + 1))?;
    if count == 0 {
        let iterator = heap.get_attr(state, "iterator")?.unwrap();
        assert!(iterator_next(heap, &iterator)?.is_none());
        Ok(Value::from(99))
    } else {
        Ok(Value::from(0))
    }
}
#[test]
fn reentrant_exhaustion_discards_outer_result_and_drops_capture_edges() {
    let mut heap = Heap::new();
    let state = new_state(&heap, vec![]);
    let state_handle = state.get().unwrap().object().unwrap();
    let callback = function(&heap, recurse, state_handle, false);
    let iterator = iter(&mut heap, vec![callback.get().unwrap(), Value::from(0)]).unwrap();
    heap.set_attr(state_handle, "iterator", iterator.get().unwrap())
        .unwrap();
    assert!(
        iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .is_none()
    );
    assert_eq!(counter(&heap, state_handle, "index"), 2);
    let callback_handle = callback.get().unwrap().object().unwrap();
    drop(callback);
    drop(state);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(callback_handle),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        heap.kind(state_handle),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(
        iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .is_none()
    );
}
