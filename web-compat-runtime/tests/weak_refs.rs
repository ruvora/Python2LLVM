use pyrustc_web_compat_runtime::*;
fn class(heap: &Heap) -> ObjectHandle {
    heap.type_object(TypeMetadata {
        name: "Target".into(),
        module: "test".into(),
        bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
    })
    .unwrap()
}
fn object(heap: &Heap, class: ObjectHandle) -> RootGuard {
    heap.root(Value::Object(heap.instance(class).unwrap()))
        .unwrap()
}

#[test]
fn canonical_weak_reference_does_not_retain_target_or_retarget_a_reused_slot() {
    let mut heap = Heap::new();
    let class = class(&heap);
    let _class = heap.root(Value::Object(class)).unwrap();
    let target = object(&heap, class);
    let handle = target.get().unwrap().object().unwrap();
    let reference = heap.weak_reference(handle).unwrap();
    let reference2 = heap.weak_reference(handle).unwrap();
    assert_eq!(reference.get().unwrap(), reference2.get().unwrap());
    let r = reference.get().unwrap().object().unwrap();
    assert_eq!(
        heap.call(r, CallArgs::default()).unwrap().get().unwrap(),
        target.get().unwrap()
    );
    let snapshot = heap.weak_reference_info(r).unwrap();
    assert_eq!(snapshot.target, handle);
    drop(target);
    heap.collect().unwrap();
    assert_eq!(
        heap.weak_reference_target(r).unwrap().get().unwrap(),
        Value::None
    );
    let replacement = object(&heap, class);
    assert_ne!(replacement.get().unwrap(), Value::Object(handle));
    assert_eq!(
        heap.weak_reference_target(r).unwrap().get().unwrap(),
        Value::None
    );
    assert_eq!(
        heap.type_of(&reference.get().unwrap()).unwrap(),
        heap.builtin_type(BuiltinType::ReferenceType).unwrap()
    );
    assert_eq!(
        heap.get_attribute(reference.get().unwrap(), "__callback__")
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
}

#[test]
fn cached_hash_survives_death_and_first_hash_of_dead_target_fails() {
    let heap = Heap::new();
    let class = class(&heap);
    let _class = heap.root(Value::Object(class)).unwrap();
    let target = object(&heap, class);
    let reference = heap
        .weak_reference(target.get().unwrap().object().unwrap())
        .unwrap();
    let r = reference.get().unwrap().object().unwrap();
    let hash = heap.weak_reference_hash(r).unwrap();
    let set = heap
        .set_from_values(vec![reference.get().unwrap()])
        .unwrap();
    let _set = heap.root(Value::Object(set)).unwrap();
    drop(target);
    heap.collect().unwrap();
    assert_eq!(heap.weak_reference_hash(r).unwrap(), hash);
    let target = object(&heap, class);
    let reference = heap
        .weak_reference(target.get().unwrap().object().unwrap())
        .unwrap();
    let r = reference.get().unwrap().object().unwrap();
    drop(target);
    heap.collect().unwrap();
    assert!(
        matches!(heap.weak_reference_hash(r),Err(RuntimeError::TypeError(message))if message=="weak object has gone away")
    );
}

fn equal_collect(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    heap.collect()?;
    Ok(Value::Bool(true))
}
#[test]
fn live_equality_calls_target_with_gc_roots_and_dead_equality_uses_reference_identity() {
    let heap = Heap::new();
    let class = class(&heap);
    let _class = heap.root(Value::Object(class)).unwrap();
    let eq = heap
        .function(NativeFunction {
            code: equal_collect,
            environment: None,
            metadata: FunctionMetadata {
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.set_attr(class, "__eq__", Value::Object(eq)).unwrap();
    let left = object(&heap, class);
    let right = object(&heap, class);
    let a = heap
        .weak_reference(left.get().unwrap().object().unwrap())
        .unwrap();
    let b = heap
        .weak_reference(right.get().unwrap().object().unwrap())
        .unwrap();
    assert_eq!(
        compare_values(&heap, a.get().unwrap(), b.get().unwrap(), Comparison::Equal).unwrap(),
        Value::Bool(true)
    );
    assert!(matches!(
        heap.weak_reference_hash(a.get().unwrap().object().unwrap()),
        Err(RuntimeError::Unsupported(_))
    ));
    drop(left);
    drop(right);
    heap.collect().unwrap();
    assert_eq!(
        compare_values(&heap, a.get().unwrap(), b.get().unwrap(), Comparison::Equal).unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        compare_values(&heap, a.get().unwrap(), a.get().unwrap(), Comparison::Equal).unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn native_reference_constructor_call_and_readonly_callback_are_real_protocols() {
    let mut heap = Heap::new();
    let class = class(&heap);
    let _class = heap.root(Value::Object(class)).unwrap();
    let target = object(&heap, class);
    let typ = heap.builtin_type(BuiltinType::ReferenceType).unwrap();
    let mut call = CallArgs::default();
    call.positional(target.get().unwrap());
    let reference = heap.call(typ, call).unwrap();
    let r = reference.get().unwrap().object().unwrap();
    let mut args = CallArgs::default();
    args.positional(Value::None);
    assert!(
        matches!(heap.call(r,args),Err(RuntimeError::TypeError(message))if message=="weakref expected 0 arguments, got 1")
    );
    let error = heap
        .set_attribute(reference.get().unwrap(), "__callback__", Value::None)
        .unwrap_err();
    assert!(
        heap.error_matches(&error, BuiltinType::AttributeError)
            .unwrap()
    );
    if let RuntimeError::Raised(error) = error {
        heap.clear_exception(error).unwrap();
    }
    let list = heap.list(vec![]).unwrap();
    let _list = heap.root(Value::Object(list)).unwrap();
    assert!(
        matches!(heap.weak_reference(list),Err(RuntimeError::TypeError(message))if message=="cannot create weak reference to 'list' object")
    );
    let foreign = Heap::new();
    let other = foreign.module("other").unwrap();
    assert!(matches!(
        heap.weak_reference(other),
        Err(RuntimeError::ForeignHeap { .. })
    ));
}
