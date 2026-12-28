use pyrustc_web_compat_runtime::*;

fn collect(
    heap: &mut Heap,
    _environment: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::Object(
        heap.tuple(
            arguments
                .parameters
                .into_iter()
                .map(|(_, value)| value)
                .collect(),
        )?,
    ))
}
fn empty(
    _heap: &mut Heap,
    _environment: Option<ObjectHandle>,
    _arguments: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::None)
}
fn function(heap: &Heap, signature: Signature) -> ObjectHandle {
    heap.function(NativeFunction {
        code: collect,
        environment: None,
        metadata: FunctionMetadata {
            name: "original".into(),
            qualname: "Scope.original".into(),
            module: "test".into(),
            signature,
            ..Default::default()
        },
    })
    .unwrap()
}
fn get(heap: &mut Heap, function: ObjectHandle, name: &str) -> Value {
    heap.get_attribute(Value::Object(function), name)
        .unwrap()
        .get()
        .unwrap()
}
fn set(heap: &mut Heap, function: ObjectHandle, name: &str, value: Value) {
    heap.set_attribute(Value::Object(function), name, value)
        .unwrap();
}

#[test]
fn arbitrary_attributes_and_intrinsic_metadata_have_distinct_actual_storage() {
    let mut heap = Heap::new();
    let function = function(&heap, Signature::default());
    let _root = heap.root(Value::Object(function)).unwrap();
    set(&mut heap, function, "route", Value::from(42));
    let dictionary = get(&mut heap, function, "__dict__").object().unwrap();
    assert_eq!(
        heap.dict_get(dictionary, &Value::from("route")).unwrap(),
        Some(Value::from(42))
    );
    heap.dict_set(
        dictionary,
        Value::from("__name__"),
        Value::from("dictionary shadow"),
    )
    .unwrap();
    assert_eq!(
        get(&mut heap, function, "__name__"),
        Value::from("original")
    );
    set(&mut heap, function, "__name__", Value::from("renamed"));
    set(
        &mut heap,
        function,
        "__qualname__",
        Value::from("Other.renamed"),
    );
    set(&mut heap, function, "__module__", Value::from(99));
    set(&mut heap, function, "__doc__", Value::from(12));
    set(&mut heap, function, "__wrapped__", Value::from(7));
    assert_eq!(get(&mut heap, function, "__name__"), Value::from("renamed"));
    assert_eq!(
        get(&mut heap, function, "__qualname__"),
        Value::from("Other.renamed")
    );
    assert_eq!(get(&mut heap, function, "__module__"), Value::from(99));
    assert_eq!(get(&mut heap, function, "__doc__"), Value::from(12));
    assert_eq!(get(&mut heap, function, "__wrapped__"), Value::from(7));
    assert!(matches!(
        heap.set_attribute(Value::Object(function), "__name__", Value::None),
        Err(RuntimeError::TypeError(_))
    ));
    assert_eq!(get(&mut heap, function, "__name__"), Value::from("renamed"));
}

#[test]
fn defaults_keep_full_tuple_and_bind_right_aligned_with_live_keyword_dictionary() {
    let mut heap = Heap::new();
    let function = function(
        &heap,
        Signature {
            parameters: vec![
                Parameter::required("a", ParameterKind::PositionalOnly),
                Parameter::defaulted("b", ParameterKind::PositionalOrKeyword, Value::from(2)),
                Parameter::defaulted("c", ParameterKind::KeywordOnly, Value::from(3)),
            ],
            ..Default::default()
        },
    );
    let _root = heap.root(Value::Object(function)).unwrap();
    let defaults = heap
        .tuple(vec![Value::from(10), Value::from(20), Value::from(30)])
        .unwrap();
    set(&mut heap, function, "__defaults__", Value::Object(defaults));
    assert_eq!(
        get(&mut heap, function, "__defaults__"),
        Value::Object(defaults)
    );
    let returned = heap.call(function, CallArgs::default()).unwrap();
    assert_eq!(
        heap.tuple_items(returned.get().unwrap().object().unwrap())
            .unwrap(),
        vec![Value::from(20), Value::from(30), Value::from(3)]
    );
    let keywords = get(&mut heap, function, "__kwdefaults__").object().unwrap();
    heap.dict_set(keywords, Value::from("c"), Value::from(9))
        .unwrap();
    heap.dict_set(keywords, Value::from("unused"), Value::from(100))
        .unwrap();
    let returned = heap.call(function, CallArgs::default()).unwrap();
    assert_eq!(
        heap.tuple_items(returned.get().unwrap().object().unwrap())
            .unwrap(),
        vec![Value::from(20), Value::from(30), Value::from(9)]
    );
    assert_eq!(
        get(&mut heap, function, "__kwdefaults__"),
        Value::Object(keywords)
    );
    assert_eq!(
        heap.function_metadata(function)
            .unwrap()
            .signature
            .parameters[2]
            .default,
        Some(Value::from(9))
    );
    set(&mut heap, function, "__defaults__", Value::None);
    assert!(matches!(
        heap.call(function, CallArgs::default()),
        Err(RuntimeError::Binding(_))
    ));
}

#[test]
fn dictionary_replacement_removes_wrapped_without_retaining_replaced_objects() {
    let mut heap = Heap::new();
    let inner = heap
        .function(NativeFunction {
            code: empty,
            environment: None,
            metadata: FunctionMetadata::default(),
        })
        .unwrap();
    let wrapper = heap
        .function(NativeFunction {
            code: empty,
            environment: None,
            metadata: FunctionMetadata {
                wrapped: Some(inner),
                ..Default::default()
            },
        })
        .unwrap();
    let wrapper_root = heap.root(Value::Object(wrapper)).unwrap();
    let old_dictionary = get(&mut heap, wrapper, "__dict__").object().unwrap();
    let old_root = heap.root(Value::Object(old_dictionary)).unwrap();
    let replacement = heap.dict().unwrap();
    set(&mut heap, wrapper, "__dict__", Value::Object(replacement));
    assert_eq!(
        get(&mut heap, wrapper, "__dict__"),
        Value::Object(replacement)
    );
    assert!(matches!(
        heap.get_attribute(Value::Object(wrapper), "__wrapped__"),
        Err(RuntimeError::AttributeMissing { .. })
    ));
    assert_eq!(heap.function_metadata(wrapper).unwrap().wrapped, None);
    heap.collect().unwrap();
    assert!(heap.kind(inner).is_ok());
    drop(old_root);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(inner),
        Err(RuntimeError::StaleHandle(_))
    ));
    drop(wrapper_root);
    assert_eq!(heap.collect().unwrap().retained, 0);
}

#[test]
fn annotations_none_resets_lazy_dictionary_and_invalid_setters_are_atomic() {
    let mut heap = Heap::new();
    let function = function(&heap, Signature::default());
    let _root = heap.root(Value::Object(function)).unwrap();
    let first = get(&mut heap, function, "__annotations__")
        .object()
        .unwrap();
    heap.dict_set(first, Value::from("x"), Value::from(42))
        .unwrap();
    heap.dict_set(first, Value::from(1), Value::from("non-string key"))
        .unwrap();
    assert_eq!(
        get(&mut heap, function, "__annotations__"),
        Value::Object(first)
    );
    set(&mut heap, function, "__annotations__", Value::None);
    let second = get(&mut heap, function, "__annotations__")
        .object()
        .unwrap();
    assert_ne!(first, second);
    assert!(heap.dict_items(second).unwrap().is_empty());
    let foreign = Heap::new();
    let dictionary = foreign.dict().unwrap();
    assert!(matches!(
        heap.set_attribute(
            Value::Object(function),
            "__annotations__",
            Value::Object(dictionary)
        ),
        Err(RuntimeError::ForeignHeap { .. })
    ));
    assert_eq!(
        get(&mut heap, function, "__annotations__"),
        Value::Object(second)
    );
    assert!(matches!(
        heap.set_attribute(Value::Object(function), "__dict__", Value::None),
        Err(RuntimeError::TypeError(_))
    ));
}

#[test]
fn function_dictionary_self_cycles_are_collected_and_builtins_have_no_python_dict() {
    let mut heap = Heap::new();
    let function = function(&heap, Signature::default());
    set(&mut heap, function, "self", Value::Object(function));
    assert_eq!(heap.collect().unwrap().retained, 0);
    let builtin = heap
        .builtin_function(NativeFunction {
            code: empty,
            environment: None,
            metadata: FunctionMetadata::default(),
        })
        .unwrap();
    assert!(heap.function_is_builtin(builtin).unwrap());
    assert!(matches!(
        heap.get_attribute(Value::Object(builtin), "__dict__"),
        Err(RuntimeError::AttributeMissing { .. })
    ));
    assert!(matches!(
        heap.set_attribute(Value::Object(builtin), "custom", Value::from(1)),
        Err(RuntimeError::AttributeMissing { .. })
    ));
}
