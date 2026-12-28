use pyrustc_web_compat_runtime::*;
fn collecting_repr(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    heap.collect()?;
    Ok(Value::from("Sequence"))
}
fn sequence_getitem(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let object = call.varargs[0].object().unwrap();
    let Value::Int(index) = &call.varargs[1] else {
        panic!()
    };
    let index = index.to_string().parse::<usize>().unwrap();
    let values = heap.get_attr(object, "values")?.unwrap().object().unwrap();
    heap.tuple_items(values)?
        .get(index)
        .cloned()
        .ok_or_else(|| RuntimeError::IndexError("end".into()))
}
fn method(heap: &Heap, code: NativeCode) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment: None,
        metadata: FunctionMetadata {
            signature: Signature {
                varargs: Some("args".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })
    .unwrap()
}
fn leaf(h: &Heap, kind: BuiltinType, text: &str) -> ObjectHandle {
    h.builtin_exception(kind, vec![Value::from(text)], None)
        .unwrap()
}
fn call(h: &mut Heap, receiver: Value, name: &str, values: Vec<Value>) -> RuntimeResult<RootGuard> {
    let f = h.get_attribute(receiver, name)?;
    h.call(
        f.get()?.object().unwrap(),
        CallArgs {
            arguments: values.into_iter().map(Argument::Positional).collect(),
        },
    )
}
fn group(h: &Heap, kind: BuiltinType, name: &str, values: Vec<ObjectHandle>) -> ObjectHandle {
    let list = h
        .list(values.into_iter().map(Value::Object).collect())
        .unwrap();
    h.builtin_exception(kind, vec![Value::from(name), Value::Object(list)], None)
        .unwrap()
}
fn children(h: &Heap, group: ObjectHandle) -> Vec<Value> {
    h.tuple_items(h.exception_group_children(group).unwrap())
        .unwrap()
}
fn error(h: &Heap, kind: BuiltinType, e: RuntimeError) {
    assert!(h.error_matches(&e, kind).unwrap(), "{e:?}");
    if let RuntimeError::Raised(e) = e {
        h.clear_exception(e).unwrap();
    }
}
#[test]
fn actual_group_construction_downcasts_preserves_args_and_freezes_children() {
    let mut h = Heap::new();
    let a = leaf(&h, BuiltinType::ValueError, "a");
    let b = leaf(&h, BuiltinType::TypeError, "b");
    let list = h.list(vec![Value::Object(a)]).unwrap();
    let _list = h.root(Value::Object(list)).unwrap();
    let g = h
        .builtin_exception(
            BuiltinType::BaseExceptionGroup,
            vec![Value::from("m"), Value::Object(list)],
            None,
        )
        .unwrap();
    let _g = h.root(Value::Object(g)).unwrap();
    assert_eq!(
        h.type_of(&Value::Object(g)).unwrap(),
        h.builtin_type(BuiltinType::ExceptionGroup).unwrap()
    );
    assert!(h
        .exception_matches(g, h.builtin_type(BuiltinType::Exception).unwrap())
        .unwrap());
    assert_eq!(
        h.exception_info(g).unwrap().arguments[1],
        Value::Object(list)
    );
    h.list_append(list, Value::Object(b)).unwrap();
    assert_eq!(children(&h, g), vec![Value::Object(a)]);
    assert_eq!(
        string_value(&h, &Value::Object(g)).unwrap(),
        "m (1 sub-exception)"
    );
    assert_eq!(
        representation_value(&h, &Value::Object(g)).unwrap(),
        "ExceptionGroup('m', [ValueError('a')])"
    );
    let e = h
        .set_attribute(Value::Object(g), "message", Value::from("changed"))
        .err()
        .unwrap();
    error(&h, BuiltinType::AttributeError, e);
    let e = h
        .set_attribute(Value::Object(g), "exceptions", Value::None)
        .err()
        .unwrap();
    error(&h, BuiltinType::AttributeError, e);
    let base = leaf(&h, BuiltinType::GeneratorExit, "base");
    let _base = h.root(Value::Object(base)).unwrap();
    let bg = group(&h, BuiltinType::BaseExceptionGroup, "b", vec![a, base]);
    assert_eq!(
        h.type_of(&Value::Object(bg)).unwrap(),
        h.builtin_type(BuiltinType::BaseExceptionGroup).unwrap()
    );
    let bad = h.list(vec![Value::Object(base)]).unwrap();
    let e = h
        .builtin_exception(
            BuiltinType::ExceptionGroup,
            vec![Value::from("bad"), Value::Object(bad)],
            None,
        )
        .err()
        .unwrap();
    error(&h, BuiltinType::TypeError, e);
}
#[test]
fn immutable_group_payload_is_an_actual_gc_edge_independent_from_mutable_args() {
    let h = Heap::new();
    let a = leaf(&h, BuiltinType::ValueError, "a");
    let g = group(&h, BuiltinType::ExceptionGroup, "m", vec![a]);
    let root = h.root(Value::Object(g)).unwrap();
    h.set_exception_arguments(g, vec![]).unwrap();
    h.set_exception_arguments(a, vec![Value::Object(g)])
        .unwrap();
    h.collect().unwrap();
    assert_eq!(h.kind(a).unwrap(), ObjectKind::Exception);
    assert_eq!(children(&h, g), vec![Value::Object(a)]);
    drop(root);
    h.collect().unwrap();
    assert!(matches!(h.kind(g), Err(RuntimeError::StaleHandle(_))));
    assert!(matches!(h.kind(a), Err(RuntimeError::StaleHandle(_))));
    let other = leaf(&h, BuiltinType::ValueError, "other");
    assert!(!h.is_exception_group(other).unwrap());
}
#[test]
fn iterative_type_split_retains_tree_leaf_identity_and_exception_metadata() {
    let mut h = Heap::new();
    let a = leaf(&h, BuiltinType::ValueError, "a");
    let b = leaf(&h, BuiltinType::TypeError, "b");
    let c = leaf(&h, BuiltinType::ValueError, "c");
    let nested = group(&h, BuiltinType::ExceptionGroup, "nested", vec![b, c]);
    let g = group(&h, BuiltinType::ExceptionGroup, "root", vec![a, nested]);
    let _g = h.root(Value::Object(g)).unwrap();
    let cause = leaf(&h, BuiltinType::RuntimeError, "cause");
    let context = leaf(&h, BuiltinType::LookupError, "context");
    h.set_exception_links(g, Some(cause), Some(context), true)
        .unwrap();
    h.add_exception_note(g, "note").unwrap();
    let plain = group(&h, BuiltinType::ExceptionGroup, "plain", vec![a, b]);
    let _plain = h.root(Value::Object(plain)).unwrap();
    let (pm, _) = h
        .exception_group_split(
            plain,
            Value::Object(h.builtin_type(BuiltinType::ValueError).unwrap()),
        )
        .unwrap();
    assert!(!h.exception_info(plain).unwrap().suppress_context);
    assert!(
        h.exception_info(pm.unwrap().get().unwrap().object().unwrap())
            .unwrap()
            .suppress_context
    );
    let condition = Value::Object(h.builtin_type(BuiltinType::ValueError).unwrap());
    let (m, r) = h.exception_group_split(g, condition).unwrap();
    let m = m.unwrap();
    let r = r.unwrap();
    let mh = m.get().unwrap().object().unwrap();
    let rh = r.get().unwrap().object().unwrap();
    let mc = children(&h, mh);
    assert_eq!(mc[0], Value::Object(a));
    assert_eq!(
        children(&h, mc[1].object().unwrap()),
        vec![Value::Object(c)]
    );
    assert_eq!(
        children(&h, children(&h, rh)[0].object().unwrap()),
        vec![Value::Object(b)]
    );
    let info = h.exception_info(mh).unwrap();
    assert_eq!(info.cause, Some(cause));
    assert_eq!(info.context, Some(context));
    assert!(info.suppress_context);
    assert_eq!(info.notes, vec!["note"]);
    let base_type = h.builtin_type(BuiltinType::BaseException).unwrap();
    let all = call(
        &mut h,
        Value::Object(g),
        "subgroup",
        vec![Value::Object(base_type)],
    )
    .unwrap();
    assert_eq!(all.get().unwrap(), Value::Object(g));
    assert!(h
        .exception_group_subgroup(
            g,
            Value::Object(h.builtin_type(BuiltinType::IndexError).unwrap())
        )
        .unwrap()
        .is_none());
}
fn predicate(h: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let log = h.get_attr(env, "log")?.unwrap().object().unwrap();
    let x = call.varargs[0].object().unwrap();
    h.list_append(
        log,
        Value::from(h.type_metadata(h.type_of(&Value::Object(x))?)?.name),
    )?;
    h.collect()?;
    Ok(Value::Bool(h.exception_matches(
        x,
        h.builtin_type(BuiltinType::ValueError)?,
    )?))
}
#[test]
fn callable_split_is_preorder_and_keeps_state_alive_through_reentrant_gc() {
    let h = Heap::new();
    let a = leaf(&h, BuiltinType::ValueError, "a");
    let b = leaf(&h, BuiltinType::TypeError, "b");
    let inner = group(&h, BuiltinType::ExceptionGroup, "inner", vec![b]);
    let g = group(&h, BuiltinType::ExceptionGroup, "outer", vec![a, inner]);
    let _g = h.root(Value::Object(g)).unwrap();
    let log = h.list(vec![]).unwrap();
    let _log = h.root(Value::Object(log)).unwrap();
    let env = h.module("pred").unwrap();
    h.set_attr(env, "log", Value::Object(log)).unwrap();
    let p = h
        .function(NativeFunction {
            code: predicate,
            environment: Some(env),
            metadata: FunctionMetadata {
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    let (m, r) = h.exception_group_split(g, Value::Object(p)).unwrap();
    assert_eq!(
        children(&h, m.unwrap().get().unwrap().object().unwrap()),
        vec![Value::Object(a)]
    );
    assert!(r.is_some());
    assert_eq!(
        h.list_items(log).unwrap(),
        vec![
            Value::from("ExceptionGroup"),
            Value::from("ValueError"),
            Value::from("ExceptionGroup"),
            Value::from("TypeError")
        ]
    );
}

#[test]
fn custom_sequence_repr_gc_cannot_reclaim_the_separately_supplied_cause() {
    let h = Heap::new();
    let class = h
        .type_object(TypeMetadata {
            name: "Sequence".into(),
            module: "test".into(),
            bases: vec![h.builtin_type(BuiltinType::Object).unwrap()],
        })
        .unwrap();
    let _class = h.root(Value::Object(class)).unwrap();
    h.set_attr(
        class,
        "__repr__",
        Value::Object(method(&h, collecting_repr)),
    )
    .unwrap();
    h.set_attr(
        class,
        "__getitem__",
        Value::Object(method(&h, sequence_getitem)),
    )
    .unwrap();
    let source = h.instance(class).unwrap();
    let child = leaf(&h, BuiltinType::ValueError, "child");
    let values = h.tuple(vec![Value::Object(child)]).unwrap();
    h.set_attr(source, "values", Value::Object(values)).unwrap();
    let cause = leaf(&h, BuiltinType::RuntimeError, "cause");
    let g = h
        .exception_of(
            h.builtin_type(BuiltinType::ExceptionGroup).unwrap(),
            vec![Value::from("g"), Value::Object(source)],
            Some(cause),
        )
        .unwrap();
    let _g = h.root(Value::Object(g)).unwrap();
    assert_eq!(h.exception_info(g).unwrap().cause, Some(cause));
    assert_eq!(h.kind(cause).unwrap(), ObjectKind::Exception);
    assert_eq!(children(&h, g), vec![Value::Object(child)]);
    assert_eq!(
        representation_value(&h, &Value::Object(g)).unwrap(),
        "ExceptionGroup('g', Sequence)"
    );
}
#[test]
fn recursive_group_repr_is_a_clear_boundary_and_releases_its_guard_on_error() {
    let h = Heap::new();
    let child = leaf(&h, BuiltinType::ValueError, "child");
    let g = group(&h, BuiltinType::ExceptionGroup, "g", vec![child]);
    let _g = h.root(Value::Object(g)).unwrap();
    h.set_exception_arguments(child, vec![Value::Object(g)])
        .unwrap();
    assert!(matches!(
        representation_value(&h, &Value::Object(g)),
        Err(RuntimeError::Unsupported(_))
    ));
    h.set_exception_arguments(child, vec![Value::from("fixed")])
        .unwrap();
    assert_eq!(
        representation_value(&h, &Value::Object(g)).unwrap(),
        "ExceptionGroup('g', [ValueError('fixed')])"
    );
}
