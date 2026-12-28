use pyrustc_web_compat_runtime::*;
fn root(heap: &Heap, h: ObjectHandle) -> RootGuard {
    heap.root(Value::Object(h)).unwrap()
}
fn h(root: &RootGuard) -> ObjectHandle {
    root.get().unwrap().object().unwrap()
}
fn class(heap: &Heap, name: &str) -> ObjectHandle {
    heap.type_object(TypeMetadata {
        name: name.into(),
        module: "starmap_fixture".into(),
        bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
    })
    .unwrap()
}
fn function(
    heap: &Heap,
    code: NativeCode,
    env: Option<ObjectHandle>,
    names: &[&str],
) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment: env,
        metadata: FunctionMetadata {
            signature: Signature {
                parameters: names
                    .iter()
                    .map(|n| Parameter::required(n, ParameterKind::PositionalOnly))
                    .collect(),
                ..Default::default()
            },
            ..Default::default()
        },
    })
    .unwrap()
}
fn identity(_: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(call.get("value").unwrap().clone())
}
fn self_iter(_: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(call.get("self").unwrap().clone())
}
fn source_next(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let this = call.get("self").unwrap().object().unwrap();
    let position = heap.get_attr(this, "position")?.unwrap_or(Value::from(0));
    if position == Value::from(0) {
        heap.set_attr(this, "position", Value::from(1))?;
        return Ok(Value::Object(heap.tuple(vec![Value::from(5)])?));
    }
    if position == Value::from(1) {
        heap.set_attr(this, "position", Value::from(2))?;
        return Err(heap.raise(env.unwrap())?);
    }
    if position == Value::from(2) {
        heap.set_attr(this, "position", Value::from(3))?;
        return Ok(Value::Object(heap.tuple(vec![Value::from(7)])?));
    }
    Err(heap.raise(env.unwrap())?)
}
#[test]
fn starmap_preserves_source_stop_identity_and_can_resume_after_a_stop() {
    let heap = Heap::new();
    let error = heap
        .builtin_exception(
            BuiltinType::StopIteration,
            vec![Value::from("source-stop")],
            None,
        )
        .unwrap();
    let _error = root(&heap, error);
    let source = class(&heap, "Source");
    let _source = root(&heap, source);
    heap.set_attr(
        source,
        "__iter__",
        Value::Object(function(&heap, self_iter, None, &["self"])),
    )
    .unwrap();
    heap.set_attr(
        source,
        "__next__",
        Value::Object(function(&heap, source_next, Some(error), &["self"])),
    )
    .unwrap();
    let source = heap.instance(source).unwrap();
    let f = function(&heap, identity, None, &["value"]);
    let mapped = heap
        .itertools_starmap(Value::Object(f), Value::Object(source))
        .unwrap();
    let _mapped = root(&heap, mapped);
    assert_eq!(
        heap.type_of(&Value::Object(mapped)).unwrap(),
        heap.builtin_type(BuiltinType::ItertoolsStarmap).unwrap()
    );
    assert_eq!(
        heap.itertools_next(mapped).unwrap().get().unwrap(),
        Value::from(5)
    );
    assert_eq!(
        heap.itertools_next(mapped).err().unwrap(),
        RuntimeError::Raised(error)
    );
    heap.clear_exception(error).unwrap();
    assert_eq!(
        heap.itertools_next(mapped).unwrap().get().unwrap(),
        Value::from(7)
    );
}
fn reenter(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = call.get("value").unwrap().clone();
    if value == Value::from(1) {
        let owner = heap
            .dict_get(env.unwrap(), &Value::from("owner"))?
            .unwrap()
            .object()
            .unwrap();
        let next = heap.itertools_next(owner)?.get()?;
        return binary_operation(heap, next, Value::from(10), BinaryOperator::Add);
    }
    Ok(value)
}
#[test]
fn callback_reentry_consumes_the_same_source_once_without_borrowing_iterator_state() {
    let heap = Heap::new();
    let env = heap.dict().unwrap();
    let _env = root(&heap, env);
    let f = function(&heap, reenter, Some(env), &["value"]);
    let mut values = Vec::new();
    for n in [1, 2, 3] {
        values.push(Value::Object(heap.tuple(vec![Value::from(n)]).unwrap()));
    }
    let source = heap.list(values).unwrap();
    let owner = heap
        .itertools_starmap(Value::Object(f), Value::Object(source))
        .unwrap();
    let owner = root(&heap, owner);
    heap.dict_set(env, Value::from("owner"), owner.get().unwrap())
        .unwrap();
    assert_eq!(
        heap.itertools_next(h(&owner)).unwrap().get().unwrap(),
        Value::from(12)
    );
    assert_eq!(
        heap.itertools_next(h(&owner)).unwrap().get().unwrap(),
        Value::from(3)
    );
    let target = h(&owner);
    drop(owner);
    drop(_env);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(target),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(heap.kind(f), Err(RuntimeError::StaleHandle(_))));
}
#[test]
fn argument_conversion_failure_consumes_one_item_and_noncallable_validation_is_lazy() {
    let heap = Heap::new();
    let f = function(&heap, identity, None, &["value"]);
    let tuple = heap.tuple(vec![Value::from(42)]).unwrap();
    let source = heap
        .list(vec![Value::from(123), Value::Object(tuple)])
        .unwrap();
    let mapped = heap
        .itertools_starmap(Value::Object(f), Value::Object(source))
        .unwrap();
    let _mapped = root(&heap, mapped);
    assert!(matches!(
        heap.itertools_next(mapped),
        Err(RuntimeError::TypeError(_))
    ));
    assert_eq!(
        heap.itertools_next(mapped).unwrap().get().unwrap(),
        Value::from(42)
    );
    let source = heap
        .list(vec![Value::Object(heap.tuple(vec![]).unwrap())])
        .unwrap();
    let mapped = heap
        .itertools_starmap(Value::from(123), Value::Object(source))
        .unwrap();
    let _mapped = root(&heap, mapped);
    assert!(
        matches!(heap.itertools_next(mapped),Err(RuntimeError::TypeError(message)) if message=="'int' object is not callable")
    );
}
fn argument_iter(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let this = call.get("self").unwrap().object().unwrap();
    let item = heap.get_attr(this, "item")?.unwrap();
    let tuple = heap.tuple(vec![item])?;
    get_iterator(heap, Value::Object(tuple))?.get()
}
fn gc_source_next(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let this = call.get("self").unwrap().object().unwrap();
    if heap.get_attr(this, "done")?.is_some() {
        return Err(heap.raise(heap.builtin_exception(
            BuiltinType::StopIteration,
            vec![],
            None,
        )?)?);
    }
    heap.set_attr(this, "done", Value::Bool(true))?;
    let env = heap.tuple_items(env.unwrap())?;
    let audit = env[0].object().unwrap();
    let argument = heap.instance(env[1].object().unwrap())?;
    let item = heap.instance(env[2].object().unwrap())?;
    heap.set_attr(argument, "item", Value::Object(item))?;
    heap.dict_set(
        audit,
        Value::from("argument"),
        heap.weak_reference(argument)?.get()?,
    )?;
    heap.dict_set(
        audit,
        Value::from("item"),
        heap.weak_reference(item)?.get()?,
    )?;
    Ok(Value::Object(argument))
}
fn gc_function(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    heap.collect()?;
    let audit = env.unwrap();
    let weak_arg = heap
        .dict_get(audit, &Value::from("argument"))?
        .unwrap()
        .object()
        .unwrap();
    let weak_item = heap
        .dict_get(audit, &Value::from("item"))?
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(
        heap.weak_reference_target(weak_arg)?.get()?,
        Value::None,
        "converted non-tuple container must be released before calling the user function"
    );
    assert_eq!(
        heap.weak_reference_target(weak_item)?.get()?,
        call.get("value").unwrap().clone()
    );
    Ok(call.get("value").unwrap().clone())
}
#[test]
fn converted_argument_container_dies_before_callback_while_argument_and_result_remain_rooted() {
    let heap = Heap::new();
    let audit = heap.dict().unwrap();
    let _audit = root(&heap, audit);
    let argument = class(&heap, "Argument");
    let _argument = root(&heap, argument);
    let item = class(&heap, "Item");
    let _item = root(&heap, item);
    heap.set_attr(
        argument,
        "__iter__",
        Value::Object(function(&heap, argument_iter, None, &["self"])),
    )
    .unwrap();
    let env = heap
        .tuple(vec![
            Value::Object(audit),
            Value::Object(argument),
            Value::Object(item),
        ])
        .unwrap();
    let _env = root(&heap, env);
    let source = class(&heap, "GCSource");
    let _source = root(&heap, source);
    heap.set_attr(
        source,
        "__iter__",
        Value::Object(function(&heap, self_iter, None, &["self"])),
    )
    .unwrap();
    heap.set_attr(
        source,
        "__next__",
        Value::Object(function(&heap, gc_source_next, Some(env), &["self"])),
    )
    .unwrap();
    let source = heap.instance(source).unwrap();
    let f = function(&heap, gc_function, Some(audit), &["value"]);
    let owner = heap
        .itertools_starmap(Value::Object(f), Value::Object(source))
        .unwrap();
    let _owner = root(&heap, owner);
    let result = heap.itertools_next(owner).unwrap();
    let returned = h(&result);
    heap.collect().unwrap();
    assert_eq!(heap.kind(returned).unwrap(), ObjectKind::Instance);
    drop(result);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(returned),
        Err(RuntimeError::StaleHandle(_))
    ));
}
