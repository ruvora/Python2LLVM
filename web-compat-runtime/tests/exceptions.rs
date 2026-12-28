use pyrustc_web_compat_runtime::*;

#[test]
fn native_errors_are_typed_and_all_handler_selectors_are_validated() {
    let heap = Heap::new();
    let error = heap
        .prepare_error(RuntimeError::IndexError("outside".into()))
        .unwrap();
    assert!(
        heap.error_matches(&error, BuiltinType::LookupError)
            .unwrap()
    );
    assert!(!heap.error_matches(&error, BuiltinType::ValueError).unwrap());
    let class = heap.builtin_type(BuiltinType::Exception).unwrap();
    assert!(
        heap.matches_exception(&error, &Value::Object(class))
            .unwrap()
    );
    let selector = heap
        .tuple(vec![Value::Object(class), Value::from(42)])
        .unwrap();
    assert!(matches!(
        heap.matches_exception(&error, &Value::Object(selector)),
        Err(RuntimeError::TypeError(_))
    ));
    assert!(matches!(
        heap.prepare_error(RuntimeError::Unsupported("native capability"))
            .unwrap(),
        RuntimeError::Unsupported(_)
    ));
}
#[test]
fn active_exception_context_is_rooted_and_explicit_none_only_suppresses_display() {
    let heap = Heap::new();
    let old = heap
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("old")], None)
        .unwrap();
    let error = heap.raise(old).unwrap();
    let scope = heap.enter_exception(old).unwrap();
    assert_eq!(heap.active_exception().unwrap(), Some(old));
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
    assert!(heap.kind(old).is_ok());
    let class = heap.builtin_type(BuiltinType::TypeError).unwrap();
    let raised = heap
        .raised_value(Value::Object(class), Some(Value::None))
        .unwrap();
    let RuntimeError::Raised(new) = raised else {
        panic!("{raised:?}")
    };
    let info = heap.exception_info(new).unwrap();
    assert_eq!(info.context, Some(old));
    assert_eq!(info.cause, None);
    assert!(info.suppress_context);
    assert_eq!(heap.reraise().unwrap(), error);
    drop(scope);
    assert_eq!(heap.active_exception().unwrap(), None);
    heap.collect().unwrap();
    assert!(heap.kind(old).is_ok());
    heap.clear_exception(old).unwrap();
    heap.clear_exception(new).unwrap();
    heap.collect().unwrap();
    assert!(matches!(heap.kind(new), Err(RuntimeError::StaleHandle(_))));
}
#[test]
fn captured_return_values_survive_cleanup_collection() {
    let heap = Heap::new();
    let list = heap.list(vec![Value::from(7)]).unwrap();
    let flow = CapturedFlow::new(&heap, Ok(Flow::Return(Value::Object(list)))).unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.list_items(list).unwrap(), vec![Value::from(7)]);
    drop(flow);
    heap.collect().unwrap();
    assert!(matches!(heap.kind(list), Err(RuntimeError::StaleHandle(_))));
}
#[test]
fn stop_iteration_value_is_independent_of_generic_exception_args() {
    let heap = Heap::new();
    let stop = heap
        .builtin_exception(BuiltinType::StopIteration, vec![Value::from(1)], None)
        .unwrap();
    let _root = heap.root(Value::Object(stop)).unwrap();
    heap.set_exception_arguments(stop, vec![Value::from(7)])
        .unwrap();
    let info = heap.exception_info(stop).unwrap();
    assert_eq!(info.arguments, vec![Value::from(7)]);
    assert_eq!(info.value, Value::from(1));
    heap.set_stop_iteration_value(stop, Value::from(9)).unwrap();
    let info = heap.exception_info(stop).unwrap();
    assert_eq!(info.arguments, vec![Value::from(7)]);
    assert_eq!(info.value, Value::from(9));
}
#[test]
fn builtin_exception_text_uses_arguments_and_key_error_quoting() {
    let mut heap = Heap::new();
    let string = heap.builtin_type(BuiltinType::Str).unwrap();
    for (kind, arguments, expected) in [
        (BuiltinType::ValueError, vec![], ""),
        (
            BuiltinType::ValueError,
            vec![Value::from("detail")],
            "detail",
        ),
        (BuiltinType::KeyError, vec![Value::from("key")], "'key'"),
        (
            BuiltinType::ValueError,
            vec![Value::from("a"), Value::from(2)],
            "('a', 2)",
        ),
    ] {
        let exception = heap.builtin_exception(kind, arguments, None).unwrap();
        let mut arguments = CallArgs::default();
        arguments.positional(Value::Object(exception));
        assert_eq!(
            heap.call(string, arguments).unwrap().get().unwrap(),
            Value::from(expected)
        );
    }
}
