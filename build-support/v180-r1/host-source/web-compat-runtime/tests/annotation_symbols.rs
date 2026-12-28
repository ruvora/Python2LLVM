use pyrustc_web_compat_runtime::*;
fn context(heap: &Heap) -> (ObjectHandle, ObjectHandle) {
    context_with_mode(heap, AnnotationMode::String)
}

fn context_with_mode(heap: &Heap, mode: AnnotationMode) -> (ObjectHandle, ObjectHandle) {
    let lookup = heap.dict().unwrap();
    let context = heap
        .annotation_context(AnnotationContextSpec {
            mode,
            allow_evaluation: false,
            owner: Value::None,
            lookup_dict: lookup,
            origin_globals: None,
            captured_builtins: Value::Object(heap.builtins().unwrap()),
            original_closure: None,
            fake_closure: None,
            override_locals: None,
            type_params: None,
            extra_names: None,
        })
        .unwrap();
    (context, lookup)
}
#[test]
fn annotation_dictionary_is_actual_subclass_with_missing_subscription_and_raw_get_separation() {
    let mut heap = Heap::new();
    let (context, lookup) = context(&heap);
    let _context = heap.root(Value::Object(context)).unwrap();
    let class = heap.type_of(&Value::Object(lookup)).unwrap();
    assert_eq!(heap.type_metadata(class).unwrap().name, "_StringifierDict");
    assert!(
        heap.is_subclass(class, heap.builtin_type(BuiltinType::Dict).unwrap())
            .unwrap()
    );
    assert_eq!(heap.kind(lookup).unwrap(), ObjectKind::Dict);
    let a = heap
        .dictionary_subscript(lookup, Value::from("Missing"))
        .unwrap();
    let _a = heap.root(a.clone()).unwrap();
    let b = heap
        .dictionary_subscript(lookup, Value::from("Missing"))
        .unwrap();
    assert_ne!(a, b);
    assert_eq!(
        heap.annotation_symbol_info(a.object().unwrap())
            .unwrap()
            .name,
        "Missing"
    );
    assert_eq!(
        heap.dict_get(lookup, &Value::from("Missing")).unwrap(),
        None
    );
    assert!(heap.dict_items(lookup).unwrap().is_empty());
    let get = heap.get_attribute(Value::Object(lookup), "get").unwrap();
    assert_eq!(
        heap.call(
            get.get().unwrap().object().unwrap(),
            CallArgs {
                arguments: vec![Argument::Positional(Value::from("Missing"))]
            }
        )
        .unwrap()
        .get()
        .unwrap(),
        Value::None
    );
    heap.dict_set(lookup, Value::from("Known"), Value::from(42))
        .unwrap();
    assert_eq!(
        heap.dictionary_subscript(lookup, Value::from("Known"))
            .unwrap(),
        Value::from(42)
    );
    assert_eq!(
        heap.annotation_load(context, "Known").unwrap(),
        Value::from(42)
    );
    let dictionary = heap
        .get_attribute(Value::Object(lookup), "__dict__")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    heap.dict_set(dictionary, Value::from("sentinel"), Value::from(9))
        .unwrap();
    assert_eq!(
        heap.get_attribute(Value::Object(lookup), "sentinel")
            .unwrap()
            .get()
            .unwrap(),
        Value::from(9)
    );
    assert_eq!(
        heap.dict_get(lookup, &Value::from("sentinel")).unwrap(),
        None
    );
    let _guard = heap.root(Value::Object(dictionary)).unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.kind(a.object().unwrap()).unwrap(),
        ObjectKind::AnnotationSymbol
    );
}
#[test]
fn context_dictionary_cycles_are_collectable_and_native_class_cache_does_not_capture_them() {
    let heap = Heap::new();
    let (context, lookup) = context(&heap);
    let symbol = heap.annotation_load(context, "Missing").unwrap();
    let handle = symbol.object().unwrap();
    let root = heap.root(symbol).unwrap();
    heap.collect().unwrap();
    assert!(heap.kind(context).is_ok());
    assert!(heap.kind(lookup).is_ok());
    drop(root);
    heap.collect().unwrap();
    for value in [context, lookup, handle] {
        assert!(matches!(
            heap.kind(value),
            Err(RuntimeError::StaleHandle(_))
        ));
    }
    assert_eq!(
        heap.type_metadata(heap.annotation_dictionary_type().unwrap())
            .unwrap()
            .name,
        "_StringifierDict"
    );
}
#[test]
fn conditional_intrinsic_only_shortcuts_actual_stringifier() {
    let mut heap = Heap::new();
    let (context, _) = context(&heap);
    let symbol = heap
        .annotation_load(context, "__conditional_annotations__")
        .unwrap();
    assert_eq!(
        heap.annotation_symbol_membership(&symbol).unwrap(),
        Some(true)
    );
    let set = Value::Object(heap.set_from_values(vec![Value::from(1)]).unwrap());
    assert_eq!(heap.annotation_symbol_membership(&set).unwrap(), None);
    let calling = heap.call_value(symbol, CallArgs::default()).unwrap();
    assert_eq!(
        representation_value(&heap, &calling.get().unwrap()).unwrap(),
        "__conditional_annotations__()"
    );
}

#[test]
fn compound_stringifier_preserves_grouping_keywords_and_tuple_commas() {
    let mut heap = Heap::new();
    let (context, _) = context(&heap);
    let _context = heap.root(Value::Object(context)).unwrap();
    let a = heap.annotation_load(context, "A").unwrap();
    let b = heap.annotation_load(context, "B").unwrap();
    let c = heap.annotation_load(context, "C").unwrap();
    let bc = binary_operation(&heap, b.clone(), c, BinaryOperator::BitOr).unwrap();
    let union = binary_operation(&heap, a.clone(), bc, BinaryOperator::BitOr).unwrap();
    assert_eq!(representation_value(&heap, &union).unwrap(), "A | (B | C)");

    let tuple = Value::Object(heap.tuple(vec![b]).unwrap());
    let subscript = get_item(&heap, a, tuple).unwrap();
    let callee = heap.get_attribute(subscript, "method").unwrap();
    let mut arguments = CallArgs::default();
    arguments.keyword("value", union);
    let call = heap.call_value(callee.get().unwrap(), arguments).unwrap();
    heap.collect().unwrap();
    assert_eq!(
        representation_value(&heap, &call.get().unwrap()).unwrap(),
        "A[B,].method(value=A | (B | C))"
    );
}

#[test]
fn compound_forward_ref_keeps_captured_value_and_late_binds_missing_name() {
    let mut heap = Heap::new();
    let (context, _) = context_with_mode(&heap, AnnotationMode::ForwardRef);
    let context_root = heap.root(Value::Object(context)).unwrap();
    let missing = heap.annotation_load(context, "Missing").unwrap();
    let int = Value::Object(heap.builtin_type(BuiltinType::Int).unwrap());
    let reference = binary_operation(&heap, missing, int.clone(), BinaryOperator::BitOr).unwrap();
    let reference_root = heap.root(reference.clone()).unwrap();
    let handle = reference.object().unwrap();
    heap.finalize_annotation_context(context, None).unwrap();
    drop(context_root);
    heap.collect().unwrap();
    assert_eq!(heap.kind(context), Err(RuntimeError::StaleHandle(context)));
    assert_eq!(heap.kind(handle).unwrap(), ObjectKind::ForwardRef);
    assert_eq!(
        heap.get_attribute(reference.clone(), "__forward_arg__")
            .unwrap()
            .get()
            .unwrap(),
        Value::from("Missing | __annotationlib_name_1__")
    );
    let options = ForwardRefEvaluation {
        format: Value::Object(heap.annotation_format(4).unwrap()),
        ..Default::default()
    };
    assert_eq!(
        heap.forward_ref_evaluate(handle, options).unwrap(),
        Value::from("Missing | int")
    );

    let names = heap.dict().unwrap();
    let _names = heap.root(Value::Object(names)).unwrap();
    let bytes = Value::Object(heap.builtin_type(BuiltinType::Bytes).unwrap());
    heap.dict_set(names, Value::from("Missing"), bytes.clone())
        .unwrap();
    let options = ForwardRefEvaluation {
        globals: Some(names),
        ..Default::default()
    };
    let result = heap.forward_ref_evaluate(handle, options).unwrap();
    assert_eq!(representation_value(&heap, &result).unwrap(), "bytes | int");
    assert_eq!(reference_root.get().unwrap(), reference);
}
