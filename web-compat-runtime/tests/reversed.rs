use pyrustc_web_compat_runtime::*;

fn reverse(heap: &mut Heap, value: Value) -> RootGuard {
    let callable = heap.lookup_builtin("reversed").unwrap().unwrap();
    heap.call_value(
        callable.get().unwrap(),
        CallArgs {
            arguments: vec![Argument::Positional(value)],
        },
    )
    .unwrap()
}
fn hint(heap: &mut Heap, value: Value) -> Value {
    let method = heap.get_attribute(value, "__length_hint__").unwrap();
    heap.call_value(method.get().unwrap(), CallArgs::default())
        .unwrap()
        .get()
        .unwrap()
}
fn method(
    heap: &Heap,
    code: NativeCode,
    environment: Option<ObjectHandle>,
    parameters: &[&str],
) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment,
        metadata: FunctionMetadata {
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
    .unwrap()
}
fn sequence(
    heap: &Heap,
    getitem: NativeCode,
    len: NativeCode,
    env: Option<ObjectHandle>,
) -> ObjectHandle {
    let class = heap
        .type_object(TypeMetadata {
            name: "Sequence".into(),
            module: "fixture".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
        })
        .unwrap();
    heap.set_attr(
        class,
        "__getitem__",
        Value::Object(method(heap, getitem, env, &["self", "index"])),
    )
    .unwrap();
    heap.set_attr(
        class,
        "__len__",
        Value::Object(method(heap, len, env, &["self"])),
    )
    .unwrap();
    heap.instance(class).unwrap()
}
fn forbidden(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    panic!("inherited list reverse must use its physical payload")
}
fn arbitrary(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(42))
}
fn len(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(3))
}
fn reenter_item(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let cells = heap.tuple_items(env.unwrap())?;
    let iterator = heap.cell_get(cells[0].object().unwrap())?.unwrap();
    let flag = cells[1].object().unwrap();
    if heap.cell_get(flag)? == Some(Value::Bool(false)) {
        heap.cell_set(flag, Some(Value::Bool(true)))?;
        assert_eq!(next_value(heap, &iterator)?.get()?, Value::from(2));
        heap.collect()?;
    }
    Ok(call.get("index").unwrap().clone())
}
fn fail(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Err(heap.raise(env.unwrap())?)
}

#[test]
fn actual_list_reverse_uses_live_physical_subtype_storage_and_ignores_other_overrides() {
    let mut heap = Heap::new();
    let base = heap.builtin_type(BuiltinType::List).unwrap();
    let ns = heap.dict().unwrap();
    heap.dict_set(
        ns,
        Value::from("__len__"),
        Value::Object(method(&heap, forbidden, None, &["self"])),
    )
    .unwrap();
    heap.dict_set(
        ns,
        Value::from("__getitem__"),
        Value::Object(method(&heap, forbidden, None, &["self", "index"])),
    )
    .unwrap();
    let class = heap
        .type_new(
            "ListChild".into(),
            "fixture".into(),
            vec![base],
            ns,
            None,
            vec![],
        )
        .unwrap();
    let source = heap
        .list_subtype(
            class.get().unwrap().object().unwrap(),
            vec![Value::from(1), Value::from(2), Value::from(3)],
        )
        .unwrap();
    let iterator = reverse(&mut heap, Value::Object(source));
    assert_eq!(
        heap.type_metadata(heap.type_of(&iterator.get().unwrap()).unwrap())
            .unwrap()
            .name,
        "list_reverseiterator"
    );
    heap.list_append(source, Value::from(4)).unwrap();
    assert_eq!(hint(&mut heap, iterator.get().unwrap()), Value::from(3));
    assert_eq!(
        next_value(&heap, &iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::from(3)
    );
    heap.list_set(source, 1, Value::from(99)).unwrap();
    assert_eq!(
        next_value(&heap, &iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::from(99)
    );
    heap.list_replace(source, vec![]).unwrap();
    assert_eq!(hint(&mut heap, iterator.get().unwrap()), Value::from(0));
    assert!(
        iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .is_none()
    );
    heap.list_append(source, Value::from(5)).unwrap();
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
}

#[test]
fn explicit_reverse_method_can_return_any_value_and_none_explicitly_disables_reverse() {
    let mut heap = Heap::new();
    let class = heap
        .type_object(TypeMetadata {
            name: "Custom".into(),
            module: "fixture".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
        })
        .unwrap();
    heap.set_attr(
        class,
        "__reversed__",
        Value::Object(method(&heap, arbitrary, None, &["self"])),
    )
    .unwrap();
    let source = heap.instance(class).unwrap();
    let _source = heap.root(Value::Object(source)).unwrap();
    assert_eq!(
        reverse(&mut heap, Value::Object(source)).get().unwrap(),
        Value::from(42)
    );
    heap.set_attr(class, "__reversed__", Value::None).unwrap();
    let callable = heap.lookup_builtin("reversed").unwrap().unwrap();
    assert!(
        matches!(heap.call_value(callable.get().unwrap(),CallArgs{arguments:vec![Argument::Positional(Value::Object(source))]}),Err(RuntimeError::TypeError(message)) if message=="'Custom' object is not reversible")
    );
}

#[test]
fn generic_reverse_reentry_uses_the_captured_cursor_and_keeps_callback_roots() {
    let mut heap = Heap::new();
    let iterator_cell = heap.cell(None).unwrap();
    let flag = heap.cell(Some(Value::Bool(false))).unwrap();
    let environment = heap
        .tuple(vec![Value::Object(iterator_cell), Value::Object(flag)])
        .unwrap();
    let source = sequence(&heap, reenter_item, len, Some(environment));
    let iterator = reverse(&mut heap, Value::Object(source));
    heap.cell_set(iterator_cell, Some(iterator.get().unwrap()))
        .unwrap();
    assert_eq!(
        next_value(&heap, &iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::from(2)
    );
    assert_eq!(hint(&mut heap, iterator.get().unwrap()), Value::from(2));
    assert_eq!(
        next_value(&heap, &iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::from(1)
    );
    assert_eq!(
        next_value(&heap, &iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::from(0)
    );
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
}

#[test]
fn generic_reverse_preserves_failure_identity_but_releases_source_and_stays_exhausted() {
    let mut heap = Heap::new();
    let error = heap
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("actual")], None)
        .unwrap();
    let source = sequence(&heap, fail, len, Some(error));
    let iterator = reverse(&mut heap, Value::Object(source));
    assert!(
        matches!(next_value(&heap,&iterator.get().unwrap()),Err(RuntimeError::Raised(actual)) if actual==error)
    );
    heap.clear_exception(error).unwrap();
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(source),
        Err(RuntimeError::StaleHandle { .. })
    ));
    assert!(
        iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .is_none()
    );
}
