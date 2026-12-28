use pyrustc_web_compat_core::{NativeCallbacks, NativeSchema};
use serde_json::{Value, json};

#[test]
fn finite_scalar_leaves_match_the_pinned_core_oracle() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/float-literal-cpython.json")).unwrap();
    for case in cases {
        let plan = NativeSchema::compile_for_python(&case["schema"]).unwrap();
        let result = plan.validate_with_strict(&case["input"], case["strict"].as_bool());
        if let Some(expected) = case.get("result") {
            assert_eq!(result.unwrap(), expected.clone(), "{case}");
        } else {
            assert_eq!(serde_json::to_value(result.unwrap_err()).unwrap(), case["errors"], "{case}");
        }
    }
}

#[test]
fn scalar_compilation_preserves_the_strict_and_finite_boundaries() {
    let schema = json!({"type":"float","gt":0});
    assert!(NativeSchema::compile(&schema, NativeCallbacks::default()).is_err());
    let plan = NativeSchema::compile(
        &json!({"type":"float","strict":true,"gt":0}), NativeCallbacks::default(),
    ).unwrap();
    assert_eq!(plan.validate(&json!(2)).unwrap(), json!(2.0));
    assert_eq!(plan.validate(&json!(true)).unwrap_err()[0].kind, "float_type");
    assert_eq!(plan.validate(&json!("2")).unwrap_err()[0].kind, "float_type");

    let literal = json!({"type":"literal","expected":["bearer"]});
    assert!(NativeSchema::compile(&literal, NativeCallbacks::default()).is_err());
    assert!(NativeSchema::compile_for_python(&literal).is_ok());
    for unsupported in [
        json!({"type":"float","allow_inf_nan":true}),
        json!({"type":"float","gt":"0"}),
        json!({"type":"float","multiple_of":0.5}),
        json!({"type":"literal","expected":[]}),
        json!({"type":"literal","expected":[{"custom":true}]}),
        json!({"type":"literal","expected":[1.0]}),
    ] {
        assert!(NativeSchema::compile_for_python(&unsupported).is_err(), "{unsupported}");
    }
}
