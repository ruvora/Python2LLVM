use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};
fn scalar(heap: &Heap, value: Value) -> Json {
    match value {
        Value::None => Json::Null,
        Value::Bool(v) => json!(v),
        Value::Int(v) => serde_json::from_str(&v.to_string()).unwrap(),
        Value::Float(v) => json!(v),
        Value::Unicode(v) => json!(v.to_string()),
        Value::Object(h) if heap.kind(h).unwrap() == ObjectKind::IntEnumMember => {
            serde_json::from_str(&heap.int_enum_info(h).unwrap().integer.to_string()).unwrap()
        }
        v => panic!("unexpected scalar {v:?}"),
    }
}
fn source_function(
    heap: &Heap,
    module: ObjectHandle,
    code: NativeCode,
    events: ObjectHandle,
    name: &str,
    closure: Option<ObjectHandle>,
) -> ObjectHandle {
    let environment = match closure {
        Some(closure) => heap.closure_environment(module, closure).unwrap(),
        None => module,
    };
    let function = heap
        .function_with_globals(
            NativeFunction {
                code,
                environment: Some(environment),
                metadata: FunctionMetadata {
                    name: name.into(),
                    qualname: name.into(),
                    module: "annotation_test".into(),
                    signature: Signature {
                        parameters: vec![
                            Parameter::required("format", ParameterKind::PositionalOrKeyword),
                            Parameter::defaulted(
                                "events",
                                ParameterKind::PositionalOrKeyword,
                                Value::Object(events),
                            ),
                        ],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            },
            module,
            closure,
        )
        .unwrap();
    let mut metadata = NativeCodeMetadata::new("annotation_test.py", name, name, 1);
    metadata.argcount = 2;
    metadata.varnames = vec!["format".into(), "events".into()];
    if closure.is_some() {
        metadata.freevars = vec!["captured".into()];
    }
    heap.attach_function_code(function, heap.native_code(metadata).unwrap())
        .unwrap();
    function
}
fn event(heap: &Heap, call: &BoundCall) -> RuntimeResult<Value> {
    let format = call.get("format").expect("format").clone();
    let events = call.get("events").and_then(Value::object).expect("events");
    let row = heap.list(vec![
        format.clone(),
        Value::from(heap.type_metadata(heap.type_of(&format)?)?.name),
    ])?;
    heap.list_append(events, Value::Object(row))?;
    heap.collect()?;
    Ok(format)
}
fn annotations(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let format = event(heap, &call)?;
    heap.check_annotation_format(format)?;
    let module = environment.expect("source globals");
    let x = heap.source_load_global(module, "Missing")?;
    let _x = heap.root(x.clone())?;
    let integer = heap.source_load_global(module, "int")?;
    let result = heap.dict()?;
    heap.dict_set(result, Value::from("x"), x)?;
    heap.dict_set(result, Value::from("integer"), integer)?;
    heap.dict_set(result, Value::from("literal"), Value::from("X"))?;
    heap.dict_set(result, Value::from("constant"), Value::from(3))?;
    Ok(Value::Object(result))
}
fn only_value(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let format = event(heap, &call)?;
    if !truthy(
        heap,
        &compare_values(heap, format, Value::from(1), Comparison::Equal)?,
    )? {
        let error = heap.builtin_exception(BuiltinType::NotImplementedError, vec![], None)?;
        return Err(heap.raise(error)?);
    }
    let result = heap.dict()?;
    for (key, value) in [
        ("x", Value::Object(heap.builtin_type(BuiltinType::Int)?)),
        ("text", Value::from("X")),
        ("constant", Value::from(3)),
        ("ellipsis", Value::Object(heap.ellipsis()?)),
    ] {
        heap.dict_set(result, Value::from(key), value)?;
    }
    Ok(Value::Object(result))
}
fn custom(_: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(call.get("format").expect("format").clone())
}
fn empty(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::None)
}
fn events(heap: &Heap, events: ObjectHandle) -> Json {
    json!(
        heap.list_items(events)
            .unwrap()
            .into_iter()
            .map(|row| heap
                .list_items(row.object().unwrap())
                .unwrap()
                .into_iter()
                .map(|v| scalar(heap, v))
                .collect::<Vec<_>>())
            .collect::<Vec<_>>()
    )
}
fn tags(heap: &Heap, dictionary: ObjectHandle, owner: ObjectHandle) -> Json {
    let mut result = serde_json::Map::new();
    for (key, value) in heap.dict_items(dictionary).unwrap() {
        let Value::Unicode(key) = key else {
            panic!("key")
        };
        let tag = match value.object() {
            Some(handle) if heap.kind(handle).unwrap() == ObjectKind::ForwardRef => {
                let info = heap.forward_ref_info(handle).unwrap();
                json!([
                    "ref",
                    info.argument,
                    info.owner == Value::Object(owner),
                    scalar(heap, info.is_argument)
                ])
            }
            Some(handle) if heap.kind(handle).unwrap() == ObjectKind::Type => {
                json!(["type", heap.type_metadata(handle).unwrap().name])
            }
            _ => scalar(heap, value),
        };
        result.insert(key.to_string(), tag);
    }
    Json::Object(result)
}
fn setup() -> (Heap, ObjectHandle, ObjectHandle, ObjectHandle) {
    let heap = Heap::new();
    let module = heap.module("annotation_test").unwrap();
    heap.set_attr(module, "__name__", Value::from("annotation_test"))
        .unwrap();
    heap.set_attr(
        module,
        "__builtins__",
        Value::Object(heap.builtins().unwrap()),
    )
    .unwrap();
    let events = heap.list(vec![]).unwrap();
    let function = source_function(&heap, module, annotations, events, "annotate", None);
    (heap, module, events, function)
}
pub fn observations() -> Json {
    let (mut heap, module, log, function) = setup();
    let _function = heap.root(Value::Object(function)).unwrap();
    let mut out = serde_json::Map::new();
    let value = heap
        .call_annotate_function(function, Value::from(4), Value::None, false)
        .unwrap();
    out.insert(
        "string".into(),
        json!([
            tags(&heap, value.get().unwrap().object().unwrap(), function),
            events(&heap, log)
        ]),
    );
    heap.list_replace(log, vec![]).unwrap();
    let forward = heap
        .call_annotate_function(function, Value::from(3), Value::Object(function), false)
        .unwrap();
    let fwd = forward.get().unwrap().object().unwrap();
    out.insert(
        "forward".into(),
        json!([tags(&heap, fwd, function), events(&heap, log)]),
    );
    heap.set_attr(module, "Missing", Value::from(12)).unwrap();
    let x = heap
        .dict_get(fwd, &Value::from("x"))
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    out.insert(
        "evaluate_late".into(),
        json!([
            scalar(
                &heap,
                heap.forward_ref_evaluate(x, Default::default()).unwrap()
            ),
            heap.forward_ref_info(x).unwrap().globals == Some(heap.module_dict(module).unwrap())
        ]),
    );
    heap.list_replace(log, vec![]).unwrap();
    let known = heap
        .call_annotate_function(function, Value::from(3), Value::None, false)
        .unwrap();
    out.insert(
        "known".into(),
        json!([
            tags(&heap, known.get().unwrap().object().unwrap(), function),
            events(&heap, log)
        ]),
    );
    heap.remove_attr(module, "Missing").unwrap();
    let value_only = source_function(&heap, module, only_value, log, "only_value", None);
    let _value_only = heap.root(Value::Object(value_only)).unwrap();
    heap.list_replace(log, vec![]).unwrap();
    let result = heap
        .call_annotate_function(value_only, Value::from(4), Value::None, false)
        .unwrap();
    out.insert(
        "value_fallback".into(),
        json!([
            tags(&heap, result.get().unwrap().object().unwrap(), function),
            events(&heap, log)
        ]),
    );
    let custom = source_function(&heap, module, custom, log, "custom", None);
    let _custom = heap.root(Value::Object(custom)).unwrap();
    let unknown = heap
        .call_annotate_function(custom, Value::from(99), Value::None, false)
        .unwrap()
        .get()
        .unwrap();
    out.insert("unknown_custom".into(), scalar(&heap, unknown));
    let error = heap
        .call_annotate_function(custom, Value::from(2), Value::None, false)
        .err()
        .unwrap();
    let RuntimeError::ValueError(message) = error else {
        panic!("{error:?}")
    };
    out.insert("format_internal".into(), json!(["ValueError", message]));
    let owner = heap
        .function(NativeFunction {
            code: empty,
            environment: None,
            metadata: FunctionMetadata {
                name: "annotated".into(),
                qualname: "annotated".into(),
                ..Default::default()
            },
        })
        .unwrap();
    let _owner = heap.root(Value::Object(owner)).unwrap();
    heap.set_attribute(
        Value::Object(owner),
        "__annotate__",
        Value::Object(function),
    )
    .unwrap();
    heap.list_replace(log, vec![]).unwrap();
    let forward = heap
        .get_annotations(
            Value::Object(owner),
            GetAnnotationsOptions {
                format: Value::from(3),
                ..Default::default()
            },
        )
        .unwrap();
    out.insert(
        "get_forward".into(),
        json!([
            tags(&heap, forward.get().unwrap().object().unwrap(), owner),
            events(&heap, log)
        ]),
    );
    heap.set_attr(module, "Missing", Value::from(21)).unwrap();
    heap.list_replace(log, vec![]).unwrap();
    let first = heap
        .get_annotations(Value::Object(owner), Default::default())
        .unwrap();
    let second = heap
        .get_annotations(Value::Object(owner), Default::default())
        .unwrap();
    let one = first.get().unwrap().object().unwrap();
    let two = second.get().unwrap().object().unwrap();
    heap.dict_set(one, Value::from("extra"), Value::from(1))
        .unwrap();
    let original = heap
        .get_attribute(Value::Object(owner), "__annotations__")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    out.insert(
        "fresh_cache".into(),
        json!([
            one != two,
            heap.dict_get(two, &Value::from("extra")).unwrap().is_none(),
            heap.dict_get(original, &Value::from("extra"))
                .unwrap()
                .is_none(),
            tags(&heap, two, owner),
            events(&heap, log)
        ]),
    );
    heap.remove_attr(module, "Missing").unwrap();
    let library = heap.module("annotationlib").unwrap();
    let _library = heap.root(Value::Object(library)).unwrap();
    heap.set_attr(library, "__name__", Value::from("annotationlib"))
        .unwrap();
    initialize_annotationlib(&mut heap, Some(library), BoundCall::default()).unwrap();
    let method = heap
        .get_attr(library, "get_annotate_from_class_namespace")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    let namespace = heap.dict().unwrap();
    let _namespace = heap.root(Value::Object(namespace)).unwrap();
    heap.dict_set(
        namespace,
        Value::from("__annotate_func__"),
        Value::Object(function),
    )
    .unwrap();
    let call = |heap: &mut Heap| {
        heap.call(
            method,
            CallArgs {
                arguments: vec![Argument::Positional(Value::Object(namespace))],
            },
        )
        .unwrap()
        .get()
        .unwrap()
    };
    let one = call(&mut heap) == Value::Object(function);
    heap.dict_set(namespace, Value::from("__annotate__"), Value::None)
        .unwrap();
    out.insert(
        "class_namespace".into(),
        json!([one, call(&mut heap) == Value::None]),
    );
    let values = heap.dict().unwrap();
    for (key, value) in [
        (
            "integer",
            Value::Object(heap.builtin_type(BuiltinType::Int).unwrap()),
        ),
        ("text", Value::from("X")),
        ("constant", Value::from(3)),
        ("ellipsis", Value::Object(heap.ellipsis().unwrap())),
    ] {
        heap.dict_set(values, Value::from(key), value).unwrap();
    }
    let values = heap.annotations_to_string(Value::Object(values)).unwrap();
    out.insert(
        "to_string".into(),
        tags(&heap, values.get().unwrap().object().unwrap(), owner),
    );
    Json::Object(out)
}
#[test]
fn native_annotation_helpers_match_independent_cpython_314() {
    let expected: Json =
        serde_json::from_str(include_str!("fixtures/annotationlib_cpython314.json")).unwrap();
    assert_eq!(observations(), expected);
}
#[test]
fn finalized_reference_keeps_identity_live_origin_and_releases_fake_context_cycle() {
    let heap = Heap::new();
    let globals = heap.module("origin").unwrap();
    let lookup = heap.dict().unwrap();
    let context = heap
        .annotation_context(AnnotationContextSpec {
            mode: AnnotationMode::ForwardRef,
            allow_evaluation: true,
            owner: Value::None,
            lookup_dict: lookup,
            origin_globals: Some(globals),
            captured_builtins: Value::Object(heap.builtins().unwrap()),
            original_closure: None,
            fake_closure: None,
            override_locals: None,
            type_params: None,
            extra_names: None,
        })
        .unwrap();
    let value = heap.annotation_load(context, "Missing").unwrap();
    let root = heap.root(value.clone()).unwrap();
    let old = value.object().unwrap();
    heap.finalize_annotation_context(context, None).unwrap();
    let origin_dictionary = heap.module_dict(globals).unwrap();
    assert_eq!(root.get().unwrap(), value);
    assert_eq!(heap.kind(old).unwrap(), ObjectKind::ForwardRef);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(context),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        heap.kind(lookup),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        heap.kind(globals),
        Err(RuntimeError::StaleHandle(_))
    ));
    heap.dict_set(origin_dictionary, Value::from("Missing"), Value::from(42))
        .unwrap();
    assert_eq!(
        heap.forward_ref_evaluate(old, Default::default()).unwrap(),
        Value::from(42)
    );
    drop(root);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(origin_dictionary),
        Err(RuntimeError::StaleHandle(_))
    ));
}
