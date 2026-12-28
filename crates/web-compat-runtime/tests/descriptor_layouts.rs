use pyrustc_web_compat_runtime::*;
fn args(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn get(heap: &Heap, h: ObjectHandle, name: &str) -> Value {
    heap.clone()
        .get_attribute(Value::Object(h), name)
        .unwrap()
        .get()
        .unwrap()
}
fn function(heap: &Heap, env: ObjectHandle, code: NativeCode) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment: Some(env),
        metadata: FunctionMetadata {
            name: "getter".into(),
            qualname: "getter".into(),
            module: "fixture".into(),
            signature: Signature {
                varargs: Some("args".into()),
                varkw: Some("kwargs".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })
    .unwrap()
}
fn subclass(heap: &Heap, name: &str, kind: BuiltinType) -> ObjectHandle {
    let h = heap
        .type_object(TypeMetadata {
            name: name.into(),
            module: "fixture".into(),
            bases: vec![heap.builtin_type(kind).unwrap()],
        })
        .unwrap();
    heap.set_attr(h, "__doc__", Value::None).unwrap();
    h
}
fn noop(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(17))
}
#[test]
fn decorators_allocate_actual_subtypes_preserve_dict_alias_and_descriptor_binding() {
    let heap = Heap::new();
    let env = heap.module("fixture").unwrap();
    let _env = heap.root(Value::Object(env)).unwrap();
    let f = function(&heap, env, noop);
    for kind in [BuiltinType::ClassMethod, BuiltinType::StaticMethod] {
        let class = subclass(&heap, "Decorator", kind);
        let result = heap
            .clone()
            .call(class, args(vec![Value::Object(f)]))
            .unwrap();
        let h = result.get().unwrap().object().unwrap();
        assert_eq!(heap.type_of(&result.get().unwrap()).unwrap(), class);
        assert_eq!(get(&heap, h, "__class__"), Value::Object(class));
        assert_eq!(get(&heap, h, "__func__"), Value::Object(f));
        let dict = get(&heap, h, "__dict__").object().unwrap();
        heap.clone()
            .set_attribute(result.get().unwrap(), "tag", Value::Object(h))
            .unwrap();
        assert_eq!(
            heap.dict_get(dict, &Value::from("tag")).unwrap(),
            Some(Value::Object(h))
        );
        let owner = heap
            .type_object(TypeMetadata {
                name: "Owner".into(),
                module: "fixture".into(),
                bases: vec![],
            })
            .unwrap();
        let bound = heap
            .clone()
            .descriptor_get(result.get().unwrap(), None, owner)
            .unwrap();
        if kind == BuiltinType::ClassMethod {
            assert_eq!(
                get(&heap, bound.get().unwrap().object().unwrap(), "__self__"),
                Value::Object(owner)
            );
            let descriptor_get = get(&heap, h, "__get__").object().unwrap();
            let bound17 = heap
                .clone()
                .call(descriptor_get, args(vec![Value::None, Value::from(17)]))
                .unwrap();
            assert_eq!(
                get(&heap, bound17.get().unwrap().object().unwrap(), "__self__"),
                Value::from(17)
            );
        } else {
            assert_eq!(bound.get().unwrap(), Value::Object(f));
        }
        assert_eq!(
            heap.clone()
                .call(bound.get().unwrap().object().unwrap(), CallArgs::default())
                .unwrap()
                .get()
                .unwrap(),
            Value::from(17)
        );
        assert!(heap.instance(class).is_err());
        let initializer = heap
            .clone()
            .get_attribute(Value::Object(heap.builtin_type(kind).unwrap()), "__init__")
            .unwrap();
        heap.clone()
            .call(
                initializer.get().unwrap().object().unwrap(),
                args(vec![result.get().unwrap(), Value::Object(f)]),
            )
            .unwrap();
        assert_eq!(get(&heap, h, "__dict__"), Value::Object(dict));
    }
}
#[test]
fn property_subtype_copy_uses_actual_constructor_preserves_name_and_reinit_preserves_dictionary() {
    let heap = Heap::new();
    let env = heap.module("fixture").unwrap();
    let _env = heap.root(Value::Object(env)).unwrap();
    let f = function(&heap, env, noop);
    heap.clone()
        .set_attribute(Value::Object(f), "__doc__", Value::from("getter doc"))
        .unwrap();
    let class = subclass(&heap, "P", BuiltinType::Property);
    let p = heap
        .clone()
        .call(class, args(vec![Value::Object(f)]))
        .unwrap();
    let h = p.get().unwrap().object().unwrap();
    assert_eq!(heap.kind(h).unwrap(), ObjectKind::Property);
    assert_eq!(heap.type_of(&p.get().unwrap()).unwrap(), class);
    assert_eq!(get(&heap, h, "__doc__"), Value::from("getter doc"));
    let dict = get(&heap, h, "__dict__").object().unwrap();
    heap.clone()
        .set_attribute(p.get().unwrap(), "tag", Value::from(7))
        .unwrap();
    heap.clone()
        .set_attribute(p.get().unwrap(), "__name__", Value::from("oldname"))
        .unwrap();
    let getter = heap
        .clone()
        .get_attribute(p.get().unwrap(), "getter")
        .unwrap();
    let copied = heap
        .clone()
        .call(
            getter.get().unwrap().object().unwrap(),
            args(vec![Value::Object(f)]),
        )
        .unwrap();
    let ch = copied.get().unwrap().object().unwrap();
    assert_eq!(heap.type_of(&copied.get().unwrap()).unwrap(), class);
    assert_eq!(get(&heap, ch, "__name__"), Value::from("oldname"));
    assert!(heap
        .dict_get(
            get(&heap, ch, "__dict__").object().unwrap(),
            &Value::from("tag")
        )
        .unwrap()
        .is_none());
    let init = heap
        .clone()
        .get_attribute(
            Value::Object(heap.builtin_type(BuiltinType::Property).unwrap()),
            "__init__",
        )
        .unwrap();
    heap.clone()
        .call(
            init.get().unwrap().object().unwrap(),
            args(vec![p.get().unwrap(), Value::Object(f)]),
        )
        .unwrap();
    assert_eq!(get(&heap, h, "__dict__"), Value::Object(dict));
    assert_eq!(get(&heap, h, "tag"), Value::from(7));
    assert_eq!(get(&heap, h, "__name__"), Value::from("getter"));
    heap.set_attr(class, "__isabstractmethod__", Value::from("override"))
        .unwrap();
    assert_eq!(
        get(&heap, h, "__isabstractmethod__"),
        Value::from("override")
    );
}
#[test]
fn descriptor_layout_cycles_trace_subtype_class_dictionary_and_wrapped_callbacks_then_collect() {
    let heap = Heap::new();
    for kind in [
        BuiltinType::ClassMethod,
        BuiltinType::StaticMethod,
        BuiltinType::Property,
    ] {
        let env = heap.module("cycle").unwrap();
        let f = function(&heap, env, noop);
        let class = subclass(&heap, "Cycle", kind);
        let classroot = heap.root(Value::Object(class)).unwrap();
        let froot = heap.root(Value::Object(f)).unwrap();
        let result = heap
            .clone()
            .call(class, args(vec![Value::Object(f)]))
            .unwrap();
        let h = result.get().unwrap().object().unwrap();
        let dict = get(&heap, h, "__dict__").object().unwrap();
        heap.dict_set(dict, Value::from("self"), result.get().unwrap())
            .unwrap();
        heap.set_attr(env, "descriptor", result.get().unwrap())
            .unwrap();
        heap.collect().unwrap();
        assert_eq!(heap.type_of(&result.get().unwrap()).unwrap(), class);
        drop(classroot);
        drop(froot);
        drop(result);
        heap.collect().unwrap();
        for h in [h, dict, class, env, f] {
            assert!(
                matches!(heap.kind(h), Err(RuntimeError::StaleHandle(_))),
                "{kind:?}: {h:?}"
            );
        }
    }
}
#[test]
fn unrelated_native_layout_multiple_inheritance_is_rejected_instead_of_forging_an_instance() {
    let heap = Heap::new();
    let p = subclass(&heap, "P", BuiltinType::Property);
    let c = subclass(&heap, "C", BuiltinType::ClassMethod);
    assert!(
        matches!(heap.type_object(TypeMetadata{name:"Bad".into(),module:"fixture".into(),bases:vec![p,c]}),Err(RuntimeError::TypeError(message))if message=="multiple bases have instance lay-out conflict")
    );
}
fn getter_doc(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let target = heap.get_attr(env, "target")?.unwrap().object().unwrap();
    let getter = heap.get_attr(env, "getter")?.unwrap();
    assert_eq!(heap.property_info(target)?.fget, getter);
    heap.collect()?;
    assert_eq!(heap.kind(target)?, ObjectKind::Property);
    Ok(Value::from("callback doc"))
}
#[test]
fn reinitialization_commits_layout_before_doc_callbacks_and_slots_failure_keeps_real_fields() {
    let heap = Heap::new();
    let env = heap.module("callbacks").unwrap();
    let _env = heap.root(Value::Object(env)).unwrap();
    let doc = function(&heap, env, getter_doc);
    let doc_descriptor = heap
        .clone()
        .property(
            Value::Object(doc),
            Value::None,
            Value::None,
            Value::from("metadata"),
        )
        .unwrap();
    let getter_class = heap
        .type_object(TypeMetadata {
            name: "Callable".into(),
            module: "fixture".into(),
            bases: vec![],
        })
        .unwrap();
    heap.set_attr(getter_class, "__doc__", Value::Object(doc_descriptor))
        .unwrap();
    let getter = heap.instance(getter_class).unwrap();
    heap.set_attr(env, "getter", Value::Object(getter)).unwrap();
    for slots in [false, true] {
        let mut class = subclass(
            &heap,
            if slots { "Slotted" } else { "P" },
            BuiltinType::Property,
        );
        if slots {
            let namespace=heap.dict().unwrap();heap.dict_set(namespace,Value::from("__slots__"),Value::Object(heap.tuple(vec![]).unwrap())).unwrap();
            class=heap.clone().type_new("Slotted".into(),"fixture".into(),vec![heap.builtin_type(BuiltinType::Property).unwrap()],namespace,None,vec![]).unwrap().get().unwrap().object().unwrap();
        }
        let allocator = heap
            .clone()
            .get_attribute(
                Value::Object(heap.builtin_type(BuiltinType::Property).unwrap()),
                "__new__",
            )
            .unwrap();
        let value = heap
            .clone()
            .call(
                allocator.get().unwrap().object().unwrap(),
                args(vec![Value::Object(class)]),
            )
            .unwrap();
        let h = value.get().unwrap().object().unwrap();
        heap.set_attr(env, "target", value.get().unwrap()).unwrap();
        let init = heap
            .clone()
            .get_attribute(
                Value::Object(heap.builtin_type(BuiltinType::Property).unwrap()),
                "__init__",
            )
            .unwrap();
        let result = heap.clone().call(
            init.get().unwrap().object().unwrap(),
            args(vec![value.get().unwrap(), Value::Object(getter)]),
        );
        if slots {
            let error = result.err().unwrap();
            assert!(heap
                .error_matches(&error, BuiltinType::AttributeError)
                .unwrap());
            if let RuntimeError::Raised(h) = error {
                heap.clear_exception(h).unwrap();
            }
        } else {
            result.unwrap();
            assert_eq!(get(&heap, h, "__doc__"), Value::from("callback doc"));
        }
        assert_eq!(heap.property_info(h).unwrap().fget, Value::Object(getter));
    }
}
fn override_get(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    assert_eq!(call.varargs.len(), 3);
    let h = call.varargs[0].object().unwrap();
    assert_eq!(heap.kind(h)?, ObjectKind::ClassMethod);
    heap.collect()?;
    heap.list_append(
        heap.get_attr(env.unwrap(), "log")?
            .unwrap()
            .object()
            .unwrap(),
        call.varargs[0].clone(),
    )?;
    Ok(Value::from("overridden"))
}
#[test]
fn subtype_descriptor_override_executes_instead_of_hardcoded_builtin_binding_under_gc() {
    let heap = Heap::new();
    let env = heap.module("override").unwrap();
    let _env = heap.root(Value::Object(env)).unwrap();
    let log = heap.list(vec![]).unwrap();
    heap.set_attr(env, "log", Value::Object(log)).unwrap();
    let class = subclass(&heap, "C", BuiltinType::ClassMethod);
    heap.set_attr(
        class,
        "__get__",
        Value::Object(function(&heap, env, override_get)),
    )
    .unwrap();
    let value = heap
        .clone()
        .call(class, args(vec![Value::Object(function(&heap, env, noop))]))
        .unwrap();
    let owner = heap
        .type_object(TypeMetadata {
            name: "Owner".into(),
            module: "fixture".into(),
            bases: vec![],
        })
        .unwrap();
    let result = heap
        .clone()
        .descriptor_get(value.get().unwrap(), None, owner)
        .unwrap();
    assert_eq!(result.get().unwrap(), Value::from("overridden"));
    assert_eq!(heap.list_items(log).unwrap(), vec![value.get().unwrap()]);
}
