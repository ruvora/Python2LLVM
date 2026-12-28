use pyrustc_web_compat_runtime::*;
mod support;

#[test]
fn descriptor_class_creation_and_call_observation_corpus() {
    let observed = support::run();
    assert_eq!(observed["c3_mro"], serde_json::json!(["D", "B", "C", "A"]));
    assert_eq!(observed["class_call"]["result"], "12");
    assert_eq!(observed["exception_identity"]["same_exception"], true);
    assert_eq!(
        observed["class_hooks"]["events"],
        serde_json::json!([
            "prepare",
            "body",
            "meta_new:before",
            "set_name:Child.field",
            "init_subclass:Child:yes",
            "meta_new:after",
            "meta_init"
        ])
    );
}

fn class(heap: &Heap, name: &str, bases: Vec<ObjectHandle>) -> ObjectHandle {
    heap.type_object(TypeMetadata {
        name: name.into(),
        module: "tests".into(),
        bases,
    })
    .unwrap()
}

#[test]
fn c3_diamond_lookup_and_inconsistent_order_rejection() {
    let heap = Heap::new();
    let a = class(&heap, "A", vec![]);
    let b = class(&heap, "B", vec![a]);
    let c = class(&heap, "C", vec![a]);
    let d = class(&heap, "D", vec![b, c]);
    assert_eq!(heap.type_mro(d).unwrap(), vec![d, b, c, a]);
    heap.set_attr(a, "value", Value::from(1i64)).unwrap();
    heap.set_attr(c, "value", Value::from(2i64)).unwrap();
    assert_eq!(
        heap.lookup_type_attr(d, "value").unwrap(),
        Some(Value::from(2i64))
    );
    let x = class(&heap, "X", vec![]);
    let y = class(&heap, "Y", vec![]);
    let xy = class(&heap, "XY", vec![x, y]);
    let yx = class(&heap, "YX", vec![y, x]);
    assert!(matches!(
        heap.type_object(TypeMetadata {
            name: "Bad".into(),
            module: "tests".into(),
            bases: vec![xy, yx]
        }),
        Err(RuntimeError::TypeError(_))
    ));
}

#[test]
fn keyword_errors_precede_excess_positional_like_cpython() {
    let signature = Signature {
        parameters: vec![Parameter::required("x", ParameterKind::PositionalOrKeyword)],
        ..Default::default()
    };
    let mut args = CallArgs::default();
    args.positional(Value::from(1i64));
    args.positional(Value::from(2i64));
    args.keyword("x", Value::from(3i64));
    assert_eq!(
        signature.bind(&args).unwrap_err(),
        BindError::MultipleValues("x".into())
    );
    args.arguments.pop();
    args.keyword("z", Value::from(3i64));
    assert_eq!(
        signature.bind(&args).unwrap_err(),
        BindError::UnexpectedKeyword("z".into())
    );
    args.arguments.pop();
    assert!(matches!(
        signature.bind(&args),
        Err(BindError::TooManyPositional { .. })
    ));
}

fn detached_read(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let child = heap.get_attr(env, "child")?.unwrap();
    heap.set_attr(env, "child", Value::None)?;
    heap.collect()?;
    heap.kind(child.object().unwrap())?;
    Ok(child)
}
#[test]
fn attribute_read_is_a_native_frame_root_after_parent_mutation() {
    let mut heap = Heap::new();
    let env = heap.module("env").unwrap();
    let child = heap.list(vec![]).unwrap();
    heap.set_attr(env, "child", Value::Object(child)).unwrap();
    let function = heap
        .function(NativeFunction {
            code: detached_read,
            environment: Some(env),
            metadata: FunctionMetadata {
                signature: Signature::default(),
                ..Default::default()
            },
        })
        .unwrap();
    let result = heap.call(function, CallArgs::default()).unwrap();
    heap.collect().unwrap();
    assert_eq!(result.get().unwrap(), Value::Object(child));
}

#[test]
fn primitive_helpers_preserve_big_integer_and_reject_unimplemented_custom_truth() {
    let heap = Heap::new();
    let big = num_bigint::BigInt::from(1u8) << 100usize;
    assert_eq!(
        add(&heap, Value::Int(big.clone()), Value::from(1i64)).unwrap(),
        Value::Int(big.clone() + 1)
    );
    assert_eq!(
        multiply(&heap, Value::Int(big.clone()), Value::from(2i64)).unwrap(),
        Value::Int(big * 2)
    );
    assert_eq!(
        subtract(&heap, Value::from(3i64), Value::from(5i64)).unwrap(),
        Value::from(-2i64)
    );
    assert!(!truthy(&heap, &Value::None).unwrap());
    assert!(truthy(&heap, &Value::Float(f64::NAN)).unwrap());
    let Value::Float(negative_zero) = negate(&heap, Value::Float(0.0)).unwrap() else {
        panic!("expected float")
    };
    assert_eq!(negative_zero, 0.0);
    assert!(negative_zero.is_sign_negative());
}

#[test]
fn float_spelling_keeps_cpython_exponent_padding_thresholds_and_negative_zero() {
    for (value, expected) in [
        (1e-7, "1e-07"),
        (1e20, "1e+20"),
        (1e16, "1e+16"),
        (1e15, "1000000000000000.0"),
        (1e-4, "0.0001"),
        (-0.0, "-0.0"),
    ] {
        assert_eq!(format_float(value), expected);
    }
}

fn newly_raised(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let exception = heap.exception("ValueError", "allocated in callback", None)?;
    heap.collect()?;
    Err(RuntimeError::Raised(exception))
}
#[test]
fn raised_exception_identity_is_a_root_after_native_frame_and_callee_drop() {
    let mut heap = Heap::new();
    let function = heap
        .function(NativeFunction {
            code: newly_raised,
            environment: None,
            metadata: FunctionMetadata::default(),
        })
        .unwrap();
    let exception = match heap.call(function, CallArgs::default()) {
        Err(RuntimeError::Raised(exception)) => exception,
        _ => panic!("expected raised exception"),
    };
    let collection = heap.collect().unwrap();
    assert_eq!(collection.pending_errors, 1);
    assert_eq!(
        heap.exception_info(exception).unwrap().message,
        "allocated in callback"
    );
    heap.clear_exception(exception).unwrap();
    assert_eq!(heap.collect().unwrap().reclaimed, 1);
    assert!(matches!(
        heap.kind(exception),
        Err(RuntimeError::StaleHandle(_))
    ));
}

fn allocate_self(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.instance(
        arguments.get("cls").unwrap().object().unwrap(),
    )?))
}
fn return_other(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(99i64))
}
fn forbidden_init(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    panic!("__init__ must be skipped for unrelated __new__ return")
}
#[test]
fn custom_new_without_init_accepts_its_args_and_unrelated_return_skips_init() {
    let mut heap = Heap::new();
    let owner = class(&heap, "NewOnly", vec![]);
    let signature = Signature {
        parameters: vec![
            Parameter::required("cls", ParameterKind::PositionalOrKeyword),
            Parameter::required("value", ParameterKind::PositionalOrKeyword),
        ],
        ..Default::default()
    };
    let new = heap
        .function(NativeFunction {
            code: allocate_self,
            environment: None,
            metadata: FunctionMetadata {
                signature: signature.clone(),
                ..Default::default()
            },
        })
        .unwrap();
    heap.set_attr(owner, "__new__", Value::Object(new)).unwrap();
    let mut args = CallArgs::default();
    args.positional(Value::from(7i64));
    let instance = heap.call(owner, args.clone()).unwrap();
    assert_eq!(
        heap.kind(instance.get().unwrap().object().unwrap())
            .unwrap(),
        ObjectKind::Instance
    );
    let other = class(&heap, "Other", vec![]);
    let new = heap
        .function(NativeFunction {
            code: return_other,
            environment: None,
            metadata: FunctionMetadata {
                signature,
                ..Default::default()
            },
        })
        .unwrap();
    let init = heap
        .function(NativeFunction {
            code: forbidden_init,
            environment: None,
            metadata: FunctionMetadata::default(),
        })
        .unwrap();
    heap.set_attr(other, "__new__", Value::Object(new)).unwrap();
    heap.set_attr(other, "__init__", Value::Object(init))
        .unwrap();
    assert_eq!(
        heap.call(other, args).unwrap().get().unwrap(),
        Value::from(99i64)
    );
}
