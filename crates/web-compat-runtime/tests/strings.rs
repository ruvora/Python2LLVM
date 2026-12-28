use pyrustc_web_compat_runtime::*;

#[test]
fn unicode_join_preserves_scalars_and_rejects_non_string_items() {
    let heap = Heap::new();
    let values = heap
        .tuple(vec![Value::from("한"), Value::from("🙂")])
        .unwrap();
    assert_eq!(
        unicode_join(&heap, "|", Value::Object(values)).unwrap(),
        "한|🙂"
    );
    assert_eq!(
        unicode_join(&heap, "-", Value::from("한🙂")).unwrap(),
        "한-🙂"
    );
    let values = heap.list(vec![Value::from("a"), Value::from(7)]).unwrap();
    assert!(
        matches!(unicode_join(&heap,"",Value::Object(values)),Err(RuntimeError::TypeError(message)) if message=="sequence item 1: expected str instance, int found")
    );
}

fn iterator_self(_: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(call.get("self").unwrap().clone())
}
fn next_and_collect(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let environment = environment.unwrap();
    if let Some(value) = heap.get_attr(environment, "value")? {
        heap.remove_attr(environment, "value")?;
        return Ok(value);
    }
    heap.collect()?;
    let stopped = heap.builtin_exception(BuiltinType::StopIteration, vec![], None)?;
    Err(heap.raise(stopped)?)
}
#[test]
fn iterable_items_remain_alive_until_post_iteration_type_validation() {
    let heap = Heap::new();
    let bad_class = heap
        .type_object(TypeMetadata {
            name: "BadItem".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let bad = heap.instance(bad_class).unwrap();
    let environment = heap.module("join_state").unwrap();
    heap.set_attr(environment, "value", Value::Object(bad))
        .unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "Iterator".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    for (name, code) in [
        ("__iter__", iterator_self as NativeCode),
        ("__next__", next_and_collect as NativeCode),
    ] {
        let function = heap
            .function(NativeFunction {
                code,
                environment: Some(environment),
                metadata: FunctionMetadata {
                    signature: Signature {
                        parameters: vec![Parameter::required(
                            "self",
                            ParameterKind::PositionalOnly,
                        )],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })
            .unwrap();
        heap.set_attr(class, name, Value::Object(function)).unwrap();
    }
    let iterable = heap.instance(class).unwrap();
    assert!(
        matches!(unicode_join(&heap,"",Value::Object(iterable)),Err(RuntimeError::TypeError(message)) if message=="sequence item 0: expected str instance, BadItem found")
    );
    heap.collect().unwrap();
    assert!(matches!(heap.kind(bad), Err(RuntimeError::StaleHandle(_))));
}
