use pyrustc_web_compat_runtime::*;

fn handle(root: &RootGuard) -> ObjectHandle {
    root.get().unwrap().object().unwrap()
}
fn root(heap: &Heap, h: ObjectHandle) -> RootGuard {
    heap.root(Value::Object(h)).unwrap()
}
fn call(
    heap: &mut Heap,
    receiver: ObjectHandle,
    name: &str,
    values: Vec<Value>,
) -> RuntimeResult<Value> {
    let method = heap.get_attribute(Value::Object(receiver), name)?;
    heap.call(
        handle(&method),
        CallArgs {
            arguments: values.into_iter().map(Argument::Positional).collect(),
        },
    )?
    .get()
}

#[test]
fn copied_contexts_are_independent_shallow_cow_and_tokens_restore_absence() {
    let heap = Heap::new();
    let var = heap
        .context_var("value", Some(Value::from("default")))
        .unwrap();
    let _var = root(&heap, var);
    assert_eq!(
        heap.context_var_get(var, None).unwrap().get().unwrap(),
        Value::from("default")
    );
    let a = heap.context_var_set(var, Value::from("one")).unwrap();
    let ctx = heap.copy_context().unwrap();
    let ctx = handle(&ctx);
    let _ctx = root(&heap, ctx);
    let b = heap.context_var_set(var, Value::from("two")).unwrap();
    assert_eq!(
        heap.context_get(ctx, &Value::Object(var), Value::None)
            .unwrap()
            .get()
            .unwrap(),
        Value::from("one")
    );
    heap.context_scope(ctx, |heap| {
        assert_eq!(heap.context_var_get(var, None)?.get()?, Value::from("one"));
        heap.context_var_set(var, Value::from("child"))?;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        heap.context_var_get(var, None).unwrap().get().unwrap(),
        Value::from("two")
    );
    heap.context_var_reset(var, handle(&a)).unwrap();
    assert!(
        !heap
            .context_contains(heap.current_context().unwrap(), &Value::Object(var))
            .unwrap()
    );
    assert_eq!(
        heap.context_var_get(var, None).unwrap().get().unwrap(),
        Value::from("default")
    );
    heap.context_var_reset(var, handle(&b)).unwrap();
    assert_eq!(
        heap.context_var_get(var, None).unwrap().get().unwrap(),
        Value::from("one")
    );
    let missing = heap.context_new().unwrap();
    let _missing = root(&heap, missing);
    assert_eq!(
        heap.context_get(missing, &Value::Object(var), Value::None)
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
}
#[test]
fn token_context_identity_used_order_and_exception_panic_restore_are_exact() {
    let heap = Heap::new();
    let var = heap.context_var("value", None).unwrap();
    let _var = root(&heap, var);
    let other = heap.context_var("other", None).unwrap();
    let _other = root(&heap, other);
    let token = heap.context_var_set(var, Value::from(3)).unwrap();
    let child = heap.copy_context().unwrap();
    let child = handle(&child);
    let _child = root(&heap, child);
    assert!(matches!(
        heap.context_var_reset(other, handle(&token)),
        Err(RuntimeError::ValueError(_))
    ));
    heap.context_scope(child, |heap| {
        assert!(matches!(
            heap.context_var_reset(var, handle(&token)),
            Err(RuntimeError::ValueError(_))
        ));
        assert!(matches!(
            heap.context_scope(child, |_| Ok(())),
            Err(RuntimeError::RuntimeError(_))
        ));
        Ok(())
    })
    .unwrap();
    assert!(!heap.context_token_info(handle(&token)).unwrap().used);
    heap.context_var_reset(var, handle(&token)).unwrap();
    assert!(matches!(
        heap.context_var_reset(other, handle(&token)),
        Err(RuntimeError::RuntimeError(_))
    ));
    let original = heap.current_context().unwrap();
    assert!(
        heap.context_scope(child, |_| Err::<(), _>(RuntimeError::ValueError(
            "original".into()
        )))
        .is_err()
    );
    assert_eq!(heap.current_context().unwrap(), original);
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = heap.context_scope(child, |_| -> RuntimeResult<()> {
            panic!("native callback panic")
        });
    }));
    assert!(panic.is_err());
    assert_eq!(heap.current_context().unwrap(), original);
    heap.context_scope(child, |_| Ok(())).unwrap();
}
#[test]
fn context_keys_values_and_iterator_snapshot_are_gc_edges_without_retaining_context() {
    let heap = Heap::new();
    let child = heap.context_new().unwrap();
    let child_root = root(&heap, child);
    let reference = heap.weak_reference(child).unwrap();
    let variable = heap.context_var("stored", None).unwrap();
    let variable_root = root(&heap, variable);
    let value = heap.list(vec![Value::from(7)]).unwrap();
    let value_root = root(&heap, value);
    heap.context_scope(child, |heap| {
        heap.context_var_set(variable, Value::Object(value))?;
        Ok(())
    })
    .unwrap();
    let iterator = heap
        .context_iterator(child, ContextIterationKind::Items)
        .unwrap();
    heap.context_scope(child, |heap| {
        heap.context_var_set(variable, Value::from(9))?;
        Ok(())
    })
    .unwrap();
    drop(child_root);
    drop(variable_root);
    drop(value_root);
    heap.collect().unwrap();
    assert_eq!(
        heap.weak_reference_target(handle(&reference))
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
    assert_eq!(heap.kind(variable).unwrap(), ObjectKind::ContextVar);
    assert_eq!(heap.kind(value).unwrap(), ObjectKind::List);
    let pair = heap
        .context_iterator_next(handle(&iterator))
        .unwrap()
        .object()
        .unwrap();
    let pair = root(&heap, pair);
    let entries = heap.tuple_items(handle(&pair)).unwrap();
    assert_eq!(entries, vec![Value::Object(variable), Value::Object(value)]);
    drop(pair);
    drop(iterator);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(value),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        heap.kind(variable),
        Err(RuntimeError::StaleHandle(_))
    ));
}
#[test]
fn current_and_entered_contexts_and_live_token_old_values_are_traced() {
    let heap = Heap::new();
    let variable = heap.context_var("current", None).unwrap();
    let value = heap.list(vec![]).unwrap();
    let token = heap
        .context_var_set(variable, Value::Object(value))
        .unwrap();
    drop(token);
    heap.collect().unwrap();
    assert_eq!(heap.kind(variable).unwrap(), ObjectKind::ContextVar);
    assert_eq!(heap.kind(value).unwrap(), ObjectKind::List);
    let token = heap.context_var_set(variable, Value::None).unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.kind(value).unwrap(), ObjectKind::List);
    heap.context_var_reset(variable, handle(&token)).unwrap();
    drop(token);
    let ctx = heap.context_new().unwrap();
    heap.context_scope(ctx, |heap| {
        heap.collect()?;
        assert_eq!(heap.kind(ctx)?, ObjectKind::Context);
        Ok(())
    })
    .unwrap();
    heap.collect().unwrap();
    assert!(matches!(heap.kind(ctx), Err(RuntimeError::StaleHandle(_))));
}
#[test]
fn native_methods_constructor_identity_readonly_missing_and_token_context_manager() {
    let mut heap = Heap::new();
    let module = heap.import_module("_contextvars").unwrap();
    let module = handle(&module);
    let _module = root(&heap, module);
    let cls = heap
        .get_attr(module, "ContextVar")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    let variable = heap
        .call(
            cls,
            CallArgs {
                arguments: vec![
                    Argument::Positional(Value::from("x")),
                    Argument::Keyword("default".into(), Value::from(5)),
                ],
            },
        )
        .unwrap();
    let v = handle(&variable);
    assert_eq!(
        heap.type_metadata(heap.type_of(&Value::Object(v)).unwrap())
            .unwrap()
            .module,
        "_contextvars"
    );
    assert_eq!(call(&mut heap, v, "get", vec![]).unwrap(), Value::from(5));
    let token = call(&mut heap, v, "set", vec![Value::from(6)])
        .unwrap()
        .object()
        .unwrap();
    let token = root(&heap, token);
    let t = handle(&token);
    assert_eq!(
        heap.get_attribute(Value::Object(t), "old_value")
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(heap.context_missing().unwrap())
    );
    assert_eq!(
        call(&mut heap, t, "__enter__", vec![]).unwrap(),
        Value::Object(t)
    );
    assert_eq!(
        call(
            &mut heap,
            t,
            "__exit__",
            vec![Value::None, Value::None, Value::None]
        )
        .unwrap(),
        Value::None
    );
    assert_eq!(
        call(&mut heap, t, "__enter__", vec![]).unwrap(),
        Value::Object(t)
    );
    assert!(call(&mut heap, v, "reset", vec![Value::Object(t)]).is_err());
    assert!(
        heap.set_attribute(Value::Object(v), "name", Value::from("bad"))
            .is_err()
    );
    assert_eq!(
        heap.type_metadata(
            heap.type_of(&Value::Object(heap.context_missing().unwrap()))
                .unwrap()
        )
        .unwrap()
        .module,
        "Token"
    );
    let ctx = heap.context_new().unwrap();
    let _ctx = root(&heap, ctx);
    assert!(
        heap.dict_set(heap.dict().unwrap(), Value::Object(ctx), Value::None)
            .is_err()
    );
    assert!(heap.set_from_values(vec![Value::Object(t)]).is_err());
    assert!(heap.weak_reference(v).is_err());
    assert!(heap.weak_reference(t).is_err());
    assert!(heap.weak_reference(ctx).is_ok());
}

fn mutate_during_equal(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let parts = heap.tuple_items(env.unwrap())?;
    heap.context_scope(parts[0].object().unwrap(), |heap| {
        heap.context_var_set(parts[1].object().unwrap(), Value::from("changed"))?;
        heap.collect()?;
        Ok(())
    })?;
    Ok(Value::Bool(true))
}
#[test]
fn comparison_pins_immutable_mapping_snapshots_across_callback_mutation_and_gc() {
    let heap = Heap::new();
    let variable = heap.context_var("item", None).unwrap();
    let _variable = root(&heap, variable);
    let left = heap.context_new().unwrap();
    let _left = root(&heap, left);
    let right = heap.context_new().unwrap();
    let _right = root(&heap, right);
    let class = heap
        .type_object(TypeMetadata {
            name: "Equal".into(),
            module: "test".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
        })
        .unwrap();
    let _class = root(&heap, class);
    let env = heap
        .tuple(vec![Value::Object(left), Value::Object(variable)])
        .unwrap();
    let function = heap
        .function(NativeFunction {
            code: mutate_during_equal,
            environment: Some(env),
            metadata: FunctionMetadata {
                name: "__eq__".into(),
                signature: Signature {
                    parameters: vec![
                        Parameter::required("self", ParameterKind::PositionalOnly),
                        Parameter::required("other", ParameterKind::PositionalOnly),
                    ],
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.set_attr(class, "__eq__", Value::Object(function))
        .unwrap();
    let a = heap.instance(class).unwrap();
    let _a = root(&heap, a);
    let b = heap.instance(class).unwrap();
    let _b = root(&heap, b);
    heap.context_scope(left, |heap| {
        heap.context_var_set(variable, Value::Object(a))?;
        Ok(())
    })
    .unwrap();
    heap.context_scope(right, |heap| {
        heap.context_var_set(variable, Value::Object(b))?;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        heap.context_equal(left, &Value::Object(right)).unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        heap.context_item(left, &Value::Object(variable))
            .unwrap()
            .get()
            .unwrap(),
        Value::from("changed")
    );
}
#[test]
fn copied_contexts_share_value_aliases_and_recursive_repr_has_an_explicit_safe_boundary() {
    let heap = Heap::new();
    let items = heap.list(vec![]).unwrap();
    let _items = root(&heap, items);
    let variable = heap
        .context_var("alias", Some(Value::Object(items)))
        .unwrap();
    let _variable = root(&heap, variable);
    heap.context_var_set(variable, Value::Object(items))
        .unwrap();
    let copied = heap.copy_context().unwrap();
    heap.list_append(items, Value::from(1)).unwrap();
    assert_eq!(
        heap.context_item(handle(&copied), &Value::Object(variable))
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(items)
    );
    assert_eq!(heap.list_items(items).unwrap(), vec![Value::from(1)]);
    heap.list_append(items, Value::Object(variable)).unwrap();
    assert!(matches!(
        representation_value(&heap, &Value::Object(variable)),
        Err(RuntimeError::Unsupported(_))
    ));
    heap.list_set(items, 1, Value::from(2)).unwrap();
    assert!(
        representation_value(&heap, &Value::Object(variable))
            .unwrap()
            .contains("default=[1, 2]")
    );
}
