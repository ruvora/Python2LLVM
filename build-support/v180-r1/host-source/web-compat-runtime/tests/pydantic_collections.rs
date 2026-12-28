use pyrustc_web_compat_runtime::*;

fn provider() -> (Heap, RootGuard) {
    let mut heap = Heap::new();
    heap.register_namespace(ModuleSpec {
        name: "pydantic_core".into(),
        filename: None,
        package: "pydantic_core".into(),
        search_paths: Some(Vec::new()),
    })
    .unwrap();
    heap.register_pydantic_core_module().unwrap();
    let module = heap.import_module("pydantic_core._pydantic_core").unwrap();
    (heap, module)
}

fn invoke(heap: &mut Heap, owner: &RootGuard, name: &str, values: Vec<Value>) -> RootGuard {
    let callable = heap.get_attribute(owner.get().unwrap(), name).unwrap();
    let mut call = CallArgs::default();
    for value in values {
        call.positional(value);
    }
    heap.call_value(callable.get().unwrap(), call).unwrap()
}

fn schema(heap: &mut Heap, module: &RootGuard, source: &str) -> RootGuard {
    invoke(heap, module, "from_json", vec![Value::from(source)])
}

#[test]
fn managed_set_preserves_real_set_results_and_indexed_errors() {
    let (mut heap, module) = provider();
    let raw = schema(
        &mut heap,
        &module,
        r#"{"type":"set","items_schema":{"type":"str"}}"#,
    );
    let validator = invoke(
        &mut heap,
        &module,
        "SchemaValidator",
        vec![raw.get().unwrap()],
    );
    let input = heap
        .list(vec![Value::from("a"), Value::from("b"), Value::from("a")])
        .unwrap();
    let output = invoke(
        &mut heap,
        &validator,
        "validate_python",
        vec![Value::Object(input)],
    );
    let set = output.get().unwrap().object().unwrap();
    assert_eq!(heap.kind(set).unwrap(), ObjectKind::Set);
    assert_eq!(heap.set_len(set).unwrap(), 2);
    assert!(heap.set_contains(set, &Value::from("a")).unwrap());
    assert!(heap.set_contains(set, &Value::from("b")).unwrap());
    let method = heap
        .get_attribute(validator.get().unwrap(), "validate_python")
        .unwrap();
    let bad = heap.list(vec![Value::from("a"), Value::from(1)]).unwrap();
    let mut call = CallArgs::default();
    call.positional(Value::Object(bad));
    let RuntimeError::Raised(error) = heap.call_value(method.get().unwrap(), call).err().unwrap()
    else {
        panic!("actual ValidationError");
    };
    let error_root = heap.root(Value::Object(error)).unwrap();
    let errors = invoke(&mut heap, &error_root, "errors", Vec::new());
    let items = heap
        .list_items(errors.get().unwrap().object().unwrap())
        .unwrap();
    let first = items[0].object().unwrap();
    assert_eq!(
        heap.dict_get(first, &Value::from("type")).unwrap(),
        Some(Value::from("string_type"))
    );
    let loc = heap
        .dict_get(first, &Value::from("loc"))
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(heap.tuple_items(loc).unwrap(), vec![Value::from(1)]);
    heap.clear_exception(error).unwrap();
}

#[test]
fn managed_typed_dict_keeps_extras_and_managed_url_children() {
    let (mut heap, module) = provider();
    let raw = schema(
        &mut heap,
        &module,
        r#"{"type":"typed-dict","computed_fields":[],"extra_behavior":"allow","config":{"extra_fields_behavior":"allow"},"fields":{"externalValue":{"type":"typed-dict-field","required":false,"schema":{"type":"nullable","schema":{"type":"url"}}}}}"#,
    );
    let validator = invoke(
        &mut heap,
        &module,
        "SchemaValidator",
        vec![raw.get().unwrap()],
    );
    let serializer = invoke(
        &mut heap,
        &module,
        "SchemaSerializer",
        vec![raw.get().unwrap()],
    );
    let object_class = heap.builtin_type(BuiltinType::Object).unwrap();
    let marker = heap.instance(object_class).unwrap();
    let input = heap.dict().unwrap();
    heap.dict_set(
        input,
        Value::from("externalValue"),
        Value::from("https://example.com"),
    )
    .unwrap();
    heap.dict_set(input, Value::from("marker"), Value::Object(marker))
        .unwrap();
    let output = invoke(
        &mut heap,
        &validator,
        "validate_python",
        vec![Value::Object(input)],
    );
    let dict = output.get().unwrap().object().unwrap();
    assert_eq!(
        heap.dict_get(dict, &Value::from("marker")).unwrap(),
        Some(Value::Object(marker))
    );
    let url = heap
        .dict_get(dict, &Value::from("externalValue"))
        .unwrap()
        .unwrap();
    assert_eq!(
        heap.type_metadata(heap.type_of(&url).unwrap())
            .unwrap()
            .name,
        "Url"
    );
    // The actual arbitrary extra is retained in Python mode, not projected.
    let copied = invoke(
        &mut heap,
        &serializer,
        "to_python",
        vec![output.get().unwrap()],
    );
    assert_eq!(
        heap.dict_get(
            copied.get().unwrap().object().unwrap(),
            &Value::from("marker")
        )
        .unwrap(),
        Some(Value::Object(marker))
    );
    heap.dict_remove(dict, &Value::from("marker")).unwrap();
    heap.dict_set(dict, Value::from("extra"), Value::None)
        .unwrap();
    let method = heap
        .get_attribute(serializer.get().unwrap(), "to_python")
        .unwrap();
    let mut call = CallArgs::default();
    call.positional(output.get().unwrap());
    call.keyword("mode", Value::from("json"));
    call.keyword("exclude_none", Value::Bool(true));
    let json = heap.call_value(method.get().unwrap(), call).unwrap();
    let json = json.get().unwrap().object().unwrap();
    assert_eq!(
        heap.dict_get(json, &Value::from("externalValue")).unwrap(),
        Some(Value::from("https://example.com/"))
    );
    assert_eq!(heap.dict_get(json, &Value::from("extra")).unwrap(), None);
}

#[test]
fn enum_plan_traces_supplied_class_and_members_through_collection() {
    let (mut heap, module) = provider();
    let (validator, serializer, member) = heap
        .native_host_scope(|heap| {
            let object = heap.builtin_type(BuiltinType::Object).unwrap();
            // core_schema.enum_schema also accepts a caller-supplied ordinary class
            // with value-bearing members; genuine stock Enum is covered by source.
            let class = heap
                .type_object(TypeMetadata {
                    name: "SuppliedMember".into(),
                    module: "test".into(),
                    bases: vec![object],
                })
                .unwrap();
            heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type).unwrap()))
                .unwrap();
            let member = heap.instance(class).unwrap();
            heap.set_attr(member, "value", Value::from("query"))
                .unwrap();
            let raw = schema(heap, &module, r#"{"type":"enum","metadata":{}}"#);
            let schema = raw.get().unwrap().object().unwrap();
            heap.dict_set(schema, Value::from("cls"), Value::Object(class))
                .unwrap();
            let members = heap.list(vec![Value::Object(member)]).unwrap();
            heap.dict_set(schema, Value::from("members"), Value::Object(members))
                .unwrap();
            let validator = invoke(heap, &module, "SchemaValidator", vec![raw.get().unwrap()]);
            let serializer = invoke(heap, &module, "SchemaSerializer", vec![raw.get().unwrap()]);
            drop(raw);
            Ok((validator, serializer, member))
        })
        .unwrap();
    heap.collect().unwrap();
    let result = invoke(
        &mut heap,
        &validator,
        "validate_python",
        vec![Value::from("query")],
    );
    assert_eq!(result.get().unwrap(), Value::Object(member));
    let method = heap
        .get_attribute(serializer.get().unwrap(), "to_python")
        .unwrap();
    let mut call = CallArgs::default();
    call.positional(result.get().unwrap());
    call.keyword("mode", Value::from("json"));
    assert_eq!(
        heap.call_value(method.get().unwrap(), call)
            .unwrap()
            .get()
            .unwrap(),
        Value::from("query")
    );
}

#[test]
fn managed_set_and_enum_strict_precedence_includes_validator_config() {
    fn accepts(heap: &mut Heap, validator: &RootGuard, input: Value, strict: Option<bool>) -> bool {
        let method = heap
            .get_attribute(validator.get().unwrap(), "isinstance_python")
            .unwrap();
        let mut call = CallArgs::default();
        call.positional(input);
        if let Some(strict) = strict {
            call.keyword("strict", Value::Bool(strict));
        }
        heap.call_value(method.get().unwrap(), call)
            .unwrap()
            .get()
            .unwrap()
            == Value::Bool(true)
    }
    let (mut heap, module) = provider();
    let strict = schema(&mut heap, &module, r#"{"strict":true}"#);
    let lax = schema(&mut heap, &module, r#"{"strict":false}"#);
    let raw = schema(
        &mut heap,
        &module,
        r#"{"type":"set","items_schema":{"type":"int"}}"#,
    );
    let strict_set = invoke(
        &mut heap,
        &module,
        "SchemaValidator",
        vec![raw.get().unwrap(), strict.get().unwrap()],
    );
    let integers = Value::Object(heap.list(vec![Value::from(1)]).unwrap());
    let floats = Value::Object(heap.list(vec![Value::Float(1.0)]).unwrap());
    assert!(!accepts(&mut heap, &strict_set, integers.clone(), None));
    assert!(accepts(&mut heap, &strict_set, floats.clone(), Some(false)));
    heap.dict_set(
        raw.get().unwrap().object().unwrap(),
        Value::from("strict"),
        Value::Bool(false),
    )
    .unwrap();
    let lax_set = invoke(
        &mut heap,
        &module,
        "SchemaValidator",
        vec![raw.get().unwrap(), strict.get().unwrap()],
    );
    assert!(accepts(&mut heap, &lax_set, integers.clone(), None));
    // Container strict=False does not relax config strictness of its items.
    assert!(!accepts(&mut heap, &lax_set, floats, None));
    assert!(!accepts(&mut heap, &lax_set, integers.clone(), Some(true)));
    heap.dict_set(
        raw.get().unwrap().object().unwrap(),
        Value::from("strict"),
        Value::Bool(true),
    )
    .unwrap();
    let node_strict_set = invoke(
        &mut heap,
        &module,
        "SchemaValidator",
        vec![raw.get().unwrap(), lax.get().unwrap()],
    );
    assert!(!accepts(
        &mut heap,
        &node_strict_set,
        integers.clone(),
        None
    ));
    assert!(accepts(&mut heap, &node_strict_set, integers, Some(false)));

    let class = heap
        .type_object(TypeMetadata {
            name: "SuppliedStrictMember".into(),
            module: "test".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
        })
        .unwrap();
    heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type).unwrap()))
        .unwrap();
    let member = heap.instance(class).unwrap();
    heap.set_attr(member, "value", Value::from("query"))
        .unwrap();
    let raw = schema(&mut heap, &module, r#"{"type":"enum"}"#);
    let source = raw.get().unwrap().object().unwrap();
    heap.dict_set(source, Value::from("cls"), Value::Object(class))
        .unwrap();
    let members = heap.list(vec![Value::Object(member)]).unwrap();
    heap.dict_set(source, Value::from("members"), Value::Object(members))
        .unwrap();
    let strict_enum = invoke(
        &mut heap,
        &module,
        "SchemaValidator",
        vec![raw.get().unwrap(), strict.get().unwrap()],
    );
    assert!(!accepts(
        &mut heap,
        &strict_enum,
        Value::from("query"),
        None
    ));
    assert!(accepts(
        &mut heap,
        &strict_enum,
        Value::Object(member),
        None
    ));
    assert!(accepts(
        &mut heap,
        &strict_enum,
        Value::from("query"),
        Some(false)
    ));
    heap.dict_set(source, Value::from("strict"), Value::Bool(false))
        .unwrap();
    let lax_enum = invoke(
        &mut heap,
        &module,
        "SchemaValidator",
        vec![raw.get().unwrap(), strict.get().unwrap()],
    );
    assert!(accepts(&mut heap, &lax_enum, Value::from("query"), None));
    assert!(!accepts(
        &mut heap,
        &lax_enum,
        Value::from("query"),
        Some(true)
    ));
    heap.dict_set(source, Value::from("strict"), Value::Bool(true))
        .unwrap();
    let node_strict_enum = invoke(
        &mut heap,
        &module,
        "SchemaValidator",
        vec![raw.get().unwrap(), lax.get().unwrap()],
    );
    assert!(!accepts(
        &mut heap,
        &node_strict_enum,
        Value::from("query"),
        None
    ));
    assert!(accepts(
        &mut heap,
        &node_strict_enum,
        Value::from("query"),
        Some(false)
    ));
}
