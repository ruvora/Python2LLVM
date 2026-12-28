use pyrustc_web_compat_runtime::*;

#[test]
fn self_assignment_and_deletion_preserve_identity_cycles_and_gc_edges() {
    let heap = Heap::new();
    let list = heap.list(vec![]).unwrap();
    let root = heap.root(Value::Object(list)).unwrap();
    heap.list_append(list, Value::Object(list)).unwrap();
    heap.list_append(list, Value::from(3)).unwrap();
    set_slice(
        &heap,
        root.get().unwrap(),
        None,
        None,
        Some(Value::from(-1)),
        root.get().unwrap(),
    )
    .unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.list_items(list).unwrap(),
        vec![Value::from(3), Value::Object(list)]
    );
    delete_slice(&heap, root.get().unwrap(), None, None, Some(Value::from(2))).unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.list_items(list).unwrap(), vec![Value::Object(list)]);
    assert!(matches!(
        set_slice(
            &heap,
            root.get().unwrap(),
            None,
            None,
            Some(Value::from(2)),
            Value::Object(heap.tuple(vec![]).unwrap())
        ),
        Err(RuntimeError::ValueError(_))
    ));
    assert_eq!(heap.list_items(list).unwrap(), vec![Value::Object(list)]);
}
