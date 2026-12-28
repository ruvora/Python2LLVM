use pyrustc_web_compat_runtime::*;

fn arguments(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn invoke(
    heap: &mut Heap,
    receiver: Value,
    name: &str,
    values: Vec<Value>,
) -> RuntimeResult<RootGuard> {
    let method = heap.get_attribute(receiver, name)?;
    heap.call_value(method.get()?, arguments(values))
}
fn function(
    heap: &Heap,
    code: NativeCode,
    env: Option<ObjectHandle>,
    name: &str,
    self_parameter: bool,
) -> RuntimeResult<ObjectHandle> {
    heap.function(NativeFunction {
        code,
        environment: env,
        metadata: FunctionMetadata {
            name: name.into(),
            qualname: name.into(),
            signature: if self_parameter {
                Signature {
                    parameters: vec![Parameter::required("self", ParameterKind::PositionalOnly)],
                    ..Default::default()
                }
            } else {
                Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                }
            },
            ..Default::default()
        },
    })
}
fn newobj(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let class = call.varargs[0].clone();
    let constructor = heap.get_attribute(class, "__new__")?;
    heap.call_value(constructor.get()?, arguments(call.varargs))?
        .get()
}
fn forbidden_init(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    panic!("copyreg.__newobj__ reconstruction must not call __init__")
}
fn setup(heap: &Heap) -> RuntimeResult<(ObjectHandle, ObjectHandle)> {
    // A deliberately user-supplied sys.modules value, not a replacement native
    // stdlib provider. Source differential uses the genuine unchanged copyreg.
    let module = heap.module("copyreg")?;
    let token = function(heap, newobj, None, "user_newobj", false)?;
    heap.set_attr(module, "__newobj__", Value::Object(token))?;
    heap.set_attr(module, "__newobj_ex__", Value::Object(token))?;
    heap.dict_set(
        heap.modules_dict()?,
        Value::from("copyreg"),
        Value::Object(module),
    )?;
    let class = heap.type_object(TypeMetadata {
        name: "Routine".into(),
        module: "fixture".into(),
        bases: vec![heap.builtin_type(BuiltinType::Object)?],
    })?;
    heap.set_attr(class, "__slotnames__", Value::Object(heap.list(vec![])?))?;
    Ok((module, class))
}

#[test]
fn default_reduction_owns_real_state_alias_and_observed_constructor_without_running_init() {
    let mut heap = Heap::new();
    let (reduced, original, payload, class) = heap
        .native_host_scope(|heap| {
            let (module, class) = setup(heap)?;
            heap.set_attr(
                class,
                "__init__",
                Value::Object(function(heap, forbidden_init, None, "__init__", true)?),
            )?;
            let original = heap.instance(class)?;
            let payload = heap.module("shared_catalog")?;
            heap.set_attr(original, "_catalog", Value::Object(payload))?;
            let state = heap.instance_dictionary(original)?;
            let result = invoke(
                heap,
                Value::Object(original),
                "__reduce_ex__",
                vec![Value::from(4)],
            )?;
            let fields = heap.tuple_items(result.get()?.object().unwrap())?;
            assert_eq!(fields.len(), 5);
            assert_eq!(fields[0], heap.get_attr(module, "__newobj__")?.unwrap());
            assert_eq!(
                heap.tuple_items(fields[1].object().unwrap())?,
                vec![Value::Object(class)]
            );
            assert_eq!(fields[2], Value::Object(state));
            assert_eq!(&fields[3..], &[Value::None, Value::None]);
            Ok((result, original, payload, class))
        })
        .unwrap();
    heap.collect().unwrap();
    assert!(matches!(
        heap.validate(&Value::Object(original)),
        Err(RuntimeError::StaleHandle(_))
    ));
    heap.validate(&Value::Object(payload)).unwrap();
    let fields = heap
        .tuple_items(reduced.get().unwrap().object().unwrap())
        .unwrap();
    let copied = heap
        .call_value(
            fields[0].clone(),
            arguments(heap.tuple_items(fields[1].object().unwrap()).unwrap()),
        )
        .unwrap();
    let copied = copied.get().unwrap().object().unwrap();
    assert_eq!(heap.instance_class(copied).unwrap(), class);
    let copied_state = heap.instance_dictionary(copied).unwrap();
    heap.dictionary_update_into(copied_state, fields[2].clone())
        .unwrap();
    assert_eq!(
        heap.get_attr(copied, "_catalog").unwrap(),
        Some(Value::Object(payload))
    );
    assert_ne!(Value::Object(copied_state), fields[2]);
}

fn newargs_ex(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let payload = heap.module("argument_payload")?;
    let args = heap.tuple(vec![Value::Object(payload)])?;
    let kwargs = heap.dict()?;
    heap.dict_set(kwargs, Value::from("token"), Value::Object(payload))?;
    Ok(Value::Object(
        heap.tuple(vec![Value::Object(args), Value::Object(kwargs)])?,
    ))
}
fn collecting_state(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    // The selected actual constructor must remain rooted even after its
    // sys.modules entry loses the attribute during this state callback.
    heap.set_attr(env.unwrap(), "__newobj_ex__", Value::None)?;
    heap.collect()?;
    Ok(Value::None)
}
#[test]
fn constructor_and_newargs_survive_state_callback_collection_and_module_mutation() {
    let mut heap = Heap::new();
    let reduced = heap
        .native_host_scope(|heap| {
            let (module, class) = setup(heap)?;
            heap.set_attr(
                class,
                "__getnewargs_ex__",
                Value::Object(function(heap, newargs_ex, None, "__getnewargs_ex__", true)?),
            )?;
            heap.set_attr(
                class,
                "__getstate__",
                Value::Object(function(
                    heap,
                    collecting_state,
                    Some(module),
                    "__getstate__",
                    true,
                )?),
            )?;
            let original = heap.instance(class)?;
            invoke(
                heap,
                Value::Object(original),
                "__reduce_ex__",
                vec![Value::from(4)],
            )
        })
        .unwrap();
    heap.collect().unwrap();
    let fields = heap
        .tuple_items(reduced.get().unwrap().object().unwrap())
        .unwrap();
    assert_eq!(
        heap.kind(fields[0].object().unwrap()).unwrap(),
        ObjectKind::Function
    );
    let arguments = heap.tuple_items(fields[1].object().unwrap()).unwrap();
    assert_eq!(arguments.len(), 3);
    let positional = heap.tuple_items(arguments[1].object().unwrap()).unwrap();
    let payload = positional[0].clone();
    heap.validate(&payload).unwrap();
    assert_eq!(
        heap.dict_get(arguments[2].object().unwrap(), &Value::from("token"))
            .unwrap(),
        Some(payload)
    );
    assert_eq!(fields[2], Value::None);
}

fn invalid_args(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(17))
}
#[test]
fn newargs_validation_precedes_copyreg_import_and_empty_default_state_is_none() {
    Heap::new().native_host_scope(|heap| {
        let (_, class) = setup(heap)?;
        let original = heap.instance(class)?;
        assert_eq!(invoke(heap, Value::Object(original), "__getstate__", vec![])?.get()?, Value::None);
        heap.set_attr(class, "__getnewargs_ex__", Value::Object(function(heap, invalid_args, None, "__getnewargs_ex__", true)?))?;
        heap.dict_remove(heap.modules_dict()?, &Value::from("copyreg"))?;
        let error = invoke(heap, Value::Object(original), "__reduce_ex__", vec![Value::from(4)]).err().unwrap();
        assert!(matches!(error, RuntimeError::TypeError(ref message) if message == "__getnewargs_ex__ should return a tuple, not 'int'"));
        Ok(())
    }).unwrap();
}
