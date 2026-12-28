use pyrustc_web_compat_runtime::*;

fn decode(row: &serde_json::Value) -> Value {
    let text = row["value"].as_str().unwrap();
    match row["kind"].as_str().unwrap() {
        "int" => Value::Int(text.parse().unwrap()),
        "float" => Value::Float(text.parse().unwrap()),
        "bool" => Value::Bool(text == "True"),
        "str" => Value::from(text),
        _ => unreachable!(),
    }
}
#[test]
fn integers_floats_bitwise_and_exact_integer_ratios_match_cpython314() {
    let reference: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/arithmetic-python314.json")).unwrap();
    let heap = Heap::new();
    let mut differences = Vec::new();
    for row in reference["cases"].as_array().unwrap() {
        use BinaryOperator::*;
        let op = match row["op"].as_str().unwrap() {
            "TrueDivide" => TrueDivide,
            "FloorDivide" => FloorDivide,
            "Modulo" => Modulo,
            "Power" => Power,
            "LeftShift" => LeftShift,
            "RightShift" => RightShift,
            "BitOr" => BitOr,
            "BitXor" => BitXor,
            "BitAnd" => BitAnd,
            _ => unreachable!(),
        };
        let output = binary_operation(&heap, decode(&row["left"]), decode(&row["right"]), op);
        let matches = if row.get("output").is_some() {
            let expected = decode(&row["output"]);
            match (&output, expected) {
                (Ok(Value::Float(actual)), Value::Float(expected)) => {
                    actual.is_nan() && expected.is_nan() || actual.to_bits() == expected.to_bits()
                }
                (Ok(actual), expected) => actual == &expected && actual.kind() == expected.kind(),
                _ => false,
            }
        } else {
            match &output {
                Err(RuntimeError::ValueError(message)) => {
                    row["error"] == "ValueError" && row["message"] == message.as_str()
                }
                Err(RuntimeError::ZeroDivisionError(message)) => {
                    row["error"] == "ZeroDivisionError" && row["message"] == message.as_str()
                }
                Err(RuntimeError::OverflowError(message)) => {
                    row["error"] == "OverflowError" && row["message"] == message.as_str()
                }
                _ => false,
            }
        };
        if !matches {
            differences.push(format!("{row}: {output:?}"));
        }
    }
    assert!(
        differences.is_empty(),
        "{} differences:\n{}",
        differences.len(),
        differences.join("\n")
    );
}

#[test]
fn sequence_repetition_preserves_shared_elements() {
    let heap = Heap::new();
    let child = heap.list(vec![]).unwrap();
    let list = heap.list(vec![Value::Object(child)]).unwrap();
    let result = binary_operation(
        &heap,
        Value::Object(list),
        Value::from(3),
        BinaryOperator::Multiply,
    )
    .unwrap();
    let result = heap.root(result).unwrap();
    assert_eq!(
        heap.list_items(result.get().unwrap().object().unwrap())
            .unwrap(),
        vec![Value::Object(child); 3]
    );
    heap.collect().unwrap();
    assert!(heap.kind(child).is_ok());
    assert_eq!(
        binary_operation(
            &heap,
            Value::from(-2),
            Value::from("한🙂"),
            BinaryOperator::Multiply
        )
        .unwrap(),
        Value::from("")
    );
}

#[test]
fn bounded_arithmetic_preserves_arbitrary_precision_at_both_integer_bounds() {
    use BinaryOperator::{Add, Multiply, Subtract};
    let heap = Heap::new();
    let cases = [
        (Add, 12, 30, "42"),
        (Subtract, -10, 4, "-14"),
        (Multiply, -7, 6, "-42"),
        (Add, i64::MAX, 1, "9223372036854775808"),
        (Subtract, i64::MIN, 1, "-9223372036854775809"),
        (Multiply, i64::MIN, -1, "9223372036854775808"),
    ];
    for (operator, left, right, expected) in cases {
        let expected = Value::Int(expected.parse().unwrap());
        assert_eq!(binary_operation(&heap, left.into(), right.into(), operator).unwrap(), expected);
        assert_eq!(inplace_operation(&heap, left.into(), right.into(), operator).unwrap(), expected);
    }
}
