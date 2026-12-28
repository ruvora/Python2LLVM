use pyrustc_web_compat_runtime::*;

fn method(heap: &Heap, code: NativeCode, environment: Option<ObjectHandle>) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment,
        metadata: FunctionMetadata {
            signature: Signature {
                parameters: vec![Parameter::required("self", ParameterKind::PositionalOnly)],
                ..Default::default()
            },
            ..Default::default()
        },
    })
    .unwrap()
}
fn hint(heap: &mut Heap, value: Value) -> RuntimeResult<Value> {
    let method = heap.get_attribute(value, "__length_hint__")?;
    heap.call_value(method.get()?, CallArgs::default())?.get()
}
fn custom_sequence(
    heap: &Heap,
    len: Option<NativeCode>,
    environment: Option<ObjectHandle>,
) -> ObjectHandle {
    let class = heap
        .type_object(TypeMetadata {
            name: "Sequence".into(),
            module: "fixture".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
        })
        .unwrap();
    let getitem = heap
        .function(NativeFunction {
            code: sequence_item,
            environment: None,
            metadata: FunctionMetadata {
                signature: Signature {
                    parameters: vec![
                        Parameter::required("self", ParameterKind::PositionalOnly),
                        Parameter::required("index", ParameterKind::PositionalOnly),
                    ],
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.set_attr(class, "__getitem__", Value::Object(getitem))
        .unwrap();
    if let Some(len) = len {
        heap.set_attr(
            class,
            "__len__",
            Value::Object(method(heap, len, environment)),
        )
        .unwrap();
    }
    heap.instance(class).unwrap()
}
fn sequence_item(_: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(call.get("index").unwrap().clone())
}
fn reenter_len(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let iterator = heap.cell_get(environment.unwrap())?.unwrap();
    assert_eq!(next_value(heap, &iterator)?.get()?, Value::from(0));
    heap.collect()?;
    Ok(Value::from(3))
}
fn bad_len(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Err(RuntimeError::TypeError("no length".into()))
}
fn failed_len(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Err(heap.raise(environment.unwrap())?)
}

#[test]
fn primitive_iterator_classes_are_canonical_and_survive_exhaustion_with_real_descriptors() {
    let mut heap = Heap::new();
    let values = [
        (Value::from(vec![1_u8]), "bytes_iterator"),
        (Value::Object(heap.list(vec![]).unwrap()), "list_iterator"),
        (Value::Object(heap.tuple(vec![]).unwrap()), "tuple_iterator"),
        (Value::from("abc"), "str_ascii_iterator"),
        (Value::from("é😀"), "str_iterator"),
    ];
    let _roots = values
        .iter()
        .map(|(value, _)| heap.root(value.clone()).unwrap())
        .collect::<Vec<_>>();
    for (source, name) in values {
        let iterator = get_iterator(&heap, source).unwrap();
        let class = heap.type_of(&iterator.get().unwrap()).unwrap();
        assert_eq!(heap.type_metadata(class).unwrap().name, name);
        assert_eq!(heap.type_metadata(class).unwrap().module, "builtins");
        assert_eq!(
            get_iterator(&heap, iterator.get().unwrap())
                .unwrap()
                .get()
                .unwrap(),
            iterator.get().unwrap()
        );
        for method in ["__iter__", "__next__"] {
            assert_eq!(
                heap.kind(
                    heap.get_attr(class, method)
                        .unwrap()
                        .unwrap()
                        .object()
                        .unwrap()
                )
                .unwrap(),
                ObjectKind::WrapperDescriptor
            );
        }
        assert_eq!(
            heap.kind(
                heap.get_attr(class, "__length_hint__")
                    .unwrap()
                    .unwrap()
                    .object()
                    .unwrap()
            )
            .unwrap(),
            ObjectKind::MethodDescriptor
        );
        while iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .is_some()
        {}
        assert_eq!(heap.type_of(&iterator.get().unwrap()).unwrap(), class);
        assert_eq!(
            hint(&mut heap, iterator.get().unwrap()).unwrap(),
            Value::from(0)
        );
        assert!(matches!(
            heap.call(class, CallArgs::default()),
            Err(RuntimeError::TypeError(_))
        ));
        assert!(matches!(
            heap.instance(class),
            Err(RuntimeError::TypeError(_))
        ));
        let namespace = heap.dict().unwrap();
        assert!(matches!(
            heap.type_new(
                "Invalid".into(),
                "fixture".into(),
                vec![class],
                namespace,
                None,
                vec![]
            ),
            Err(RuntimeError::TypeError(_))
        ));
        heap.collect().unwrap();
        assert_eq!(heap.type_of(&iterator.get().unwrap()).unwrap(), class);
    }
}

#[test]
fn list_hints_observe_live_mutation_and_exhaustion_releases_its_payload() {
    let mut heap = Heap::new();
    let source = heap.list(vec![Value::from(1)]).unwrap();
    let iterator = get_iterator(&heap, Value::Object(source)).unwrap();
    assert_eq!(
        hint(&mut heap, iterator.get().unwrap()).unwrap(),
        Value::from(1)
    );
    assert_eq!(
        next_value(&heap, &iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::from(1)
    );
    heap.list_append(source, Value::from(2)).unwrap();
    assert_eq!(
        hint(&mut heap, iterator.get().unwrap()).unwrap(),
        Value::from(1)
    );
    next_value(&heap, &iterator.get().unwrap()).unwrap();
    assert!(
        iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .is_none()
    );
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(source),
        Err(RuntimeError::StaleHandle { .. })
    ));
    assert_eq!(
        hint(&mut heap, iterator.get().unwrap()).unwrap(),
        Value::from(0)
    );
}

#[test]
fn sequence_hint_reentry_reads_live_cursor_and_releases_borrows_before_callbacks() {
    let mut heap = Heap::new();
    let cell = heap.cell(None).unwrap();
    let source = custom_sequence(&heap, Some(reenter_len), Some(cell));
    let iterator = get_iterator(&heap, Value::Object(source)).unwrap();
    heap.cell_set(cell, Some(iterator.get().unwrap())).unwrap();
    assert_eq!(
        heap.type_metadata(heap.type_of(&iterator.get().unwrap()).unwrap())
            .unwrap()
            .name,
        "iterator"
    );
    assert_eq!(
        hint(&mut heap, iterator.get().unwrap()).unwrap(),
        Value::from(2)
    );
    assert_eq!(
        next_value(&heap, &iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::from(1)
    );
    drop(iterator);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(source),
        Err(RuntimeError::StaleHandle { .. })
    ));
}

#[test]
fn sequence_hint_missing_length_is_notimplemented_but_callback_exception_identity_survives() {
    let mut heap = Heap::new();
    let source = custom_sequence(&heap, None, None);
    let iterator = get_iterator(&heap, Value::Object(source)).unwrap();
    assert_eq!(
        hint(&mut heap, iterator.get().unwrap()).unwrap(),
        Value::NotImplemented
    );
    let source = custom_sequence(&heap, Some(bad_len), None);
    let iterator = get_iterator(&heap, Value::Object(source)).unwrap();
    assert!(
        matches!(hint(&mut heap,iterator.get().unwrap()),Err(RuntimeError::TypeError(message)) if message=="no length")
    );
    let exception = heap
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("actual")], None)
        .unwrap();
    let source = custom_sequence(&heap, Some(failed_len), Some(exception));
    let iterator = get_iterator(&heap, Value::Object(source)).unwrap();
    assert_eq!(
        hint(&mut heap, iterator.get().unwrap()),
        Err(RuntimeError::Raised(exception))
    );
    heap.clear_exception(exception).unwrap();
}
