use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};
fn make(heap: &Heap, arg: &str) -> ObjectHandle {
    heap.forward_ref(
        Value::from(arg),
        Value::None,
        Value::None,
        Value::Bool(true),
        Value::Bool(false),
    )
    .unwrap()
}
fn attr(heap: &mut Heap, handle: ObjectHandle, name: &str) -> Value {
    heap.get_attribute(Value::Object(handle), name)
        .unwrap()
        .get()
        .unwrap()
}
fn tag(value: Value) -> Json {
    match value {
        Value::None => Json::Null,
        Value::Bool(v) => json!(v),
        Value::Int(v) => serde_json::from_str(&v.to_string()).unwrap(),
        Value::Float(v) => json!(v),
        Value::Unicode(v) => json!(v.to_string()),
        value => panic!("unexpected scalar {value:?}"),
    }
}
fn dictionary(heap: &Heap, name: &str, value: i64) -> ObjectHandle {
    let dict = heap.dict().unwrap();
    heap.dict_set(dict, Value::from(name), Value::from(value))
        .unwrap();
    dict
}
fn equals(heap: &Heap, a: ObjectHandle, b: Value) -> bool {
    truthy(
        heap,
        &compare_values(heap, Value::Object(a), b, Comparison::Equal).unwrap(),
    )
    .unwrap()
}
fn format_equal(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let other = &call.varargs[1];
    let row = heap.list(vec![
        Value::Int(heap.native_integer(other)?.expect("actual Format")),
        Value::from(heap.type_metadata(heap.type_of(other)?)?.name),
    ])?;
    heap.list_append(environment.expect("log"), Value::Object(row))?;
    heap.collect()?;
    Ok(Value::Bool(heap.native_integer(other)? == Some(1.into())))
}
fn false_value(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Bool(false))
}

#[test]
fn discarded_forward_ref_code_read_checks_syntax_without_synthesizing_code() {
    let mut heap = Heap::new();
    let valid = make(&heap, "Required[Literal['invalid (']]");
    let _valid = heap.root(Value::Object(valid)).unwrap();
    heap.source_validate_typing_forward_ref(Value::Object(valid)).unwrap();
    assert_eq!(attr(&mut heap, valid, "__code__"), Value::None);
    assert!(matches!(heap.get_attribute(Value::Object(valid), "__forward_code__"), Err(RuntimeError::Unsupported(_))));

    let invalid = make(&heap, "list[");
    let _invalid = heap.root(Value::Object(invalid)).unwrap();
    let error = heap.source_validate_typing_forward_ref(Value::Object(invalid)).unwrap_err();
    assert!(heap.error_matches(&error, BuiltinType::SyntaxError).unwrap());
    let RuntimeError::Raised(exception) = error else { panic!("typed SyntaxError expected") };
    let message = Value::from("Forward reference must be an expression -- got 'list['");
    assert_eq!(heap.exception_info(exception).unwrap().arguments, vec![message.clone()]);
    assert_eq!(attr(&mut heap, exception, "msg"), message);
    assert_eq!(attr(&mut heap, exception, "filename"), Value::None);
    heap.clear_exception(exception).unwrap();

    let unknown = make(&heap, "Factory(A)");
    assert!(matches!(heap.source_validate_typing_forward_ref(Value::Object(unknown)), Err(RuntimeError::Unsupported(_))));
}

fn record_forward_code_read(heap: &mut Heap, log: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    heap.list_append(log.expect("lookup log"), Value::from("read"))?;
    Ok(Value::from("custom code attribute"))
}

#[test]
fn discarded_forward_ref_code_read_observes_custom_descriptors_once() {
    let mut heap = Heap::new();
    let log = heap.list(vec![]).unwrap();
    let _log = heap.root(Value::Object(log)).unwrap();
    let getter = heap.function(NativeFunction {
        code: record_forward_code_read,
        environment: Some(log),
        metadata: FunctionMetadata {
            signature: Signature { varargs: Some("args".into()), ..Default::default() },
            ..Default::default()
        },
    }).unwrap();
    let property = Value::Object(heap.property(Value::Object(getter), Value::None, Value::None, Value::None).unwrap());
    let _property = heap.root(property.clone()).unwrap();
    let replaced = heap.type_object(TypeMetadata {
        name: "ReturnedByCustomConstructor".into(), module: "test".into(),
        bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
    }).unwrap();
    heap.set_attr(replaced, "__forward_code__", property.clone()).unwrap();
    let instance = heap.instance(replaced).unwrap();
    heap.source_validate_typing_forward_ref(Value::Object(instance)).unwrap();
    assert_eq!(heap.list_items(log).unwrap(), vec![Value::from("read")]);

    let reference = make(&heap, "list[");
    let _reference = heap.root(Value::Object(reference)).unwrap();
    let class = heap.annotation_forward_ref_type().unwrap();
    heap.set_attr(class, "__forward_code__", property).unwrap();
    heap.source_validate_typing_forward_ref(Value::Object(reference)).unwrap();
    assert_eq!(heap.list_items(log).unwrap(), vec![Value::from("read"), Value::from("read")]);
}

#[test]
fn canonical_forward_ref_slots_expose_and_trace_native_members() {
    let mut heap = Heap::new();
    let reference = make(&heap, "Item");
    let reference_root = heap.root(Value::Object(reference)).unwrap();
    let class = heap.type_of(&Value::Object(reference)).unwrap();
    let slots = [
        "__forward_is_argument__",
        "__forward_is_class__",
        "__forward_module__",
        "__weakref__",
        "__arg__",
        "__globals__",
        "__extra_names__",
        "__code__",
        "__ast_node__",
        "__cell__",
        "__owner__",
        "__stringifier_dict__",
        "__resolved_str_cache__",
    ];
    let declared = attr(&mut heap, class, "__slots__").object().unwrap();
    assert_eq!(heap.tuple_items(declared).unwrap(), slots.map(Value::from));

    let namespace = heap.get_attribute(Value::Object(class), "__dict__").unwrap();
    for name in slots {
        let descriptor = get_item(&heap, namespace.get().unwrap(), Value::from(name)).unwrap();
        let kind = if name == "__weakref__" {
            ObjectKind::GetSetDescriptor
        } else {
            ObjectKind::MemberDescriptor
        };
        let descriptor = descriptor.object().unwrap();
        assert_eq!(heap.kind(descriptor).unwrap(), kind);
        assert_eq!(attr(&mut heap, descriptor, "__objclass__"), Value::Object(class));
    }

    let is_class = get_item(&heap, namespace.get().unwrap(), Value::from("__forward_is_class__")).unwrap();
    let setter = heap.get_attribute(is_class, "__set__").unwrap();
    let mut arguments = CallArgs::default();
    arguments.positional(Value::Object(reference));
    arguments.positional(Value::Bool(true));
    heap.call_value(setter.get().unwrap(), arguments).unwrap();
    assert_eq!(attr(&mut heap, reference, "__forward_is_class__"), Value::Bool(true));

    let missing = heap.get_attribute(Value::Object(reference), "__stringifier_dict__").err().unwrap();
    assert!(heap.error_matches(&missing, BuiltinType::AttributeError).unwrap());
    if let RuntimeError::Raised(exception) = missing {
        heap.clear_exception(exception).unwrap();
    }
    heap.set_attribute(Value::Object(reference), "__stringifier_dict__", Value::None).unwrap();
    assert_eq!(attr(&mut heap, reference, "__stringifier_dict__"), Value::None);
    heap.delete_attribute(Value::Object(reference), "__stringifier_dict__").unwrap();

    assert_eq!(attr(&mut heap, reference, "__code__"), Value::None);
    assert!(matches!(
        heap.get_attribute(Value::Object(reference), "__forward_code__"),
        Err(RuntimeError::Unsupported(_)),
    ));
    let supplied = heap.list(vec![]).unwrap();
    heap.set_attribute(Value::Object(reference), "__code__", Value::Object(supplied)).unwrap();
    heap.collect().unwrap();
    assert_eq!(attr(&mut heap, reference, "__forward_code__"), Value::Object(supplied));
    heap.delete_attribute(Value::Object(reference), "__code__").unwrap();
    heap.collect().unwrap();
    assert!(matches!(heap.kind(supplied), Err(RuntimeError::StaleHandle(handle)) if handle == supplied));

    assert_eq!(attr(&mut heap, reference, "__weakref__"), Value::None);
    let weak = heap.weak_reference(reference).unwrap();
    assert_eq!(attr(&mut heap, reference, "__weakref__"), weak.get().unwrap());
    drop(reference_root);
    heap.collect().unwrap();
    assert_eq!(
        heap.weak_reference_target(weak.get().unwrap().object().unwrap()).unwrap().get().unwrap(),
        Value::None,
    );
}

pub fn observations() -> Json {
    let mut heap = Heap::new();
    let mut out = serde_json::Map::new();
    let reference = make(&heap, "Missing");
    let _ref = heap.root(Value::Object(reference)).unwrap();
    let class = heap.type_of(&Value::Object(reference)).unwrap();
    let mut initial = vec![
        json!(heap.type_metadata(class).unwrap().name),
        json!(heap.type_metadata(class).unwrap().module),
        json!(representation_value(&heap, &Value::Object(reference)).unwrap()),
    ];
    for name in [
        "__forward_arg__",
        "__forward_module__",
        "__forward_is_argument__",
        "__forward_is_class__",
        "__owner__",
        "__globals__",
        "__cell__",
        "__extra_names__",
    ] {
        initial.push(tag(attr(&mut heap, reference, name)));
    }
    for name in ["__dict__", "__stringifier_dict__"] {
        initial.push(json!(
            heap.get_attribute(Value::Object(reference), name).is_ok()
        ));
    }
    out.insert("constructor".into(), json!(initial));
    let flags = heap
        .forward_ref(
            Value::from("X"),
            Value::from("where"),
            Value::None,
            Value::Bool(true),
            Value::Bool(true),
        )
        .unwrap();
    let nonarg = heap
        .forward_ref(
            Value::from("X"),
            Value::None,
            Value::None,
            Value::Bool(false),
            Value::Bool(false),
        )
        .unwrap();
    out.insert(
        "repr_flags".into(),
        json!([
            representation_value(&heap, &Value::Object(flags)).unwrap(),
            representation_value(&heap, &Value::Object(nonarg)).unwrap()
        ]),
    );
    let a = make(&heap, "X");
    let _a = heap.root(Value::Object(a)).unwrap();
    let y = make(&heap, "Y");
    let module = heap
        .forward_ref(
            Value::from("X"),
            Value::from("where"),
            Value::None,
            Value::Bool(true),
            Value::Bool(false),
        )
        .unwrap();
    let isclass = heap
        .forward_ref(
            Value::from("X"),
            Value::None,
            Value::None,
            Value::Bool(true),
            Value::Bool(true),
        )
        .unwrap();
    out.insert(
        "equal".into(),
        json!([
            equals(&heap, a, Value::Object(nonarg)),
            equals(&heap, a, Value::Object(y)),
            equals(&heap, a, Value::Object(module)),
            equals(&heap, a, Value::Object(isclass)),
            equals(&heap, a, Value::from("X"))
        ]),
    );
    let global = dictionary(&heap, "X", 1);
    let _global = heap.root(Value::Object(global)).unwrap();
    let local = dictionary(&heap, "X", 2);
    let builtin = make(&heap, "int");
    out.insert(
        "lookup".into(),
        json!([
            tag(heap
                .forward_ref_evaluate(
                    a,
                    ForwardRefEvaluation {
                        globals: Some(global),
                        ..Default::default()
                    }
                )
                .unwrap()),
            tag(heap
                .forward_ref_evaluate(
                    a,
                    ForwardRefEvaluation {
                        globals: Some(global),
                        locals: Some(local),
                        ..Default::default()
                    }
                )
                .unwrap()),
            heap.forward_ref_evaluate(builtin, Default::default())
                .unwrap()
                == Value::Object(heap.builtin_type(BuiltinType::Int).unwrap())
        ]),
    );
    heap.set_attribute(Value::Object(a), "__globals__", Value::Object(global))
        .unwrap();
    let first = heap.forward_ref_evaluate(a, Default::default()).unwrap();
    heap.dict_set(global, Value::from("X"), Value::from(2))
        .unwrap();
    let second = heap.forward_ref_evaluate(a, Default::default()).unwrap();
    let override_global = dictionary(&heap, "X", 3);
    out.insert(
        "live_global".into(),
        json!([
            tag(first),
            tag(second),
            tag(heap
                .forward_ref_evaluate(
                    a,
                    ForwardRefEvaluation {
                        globals: Some(override_global),
                        ..Default::default()
                    }
                )
                .unwrap())
        ]),
    );
    let cell = heap.cell(Some(Value::from(5))).unwrap();
    heap.set_attribute(Value::Object(a), "__cell__", Value::Object(cell))
        .unwrap();
    let override_global = dictionary(&heap, "X", 9);
    let one = heap
        .forward_ref_evaluate(
            a,
            ForwardRefEvaluation {
                globals: Some(override_global),
                ..Default::default()
            },
        )
        .unwrap();
    heap.cell_set(cell, Some(Value::from(6))).unwrap();
    let two = heap.forward_ref_evaluate(a, Default::default()).unwrap();
    heap.cell_set(cell, None).unwrap();
    out.insert(
        "cell_priority".into(),
        json!([
            tag(one),
            tag(two),
            tag(heap.forward_ref_evaluate(a, Default::default()).unwrap())
        ]),
    );
    let missing = make(&heap, "Absent");
    let _missing = heap.root(Value::Object(missing)).unwrap();
    out.insert(
        "unresolved".into(),
        json!([
            heap.forward_ref_evaluate(
                missing,
                ForwardRefEvaluation {
                    format: Value::Object(heap.annotation_format(3).unwrap()),
                    ..Default::default()
                }
            )
            .unwrap()
                == Value::Object(missing),
            tag(heap
                .forward_ref_evaluate(
                    missing,
                    ForwardRefEvaluation {
                        format: Value::Object(heap.annotation_format(4).unwrap()),
                        ..Default::default()
                    }
                )
                .unwrap()),
            tag(heap
                .forward_ref_evaluate(
                    missing,
                    ForwardRefEvaluation {
                        format: Value::Float(4.0),
                        ..Default::default()
                    }
                )
                .unwrap())
        ]),
    );
    let RuntimeError::Raised(error) = heap
        .forward_ref_evaluate(missing, Default::default())
        .unwrap_err()
    else {
        panic!("expected typed name error")
    };
    let info = heap.exception_info(error).unwrap();
    out.insert(
        "name_error".into(),
        json!([
            heap.type_metadata(info.class.unwrap()).unwrap().name,
            info.message,
            tag(heap.get_attr(error, "name").unwrap().unwrap())
        ]),
    );
    heap.clear_exception(error).unwrap();
    let RuntimeError::Raised(error) = heap
        .forward_ref_evaluate(
            missing,
            ForwardRefEvaluation {
                format: Value::from(2),
                ..Default::default()
            },
        )
        .unwrap_err()
    else {
        panic!("expected typed format error")
    };
    let info = heap.exception_info(error).unwrap();
    out.insert(
        "invalid_format".into(),
        json!([
            heap.type_metadata(info.class.unwrap()).unwrap().name,
            info.arguments.into_iter().map(tag).collect::<Vec<_>>()
        ]),
    );
    heap.clear_exception(error).unwrap();
    let module = heap.module("forward_ref_test").unwrap();
    heap.set_attr(module, "X", Value::from(12)).unwrap();
    heap.dict_set(
        heap.modules_dict().unwrap(),
        Value::from("forward_ref_test"),
        Value::Object(module),
    )
    .unwrap();
    let reference = heap
        .forward_ref(
            Value::from("X"),
            Value::from("forward_ref_test"),
            Value::None,
            Value::Bool(true),
            Value::Bool(false),
        )
        .unwrap();
    let override_global = dictionary(&heap, "X", 13);
    out.insert(
        "module_cache".into(),
        json!([
            tag(heap
                .forward_ref_evaluate(reference, Default::default())
                .unwrap()),
            tag(heap
                .forward_ref_evaluate(
                    reference,
                    ForwardRefEvaluation {
                        globals: Some(override_global),
                        ..Default::default()
                    }
                )
                .unwrap())
        ]),
    );
    let extra_ref = make(&heap, "X");
    let extra = dictionary(&heap, "X", 8);
    heap.set_attribute(
        Value::Object(extra_ref),
        "__extra_names__",
        Value::Object(extra),
    )
    .unwrap();
    let local = dictionary(&heap, "X", 7);
    let global = dictionary(&heap, "X", 6);
    out.insert("extra_names".into(),json!([tag(heap.forward_ref_evaluate(extra_ref,ForwardRefEvaluation{globals:Some(global),locals:Some(local),..Default::default()}).unwrap()),{"X":tag(heap.dict_get(local,&Value::from("X")).unwrap().unwrap())}]));
    let x = make(&heap, "X");
    let y = make(&heap, "X");
    let empty = heap.dict().unwrap();
    heap.set_attribute(Value::Object(x), "__extra_names__", Value::Object(empty))
        .unwrap();
    let first = equals(&heap, x, Value::Object(y));
    let acells = heap.dict().unwrap();
    let bcells = heap.dict().unwrap();
    for dict in [acells, bcells] {
        heap.dict_set(dict, Value::from("a"), Value::Object(cell))
            .unwrap();
    }
    heap.set_attribute(Value::Object(x), "__cell__", Value::Object(acells))
        .unwrap();
    heap.set_attribute(Value::Object(y), "__cell__", Value::Object(bcells))
        .unwrap();
    out.insert(
        "empty_extra_equal".into(),
        json!([first, equals(&heap, x, Value::Object(y))]),
    );
    let cache = make(&heap, "Old");
    let first = heap
        .forward_ref_evaluate(
            cache,
            ForwardRefEvaluation {
                format: Value::from(4),
                ..Default::default()
            },
        )
        .unwrap();
    heap.set_attribute(Value::Object(cache), "__arg__", Value::from("New"))
        .unwrap();
    out.insert(
        "resolved_cache".into(),
        json!([
            tag(first),
            tag(attr(&mut heap, cache, "__forward_arg__")),
            tag(heap
                .forward_ref_evaluate(
                    cache,
                    ForwardRefEvaluation {
                        format: Value::from(4),
                        ..Default::default()
                    }
                )
                .unwrap()),
            representation_value(&heap, &Value::Object(cache)).unwrap()
        ]),
    );
    let mut bad = serde_json::Map::new();
    let empty = heap.list(vec![]).unwrap();
    for value in [Value::from(42), Value::None, Value::Object(empty)] {
        let key = representation_value(&heap, &value).unwrap();
        let RuntimeError::TypeError(message) = heap
            .forward_ref(
                value,
                Value::None,
                Value::None,
                Value::Bool(true),
                Value::Bool(false),
            )
            .unwrap_err()
        else {
            panic!("expected constructor type error")
        };
        bad.insert(key, json!(["TypeError", message]));
    }
    out.insert("bad_constructor".into(), Json::Object(bad));
    let order = heap.list(vec![]).unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "Probe".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let _class = heap.root(Value::Object(class)).unwrap();
    let eq = heap
        .function(NativeFunction {
            code: format_equal,
            environment: Some(order),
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
    let probe = heap.instance(class).unwrap();
    let reference = make(&heap, "int");
    let result = heap
        .forward_ref_evaluate(
            reference,
            ForwardRefEvaluation {
                format: Value::Object(probe),
                ..Default::default()
            },
        )
        .unwrap();
    out.insert(
        "format_order".into(),
        json!([
            result == Value::Object(heap.builtin_type(BuiltinType::Int).unwrap()),
            heap.list_items(order)
                .unwrap()
                .into_iter()
                .map(|row| heap
                    .list_items(row.object().unwrap())
                    .unwrap()
                    .into_iter()
                    .map(tag)
                    .collect::<Vec<_>>())
                .collect::<Vec<_>>()
        ]),
    );
    let class = heap
        .type_object(TypeMetadata {
            name: "Owner".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let owner = heap.instance(class).unwrap();
    let globals = dictionary(&heap, "X", 99);
    heap.set_attr(owner, "__globals__", Value::Object(globals))
        .unwrap();
    let reference = make(&heap, "X");
    let RuntimeError::Raised(error) = heap
        .forward_ref_evaluate(
            reference,
            ForwardRefEvaluation {
                owner: Some(Value::Object(owner)),
                ..Default::default()
            },
        )
        .unwrap_err()
    else {
        panic!("expected NameError")
    };
    let info = heap.exception_info(error).unwrap();
    out.insert(
        "noncallable_owner".into(),
        json!([
            heap.type_metadata(info.class.unwrap()).unwrap().name,
            tag(heap.get_attr(error, "name").unwrap().unwrap())
        ]),
    );
    heap.clear_exception(error).unwrap();
    let cached = heap.module("").unwrap();
    heap.set_attr(cached, "X", Value::from(22)).unwrap();
    heap.dict_set(
        heap.modules_dict().unwrap(),
        Value::from(""),
        Value::Object(cached),
    )
    .unwrap();
    let owner = heap
        .type_object(TypeMetadata {
            name: "Owner".into(),
            module: "".into(),
            bases: vec![],
        })
        .unwrap();
    let reference = make(&heap, "X");
    let RuntimeError::Raised(error) = heap
        .forward_ref_evaluate(
            reference,
            ForwardRefEvaluation {
                owner: Some(Value::Object(owner)),
                ..Default::default()
            },
        )
        .unwrap_err()
    else {
        panic!("expected NameError")
    };
    let info = heap.exception_info(error).unwrap();
    let mut checks = vec![
        json!(heap.type_metadata(info.class.unwrap()).unwrap().name),
        tag(heap.get_attr(error, "name").unwrap().unwrap()),
    ];
    heap.clear_exception(error).unwrap();
    let explicit = heap
        .forward_ref(
            Value::from("X"),
            Value::from(""),
            Value::None,
            Value::Bool(true),
            Value::Bool(false),
        )
        .unwrap();
    checks.push(tag(heap
        .forward_ref_evaluate(explicit, Default::default())
        .unwrap()));
    let cached_class = heap
        .type_object(TypeMetadata {
            name: "Falsy".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let boolean = heap
        .function(NativeFunction {
            code: false_value,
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
    heap.set_attr(cached_class, "__bool__", Value::Object(boolean))
        .unwrap();
    let cached = heap.instance(cached_class).unwrap();
    heap.set_attr(cached, "X", Value::from(23)).unwrap();
    heap.dict_set(
        heap.modules_dict().unwrap(),
        Value::from("falsy_refmod"),
        Value::Object(cached),
    )
    .unwrap();
    let owner = heap
        .type_object(TypeMetadata {
            name: "Owner".into(),
            module: "falsy_refmod".into(),
            bases: vec![],
        })
        .unwrap();
    let reference = make(&heap, "X");
    let RuntimeError::Raised(error) = heap
        .forward_ref_evaluate(
            reference,
            ForwardRefEvaluation {
                owner: Some(Value::Object(owner)),
                ..Default::default()
            },
        )
        .unwrap_err()
    else {
        panic!("expected NameError")
    };
    let info = heap.exception_info(error).unwrap();
    checks.extend([
        json!(heap.type_metadata(info.class.unwrap()).unwrap().name),
        tag(heap.get_attr(error, "name").unwrap().unwrap()),
    ]);
    heap.clear_exception(error).unwrap();
    let explicit = heap
        .forward_ref(
            Value::from("X"),
            Value::from("falsy_refmod"),
            Value::None,
            Value::Bool(true),
            Value::Bool(false),
        )
        .unwrap();
    checks.push(tag(heap
        .forward_ref_evaluate(explicit, Default::default())
        .unwrap()));
    out.insert("owner_module_truthiness".into(), json!(checks));
    Json::Object(out)
}
#[test]
fn native_name_forward_refs_match_cpython_314() {
    let expected: Json =
        serde_json::from_str(include_str!("fixtures/forward_refs_cpython314.json")).unwrap();
    assert_eq!(observations(), expected);
}
#[test]
fn native_constructor_slot_binding_and_compound_boundary_are_explicit() {
    let mut heap = Heap::new();
    let class = heap.annotation_forward_ref_type().unwrap();
    let mut args = CallArgs::default();
    args.positional(Value::from("X"));
    args.keyword("module", Value::from("m"));
    let result = heap.call(class, args).unwrap();
    assert_eq!(
        heap.kind(result.get().unwrap().object().unwrap()).unwrap(),
        ObjectKind::ForwardRef
    );
    assert_eq!(
        attr(
            &mut heap,
            result.get().unwrap().object().unwrap(),
            "__forward_module__"
        ),
        Value::from("m")
    );
    let compound = make(&heap, "X + 1");
    assert!(matches!(
        heap.forward_ref_evaluate(compound, Default::default()),
        Err(RuntimeError::Unsupported(_))
    ));
    assert!(matches!(
        heap.get_attribute(Value::Object(compound), "__forward_code__"),
        Err(RuntimeError::Unsupported(_))
    ));
    let dict = heap.dict().unwrap();
    assert!(matches!(
        heap.dict_set(dict, Value::Object(compound), Value::from(1)),
        Err(RuntimeError::Unsupported(_))
    ));
}
#[test]
fn forward_ref_gc_traces_live_origins_cells_and_owner_without_leaking_native_class_cache() {
    let heap = Heap::new();
    let owner = heap.list(vec![]).unwrap();
    let globals = heap.dict().unwrap();
    let cell = heap.cell(Some(Value::Object(owner))).unwrap();
    let reference = heap
        .forward_ref(
            Value::from("X"),
            Value::None,
            Value::Object(owner),
            Value::Bool(true),
            Value::Bool(false),
        )
        .unwrap();
    heap.configure_forward_ref_origin(reference, Some(globals), Some(cell), None)
        .unwrap();
    heap.list_append(owner, Value::Object(reference)).unwrap();
    let root = heap.root(Value::Object(reference)).unwrap();
    heap.collect().unwrap();
    for value in [owner, globals, cell, reference] {
        assert!(heap.kind(value).is_ok());
    }
    drop(root);
    heap.collect().unwrap();
    for value in [owner, globals, cell, reference] {
        assert!(matches!(
            heap.kind(value),
            Err(RuntimeError::StaleHandle(_))
        ));
    }
}
