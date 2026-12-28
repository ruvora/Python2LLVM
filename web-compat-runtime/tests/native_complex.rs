use pyrustc_web_compat_runtime::{
    BinaryOperator, BuiltinType, CallArgs, Comparison, Heap, RootGuard, RuntimeError, Value,
    binary_operation, compare_values, invoke_special, representation_value, truthy,
};

fn make(heap: &mut Heap, values: Vec<Value>) -> RootGuard {
    let class = heap.builtin_type(BuiltinType::Complex).unwrap();
    let mut args = CallArgs::default();
    for value in values {
        args.positional(value);
    }
    heap.call_value(Value::Object(class), args).unwrap()
}

fn write(heap: &Heap, value: &Value) -> String {
    representation_value(heap, value).unwrap()
}

#[test]
fn canonical_complex_preserves_its_float_components_and_identity() {
    let mut heap = Heap::new();
    let registered = heap
        .lookup_builtin("complex")
        .unwrap()
        .unwrap()
        .get()
        .unwrap();
    let class = heap.builtin_type(BuiltinType::Complex).unwrap();
    assert_eq!(registered, Value::Object(class));
    let guard = make(&mut heap, vec![Value::from(3_i64), Value::from(4_i64)]);
    let value = guard.get().unwrap();
    assert_eq!(heap.type_of(&value).unwrap(), class);
    assert_eq!(
        heap.get_attribute(value.clone(), "real")
            .unwrap()
            .get()
            .unwrap(),
        Value::Float(3.0)
    );
    assert_eq!(
        heap.get_attribute(value.clone(), "imag")
            .unwrap()
            .get()
            .unwrap(),
        Value::Float(4.0)
    );
    assert_eq!(write(&heap, &value), "(3+4j)");
    assert_eq!(make(&mut heap, vec![value.clone()]).get().unwrap(), value);
    assert!(truthy(&heap, &value).unwrap());
    assert_eq!(
        invoke_special(&heap, &value, "__abs__", &[])
            .unwrap()
            .unwrap()
            .get()
            .unwrap(),
        Value::Float(5.0)
    );

    let value = make(&mut heap, vec![Value::Float(-0.0), Value::Float(-0.0)])
        .get()
        .unwrap();
    assert!(!truthy(&heap, &value).unwrap());
    assert_eq!(write(&heap, &value), "(-0-0j)");
    let value = make(&mut heap, vec![Value::from(" (١_٠-2.50j) ")])
        .get()
        .unwrap();
    assert_eq!(write(&heap, &value), "(10-2.5j)");
    for source in ["1 + 2j", "1j+2", "1__0j", "(3+2j))"] {
        let mut args = CallArgs::default();
        args.positional(Value::from(source));
        assert!(matches!(
            heap.call_value(registered.clone(), args),
            Err(RuntimeError::ValueError(_))
        ));
    }
    let mut args = CallArgs::default();
    args.keyword("imag", Value::Float(-0.0));
    let negative_zero = heap.call_value(registered, args).unwrap().get().unwrap();
    assert_eq!(write(&heap, &negative_zero), "-0j");
}

#[test]
fn complex_numbers_use_native_arithmetic_and_exact_numeric_equality() {
    let mut heap = Heap::new();
    let left = make(&mut heap, vec![Value::from(3_i64), Value::from(4_i64)]);
    let right = make(&mut heap, vec![Value::from(1_i64), Value::from(-2_i64)]);
    let left = left.get().unwrap();
    let right = right.get().unwrap();
    for (operator, expected) in [
        (BinaryOperator::Add, "(4+2j)"),
        (BinaryOperator::Subtract, "(2+6j)"),
        (BinaryOperator::Multiply, "(11-2j)"),
        (BinaryOperator::TrueDivide, "(-1+2j)"),
    ] {
        let result = binary_operation(&heap, left.clone(), right.clone(), operator).unwrap();
        assert_eq!(write(&heap, &result), expected);
    }
    let squared = binary_operation(
        &heap,
        left.clone(),
        Value::from(2_i64),
        BinaryOperator::Power,
    )
    .unwrap();
    assert_eq!(write(&heap, &squared), "(-7+24j)");
    let quotient = binary_operation(
        &heap,
        Value::from(2_i64),
        left.clone(),
        BinaryOperator::TrueDivide,
    )
    .unwrap();
    assert_eq!(write(&heap, &quotient), "(0.24-0.32j)");
    let negate = invoke_special(&heap, &left, "__neg__", &[])
        .unwrap()
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(write(&heap, &negate), "(-3-4j)");
    let conjugate = heap
        .get_attribute(left.clone(), "conjugate")
        .unwrap()
        .get()
        .unwrap();
    let conjugate = heap
        .call_value(conjugate, CallArgs::default())
        .unwrap()
        .get()
        .unwrap();
    assert_eq!(write(&heap, &conjugate), "(3-4j)");

    let real = heap.complex(9_007_199_254_740_992.0, 0.0).unwrap();
    assert_eq!(
        compare_values(
            &heap,
            real.clone(),
            Value::from(9_007_199_254_740_993_i64),
            Comparison::Equal
        )
        .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        compare_values(
            &heap,
            real,
            Value::from(9_007_199_254_740_992_i64),
            Comparison::Equal
        )
        .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        compare_values(
            &heap,
            left.clone(),
            Value::from(3_i64),
            Comparison::NotEqual
        )
        .unwrap(),
        Value::Bool(true)
    );
    let nan = heap.complex(f64::NAN, 0.0).unwrap();
    assert_eq!(
        compare_values(&heap, nan.clone(), nan, Comparison::Equal).unwrap(),
        Value::Bool(false)
    );
    assert!(matches!(
        binary_operation(&heap, left, Value::from(0_i64), BinaryOperator::TrueDivide),
        Err(RuntimeError::ZeroDivisionError(_))
    ));
    let result = binary_operation(
        &heap,
        Value::Float(-1.0),
        Value::Float(0.5),
        BinaryOperator::Power,
    )
    .unwrap();
    assert_eq!(write(&heap, &result), "(6.123233995736766e-17+1j)");
}

#[test]
fn complex_dictionary_and_set_keys_share_python_numeric_equality() {
    let heap = Heap::new();
    let dictionary = heap.dict().unwrap();
    let _dictionary = heap.root(Value::Object(dictionary)).unwrap();
    let two = heap.complex(2.0, -0.0).unwrap();
    heap.dict_set(dictionary, two.clone(), Value::from("two"))
        .unwrap();
    assert_eq!(
        heap.dict_get(dictionary, &Value::from(2_i64)).unwrap(),
        Some(Value::from("two"))
    );

    let value = heap.complex(1.0, 2.0).unwrap();
    let tuple = Value::Object(heap.tuple(vec![value.clone()]).unwrap());
    heap.dict_set(dictionary, tuple, Value::from("pair"))
        .unwrap();
    let equal = heap.complex(1.0, 2.0).unwrap();
    let tuple = Value::Object(heap.tuple(vec![equal.clone()]).unwrap());
    assert_eq!(
        heap.dict_get(dictionary, &tuple).unwrap(),
        Some(Value::from("pair"))
    );

    let set = heap
        .set_from_values(vec![two, Value::from(2_i64), value, equal.clone()])
        .unwrap();
    assert_eq!(heap.set_len(set).unwrap(), 2);
    assert!(heap.set_contains(set, &equal).unwrap());

    let nan = heap.complex(f64::NAN, 0.0).unwrap();
    heap.dict_set(dictionary, nan.clone(), Value::from("nan"))
        .unwrap();
    assert_eq!(
        heap.dict_get(dictionary, &nan).unwrap(),
        Some(Value::from("nan"))
    );
    assert_eq!(
        heap.dict_get(dictionary, &heap.complex(f64::NAN, 0.0).unwrap())
            .unwrap(),
        None
    );
}
