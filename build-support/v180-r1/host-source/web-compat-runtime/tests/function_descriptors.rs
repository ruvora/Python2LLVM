use pyrustc_web_compat_runtime::*;

fn args(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn body(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    heap.collect()?;
    let state = environment.unwrap();
    let token = heap.get_attr(state, "token")?.unwrap();
    let mut values = call.varargs;
    values.push(token);
    Ok(Value::Object(heap.tuple(values)?))
}
fn function(heap: &Heap, environment: ObjectHandle, builtin: bool) -> ObjectHandle {
    let native = NativeFunction {
        code: body,
        environment: Some(environment),
        metadata: FunctionMetadata {
            name: "f".into(),
            qualname: "scope.f".into(),
            module: "tests".into(),
            signature: Signature {
                varargs: Some("args".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    };
    if builtin {
        heap.builtin_function(native)
    } else {
        heap.function(native)
    }
    .unwrap()
}
fn get(heap: &mut Heap, value: Value, name: &str) -> Value {
    heap.get_attribute(value, name).unwrap().get().unwrap()
}
fn error_message(heap: &Heap, error: RuntimeError) -> String {
    match error {
        RuntimeError::TypeError(message) => message,
        RuntimeError::Raised(handle) => {
            assert!(
                heap.error_matches(&RuntimeError::Raised(handle), BuiltinType::TypeError)
                    .unwrap()
            );
            let text = string_value(heap, &Value::Object(handle)).unwrap();
            heap.clear_exception(handle).unwrap();
            text
        }
        other => panic!("unexpected error {other:?}"),
    }
}

#[test]
fn canonical_function_slot_has_actual_descriptor_identity_and_instance_dictionary_shadow() {
    let mut heap = Heap::new();
    let module = heap.module("tests").unwrap();
    let f = function(&heap, module, false);
    let _f = heap.root(Value::Object(f)).unwrap();
    let class = heap.builtin_type(BuiltinType::Function).unwrap();
    let descriptor = get(&mut heap, Value::Object(class), "__get__")
        .object()
        .unwrap();
    assert_eq!(
        heap.kind(descriptor).unwrap(),
        ObjectKind::WrapperDescriptor
    );
    let dictionary = heap.type_dictionary(class).unwrap();
    assert_eq!(
        heap.dict_get(dictionary, &Value::from("__get__")).unwrap(),
        Some(Value::Object(descriptor))
    );
    let wrapper = get(&mut heap, Value::Object(f), "__get__")
        .object()
        .unwrap();
    assert_eq!(heap.kind(wrapper).unwrap(), ObjectKind::MethodWrapper);
    assert_eq!(
        get(&mut heap, Value::Object(wrapper), "__self__"),
        Value::Object(f)
    );
    assert_eq!(
        get(&mut heap, Value::Object(wrapper), "__objclass__"),
        Value::Object(class)
    );
    assert_eq!(
        get(&mut heap, Value::Object(wrapper), "__qualname__"),
        Value::from("function.__get__")
    );
    assert_eq!(
        get(&mut heap, Value::Object(wrapper), "__doc__"),
        Value::from("Return an attribute of instance, which is of type owner.")
    );
    let dictionary = get(&mut heap, Value::Object(f), "__dict__")
        .object()
        .unwrap();
    heap.dict_set(dictionary, Value::from("__get__"), Value::from(42))
        .unwrap();
    assert_eq!(get(&mut heap, Value::Object(f), "__get__"), Value::from(42));
    heap.dict_remove(dictionary, &Value::from("__get__"))
        .unwrap();
    let restored = get(&mut heap, Value::Object(f), "__get__")
        .object()
        .unwrap();
    assert_eq!(heap.kind(restored).unwrap(), ObjectKind::MethodWrapper);
    let builtin = function(&heap, module, true);
    assert!(matches!(
        heap.get_attribute(Value::Object(builtin), "__get__"),
        Err(RuntimeError::AttributeMissing { .. })
    ));
}

#[test]
fn function_descriptor_call_matches_cpython_none_owner_arity_keywords_and_receiver_errors() {
    let mut heap = Heap::new();
    let module = heap.module("tests").unwrap();
    let f = function(&heap, module, false);
    let _f = heap.root(Value::Object(f)).unwrap();
    let wrapper = get(&mut heap, Value::Object(f), "__get__")
        .object()
        .unwrap();
    for (values, expected) in [
        (vec![], "__get__ expected at least 1 argument, got 0"),
        (vec![Value::None], "__get__(None, None) is invalid"),
        (
            vec![Value::None, Value::None],
            "__get__(None, None) is invalid",
        ),
        (
            vec![Value::None, Value::None, Value::None],
            "__get__ expected at most 2 arguments, got 3",
        ),
    ] {
        let error = heap.call(wrapper, args(values)).err().unwrap();
        assert_eq!(error_message(&heap, error), expected);
    }
    let error = heap
        .call(
            wrapper,
            CallArgs {
                arguments: vec![Argument::Keyword("owner".into(), Value::from(17))],
            },
        )
        .err()
        .unwrap();
    assert_eq!(
        error_message(&heap, error),
        "wrapper __get__() takes no keyword arguments"
    );
    assert_eq!(
        heap.call(wrapper, args(vec![Value::None, Value::from(17)]))
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(f)
    );
    let class = heap.builtin_type(BuiltinType::Function).unwrap();
    let descriptor = get(&mut heap, Value::Object(class), "__get__")
        .object()
        .unwrap();
    for (values, expected) in [
        (
            vec![],
            "descriptor '__get__' of 'function' object needs an argument",
        ),
        (
            vec![Value::from(17), Value::None],
            "descriptor '__get__' requires a 'function' object but received a 'int'",
        ),
    ] {
        let error = heap.call(descriptor, args(values)).err().unwrap();
        assert_eq!(error_message(&heap, error), expected);
    }
    assert_eq!(
        heap.descriptor_get(Value::Object(f), Some(Value::None), class)
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(f)
    );
}

#[test]
fn bound_function_and_wrapper_trace_original_receiver_environment_and_metadata_across_callback_gc()
{
    let mut heap = Heap::new();
    let (f, wrapper, bound, receiver, state, token) = heap
        .native_host_scope(|heap| {
            let state = heap.module("state")?;
            let token = heap.list(vec![Value::from("token")])?;
            heap.set_attr(state, "token", Value::Object(token))?;
            let f = function(heap, state, false);
            let receiver = heap.list(vec![Value::from("receiver")])?;
            let wrapper = heap
                .clone()
                .get_attribute(Value::Object(f), "__get__")?
                .get()?
                .object()
                .unwrap();
            let bound = heap
                .clone()
                .call(
                    wrapper,
                    args(vec![Value::Object(receiver), Value::from(17)]),
                )?
                .get()?
                .object()
                .unwrap();
            Ok((
                f,
                heap.root(Value::Object(wrapper))?,
                heap.root(Value::Object(bound))?,
                receiver,
                state,
                token,
            ))
        })
        .unwrap();
    heap.collect().unwrap();
    let wrapper_handle = wrapper.get().unwrap().object().unwrap();
    let bound_handle = bound.get().unwrap().object().unwrap();
    assert_eq!(heap.kind(bound_handle).unwrap(), ObjectKind::BoundMethod);
    assert_eq!(
        get(&mut heap, Value::Object(bound_handle), "__func__"),
        Value::Object(f)
    );
    assert_eq!(
        get(&mut heap, Value::Object(bound_handle), "__self__"),
        Value::Object(receiver)
    );
    assert_eq!(
        get(&mut heap, Value::Object(bound_handle), "__qualname__"),
        Value::from("scope.f")
    );
    let result = heap.call(bound_handle, args(vec![Value::from(9)])).unwrap();
    assert_eq!(
        heap.tuple_items(result.get().unwrap().object().unwrap())
            .unwrap(),
        vec![
            Value::Object(receiver),
            Value::from(9),
            Value::Object(token)
        ]
    );
    drop(result);
    drop(bound);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(receiver),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(heap.kind(f).is_ok());
    assert!(heap.kind(state).is_ok());
    drop(wrapper);
    heap.collect().unwrap();
    for handle in [wrapper_handle, bound_handle, f, state, token] {
        assert!(
            matches!(heap.kind(handle), Err(RuntimeError::StaleHandle(_))),
            "retained {handle:?}"
        );
    }
}
