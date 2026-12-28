use num_bigint::BigInt;
use pyrustc_web_compat_runtime::*;

#[test]
fn actual_math_module_uses_canonical_native_functions_and_pydatetime_modf_values() {
    let mut heap = Heap::new();
    let module = heap.import_module("math").unwrap();
    let handle = module.get().unwrap().object().unwrap();
    assert_eq!(
        heap.import_module("math").unwrap().get().unwrap(),
        module.get().unwrap()
    );
    assert_eq!(
        heap.get_attr(handle, "pi").unwrap(),
        Some(Value::Float(std::f64::consts::PI))
    );
    let method = heap.get_attribute(module.get().unwrap(), "modf").unwrap();
    assert_eq!(
        heap.type_of(&method.get().unwrap()).unwrap(),
        heap.builtin_type(BuiltinType::BuiltinFunctionOrMethod)
            .unwrap()
    );
    let result = heap
        .call(
            method.get().unwrap().object().unwrap(),
            CallArgs {
                arguments: vec![Argument::Positional(Value::Float(-1.25))],
            },
        )
        .unwrap();
    assert_eq!(
        heap.tuple_items(result.get().unwrap().object().unwrap())
            .unwrap(),
        vec![Value::Float(-0.25), Value::Float(-1.)]
    );
    for number in [0., -0., f64::INFINITY, f64::NEG_INFINITY] {
        let result = native_math_call(&heap, "modf", vec![Value::Float(number)])
            .unwrap()
            .object()
            .unwrap();
        let parts = heap.tuple_items(result).unwrap();
        let Value::Float(fraction) = parts[0] else {
            panic!()
        };
        assert_eq!(fraction.to_bits(), 0.0_f64.copysign(number).to_bits());
        assert_eq!(parts[1], Value::Float(number));
    }
    assert!(matches!(
        heap.get_attribute(module.get().unwrap(), "fsum"),
        Err(_)
    ));
}
#[test]
fn arbitrary_integer_rounding_logarithms_and_scaled_subnormal_results_preserve_ranges() {
    let heap = Heap::new();
    let integer = BigInt::from(10).pow(1000);
    for name in ["floor", "ceil", "trunc"] {
        assert_eq!(
            native_math_call(&heap, name, vec![Value::Int(integer.clone())]).unwrap(),
            Value::Int(integer.clone())
        );
    }
    assert!(matches!(
        native_math_call(&heap, "isfinite", vec![Value::Int(integer.clone())]),
        Err(RuntimeError::OverflowError(_))
    ));
    let Value::Float(value) =
        native_math_call(&heap, "log2", vec![Value::Int(BigInt::from(1) << 10000)]).unwrap()
    else {
        panic!()
    };
    assert_eq!(value, 10000.);
    for (number, exponent, expected) in [
        (1., -1074, 1u64),
        (-1., -1075, 0x8000000000000000),
        (1.5, -1074, 2u64),
        (0.5, 1024, 0x7fe0000000000000),
    ] {
        let Value::Float(value) = native_math_call(
            &heap,
            "ldexp",
            vec![Value::Float(number), Value::from(exponent)],
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(value.to_bits(), expected);
    }
    let result = native_math_call(&heap, "frexp", vec![Value::Float(f64::from_bits(1))])
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(
        heap.tuple_items(result).unwrap(),
        vec![Value::Float(0.5), Value::from(-1073)]
    );
    assert!(matches!(
        native_math_call(&heap, "ldexp", vec![Value::Float(1.), Value::Int(integer)]),
        Err(RuntimeError::OverflowError(_))
    ));
}
fn returned(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let value = heap.get_attr(environment.unwrap(), "value")?.unwrap();
    heap.collect()?;
    Ok(value)
}
fn method(
    heap: &Heap,
    class: ObjectHandle,
    name: &str,
    environment: ObjectHandle,
    code: NativeCode,
) {
    let method = heap
        .function(NativeFunction {
            code,
            environment: Some(environment),
            metadata: FunctionMetadata {
                signature: Signature {
                    parameters: vec![Parameter::required("self", ParameterKind::PositionalOnly)],
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.set_attr(class, name, Value::Object(method)).unwrap();
}
#[test]
fn rounding_special_methods_return_original_values_while_trunc_never_uses_float_fallback() {
    let heap = Heap::new();
    let class = heap
        .type_object(TypeMetadata {
            name: "Custom".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let env = heap.module("state").unwrap();
    let payload = heap.list(vec![Value::from(17)]).unwrap();
    heap.set_attr(env, "value", Value::Object(payload)).unwrap();
    for name in ["__floor__", "__ceil__", "__trunc__"] {
        method(&heap, class, name, env, returned);
    }
    let instance = heap.instance(class).unwrap();
    let _root = heap.root(Value::Object(instance)).unwrap();
    for name in ["floor", "ceil", "trunc"] {
        assert_eq!(
            native_math_call(&heap, name, vec![Value::Object(instance)]).unwrap(),
            Value::Object(payload)
        );
    }
    let other = heap
        .type_object(TypeMetadata {
            name: "OnlyFloat".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    method(&heap, other, "__float__", env, returned);
    let other = heap.instance(other).unwrap();
    assert!(
        matches!(native_math_call(&heap,"trunc",vec![Value::Object(other)]),Err(RuntimeError::TypeError(message))if message=="type OnlyFloat doesn't define __trunc__ method")
    );
}
fn converted(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let env = environment.unwrap();
    let receiver = call.get("self").unwrap().object().unwrap();
    let events = heap.get_attr(env, "events")?.unwrap().object().unwrap();
    heap.list_append(events, heap.get_attr(receiver, "name")?.unwrap())?;
    heap.set_attr(env, "owners", Value::None)?;
    heap.collect()?;
    if let Some(Value::Object(error)) = heap.get_attr(receiver, "error")? {
        return Err(heap.raise(error)?);
    }
    Ok(heap.get_attr(receiver, "value")?.unwrap())
}
#[test]
fn float_callbacks_follow_left_to_right_order_pin_all_arguments_and_preserve_raised_identity() {
    let heap = Heap::new();
    let class = heap
        .type_object(TypeMetadata {
            name: "Converted".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let env = heap.module("state").unwrap();
    let events = heap.list(vec![]).unwrap();
    heap.set_attr(env, "events", Value::Object(events)).unwrap();
    method(&heap, class, "__float__", env, converted);
    let x = heap.instance(class).unwrap();
    let y = heap.instance(class).unwrap();
    for (object, name, value) in [(x, "x", 5.5), (y, "y", 2.)] {
        heap.set_attr(object, "name", Value::from(name)).unwrap();
        heap.set_attr(object, "value", Value::Float(value)).unwrap();
    }
    let owners = heap.list(vec![Value::Object(x), Value::Object(y)]).unwrap();
    heap.set_attr(env, "owners", Value::Object(owners)).unwrap();
    assert_eq!(
        native_math_call(&heap, "fmod", vec![Value::Object(x), Value::Object(y)]).unwrap(),
        Value::Float(1.5)
    );
    assert_eq!(
        heap.list_items(events).unwrap(),
        vec![Value::from("x"), Value::from("y")]
    );
    let error = heap
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("original")], None)
        .unwrap();
    heap.set_attr(x, "error", Value::Object(error)).unwrap();
    assert!(
        matches!(native_math_call(&heap,"copysign",vec![Value::Object(x),Value::Object(y)]),Err(RuntimeError::Raised(actual))if actual==error)
    );
    heap.clear_exception(error).unwrap();
    assert_eq!(heap.list_items(events).unwrap().len(), 3);
}
#[test]
fn math_domain_errors_and_large_argument_trig_do_not_use_broken_gnu_reduction() {
    let heap = Heap::new();
    assert!(
        matches!(native_math_call(&heap,"sqrt",vec![Value::Float(-1.)]),Err(RuntimeError::ValueError(message))if message=="expected a nonnegative input, got -1.0")
    );
    assert!(
        matches!(native_math_call(&heap,"exp",vec![Value::Float(1000.)]),Err(RuntimeError::OverflowError(message))if message=="math range error")
    );
    assert!(
        matches!(native_math_call(&heap,"log",vec![Value::Float(2.),Value::Float(1.)]),Err(RuntimeError::ZeroDivisionError(message))if message=="division by zero")
    );
    let Value::Float(result) =
        native_math_call(&heap, "sin", vec![Value::Float(f64::MAX)]).unwrap()
    else {
        panic!()
    };
    assert!((result - 0.004961954789184062).abs() < 1e-17);
    let Value::Float(result) = native_math_call(
        &heap,
        "hypot",
        vec![Value::Float(f64::NAN), Value::Float(f64::INFINITY)],
    )
    .unwrap() else {
        panic!()
    };
    assert_eq!(result, f64::INFINITY);
}

#[test]
fn actual_integer_subtype_slots_override_float_rounding_but_not_log_or_ldexp_payloads() {
    let heap = Heap::new();
    let class = heap
        .int_enum_type("test", "Numeric", vec![("A".into(), BigInt::from(9))])
        .unwrap();
    let float_env = heap.module("floating").unwrap();
    heap.set_attr(float_env, "value", Value::Float(16.))
        .unwrap();
    method(&heap, class, "__float__", float_env, returned);
    let round_env = heap.module("rounding").unwrap();
    heap.set_attr(round_env, "value", Value::from("actual override"))
        .unwrap();
    for name in ["__floor__", "__ceil__", "__trunc__"] {
        method(&heap, class, name, round_env, returned);
    }
    let value = heap.get_attr(class, "A").unwrap().unwrap();
    let _root = heap.root(value.clone()).unwrap();
    assert_eq!(
        native_math_call(&heap, "sqrt", vec![value.clone()]).unwrap(),
        Value::Float(4.)
    );
    for name in ["floor", "ceil", "trunc"] {
        assert_eq!(
            native_math_call(&heap, name, vec![value.clone()]).unwrap(),
            Value::from("actual override")
        );
    }
    assert_eq!(
        native_math_call(&heap, "log2", vec![value.clone()]).unwrap(),
        Value::Float(9.0_f64.log2())
    );
    assert_eq!(
        native_math_call(&heap, "ldexp", vec![Value::Float(1.), value]).unwrap(),
        Value::Float(512.)
    );
}

#[test]
fn escaped_math_builtin_preserves_actual_module_receiver_and_collects_unreachable_cycle() {
    let mut heap = Heap::new();
    let module = heap.import_module("math").unwrap();
    let handle = module.get().unwrap().object().unwrap();
    let function = heap.get_attribute(module.get().unwrap(), "modf").unwrap();
    assert_eq!(
        heap.get_attribute(function.get().unwrap(), "__self__")
            .unwrap()
            .get()
            .unwrap(),
        module.get().unwrap()
    );
    heap.dict_remove(heap.modules_dict().unwrap(), &Value::from("math"))
        .unwrap();
    drop(module);
    heap.collect().unwrap();
    assert_eq!(heap.kind(handle).unwrap(), ObjectKind::Module);
    drop(function);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(handle),
        Err(RuntimeError::StaleHandle(_))
    ));
}
