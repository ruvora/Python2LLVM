use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};
pub fn observations() -> Json {
    let mut heap = Heap::new();
    let module = module(&mut heap);
    let _module = heap.root(Value::Object(module)).unwrap();
    let mut out = serde_json::Map::new();
    let names = [
        "GenericAlias",
        "UnionType",
        "FunctionType",
        "LambdaType",
        "ClassMethodDescriptorType",
        "ModuleType",
        "CodeType",
        "NoneType",
        "AsyncGeneratorType",
        "MappingProxyType",
        "MethodWrapperType",
    ];
    let mut identities = serde_json::Map::new();
    for name in names {
        let class = get(&mut heap, module, name).object().unwrap();
        let info = heap.type_metadata(class).unwrap();
        identities.insert(name.into(), json!([info.name, info.module]));
    }
    out.insert("identities".into(), Json::Object(identities));
    out.insert(
        "aliases".into(),
        json!([
            get(&mut heap, module, "FunctionType") == get(&mut heap, module, "LambdaType"),
            get(&mut heap, module, "BuiltinFunctionType")
                == get(&mut heap, module, "BuiltinMethodType")
        ]),
    );
    let all = get(&mut heap, module, "__all__").object().unwrap();
    out.insert(
        "all".into(),
        json!(
            heap.list_items(all)
                .unwrap()
                .into_iter()
                .map(|v| {
                    let Value::Unicode(v) = v else { panic!("name") };
                    v.to_string()
                })
                .collect::<Vec<_>>()
        ),
    );
    let integer = Value::Object(heap.builtin_type(BuiltinType::Int).unwrap());
    let plain = heap.tuple(vec![integer.clone()]).unwrap();
    let array = heap.list(vec![integer.clone(), Value::from(1)]).unwrap();
    out.insert(
        "unchanged".into(),
        json!([
            heap.resolve_type_bases(Value::Object(plain)).unwrap() == Value::Object(plain),
            heap.resolve_type_bases(Value::Object(array)).unwrap() == Value::Object(array)
        ]),
    );
    let original = heap
        .tuple(vec![
            Value::Object(
                heap.generic_alias(
                    Value::Object(heap.builtin_type(BuiltinType::List).unwrap()),
                    integer.clone(),
                    false,
                )
                .unwrap(),
            ),
            integer.clone(),
        ])
        .unwrap();
    let resolved = heap
        .resolve_type_bases(Value::Object(original))
        .unwrap()
        .object()
        .unwrap();
    out.insert(
        "resolved".into(),
        json!(
            heap.tuple_items(resolved)
                .unwrap()
                .into_iter()
                .map(|v| heap.type_metadata(v.object().unwrap()).unwrap().name)
                .collect::<Vec<_>>()
        ),
    );
    let parent = heap
        .type_object(TypeMetadata {
            name: "Parent".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    heap.set_attr(parent, "__orig_bases__", Value::Object(original))
        .unwrap();
    let child = heap
        .type_object(TypeMetadata {
            name: "Child".into(),
            module: "test".into(),
            bases: vec![parent],
        })
        .unwrap();
    let original_bases = get(&mut heap, module, "get_original_bases")
        .object()
        .unwrap();
    let parent_result = heap
        .call(
            original_bases,
            CallArgs {
                arguments: vec![Argument::Positional(Value::Object(parent))],
            },
        )
        .unwrap();
    let child_result = heap
        .call(
            original_bases,
            CallArgs {
                arguments: vec![Argument::Positional(Value::Object(child))],
            },
        )
        .unwrap();
    out.insert(
        "original_bases".into(),
        json!([
            parent_result.get().unwrap() == Value::Object(original),
            heap.tuple_items(child_result.get().unwrap().object().unwrap())
                .unwrap()
                == vec![Value::Object(parent)]
        ]),
    );
    let events = heap.list(vec![]).unwrap();
    let _events = heap.root(Value::Object(events)).unwrap();
    let callback = heap
        .function(NativeFunction {
            code: mro_call,
            environment: Some(heap.tuple(vec![Value::Object(events)]).unwrap()),
            metadata: FunctionMetadata {
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    let getter = heap
        .function(NativeFunction {
            code: mro_get,
            environment: Some(
                heap.tuple(vec![Value::Object(events), Value::Object(callback)])
                    .unwrap(),
            ),
            metadata: FunctionMetadata {
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    let property = heap
        .property(Value::Object(getter), Value::None, Value::None, Value::None)
        .unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "Proxy".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    heap.set_attr(class, "__mro_entries__", Value::Object(property))
        .unwrap();
    let base = heap.instance(class).unwrap();
    let bases = heap.list(vec![Value::Object(base), integer]).unwrap();
    let _bases = heap.root(Value::Object(bases)).unwrap();
    let result = heap
        .resolve_type_bases(Value::Object(bases))
        .unwrap()
        .object()
        .unwrap();
    out.insert(
        "mutation".into(),
        json!([
            heap.tuple_items(result)
                .unwrap()
                .into_iter()
                .map(|v| heap.type_metadata(v.object().unwrap()).unwrap().name)
                .collect::<Vec<_>>(),
            heap.list_items(events)
                .unwrap()
                .into_iter()
                .map(|v| {
                    let Value::Unicode(v) = v else {
                        panic!("event")
                    };
                    v.to_string()
                })
                .collect::<Vec<_>>(),
            heap.list_items(bases).unwrap()[1]
                == Value::Object(heap.builtin_type(BuiltinType::Str).unwrap())
        ]),
    );
    Json::Object(out)
}
#[test]
fn native_types_supported_names_and_base_resolution_match_cpython() {
    let mut expected: Json =
        serde_json::from_str(include_str!("fixtures/type_module_cpython314.json")).unwrap();
    // The CPython fixture has a C-ABI capsule provider. The native module does not.
    expected["all"]
        .as_array_mut()
        .unwrap()
        .retain(|name| name.as_str() != Some("CapsuleType"));
    assert_eq!(observations(), expected);
}
fn module(heap: &mut Heap) -> ObjectHandle {
    let module = heap.module("types").unwrap();
    heap.set_attr(module, "__name__", Value::from("types"))
        .unwrap();
    initialize_types(heap, Some(module), BoundCall::default()).unwrap();
    module
}
fn get(heap: &mut Heap, module: ObjectHandle, name: &str) -> Value {
    heap.get_attribute(Value::Object(module), name)
        .unwrap()
        .get()
        .unwrap()
}
#[test]
fn public_types_names_are_actual_identities_and_unfinished_names_fail_instead_of_fake_types() {
    let mut heap = Heap::new();
    let module = module(&mut heap);
    let _module = heap.root(Value::Object(module)).unwrap();
    for (name, kind) in [
        ("GenericAlias", BuiltinType::GenericAlias),
        ("GetSetDescriptorType",BuiltinType::GetSetDescriptor),
        ("UnionType", BuiltinType::Union),
        ("FunctionType", BuiltinType::Function),
        (
            "ClassMethodDescriptorType",
            BuiltinType::ClassMethodDescriptor,
        ),
        ("ModuleType", BuiltinType::Module),
        ("CodeType", BuiltinType::Code),
        ("NoneType", BuiltinType::NoneType),
        ("AsyncGeneratorType", BuiltinType::AsyncGenerator),
    ] {
        let class = heap.builtin_type(kind).unwrap();
        assert_eq!(get(&mut heap, module, name), Value::Object(class));
    }
    assert_eq!(
        get(&mut heap, module, "FunctionType"),
        get(&mut heap, module, "LambdaType")
    );
    let alias = heap
        .generic_alias(
            Value::Object(heap.builtin_type(BuiltinType::List).unwrap()),
            Value::Object(heap.builtin_type(BuiltinType::Int).unwrap()),
            false,
        )
        .unwrap();
    assert_eq!(
        get(&mut heap, module, "GenericAlias"),
        Value::Object(heap.type_of(&Value::Object(alias)).unwrap())
    );
    let capsule = heap
        .get_attribute(Value::Object(module), "CapsuleType")
        .err()
        .expect("CapsuleType is absent when there is no capsule provider");
    assert!(heap.error_matches(&capsule, BuiltinType::AttributeError).unwrap());
    for name in [
        "SimpleNamespace",
        "DynamicClassAttribute",
        "new_class",
        "prepare_class",
        "coroutine",
    ] {
        assert!(matches!(
            heap.get_attribute(Value::Object(module), name),
            Err(RuntimeError::Unsupported(_))
        ));
    }
    let names = get(&mut heap, module, "__all__").object().unwrap();
    let names = heap.list_items(names).unwrap();
    assert_eq!(names.len(), 32);
    assert!(names.contains(&Value::from("GetSetDescriptorType")));
    assert!(!names.contains(&Value::from("CapsuleType")));
    let function = get(&mut heap, module, "FunctionType").object().unwrap();
    assert!(matches!(
        heap.call(function, CallArgs::default()),
        Err(RuntimeError::TypeError(message)) if message == "function() missing required argument 'code' (pos 1)"
    ));
}
#[test]
fn resolve_bases_preserves_unchanged_identity_and_original_bases_reads_only_own_namespace() {
    let mut heap = Heap::new();
    let module = module(&mut heap);
    let _module = heap.root(Value::Object(module)).unwrap();
    let list = Value::Object(heap.builtin_type(BuiltinType::List).unwrap());
    let int = Value::Object(heap.builtin_type(BuiltinType::Int).unwrap());
    let plain = heap.list(vec![int.clone(), Value::from(1)]).unwrap();
    assert_eq!(
        heap.resolve_type_bases(Value::Object(plain)).unwrap(),
        Value::Object(plain)
    );
    let alias = Value::Object(
        heap.generic_alias(list.clone(), int.clone(), false)
            .unwrap(),
    );
    let original = heap.tuple(vec![alias, int.clone()]).unwrap();
    let result = heap
        .resolve_type_bases(Value::Object(original))
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(heap.tuple_items(result).unwrap(), vec![list, int]);
    let parent = heap
        .type_object(TypeMetadata {
            name: "Parent".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    heap.set_attr(parent, "__orig_bases__", Value::Object(original))
        .unwrap();
    let child = heap
        .type_object(TypeMetadata {
            name: "Child".into(),
            module: "test".into(),
            bases: vec![parent],
        })
        .unwrap();
    let function = get(&mut heap, module, "get_original_bases")
        .object()
        .unwrap();
    let result = heap
        .call(
            function,
            CallArgs {
                arguments: vec![Argument::Positional(Value::Object(child))],
            },
        )
        .unwrap();
    assert_eq!(
        heap.tuple_items(result.get().unwrap().object().unwrap())
            .unwrap(),
        vec![Value::Object(parent)]
    );
}
fn mro_get(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let env = heap.tuple_items(environment.unwrap())?;
    heap.list_append(env[0].object().unwrap(), Value::from("get"))?;
    heap.collect()?;
    Ok(env[1].clone())
}
fn mro_call(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let env = heap.tuple_items(environment.unwrap())?;
    heap.list_append(env[0].object().unwrap(), Value::from("call"))?;
    let bases = call.varargs[0].object().unwrap();
    heap.list_set(
        bases,
        1,
        Value::Object(heap.builtin_type(BuiltinType::Str)?),
    )?;
    heap.collect()?;
    Ok(Value::Object(heap.tuple(vec![Value::Object(
        heap.builtin_type(BuiltinType::List)?,
    )])?))
}
#[test]
fn resolve_bases_uses_two_property_reads_live_input_and_a_traced_original_result_snapshot() {
    let mut heap = Heap::new();
    let events = heap.list(vec![]).unwrap();
    let _events = heap.root(Value::Object(events)).unwrap();
    let callback = heap
        .function(NativeFunction {
            code: mro_call,
            environment: Some(heap.tuple(vec![Value::Object(events)]).unwrap()),
            metadata: FunctionMetadata {
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    let getter = heap
        .function(NativeFunction {
            code: mro_get,
            environment: Some(
                heap.tuple(vec![Value::Object(events), Value::Object(callback)])
                    .unwrap(),
            ),
            metadata: FunctionMetadata {
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    let property = heap
        .property(Value::Object(getter), Value::None, Value::None, Value::None)
        .unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "BaseProxy".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    heap.set_attr(class, "__mro_entries__", Value::Object(property))
        .unwrap();
    let instance = heap.instance(class).unwrap();
    let int = heap.builtin_type(BuiltinType::Int).unwrap();
    let bases = heap
        .list(vec![Value::Object(instance), Value::Object(int)])
        .unwrap();
    let _bases = heap.root(Value::Object(bases)).unwrap();
    let result = heap.resolve_type_bases(Value::Object(bases)).unwrap();
    assert_eq!(
        heap.tuple_items(result.object().unwrap()).unwrap(),
        vec![
            Value::Object(heap.builtin_type(BuiltinType::List).unwrap()),
            Value::Object(int)
        ]
    );
    assert_eq!(
        heap.list_items(events).unwrap(),
        vec![Value::from("get"), Value::from("get"), Value::from("call")]
    );
    assert_eq!(
        heap.list_items(bases).unwrap()[1],
        Value::Object(heap.builtin_type(BuiltinType::Str).unwrap())
    );
}
