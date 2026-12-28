use pyrustc_web_compat_runtime::*;
use std::rc::Rc;

fn args(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn subtype(heap: &Heap, name: &str, text: &str) -> RuntimeResult<RootGuard> {
    let mut access = heap.clone();
    let namespace = heap.dict()?;
    let class = access.type_new(
        name.into(),
        "format_test".into(),
        vec![heap.builtin_type(BuiltinType::Str)?],
        namespace,
        None,
        vec![],
    )?;
    access.call_value(class.get()?, args(vec![Value::from(text)]))
}
fn callback(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let environment = heap.tuple_items(environment.unwrap())?;
    let state = environment[0].object().unwrap();
    let events = heap.get_attr(state, "events")?.unwrap().object().unwrap();
    heap.list_append(events, environment[1].clone())?;
    if let Some(spec) = call.get("spec") {
        heap.set_attr(state, "seen_spec", spec.clone())?;
    }
    if let Some(Value::Object(exception)) = heap.get_attr(state, "error")? {
        return Err(heap.raise(exception)?);
    }
    let result = heap.get_attr(state, "result")?.unwrap();
    if heap.get_attr(state, "consume")? == Some(Value::Bool(true)) {
        heap.set_attr(state, "result", Value::None)?;
    }
    heap.collect()?;
    heap.validate(&result)?;
    Ok(result)
}
fn trap(heap: &mut Heap, environment: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let state = environment.unwrap();
    let events = heap.get_attr(state, "events")?.unwrap().object().unwrap();
    heap.list_append(events, Value::from("returned.__str__"))?;
    Ok(Value::from("unexpected conversion"))
}
fn install(
    heap: &Heap,
    class: ObjectHandle,
    name: &str,
    code: NativeCode,
    environment: Option<ObjectHandle>,
) -> RuntimeResult<()> {
    let mut parameters = vec![Parameter::required("self", ParameterKind::PositionalOnly)];
    if name == "__format__" {
        parameters.push(Parameter::required("spec", ParameterKind::PositionalOnly));
    }
    let function = heap.function(NativeFunction {
        code,
        environment,
        metadata: FunctionMetadata {
            name: name.into(),
            signature: Signature {
                parameters,
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    heap.set_attr(class, name, Value::Object(function))
}
fn carrier(heap: &Heap, result: Value) -> RuntimeResult<(RootGuard, ObjectHandle, ObjectHandle)> {
    let state = heap.module("format_results_state")?;
    let _state = heap.root(Value::Object(state))?;
    let events = heap.list(vec![])?;
    heap.set_attr(state, "events", Value::Object(events))?;
    heap.set_attr(state, "result", result)?;
    let class = heap.type_object(TypeMetadata {
        name: "Carrier".into(),
        module: "format_test".into(),
        bases: vec![],
    })?;
    let _class = heap.root(Value::Object(class))?;
    for name in ["__str__", "__repr__", "__format__"] {
        let environment = heap.tuple(vec![Value::Object(state), Value::from(name)])?;
        install(heap, class, name, callback, Some(environment))?;
    }
    let object = heap.instance(class)?;
    Ok((heap.root(Value::Object(object))?, state, events))
}

#[test]
fn conversion_and_format_results_preserve_native_unicode_subtypes_and_specs_under_callback_gc() {
    let heap = Heap::new();
    let returned = subtype(&heap, "Returned", "ASCII").unwrap();
    let expected = returned.get().unwrap();
    let (object, state, events) = carrier(&heap, expected.clone()).unwrap();
    install(
        &heap,
        heap.type_of(&expected).unwrap(),
        "__str__",
        trap,
        Some(state),
    )
    .unwrap();
    assert_eq!(
        string_result(&heap, &object.get().unwrap()).unwrap(),
        expected
    );
    assert_eq!(
        string_value(&heap, &object.get().unwrap()).unwrap(),
        "ASCII"
    );
    assert_eq!(
        representation_result(&heap, &object.get().unwrap()).unwrap(),
        expected
    );
    assert_eq!(
        representation_value(&heap, &object.get().unwrap()).unwrap(),
        "ASCII"
    );
    assert_eq!(
        ascii_result(&heap, &object.get().unwrap()).unwrap(),
        expected
    );
    assert_eq!(ascii_value(&heap, &object.get().unwrap()).unwrap(), "ASCII");
    let spec = subtype(&heap, "Spec", ">9").unwrap();
    install(
        &heap,
        heap.type_of(&spec.get().unwrap()).unwrap(),
        "__str__",
        trap,
        Some(state),
    )
    .unwrap();
    assert_eq!(
        format_result(&heap, &object.get().unwrap(), &spec.get().unwrap()).unwrap(),
        expected
    );
    assert_eq!(
        heap.get_attr(state, "seen_spec").unwrap(),
        Some(spec.get().unwrap())
    );
    assert_eq!(
        format_value(&heap, &object.get().unwrap(), "").unwrap(),
        "ASCII"
    );
    for conversion in [115, 114, 97] {
        assert_eq!(
            convert_formatted_value(&heap, object.get().unwrap(), conversion).unwrap(),
            expected
        );
    }
    assert!(
        !heap
            .list_items(events)
            .unwrap()
            .contains(&Value::from("returned.__str__"))
    );
    let nonascii = subtype(&heap, "NonAscii", "é🚀").unwrap();
    heap.set_attr(state, "result", nonascii.get().unwrap())
        .unwrap();
    let escaped = ascii_result(&heap, &object.get().unwrap()).unwrap();
    assert!(matches!(escaped, Value::Unicode(_)));
    assert_eq!(
        heap.native_unicode(&escaped).unwrap().unwrap().as_ref(),
        "\\xe9\\U0001f680"
    );
}

#[test]
fn inherited_object_str_and_format_preserve_the_custom_repr_subtype_result() {
    let heap = Heap::new();
    let returned = subtype(&heap, "ReprResult", "kept representation").unwrap();
    let expected = returned.get().unwrap();
    let (_holder, state, events) = carrier(&heap, expected.clone()).unwrap();
    install(
        &heap,
        heap.type_of(&expected).unwrap(),
        "__str__",
        trap,
        Some(state),
    )
    .unwrap();
    let mut access = heap.clone();
    let namespace = heap.dict().unwrap();
    let class = access
        .type_new(
            "ReprOnly".into(),
            "format_test".into(),
            vec![],
            namespace,
            None,
            vec![],
        )
        .unwrap();
    let environment = heap
        .tuple(vec![Value::Object(state), Value::from("__repr__")])
        .unwrap();
    install(
        &heap,
        class.get().unwrap().object().unwrap(),
        "__repr__",
        callback,
        Some(environment),
    )
    .unwrap();
    let object = heap
        .instance(class.get().unwrap().object().unwrap())
        .unwrap();
    let object = heap.root(Value::Object(object)).unwrap();
    assert_eq!(
        string_result(&heap, &object.get().unwrap()).unwrap(),
        expected
    );
    assert_eq!(
        string_value(&heap, &object.get().unwrap()).unwrap(),
        "kept representation"
    );
    assert_eq!(
        format_result(&heap, &object.get().unwrap(), &Value::from("")).unwrap(),
        expected
    );
    let formatter = access
        .get_attribute(
            Value::Object(heap.builtin_type(BuiltinType::Object).unwrap()),
            "__format__",
        )
        .unwrap();
    assert_eq!(
        access
            .call_value(
                formatter.get().unwrap(),
                args(vec![object.get().unwrap(), Value::from("")])
            )
            .unwrap()
            .get()
            .unwrap(),
        expected
    );
    assert_eq!(
        heap.list_items(events).unwrap(),
        vec![Value::from("__repr__"); 4]
    );
}

#[test]
fn exact_string_fast_paths_and_result_errors_preserve_order_and_exception_identity() {
    let heap = Heap::new();
    let original = Value::from("not a cached static literal");
    let Value::Unicode(text) = &original else {
        unreachable!()
    };
    for result in [
        string_result(&heap, &original).unwrap(),
        format_result(&heap, &original, &Value::from("")).unwrap(),
    ] {
        let Value::Unicode(result) = result else {
            panic!("expected exact Unicode")
        };
        assert!(Rc::ptr_eq(text, &result));
    }
    let (object, state, events) = carrier(&heap, Value::from(17i64)).unwrap();
    for (operation, result) in [
        ("__str__", string_result(&heap, &object.get().unwrap())),
        (
            "__repr__",
            representation_result(&heap, &object.get().unwrap()),
        ),
        (
            "__format__",
            format_result(&heap, &object.get().unwrap(), &Value::from("")),
        ),
    ] {
        let expected = if operation == "__format__" {
            "__format__ must return a str, not int".to_owned()
        } else {
            format!("{operation} returned non-string (type int)")
        };
        assert!(matches!(result,Err(RuntimeError::TypeError(message))if message==expected));
    }
    let before = heap.list_items(events).unwrap().len();
    assert!(
        matches!(format_result(&heap,&object.get().unwrap(),&Value::from(4i64)),Err(RuntimeError::TypeError(message))if message=="format() argument 2 must be str, not int")
    );
    assert_eq!(heap.list_items(events).unwrap().len(), before);
    let marker = heap
        .builtin_exception(
            BuiltinType::ValueError,
            vec![Value::from("same error")],
            None,
        )
        .unwrap();
    let _marker = heap.root(Value::Object(marker)).unwrap();
    heap.set_attr(state, "error", Value::Object(marker))
        .unwrap();
    for operation in [0, 1, 2] {
        let error = match operation {
            0 => string_result(&heap, &object.get().unwrap()),
            1 => representation_result(&heap, &object.get().unwrap()),
            _ => format_result(&heap, &object.get().unwrap(), &Value::from("")),
        };
        assert!(matches!(error,Err(RuntimeError::Raised(exception))if exception==marker));
        heap.clear_exception(marker).unwrap();
    }
    let named = subtype(&heap, "Presentation", "payload").unwrap();
    assert!(
        matches!(format_result(&heap,&named.get().unwrap(),&Value::from("d")),Err(RuntimeError::ValueError(message))if message=="Unknown format code 'd' for object of type 'Presentation'")
    );
}

#[test]
fn returned_unicode_has_finite_gc_ownership_after_its_callback_environment_releases_it() {
    let heap = Heap::new();
    let (result, weak, handle) = heap
        .native_host_scope(|heap| {
            let returned = subtype(heap, "OwnedResult", "kept")?;
            let handle = returned.get()?.object().unwrap();
            let weak = heap.weak_reference(handle)?;
            let (object, state, _) = carrier(heap, returned.get()?)?;
            heap.set_attr(state, "consume", Value::Bool(true))?;
            drop(returned);
            let result = heap.root(string_result(heap, &object.get()?)?)?;
            Ok((result, weak, handle))
        })
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.kind(handle).unwrap(), ObjectKind::UnicodeSubclass);
    assert_eq!(
        heap.native_unicode(&result.get().unwrap())
            .unwrap()
            .unwrap()
            .as_ref(),
        "kept"
    );
    drop(result);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(handle),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert_eq!(
        heap.weak_reference_target(weak.get().unwrap().object().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
}
