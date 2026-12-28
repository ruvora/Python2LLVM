use pyrustc_web_compat_runtime::{
    BoundCall, FunctionMetadata, NativeFunction, ObjectHandle, RuntimeResult, Signature,
};
use pyrustc_web_compat_runtime::{CallArgs, Heap, ModuleSpec, RootGuard, RuntimeError, Value};

const MODULE: &str = "pydantic_core._pydantic_core";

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
    let module = heap.import_module(MODULE).unwrap();
    (heap, module)
}

fn call(heap: &mut Heap, owner: &RootGuard, name: &str, values: Vec<Value>) -> RootGuard {
    let function = heap.get_attribute(owner.get().unwrap(), name).unwrap();
    let mut args = CallArgs::default();
    for value in values {
        args.positional(value);
    }
    heap.call_value(function.get().unwrap(), args).unwrap()
}

fn json(heap: &mut Heap, module: &RootGuard, source: &str) -> RootGuard {
    call(heap, module, "from_json", vec![Value::from(source)])
}

#[test]
fn compiled_schema_validates_serializes_and_reports_structured_errors() {
    let (mut heap, module) = provider();
    let schema = json(
        &mut heap,
        &module,
        r#"{
        "type":"typed-dict","strict":true,"extra_behavior":"forbid","fields":{
            "name":{"type":"typed-dict-field","schema":{"type":"str","strict":true,"min_length":2}},
            "items":{"type":"typed-dict-field","schema":{"type":"list","strict":true,"items_schema":{"type":"int","strict":true,"ge":0}}}
        }
    }"#,
    );
    let config = json(&mut heap, &module, r#"{"title":"Inventory"}"#);
    let validator = call(
        &mut heap,
        &module,
        "SchemaValidator",
        vec![schema.get().unwrap(), config.get().unwrap()],
    );
    let serializer = call(
        &mut heap,
        &module,
        "SchemaSerializer",
        vec![schema.get().unwrap()],
    );
    heap.collect().unwrap();
    let valid_json = r#"{"name":"🙂한","items":[0,1361129467683753853853498429727072845824]}"#;
    let valid = call(
        &mut heap,
        &validator,
        "validate_json",
        vec![Value::from(valid_json)],
    );
    assert_eq!(
        call(
            &mut heap,
            &serializer,
            "to_json",
            vec![valid.get().unwrap()]
        )
        .get()
        .unwrap(),
        Value::from(valid_json.as_bytes().to_vec())
    );

    let invalid = json(
        &mut heap,
        &module,
        r#"{"name":"x","items":[-1,"oops"],"other":3}"#,
    );
    assert_eq!(
        call(
            &mut heap,
            &validator,
            "isinstance_python",
            vec![invalid.get().unwrap()]
        )
        .get()
        .unwrap(),
        Value::Bool(false)
    );
    let function = heap
        .get_attribute(validator.get().unwrap(), "validate_python")
        .unwrap();
    let mut args = CallArgs::default();
    args.positional(invalid.get().unwrap());
    let error = heap
        .call_value(function.get().unwrap(), args)
        .err()
        .expect("invalid input");
    let RuntimeError::Raised(handle) = error else {
        panic!("expected actual ValidationError: {error:?}")
    };
    let root = heap.root(Value::Object(handle)).unwrap();
    let class = heap.type_of(&root.get().unwrap()).unwrap();
    assert_eq!(heap.type_metadata(class).unwrap().name, "ValidationError");
    assert_eq!(
        heap.get_attribute(root.get().unwrap(), "title")
            .unwrap()
            .get()
            .unwrap(),
        Value::from("Inventory")
    );
    assert_eq!(
        call(&mut heap, &root, "error_count", Vec::new())
            .get()
            .unwrap(),
        Value::from(4_i64)
    );
    let errors = call(&mut heap, &root, "errors", Vec::new());
    let items = heap
        .list_items(errors.get().unwrap().object().unwrap())
        .unwrap();
    let second = items[1].object().unwrap();
    assert_eq!(
        heap.dict_get(second, &Value::from("type")).unwrap(),
        Some(Value::from("greater_than_equal"))
    );
    let loc = heap
        .dict_get(second, &Value::from("loc"))
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(
        heap.tuple_items(loc).unwrap(),
        vec![Value::from("items"), Value::from(0_i64)]
    );
    let encoded = call(&mut heap, &root, "json", Vec::new()).get().unwrap();
    let Value::Unicode(encoded) = encoded else {
        panic!("expected JSON text")
    };
    let table: serde_json::Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(table[0]["type"], "string_too_short");
    assert_eq!(table[1]["ctx"]["ge"], 0);
    assert_eq!(table[2]["type"], "int_type");
    assert_eq!(table[3]["type"], "extra_forbidden");
    heap.clear_exception(handle).unwrap();
}

#[test]
fn pydantic_values_hold_real_references_through_collection() {
    let (mut heap, module) = provider();
    let value = json(&mut heap, &module, r#"{"deep":[1,2]}"#);
    let object = value.get().unwrap();
    let some = call(&mut heap, &module, "Some", vec![object.clone()]);
    drop(value);
    heap.collect().unwrap();
    assert_eq!(
        heap.get_attribute(some.get().unwrap(), "value")
            .unwrap()
            .get()
            .unwrap(),
        object
    );
    assert_eq!(
        call(&mut heap, &some, "__repr__", Vec::new())
            .get()
            .unwrap(),
        Value::from("Some({'deep': [1, 2]})")
    );
    let undefined = heap
        .get_attribute(module.get().unwrap(), "PydanticUndefined")
        .unwrap();
    assert_eq!(
        call(&mut heap, &undefined, "__copy__", Vec::new())
            .get()
            .unwrap(),
        undefined.get().unwrap()
    );
    assert_eq!(
        call(&mut heap, &undefined, "__reduce__", Vec::new())
            .get()
            .unwrap(),
        Value::from("PydanticUndefined")
    );
}

#[test]
fn schema_gather_retains_definition_identity_and_marks_shared_references() {
    let (mut heap, module) = provider();
    let gather = heap
        .get_attribute(module.get().unwrap(), "_schema_gather")
        .unwrap();
    let reference = json(
        &mut heap,
        &module,
        r#"{"type":"definition-ref","schema_ref":"Item"}"#,
    );
    let definitions = json(
        &mut heap,
        &module,
        r#"{"Item":{"type":"int","metadata":{"pydantic_internal_union_discriminator":"kind"}}}"#,
    );
    let result = call(
        &mut heap,
        &gather,
        "gather_schemas_for_cleaning",
        vec![reference.get().unwrap(), definitions.get().unwrap()],
    );
    let values = heap
        .tuple_items(result.get().unwrap().object().unwrap())
        .unwrap();
    assert_eq!(
        heap.dict_get(values[0].object().unwrap(), &Value::from("Item"))
            .unwrap(),
        Some(reference.get().unwrap())
    );
    assert_eq!(
        heap.list_items(values[1].object().unwrap()).unwrap().len(),
        1
    );

    let chain = json(&mut heap, &module, r#"{"type":"chain"}"#);
    let refs = heap
        .list(vec![reference.get().unwrap(), reference.get().unwrap()])
        .unwrap();
    heap.dict_set(
        chain.get().unwrap().object().unwrap(),
        Value::from("steps"),
        Value::Object(refs),
    )
    .unwrap();
    let result = call(
        &mut heap,
        &gather,
        "gather_schemas_for_cleaning",
        vec![chain.get().unwrap(), definitions.get().unwrap()],
    );
    let values = heap
        .tuple_items(result.get().unwrap().object().unwrap())
        .unwrap();
    assert_eq!(
        heap.dict_get(values[0].object().unwrap(), &Value::from("Item"))
            .unwrap(),
        Some(Value::None)
    );
    assert_eq!(
        heap.list_items(values[1].object().unwrap()).unwrap().len(),
        1
    );
}

#[test]
fn native_urls_normalize_hosts_authorities_and_queries() {
    let (mut heap, module) = provider();
    let url = call(
        &mut heap,
        &module,
        "Url",
        vec![Value::from("https://пример.рф:443?q=a+b")],
    );
    assert_eq!(
        call(&mut heap, &url, "__str__", vec![]).get().unwrap(),
        Value::from("https://xn--e1afmkfd.xn--p1ai/?q=a+b")
    );
    assert_eq!(
        call(&mut heap, &url, "unicode_host", vec![]).get().unwrap(),
        Value::from("пример.рф")
    );
    assert_eq!(
        call(&mut heap, &url, "unicode_string", vec![])
            .get()
            .unwrap(),
        Value::from("https://пример.рф/?q=a+b")
    );
    assert_eq!(
        heap.get_attribute(url.get().unwrap(), "port")
            .unwrap()
            .get()
            .unwrap(),
        Value::from(443_i64)
    );
    let output = call(&mut heap, &url, "query_params", vec![]);
    let pairs = heap
        .list_items(output.get().unwrap().object().unwrap())
        .unwrap();
    assert_eq!(
        heap.tuple_items(pairs[0].object().unwrap()).unwrap(),
        vec![Value::from("q"), Value::from("a b")]
    );

    let multi = call(
        &mut heap,
        &module,
        "MultiHostUrl",
        vec![Value::from("postgres://u:p@one:5432,two:5433/db?pool=3")],
    );
    let hosts = call(&mut heap, &multi, "hosts", vec![]);
    let values = heap
        .list_items(hosts.get().unwrap().object().unwrap())
        .unwrap();
    assert_eq!(
        heap.dict_get(values[0].object().unwrap(), &Value::from("username"))
            .unwrap(),
        Some(Value::from("u"))
    );
    assert_eq!(
        heap.dict_get(values[1].object().unwrap(), &Value::from("port"))
            .unwrap(),
        Some(Value::from(5433_i64))
    );
    assert_eq!(
        call(&mut heap, &multi, "__str__", vec![]).get().unwrap(),
        Value::from("postgres://u:p@one:5432,two:5433/db?pool=3")
    );
}

#[test]
fn native_custom_and_known_errors_render_context() {
    let (mut heap, module) = provider();
    let context = json(&mut heap, &module, r#"{"ge":3,"x":4}"#);
    let known = call(
        &mut heap,
        &module,
        "PydanticKnownError",
        vec![Value::from("greater_than_equal"), context.get().unwrap()],
    );
    assert_eq!(
        call(&mut heap, &known, "message", vec![]).get().unwrap(),
        Value::from("Input should be greater than or equal to 3")
    );
    assert_eq!(
        heap.get_attribute(known.get().unwrap(), "context")
            .unwrap()
            .get()
            .unwrap(),
        context.get().unwrap()
    );
    let custom = call(
        &mut heap,
        &module,
        "PydanticCustomError",
        vec![
            Value::from("thing"),
            Value::from("Oops {x}"),
            context.get().unwrap(),
        ],
    );
    assert_eq!(
        call(&mut heap, &custom, "message", vec![]).get().unwrap(),
        Value::from("Oops 4")
    );
}

#[test]
fn scalar_coercion_and_call_strictness_match_the_pinned_core() {
    let (mut heap, module) = provider();
    let schema = json(
        &mut heap,
        &module,
        r#"{"type":"list","items_schema":{"type":"int","strict":true}}"#,
    );
    let validator = call(
        &mut heap,
        &module,
        "SchemaValidator",
        vec![schema.get().unwrap()],
    );
    let validate = heap
        .get_attribute(validator.get().unwrap(), "validate_python")
        .unwrap();
    let value = json(&mut heap, &module, r#"[" 001.0 ",true,1.0]"#);
    let mut args = CallArgs::default();
    args.positional(value.get().unwrap());
    assert!(matches!(
        heap.call_value(validate.get().unwrap(), args),
        Err(RuntimeError::Raised(_))
    ));

    let mut args = CallArgs::default();
    args.positional(value.get().unwrap());
    args.keyword("strict", Value::Bool(false));
    let result = heap.call_value(validate.get().unwrap(), args).unwrap();
    assert_eq!(
        heap.list_items(result.get().unwrap().object().unwrap())
            .unwrap(),
        vec![Value::from(1_i64); 3]
    );

    let schema = json(&mut heap, &module, r#"{"type":"bool"}"#);
    let validator = call(
        &mut heap,
        &module,
        "SchemaValidator",
        vec![schema.get().unwrap()],
    );
    assert_eq!(
        call(
            &mut heap,
            &validator,
            "validate_python",
            vec![Value::from("No")]
        )
        .get()
        .unwrap(),
        Value::Bool(false),
    );
}

#[test]
fn decimal_schema_requires_the_canonical_stdlib_decimal_module() {
    let (mut heap, module) = provider();
    let schema = json(&mut heap, &module, r#"{"type":"decimal","ge":0}"#);
    let class = heap
        .get_attribute(module.get().unwrap(), "SchemaValidator")
        .unwrap();
    let mut args = CallArgs::default();
    args.positional(schema.get().unwrap());
    let error = heap
        .call_value(class.get().unwrap(), args)
        .err()
        .expect("requires the actual decimal stdlib module");
    let RuntimeError::Raised(handle) = error else {
        panic!("{error:?}")
    };
    let exception = heap.root(Value::Object(handle)).unwrap();
    let class = heap.type_of(&exception.get().unwrap()).unwrap();
    assert_eq!(
        heap.type_metadata(class).unwrap().name,
        "ModuleNotFoundError"
    );
    assert!(
        heap.exception_info(handle)
            .unwrap()
            .message
            .contains("decimal")
    );
    heap.clear_exception(handle).unwrap();
}

#[test]
fn recursive_definition_graph_validates_nested_lists_and_maps() {
    let (mut heap, module) = provider();
    let schema = json(
        &mut heap,
        &module,
        r#"{
        "type":"definitions",
        "schema":{"type":"definition-ref","schema_ref":"Tree"},
        "definitions":[{"type":"union","ref":"Tree","choices":[
            {"type":"int"},
            {"type":"list","items_schema":{"type":"definition-ref","schema_ref":"Tree"}},
            {"type":"dict","keys_schema":{"type":"str"},"values_schema":{"type":"definition-ref","schema_ref":"Tree"}}
        ]}]
    }"#,
    );
    let validator = call(
        &mut heap,
        &module,
        "SchemaValidator",
        vec![schema.get().unwrap()],
    );
    let serializer = call(
        &mut heap,
        &module,
        "SchemaSerializer",
        vec![schema.get().unwrap()],
    );
    drop(schema);
    heap.collect().unwrap();
    let value = call(
        &mut heap,
        &validator,
        "validate_json",
        vec![Value::from(r#"{"node":["1",["2",3]],"empty":{}}"#)],
    );
    let encoded = call(
        &mut heap,
        &serializer,
        "to_json",
        vec![value.get().unwrap()],
    );
    assert_eq!(
        encoded.get().unwrap(),
        Value::from(br#"{"node":[1,[2,3]],"empty":{}}"#.to_vec())
    );

    let cyclic = heap.dict().unwrap();
    let _cyclic = heap.root(Value::Object(cyclic)).unwrap();
    heap.dict_set(cyclic, Value::from("again"), Value::Object(cyclic))
        .unwrap();
    let validate = heap
        .get_attribute(validator.get().unwrap(), "validate_python")
        .unwrap();
    let mut args = CallArgs::default();
    args.positional(Value::Object(cyclic));
    let error = heap
        .call_value(validate.get().unwrap(), args)
        .err()
        .expect("recursive native value");
    let RuntimeError::Raised(error) = error else {
        panic!("{error:?}")
    };
    let error = heap.root(Value::Object(error)).unwrap();
    let errors = call(&mut heap, &error, "errors", vec![]);
    let rows = heap
        .list_items(errors.get().unwrap().object().unwrap())
        .unwrap();
    let recursive = rows.last().unwrap().object().unwrap();
    assert_eq!(
        heap.dict_get(recursive, &Value::from("type")).unwrap(),
        Some(Value::from("recursion_loop"))
    );
    assert_eq!(
        heap.dict_get(recursive, &Value::from("input")).unwrap(),
        Some(Value::Object(cyclic))
    );
}

#[test]
fn unions_choose_exact_values_and_dictionary_errors_keep_key_locations() {
    let (mut heap, module) = provider();
    for (mode, expected) in [
        ("smart", Value::from("7")),
        ("left_to_right", Value::from(7_i64)),
    ] {
        let schema = json(
            &mut heap,
            &module,
            &format!(
                r#"{{"type":"union","mode":"{mode}","choices":[{{"type":"int"}},{{"type":"str"}}]}}"#
            ),
        );
        let validator = call(
            &mut heap,
            &module,
            "SchemaValidator",
            vec![schema.get().unwrap()],
        );
        let result = call(
            &mut heap,
            &validator,
            "validate_python",
            vec![Value::from("7")],
        );
        assert_eq!(result.get().unwrap(), expected);
    }
    let schema = json(
        &mut heap,
        &module,
        r#"{"type":"dict","keys_schema":{"type":"int"},"values_schema":{"type":"list","items_schema":{"type":"int"}}}"#,
    );
    let validator = call(
        &mut heap,
        &module,
        "SchemaValidator",
        vec![schema.get().unwrap()],
    );
    let serializer = call(
        &mut heap,
        &module,
        "SchemaSerializer",
        vec![schema.get().unwrap()],
    );
    let value = call(
        &mut heap,
        &validator,
        "validate_json",
        vec![Value::from(r#"{"07":["2",3]}"#)],
    );
    let dictionary = value.get().unwrap().object().unwrap();
    assert!(
        heap.dict_get(dictionary, &Value::from(7_i64))
            .unwrap()
            .is_some()
    );
    let encoded = call(
        &mut heap,
        &serializer,
        "to_json",
        vec![value.get().unwrap()],
    );
    assert_eq!(
        encoded.get().unwrap(),
        Value::from(br#"{"7":[2,3]}"#.to_vec())
    );

    let validate = heap
        .get_attribute(validator.get().unwrap(), "validate_json")
        .unwrap();
    let mut args = CallArgs::default();
    args.positional(Value::from(r#"{"bad":["no"]}"#));
    let error = heap
        .call_value(validate.get().unwrap(), args)
        .err()
        .expect("invalid dictionary");
    let RuntimeError::Raised(error) = error else {
        panic!("{error:?}")
    };
    let error = heap.root(Value::Object(error)).unwrap();
    let output = call(&mut heap, &error, "json", vec![]);
    let Value::Unicode(output) = output.get().unwrap() else {
        panic!("expected JSON errors")
    };
    let table: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(table[0]["loc"], serde_json::json!(["bad", "[key]"]));
    assert_eq!(table[1]["loc"], serde_json::json!(["bad", 0]));
}

#[test]
fn smart_model_union_prefers_the_branch_with_more_valid_fields() {
    use pyrustc_web_compat_runtime::{BuiltinType, TypeMetadata};

    let (mut heap, module) = provider();
    let schema = json(
        &mut heap,
        &module,
        r#"{"type":"union","choices":[
        {"type":"model","schema":{"type":"model-fields","fields":{
            "name":{"type":"model-field","schema":{"type":"str"}}
        }}},
        {"type":"model","schema":{"type":"model-fields","fields":{
            "name":{"type":"model-field","schema":{"type":"str"}},
            "count":{"type":"model-field","schema":{"type":"int"}}
        }}}
    ]}"#,
    );
    let values = heap
        .dict_get(
            schema.get().unwrap().object().unwrap(),
            &Value::from("choices"),
        )
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    let choices = heap.list_items(values).unwrap();
    let mut classes = Vec::new();
    for (choice, name) in choices.into_iter().zip(["Sparse", "Full"]) {
        let class = heap
            .type_object(TypeMetadata {
                name: name.into(),
                module: "test".into(),
                bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
            })
            .unwrap();
        heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type).unwrap()))
            .unwrap();
        heap.dict_set(
            choice.object().unwrap(),
            Value::from("cls"),
            Value::Object(class),
        )
        .unwrap();
        classes.push(class);
    }
    let validator = call(
        &mut heap,
        &module,
        "SchemaValidator",
        vec![schema.get().unwrap()],
    );
    let valid = call(
        &mut heap,
        &validator,
        "validate_json",
        vec![Value::from(r#"{"name":"x","count":"1"}"#)],
    );
    let value = valid.get().unwrap();
    assert_eq!(heap.type_of(&value).unwrap(), classes[1]);
    assert_eq!(
        heap.get_attribute(value.clone(), "count")
            .unwrap()
            .get()
            .unwrap(),
        Value::from(1_i64)
    );
    assert_eq!(
        call(
            &mut heap,
            &validator,
            "validate_python",
            vec![value.clone()]
        )
        .get()
        .unwrap(),
        value
    );
}

fn serialize_mode(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let [value, info] = args.varargs.as_slice() else {
        panic!("the actual callback needs both original value and serialization info");
    };
    let mode = heap.get_attribute(info.clone(), "mode")?.get()?;
    if mode == Value::from("python") {
        return Ok(value.clone());
    }
    let by_alias = heap.get_attribute(info.clone(), "by_alias")?.get()?;
    Ok(Value::from(if by_alias == Value::Bool(true) {
        "json alias"
    } else {
        "json"
    }))
}

#[test]
fn compiled_plain_serializer_calls_through_python_value_and_info_abi() {
    let (mut heap, module) = provider();
    let schema = json(
        &mut heap,
        &module,
        r#"{"type":"any","serialization":{"type":"function-plain","info_arg":true}}"#,
    );
    let override_ = heap
        .dict_get(
            schema.get().unwrap().object().unwrap(),
            &Value::from("serialization"),
        )
        .unwrap()
        .unwrap();
    let function = heap
        .builtin_function(NativeFunction {
            code: serialize_mode,
            environment: None,
            metadata: FunctionMetadata {
                name: "serialize_mode".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.dict_set(
        override_.object().unwrap(),
        Value::from("function"),
        Value::Object(function),
    )
    .unwrap();

    let serializer = call(
        &mut heap,
        &module,
        "SchemaSerializer",
        vec![schema.get().unwrap()],
    );
    drop(schema);
    heap.collect().unwrap();
    let input = json(&mut heap, &module, r#"[1,2]"#);
    let value = input.get().unwrap();
    assert_eq!(
        call(&mut heap, &serializer, "to_python", vec![value.clone()])
            .get()
            .unwrap(),
        value
    );
    let encode = heap
        .get_attribute(serializer.get().unwrap(), "to_json")
        .unwrap();
    let mut args = CallArgs::default();
    args.positional(value);
    args.keyword("by_alias", Value::Bool(true));
    assert_eq!(
        heap.call_value(encode.get().unwrap(), args)
            .unwrap()
            .get()
            .unwrap(),
        Value::from(br#""json alias""#.to_vec())
    );

    let schema = json(
        &mut heap,
        &module,
        r#"{"type":"any","serialization":{"type":"to-string"}}"#,
    );
    let serializer = call(
        &mut heap,
        &module,
        "SchemaSerializer",
        vec![schema.get().unwrap()],
    );
    let url = call(
        &mut heap,
        &module,
        "Url",
        vec![Value::from("https://example.test")],
    );
    assert_eq!(
        call(&mut heap, &serializer, "to_json", vec![url.get().unwrap()])
            .get()
            .unwrap(),
        Value::from(br#""https://example.test/""#.to_vec())
    );
    assert_eq!(
        call(
            &mut heap,
            &serializer,
            "to_python",
            vec![url.get().unwrap()]
        )
        .get()
        .unwrap(),
        url.get().unwrap()
    );
}

#[test]
fn validation_error_factory_keeps_original_input_and_custom_context() {
    let (mut heap, module) = provider();
    let lines = json(
        &mut heap,
        &module,
        r#"[{"type":"missing","loc":["body","name"],"input":{}},{"loc":["body",0],"input":[1,2]}]"#,
    );
    let items = heap
        .list_items(lines.get().unwrap().object().unwrap())
        .unwrap();
    let first_input = heap
        .dict_get(items[0].object().unwrap(), &Value::from("input"))
        .unwrap()
        .unwrap();
    let detail_context = json(&mut heap, &module, r#"{"x":2}"#);
    let custom = call(
        &mut heap,
        &module,
        "PydanticCustomError",
        vec![
            Value::from("my_error"),
            Value::from("Oops {x}"),
            detail_context.get().unwrap(),
        ],
    );
    heap.dict_set(
        items[1].object().unwrap(),
        Value::from("type"),
        custom.get().unwrap(),
    )
    .unwrap();
    let class = heap
        .get_attribute(module.get().unwrap(), "ValidationError")
        .unwrap();
    let error = call(
        &mut heap,
        &class,
        "from_exception_data",
        vec![Value::from("Field required"), lines.get().unwrap()],
    );
    let context = detail_context.get().unwrap();
    drop(lines);
    drop(custom);
    drop(detail_context);
    heap.collect().unwrap();

    let errors = call(&mut heap, &error, "errors", vec![]);
    let items = heap
        .list_items(errors.get().unwrap().object().unwrap())
        .unwrap();
    let first = items[0].object().unwrap();
    let second = items[1].object().unwrap();
    assert_eq!(
        heap.dict_get(first, &Value::from("input")).unwrap(),
        Some(first_input)
    );
    assert_eq!(
        heap.dict_get(first, &Value::from("msg")).unwrap(),
        Some(Value::from("Field required"))
    );
    assert_eq!(
        heap.dict_get(first, &Value::from("url")).unwrap(),
        Some(Value::from("https://errors.pydantic.dev/2.14/v/missing"))
    );
    assert_eq!(
        heap.dict_get(second, &Value::from("ctx")).unwrap(),
        Some(context)
    );
    assert_eq!(
        heap.dict_get(second, &Value::from("msg")).unwrap(),
        Some(Value::from("Oops 2"))
    );
    assert_eq!(heap.dict_get(second, &Value::from("url")).unwrap(), None);
    let encoded = call(&mut heap, &error, "json", vec![]);
    let Value::Unicode(encoded) = encoded.get().unwrap() else {
        panic!("expected JSON text")
    };
    let encoded: serde_json::Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(encoded[0]["loc"], serde_json::json!(["body", "name"]));
    assert_eq!(encoded[1]["ctx"], serde_json::json!({"x": 2}));
}

fn serialize_model_name(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let [owner, value, info] = args.varargs.as_slice() else {
        panic!("expected owner, value and serialization info")
    };
    let environment = environment.expect("serializer call counter");
    assert_eq!(heap.get_attr(environment, "called")?, None);
    heap.set_attr(environment, "called", Value::Bool(true))?;
    let field = heap.get_attribute(info.clone(), "field_name")?;
    let labels = heap.get_attribute(owner.clone(), "labels")?;
    let labels = heap.list_items(labels.get()?.object().expect("labels list"))?;
    let field = pyrustc_web_compat_runtime::string_value(heap, &field.get()?)?;
    let value = pyrustc_web_compat_runtime::string_value(heap, value)?;
    Ok(Value::from(format!("{field}:{value}:{}", labels.len())))
}

fn strip_model_name(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let [value] = args.varargs.as_slice() else {
        panic!("expected received model field value")
    };
    let original = pyrustc_web_compat_runtime::string_value(heap, value)?;
    let stripped = original.trim();
    if stripped.is_empty() {
        let error = heap.builtin_exception(
            pyrustc_web_compat_runtime::BuiltinType::ValueError,
            vec![Value::from("name cannot be blank")],
            None,
        )?;
        return Err(heap.raise(error)?);
    }
    Ok(Value::from(stripped))
}

#[test]
fn model_schema_allocates_real_instances_with_aliases_and_per_call_factories() {
    use pyrustc_web_compat_runtime::{BuiltinType, TypeMetadata};

    let (mut heap, module) = provider();
    let class = heap
        .type_object(TypeMetadata {
            name: "Details".into(),
            module: "test".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
        })
        .unwrap();
    let model = heap.root(Value::Object(class)).unwrap();
    heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type).unwrap()))
        .unwrap();
    let schema = json(
        &mut heap,
        &module,
        r#"{
        "type":"model","root_model":false,"custom_init":false,
        "config":{"title":"Details","extra_fields_behavior":"forbid","validate_by_alias":true,"validate_by_name":true},
        "schema":{"type":"model-fields","model_name":"Details","computed_fields":[],"fields":{
            "name":{"type":"model-field","validation_alias":"title","serialization_alias":"label","schema":{"type":"str","min_length":2}},
            "labels":{"type":"model-field","schema":{"type":"default","default_factory_takes_data":false,"schema":{"type":"list","items_schema":{"type":"str"}}}},
            "note":{"type":"model-field","schema":{"type":"default","default":null,"schema":{"type":"nullable","schema":{"type":"str"}}}}
        }}
    }"#,
    );
    let root = schema.get().unwrap().object().unwrap();
    let child = |heap: &Heap, owner, key| {
        heap.dict_get(owner, &Value::from(key))
            .unwrap()
            .unwrap()
            .object()
            .unwrap()
    };
    let fields = child(&heap, child(&heap, root, "schema"), "fields");
    let default = child(&heap, child(&heap, fields, "labels"), "schema");
    let list = heap.builtin_type(BuiltinType::List).unwrap();
    heap.dict_set(default, Value::from("default_factory"), Value::Object(list))
        .unwrap();
    heap.dict_set(root, Value::from("cls"), model.get().unwrap())
        .unwrap();
    let name_field = child(&heap, fields, "name");
    let original = child(&heap, name_field, "schema");
    let after = json(
        &mut heap,
        &module,
        r#"{"type":"function-after","function":{"type":"no-info"}}"#,
    );
    let after_schema = after.get().unwrap().object().unwrap();
    let callback = heap
        .builtin_function(NativeFunction {
            code: strip_model_name,
            environment: None,
            metadata: FunctionMetadata {
                name: "strip_model_name".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.dict_set(
        child(&heap, after_schema, "function"),
        Value::from("function"),
        Value::Object(callback),
    )
    .unwrap();
    heap.dict_set(after_schema, Value::from("schema"), Value::Object(original))
        .unwrap();
    heap.dict_set(name_field, Value::from("schema"), after.get().unwrap())
        .unwrap();
    drop(after);

    let validator = call(
        &mut heap,
        &module,
        "SchemaValidator",
        vec![schema.get().unwrap()],
    );
    let serializer = call(
        &mut heap,
        &module,
        "SchemaSerializer",
        vec![schema.get().unwrap()],
    );
    let override_spec = json(
        &mut heap,
        &module,
        r#"{"type":"function-plain","is_field_serializer":true,"info_arg":true,"return_schema":{"type":"str"}}"#,
    );
    let serializer_environment = heap.module("model_serializer_observer").unwrap();
    let _serializer_environment = heap.root(Value::Object(serializer_environment)).unwrap();
    let function = heap
        .builtin_function(NativeFunction {
            code: serialize_model_name,
            environment: Some(serializer_environment),
            metadata: FunctionMetadata {
                name: "serialize_model_name".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.dict_set(
        override_spec.get().unwrap().object().unwrap(),
        Value::from("function"),
        Value::Object(function),
    )
    .unwrap();
    let name = child(&heap, child(&heap, fields, "name"), "schema");
    heap.dict_set(
        name,
        Value::from("serialization"),
        override_spec.get().unwrap(),
    )
    .unwrap();
    let callback_serializer = call(
        &mut heap,
        &module,
        "SchemaSerializer",
        vec![schema.get().unwrap()],
    );
    drop(override_spec);
    drop(model);
    drop(schema);
    heap.collect().unwrap();
    let valid = call(
        &mut heap,
        &validator,
        "validate_json",
        vec![Value::from(r#"{"title":" AB "}"#)],
    );
    let value = valid.get().unwrap();
    assert_eq!(heap.type_of(&value).unwrap(), class);
    assert_eq!(
        heap.get_attribute(value.clone(), "name")
            .unwrap()
            .get()
            .unwrap(),
        Value::from("AB")
    );
    assert_eq!(
        call(
            &mut heap,
            &validator,
            "validate_python",
            vec![value.clone()]
        )
        .get()
        .unwrap(),
        value
    );
    let labels = heap.get_attribute(value.clone(), "labels").unwrap();
    heap.list_append(labels.get().unwrap().object().unwrap(), Value::from("tag"))
        .unwrap();
    let other = call(
        &mut heap,
        &validator,
        "validate_json",
        vec![Value::from(r#"{"name":"AB"}"#)],
    );
    let fresh = heap.get_attribute(other.get().unwrap(), "labels").unwrap();
    assert!(
        heap.list_items(fresh.get().unwrap().object().unwrap())
            .unwrap()
            .is_empty()
    );
    let fields_set = heap
        .get_attribute(value.clone(), "__pydantic_fields_set__")
        .unwrap();
    let values = heap
        .set_items(fields_set.get().unwrap().object().unwrap())
        .unwrap();
    assert_eq!(values, vec![Value::from("name")]);

    let encode = heap
        .get_attribute(serializer.get().unwrap(), "to_json")
        .unwrap();
    let python_output = heap.get_attribute(serializer.get().unwrap(), "to_python").unwrap();
    heap.enable_activity_counters().unwrap();
    let allocations = |heap: &Heap| heap.activity_counters().unwrap().unwrap().object_allocations;
    let mut args = CallArgs::default();
    args.positional(value.clone());
    args.keyword("by_alias", Value::Bool(true));
    let direct_start = allocations(&heap);
    assert_eq!(
        heap.call_value(encode.get().unwrap(), args)
            .unwrap()
            .get()
            .unwrap(),
        Value::from(br#"{"label":"AB","labels":["tag"],"note":null}"#.to_vec()),
    );
    let direct = allocations(&heap) - direct_start;
    let mut args = CallArgs::default();
    args.positional(value.clone());
    args.keyword("by_alias", Value::Bool(true));
    args.keyword("mode", Value::from("json"));
    let python_start = allocations(&heap);
    let output = heap.call_value(python_output.get().unwrap(), args).unwrap();
    assert!(output.get().unwrap().object().is_some());
    assert_eq!(allocations(&heap) - python_start, direct + 1);
    assert_eq!(
        call(
            &mut heap,
            &callback_serializer,
            "to_json",
            vec![value.clone()]
        )
        .get()
        .unwrap(),
        Value::from(br#"{"name":"name:AB:1","labels":["tag"],"note":null}"#.to_vec()),
    );
    assert_eq!(heap.get_attr(serializer_environment, "called").unwrap(), Some(Value::Bool(true)));
    let load = heap
        .get_attribute(validator.get().unwrap(), "validate_python")
        .unwrap();
    let invalid = json(&mut heap, &module, r#"{"title":"a","other":1}"#);
    let mut args = CallArgs::default();
    args.positional(invalid.get().unwrap());
    args.keyword("self_instance", value);
    let failure = heap
        .call_value(load.get().unwrap(), args)
        .err()
        .expect("invalid native model fields");
    let RuntimeError::Raised(handle) = failure else {
        panic!("{failure:?}")
    };
    let error = heap.root(Value::Object(handle)).unwrap();
    let data = call(&mut heap, &error, "json", vec![]);
    let Value::Unicode(data) = data.get().unwrap() else {
        panic!("expected JSON text")
    };
    let table: serde_json::Value = serde_json::from_str(&data).unwrap();
    assert_eq!(table[0]["loc"], serde_json::json!(["title"]));
    assert_eq!(table[1]["type"], "extra_forbidden");
    assert_eq!(
        heap.get_attribute(valid.get().unwrap(), "name")
            .unwrap()
            .get()
            .unwrap(),
        Value::from("AB")
    );
    heap.clear_exception(handle).unwrap();

    let invalid = json(&mut heap, &module, r#"{"title":"   "}"#);
    let mut args = CallArgs::default();
    args.positional(invalid.get().unwrap());
    let failure = heap
        .call_value(load.get().unwrap(), args)
        .err()
        .expect("compiled model validation rejection");
    let RuntimeError::Raised(handle) = failure else {
        panic!("{failure:?}")
    };
    let error = heap.root(Value::Object(handle)).unwrap();
    heap.collect().unwrap();
    let errors = call(&mut heap, &error, "errors", vec![]);
    let row = heap
        .list_items(errors.get().unwrap().object().unwrap())
        .unwrap()[0]
        .object()
        .unwrap();
    assert_eq!(
        heap.dict_get(row, &Value::from("type")).unwrap(),
        Some(Value::from("value_error"))
    );
    let context = heap
        .dict_get(row, &Value::from("ctx"))
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    let cause = heap
        .dict_get(context, &Value::from("error"))
        .unwrap()
        .unwrap();
    assert_eq!(
        heap.type_of(&cause).unwrap(),
        heap.builtin_type(BuiltinType::ValueError).unwrap()
    );
    let data = call(&mut heap, &error, "json", vec![]);
    let Value::Unicode(data) = data.get().unwrap() else {
        panic!("expected JSON text")
    };
    let table: serde_json::Value = serde_json::from_str(&data).unwrap();
    assert_eq!(table[0]["ctx"]["error"], "name cannot be blank");
    heap.clear_exception(handle).unwrap();

    let source_class = heap
        .type_object(TypeMetadata {
            name: "PublicInput".into(),
            module: "test".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
        })
        .unwrap();
    let _source_class = heap.root(Value::Object(source_class)).unwrap();
    heap.set_metaclass(
        source_class,
        Some(heap.builtin_type(BuiltinType::Type).unwrap()),
    )
    .unwrap();
    let source = heap.instance(source_class).unwrap();
    let _source = heap.root(Value::Object(source)).unwrap();
    heap.set_attr(source, "title", Value::from(" CD ")).unwrap();
    heap.set_attr(source, "internal", Value::from("private"))
        .unwrap();
    let mut args = CallArgs::default();
    args.positional(Value::Object(source));
    args.keyword("from_attributes", Value::Bool(true));
    let loaded = heap.call_value(load.get().unwrap(), args).unwrap();
    let loaded = loaded.get().unwrap();
    assert_eq!(heap.type_of(&loaded).unwrap(), class);
    assert_eq!(
        heap.get_attribute(loaded, "name").unwrap().get().unwrap(),
        Value::from("CD")
    );
}

fn retain_validation_data(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let [value, info] = args.varargs.as_slice() else {
        panic!("expected value and validation info");
    };
    let data = heap.get_attribute(info.clone(), "data")?;
    let handle = data.get()?.object().expect("live validation dictionary");
    assert_eq!(heap.dict_get(handle, &Value::from("first"))?, Some(Value::from(1)));
    assert_eq!(heap.dict_get(handle, &Value::from("third"))?, None);
    heap.dict_set(handle, Value::from("first"), Value::from(9))?;
    heap.set_attr(environment.unwrap(), "data", data.get()?)?;
    heap.collect()?;
    Ok(value.clone())
}

#[test]
fn validation_info_keeps_the_same_live_data_across_later_fields() {
    use pyrustc_web_compat_runtime::{BuiltinType, TypeMetadata};
    let (mut heap, module) = provider();
    let class = heap.type_object(TypeMetadata {
        name: "Observed".into(), module: "test".into(),
        bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
    }).unwrap();
    let class = heap.root(Value::Object(class)).unwrap();
    let environment = heap.module("validation_observer").unwrap();
    let _environment = heap.root(Value::Object(environment)).unwrap();
    let callback = heap.builtin_function(NativeFunction {
        code: retain_validation_data,
        environment: Some(environment),
        metadata: FunctionMetadata {
            name: "retain_validation_data".into(),
            signature: Signature { varargs: Some("args".into()), ..Default::default() },
            ..Default::default()
        },
    }).unwrap();
    let callback = heap.root(Value::Object(callback)).unwrap();
    let schema = json(&mut heap, &module, r#"{
        "type":"model","schema":{"type":"model-fields","fields":{
            "first":{"type":"model-field","schema":{"type":"int"}},
            "second":{"type":"model-field","schema":{"type":"function-plain","function":{"type":"with-info"}}},
            "third":{"type":"model-field","schema":{"type":"str"}}
        }}}
    "#);
    let root = schema.get().unwrap().object().unwrap();
    heap.dict_set(root, Value::from("cls"), class.get().unwrap()).unwrap();
    let child = |heap: &Heap, owner, key| {
        heap.dict_get(owner, &Value::from(key)).unwrap().unwrap().object().unwrap()
    };
    let fields = child(&heap, child(&heap, root, "schema"), "fields");
    let function = child(&heap, child(&heap, child(&heap, fields, "second"), "schema"), "function");
    heap.dict_set(function, Value::from("function"), callback.get().unwrap()).unwrap();
    let validator = call(&mut heap, &module, "SchemaValidator", vec![schema.get().unwrap()]);
    let result = call(&mut heap, &validator, "validate_json", vec![Value::from(r#"{"first":1,"second":2,"third":"value"}"#)]);
    let retained = heap.get_attr(environment, "data").unwrap().unwrap();
    let data = heap.get_attribute(result.get().unwrap(), "__dict__").unwrap();
    assert_eq!(data.get().unwrap(), retained);
    let retained = retained.object().unwrap();
    for (name, expected) in [("first", Value::from(9)), ("second", Value::from(2)), ("third", Value::from("value"))] {
        assert_eq!(heap.dict_get(retained, &Value::from(name)).unwrap(), Some(expected));
    }
}
