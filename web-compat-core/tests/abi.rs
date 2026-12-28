use pyrustc_web_compat_core::{NativeCallbacks, NativeSchema};
use serde_json::{Value, json};

#[test]
fn arbitrary_precision_round_trip_does_not_convert_to_f64() {
    let schema = NativeSchema::compile(
        &json!({"type":"int","strict":true}),
        NativeCallbacks::default(),
    )
    .unwrap();
    let input: Value = serde_json::from_str("1267650600228229401496703205376").unwrap();
    let value = schema.validate(&input).unwrap();
    assert_eq!(
        schema.to_json(&value).unwrap(),
        "1267650600228229401496703205376"
    );
}

#[test]
fn unsupported_options_and_unbound_callbacks_fail_at_schema_compile() {
    let unknown = NativeSchema::compile(
        &json!({"type":"int","strict":true,"metadata":{},"unexpected":true}),
        NativeCallbacks::default(),
    );
    assert!(
        unknown
            .err()
            .unwrap()
            .reason
            .contains("unsupported schema option")
    );
    let callback = NativeSchema::compile(
        &json!({"type":"function-after","function":{"type":"no-info","function":{"$native_callback":"missing"}},"schema":{"type":"int","strict":true}}),
        NativeCallbacks::default(),
    );
    assert!(
        callback
            .err()
            .unwrap()
            .reason
            .contains("unbound native callback")
    );
    let invalid = NativeSchema::compile(
        &json!({"type":"typed-dict","strict":true,"fields":{},"extra_behavior":7}),
        NativeCallbacks::default(),
    );
    assert!(invalid.is_err());
}

#[test]
fn metadata_on_the_original_fastapi_query_schema_is_inert() {
    let raw = json!({
        "type": "default",
        "schema": {"type": "int", "ge": 1, "metadata": {}},
        "default": 1,
    });
    let plan = NativeSchema::compile_for_python(&raw).unwrap();
    assert_eq!(plan.validate(&json!("2")).unwrap(), json!(2));
    assert_eq!(plan.validate(&json!(0)).unwrap_err()[0].kind, "greater_than_equal");
    assert_eq!(plan.to_json(&json!(2)).unwrap(), "2");
    assert_eq!(raw["schema"]["metadata"], json!({}));
}

#[test]
fn schema_metadata_does_not_hide_a_field_or_its_value() {
    let schema = NativeSchema::compile_for_python(&json!({
        "type": "typed-dict",
        "metadata": {"$native_callback": "unbound_and_unused"},
        "fields": {
            "metadata": {
                "type": "typed-dict-field",
                "metadata": "field annotation",
                "schema": {"type": "str", "metadata": [42, null]},
            },
            "scores": {
                "type": "typed-dict-field",
                "schema": {
                    "type": "list", "metadata": null,
                    "items_schema": {
                        "type": "nullable", "metadata": false,
                        "schema": {"type": "float", "gt": 0, "metadata": {}},
                    },
                },
            },
            "choice": {
                "type": "typed-dict-field",
                "schema": {"type": "literal", "expected": ["keep"], "metadata": 7},
            },
        },
    }))
    .unwrap();
    let input = json!({"metadata": "input value", "scores": [null, 2.5], "choice": "keep"});
    let validated = schema.validate(&input).unwrap();
    assert_eq!(validated, input);
    assert_eq!(schema.serialize_value(&validated).unwrap(), input);
}

#[test]
fn nested_error_locations_and_order_preserve_declared_fields() {
    let schema = NativeSchema::compile(&json!({"type":"typed-dict","strict":true,"extra_behavior":"forbid","fields":{
        "z":{"type":"typed-dict-field","schema":{"type":"list","strict":true,"items_schema":{"type":"int","strict":true}}},
        "a":{"type":"typed-dict-field","schema":{"type":"bool","strict":true}}
    }}), NativeCallbacks::default()).unwrap();
    let errors = schema
        .validate(&json!({"z":["bad"],"a":1,"extra":true}))
        .unwrap_err();
    assert_eq!(
        errors.iter().map(|e| e.loc.clone()).collect::<Vec<_>>(),
        vec![
            vec![json!("z"), json!(0)],
            vec![json!("a")],
            vec![json!("extra")]
        ]
    );
}

#[test]
fn callback_failure_is_structured_and_native_serializer_is_invoked() {
    let mut callbacks = NativeCallbacks::default();
    callbacks.register("reject", |_| Err("rejected".into()));
    let schema = NativeSchema::compile(&json!({"type":"function-after","function":{"type":"no-info","function":{"$native_callback":"reject"}},"schema":{"type":"int","strict":true}}), callbacks).unwrap();
    let errors = schema.validate(&json!(2)).unwrap_err();
    assert_eq!(errors[0].kind, "value_error");
    assert_eq!(errors[0].ctx, Some(json!({"error":"rejected"})));
    let mut callbacks = NativeCallbacks::default();
    callbacks.register("tag", |v| Ok(json!(format!("n={v}"))));
    let schema = NativeSchema::compile(
        &json!({
            "type": "int", "strict": true,
            "serialization": {
                "type": "function-plain", "function": {"$native_callback": "tag"},
                "metadata": false,
                "return_schema": {"type": "str", "metadata": {"title": "Tagged value"}},
            },
        }),
        callbacks,
    )
    .unwrap();
    let value = schema.validate(&json!(7)).unwrap();
    assert_eq!(schema.to_json(&value).unwrap(), "\"n=7\"");
}

#[test]
fn required_default_schema_is_rejected_instead_of_weakening_required() {
    let schema = json!({"type":"typed-dict","strict":true,"fields":{"x":{"type":"typed-dict-field","required":true,"schema":{"type":"default","schema":{"type":"int","strict":true},"default":7}}}});
    assert!(
        NativeSchema::compile(&schema, NativeCallbacks::default())
            .err()
            .unwrap()
            .reason
            .contains("required field cannot have a default")
    );
}

#[test]
fn exclude_none_omits_only_typed_dictionary_fields() {
    let inner = json!({
        "type": "typed-dict",
        "fields": {"optional": {"type": "typed-dict-field", "schema": {"type": "any"}}},
    });
    let schema = NativeSchema::compile_for_python(&json!({
        "type": "typed-dict",
        "fields": {
            "optional": {"type": "typed-dict-field", "schema": {"type": "any"}},
            "items": {"type": "typed-dict-field", "schema": {
                "type": "list", "items_schema": {"type": "nullable", "schema": inner},
            }},
            "mapping": {"type": "typed-dict-field", "schema": {"type": "any"}},
        },
    }))
    .unwrap();
    let value = json!({"optional": null, "items": [null, {"optional": null}], "mapping": {"value": null}});
    let validated = schema.validate(&value).unwrap();
    assert_eq!(schema.serialize_value(&validated).unwrap(), value);
    assert_eq!(
        schema.serialize_value_with_exclude_none(&validated, true).unwrap(),
        json!({"items": [null, {}], "mapping": {"value": null}}),
    );
}
