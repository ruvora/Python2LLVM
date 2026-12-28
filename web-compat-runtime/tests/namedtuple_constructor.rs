use pyrustc_web_compat_runtime::{
    BoundCall, BuiltinType, CallArgs, FunctionMetadata, Heap, NativeFunction, ObjectHandle,
    RuntimeError, RuntimeResult, Signature, TypeMetadata, Value,
};

fn make_constructor(heap: &mut Heap, fields: &[&str], globals: ObjectHandle) -> Value {
    let fields = heap
        .tuple(fields.iter().map(|name| Value::from(*name)).collect())
        .unwrap();
    heap.namedtuple_constructor(Value::Object(fields), Value::Object(globals))
        .unwrap()
}

fn namespace(heap: &mut Heap, tuple: ObjectHandle) -> ObjectHandle {
    let allocate = heap.get_attribute(Value::Object(tuple), "__new__").unwrap();
    let dictionary = heap.dict().unwrap();
    heap.dict_set(
        dictionary,
        Value::from("_tuple_new"),
        allocate.get().unwrap(),
    )
    .unwrap();
    heap.dict_set(
        dictionary,
        Value::from("__name__"),
        Value::from("namedtuple_Example"),
    )
    .unwrap();
    heap.dict_set(
        dictionary,
        Value::from("__builtins__"),
        Value::Object(heap.dict().unwrap()),
    )
    .unwrap();
    dictionary
}

#[test]
fn generated_constructor_binds_zero_one_and_multiple_fields() {
    let mut heap = Heap::new();
    let tuple = heap.builtin_type(BuiltinType::Tuple).unwrap();
    let subclass = heap
        .type_object(TypeMetadata {
            name: "Example".into(),
            module: "sample".into(),
            bases: vec![tuple],
        })
        .unwrap();
    let globals = namespace(&mut heap, tuple);
    let defaults = Value::Object(heap.tuple(vec![Value::from(22)]).unwrap());
    for (fields, keyword, expected) in [
        (&[][..], None, vec![]),
        (&["Ａ"][..], Some("A"), vec![Value::from(11)]),
        (
            &["first", "last"][..],
            Some("first"),
            vec![Value::from(11), Value::from(22)],
        ),
    ] {
        let function = make_constructor(&mut heap, fields, globals);
        let code = heap
            .get_attribute(function.clone(), "__code__")
            .unwrap()
            .get()
            .unwrap()
            .object()
            .unwrap();
        let metadata = heap.code_info(code).unwrap();
        let field_names = if fields == ["Ａ"] {
            &["A"][..]
        } else {
            fields
        };
        let names = std::iter::once("_cls")
            .chain(field_names.iter().copied())
            .collect::<Vec<_>>();
        assert_eq!(metadata.varnames, names);
        assert_eq!(metadata.argcount as usize, 1 + fields.len());
        assert_eq!(metadata.filename, "<string>");
        assert_eq!(
            heap.get_attribute(function.clone(), "__globals__")
                .unwrap()
                .get()
                .unwrap(),
            Value::Object(globals),
        );
        if fields.len() == 2 {
            heap.set_attribute(function.clone(), "__defaults__", defaults.clone())
                .unwrap();
        }
        let mut arguments = CallArgs::default();
        arguments.positional(Value::Object(subclass));
        if let Some(keyword) = keyword {
            arguments.keyword(keyword, Value::from(11));
        }
        let instance = heap.call_value(function, arguments).unwrap().get().unwrap();
        assert_eq!(heap.type_of(&instance).unwrap(), subclass);
        assert_eq!(
            heap.tuple_items(instance.object().unwrap()).unwrap(),
            expected
        );
    }
}

fn collecting_allocator(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    heap.collect()?;
    Ok(call.varargs[1].clone())
}

#[test]
fn generated_constructor_aliases_globals_and_releases_uncached_code() {
    let mut heap = Heap::new();
    let tuple = heap.builtin_type(BuiltinType::Tuple).unwrap();
    let dictionary = namespace(&mut heap, tuple);
    let function = make_constructor(&mut heap, &["field"], dictionary);
    let first = heap.root(function.clone()).unwrap();
    let second = make_constructor(&mut heap, &["field"], dictionary);
    let second = heap.root(second).unwrap();
    let first_code = heap
        .get_attribute(function.clone(), "__code__")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    let second_code = heap
        .get_attribute(second.get().unwrap(), "__code__")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    assert_ne!(first_code, second_code);

    let callback = heap
        .builtin_function(NativeFunction {
            code: collecting_allocator,
            environment: None,
            metadata: FunctionMetadata {
                name: "collecting_allocator".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.dict_set(
        dictionary,
        Value::from("_tuple_new"),
        Value::Object(callback),
    )
    .unwrap();
    let payload = Value::Object(heap.list(vec![Value::from("alive")]).unwrap());
    let mut args = CallArgs::default();
    // The live replacement deliberately accepts a non-class first argument.
    args.positional(Value::None);
    args.positional(payload.clone());
    let output = heap.call_value(function, args).unwrap();
    assert_eq!(
        heap.tuple_items(output.get().unwrap().object().unwrap())
            .unwrap(),
        vec![payload],
    );
    drop(first);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(first_code),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(heap.kind(second_code).is_ok());
}
