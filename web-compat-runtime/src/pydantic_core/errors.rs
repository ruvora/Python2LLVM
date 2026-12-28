//! Pydantic error objects retain their own type, template and context. Known
//! templates match the core-schema nodes supported by the native engine.
use super::*;

struct ErrorTemplate {
    name: &'static str,
    template: &'static str,
    parameter: Option<(&'static str, &'static str)>,
}

const TEMPLATES: &[ErrorTemplate] = &[
    ErrorTemplate {
        name: "missing",
        template: "Field required",
        parameter: None,
    },
    ErrorTemplate {
        name: "int_type",
        template: "Input should be a valid integer",
        parameter: None,
    },
    ErrorTemplate {
        name: "int_parsing",
        template: "Input should be a valid integer, unable to parse string as an integer",
        parameter: None,
    },
    ErrorTemplate {
        name: "int_from_float",
        template: "Input should be a valid integer, got a number with a fractional part",
        parameter: None,
    },
    ErrorTemplate {
        name: "string_type",
        template: "Input should be a valid string",
        parameter: None,
    },
    ErrorTemplate {
        name: "string_too_short",
        template: "String should have at least {min_length} character{expected_plural}",
        parameter: Some(("StringTooShort", "min_length")),
    },
    ErrorTemplate {
        name: "string_too_long",
        template: "String should have at most {max_length} character{expected_plural}",
        parameter: Some(("StringTooLong", "max_length")),
    },
    ErrorTemplate {
        name: "bool_type",
        template: "Input should be a valid boolean",
        parameter: None,
    },
    ErrorTemplate {
        name: "bool_parsing",
        template: "Input should be a valid boolean, unable to interpret input",
        parameter: None,
    },
    ErrorTemplate {
        name: "list_type",
        template: "Input should be a valid list",
        parameter: None,
    },
    ErrorTemplate {
        name: "dict_type",
        template: "Input should be a valid dictionary",
        parameter: None,
    },
    ErrorTemplate {
        name: "extra_forbidden",
        template: "Extra inputs are not permitted",
        parameter: None,
    },
    ErrorTemplate {
        name: "greater_than_equal",
        template: "Input should be greater than or equal to {ge}",
        parameter: Some(("GreaterThanEqual", "ge")),
    },
    ErrorTemplate {
        name: "greater_than",
        template: "Input should be greater than {gt}",
        parameter: Some(("GreaterThan", "gt")),
    },
    ErrorTemplate {
        name: "less_than_equal",
        template: "Input should be less than or equal to {le}",
        parameter: Some(("LessThanEqual", "le")),
    },
    ErrorTemplate {
        name: "less_than",
        template: "Input should be less than {lt}",
        parameter: Some(("LessThan", "lt")),
    },
    ErrorTemplate {
        name: "multiple_of",
        template: "Input should be a multiple of {multiple_of}",
        parameter: Some(("MultipleOf", "multiple_of")),
    },
    ErrorTemplate {
        name: "json_invalid",
        template: "Invalid JSON: {error}",
        parameter: Some(("JsonInvalid", "error")),
    },
    ErrorTemplate {
        name: "json_type",
        template: "JSON input should be string, bytes or bytearray",
        parameter: None,
    },
    ErrorTemplate {
        name: "url_parsing",
        template: "Input should be a valid URL, {error}",
        parameter: Some(("UrlParsing", "error")),
    },
    ErrorTemplate {
        name: "url_type",
        template: "URL input should be a string or URL",
        parameter: None,
    },
    ErrorTemplate {
        name: "value_error",
        template: "Value error, {error}",
        parameter: Some(("ValueError", "error")),
    },
    ErrorTemplate {
        name: "assertion_error",
        template: "Assertion failed, {error}",
        parameter: Some(("AssertionError", "error")),
    },
];

fn unicode(heap: &Heap, value: &Value, name: &str) -> RuntimeResult<Value> {
    heap.native_unicode(value)?
        .map(Value::Unicode)
        .ok_or_else(|| RuntimeError::TypeError(format!("{name} must be a string")))
}

pub(super) fn optional_context(heap: &Heap, value: Option<&Value>) -> RuntimeResult<Value> {
    match value {
        None | Some(Value::None) => Ok(Value::None),
        Some(Value::Object(object)) if heap.kind(*object)? == ObjectKind::Dict => {
            Ok(Value::Object(*object))
        }
        _ => Err(RuntimeError::TypeError(
            "error context must be a dictionary".into(),
        )),
    }
}

pub(super) fn known_template(heap: &Heap, kind: &str, context: &Value) -> RuntimeResult<String> {
    let template = TEMPLATES
        .iter()
        .find(|entry| entry.name == kind)
        .ok_or_else(|| {
            RuntimeError::KeyError(format!("Invalid or unsupported error type: '{kind}'"))
        })?;
    if let Some((internal, parameter)) = template.parameter {
        let value = context
            .object()
            .map(|object| heap.dict_get(object, &Value::from(parameter)))
            .transpose()?
            .flatten();
        if value.is_none() {
            return Err(RuntimeError::TypeError(format!(
                "{internal}: '{parameter}' required in context"
            )));
        }
    }
    Ok(template.template.into())
}

fn new_error(
    heap: &Heap,
    class: ObjectHandle,
    args: &BoundCall,
    fields: Vec<Value>,
) -> RuntimeResult<Value> {
    let error = heap.exception_of(class, args.varargs.clone(), None)?;
    let _error = heap.root(Value::Object(error))?;
    let fields = heap.tuple(fields)?;
    heap.store_pydantic_error_data(error, Value::Object(fields))?;
    Ok(Value::Object(error))
}

fn error_fields(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<Vec<Value>> {
    let fields = heap
        .exception_info(receiver(heap, env)?)?
        .value
        .object()
        .ok_or_else(|| RuntimeError::TypeError("missing native Pydantic error data".into()))?;
    heap.tuple_items(fields)
}

fn custom_new(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (class, call) = constructor_arguments(call)?;
    let [kind, template, trailing @ ..] = call.varargs.as_slice() else {
        return Err(RuntimeError::TypeError(
            "PydanticCustomError requires error_type and message_template".into(),
        ));
    };
    if !call.varkw.is_empty() || trailing.len() > 1 {
        return Err(RuntimeError::TypeError(
            "PydanticCustomError takes two or three positional arguments".into(),
        ));
    }
    new_error(
        heap,
        class,
        &call,
        vec![
            unicode(heap, kind, "error_type")?,
            unicode(heap, template, "message_template")?,
            optional_context(heap, trailing.first())?,
        ],
    )
}

fn known_new(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (class, call) = constructor_arguments(call)?;
    if !call.varkw.is_empty() || !(1..=2).contains(&call.varargs.len()) {
        return Err(RuntimeError::TypeError(
            "PydanticKnownError takes one or two positional arguments".into(),
        ));
    }
    let kind = unicode(heap, &call.varargs[0], "error_type")?;
    let context = optional_context(heap, call.varargs.get(1))?;
    let Value::Unicode(name) = &kind else {
        unreachable!()
    };
    let template = known_template(heap, name, &context)?;
    new_error(
        heap,
        class,
        &call,
        vec![kind, Value::from(template), context],
    )
}

fn error_type(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(error_fields(heap, env)?[0].clone())
}

fn message_template(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(error_fields(heap, env)?[1].clone())
}

fn error_context(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(error_fields(heap, env)?[2].clone())
}

pub(super) fn render_message(
    heap: &Heap,
    template: &Value,
    context: &Value,
) -> RuntimeResult<String> {
    let Value::Unicode(template) = template else {
        return Err(RuntimeError::TypeError(
            "missing error message template".into(),
        ));
    };
    let mut message = template.to_string();
    if let Some(context) = context.object() {
        let items = heap.dict_items(context)?;
        for (key, value) in &items {
            let key = heap.native_unicode(key)?.ok_or_else(|| {
                RuntimeError::TypeError("message context key must be a string".into())
            })?;
            let value = match value {
                Value::Bool(value) => {
                    if *value {
                        "1".into()
                    } else {
                        "0".into()
                    }
                }
                _ => crate::ops::printable(heap, value)?,
            };
            message = message.replace(&format!("{{{key}}}"), &value);
        }
        let length = items.iter().find(|(key, _)| {
            key == &Value::from("max_length") || key == &Value::from("min_length")
        });
        if let Some((_, value)) = length {
            message = message.replace(
                "{expected_plural}",
                if *value == Value::from(1_i64) {
                    ""
                } else {
                    "s"
                },
            );
        }
    }
    Ok(message)
}

fn error_message(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    parse_arguments(&call, "message", &[], 0, 0)?;
    let fields = error_fields(heap, env)?;
    Ok(Value::from(render_message(heap, &fields[1], &fields[2])?))
}

fn error_repr(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let fields = error_fields(heap, env)?;
    let message = render_message(heap, &fields[1], &fields[2])?;
    let kind = crate::ops::printable(heap, &fields[0])?;
    let context = representation_value(heap, &fields[2])?;
    Ok(Value::from(format!(
        "{message} [type={kind}, context={context}]"
    )))
}

fn serialization_error_new(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let (class, call) = constructor_arguments(call)?;
    if !call.varkw.is_empty() || call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(
            "PydanticSerializationError takes one positional argument".into(),
        ));
    }
    let message = unicode(heap, &call.varargs[0], "message")?;
    Ok(Value::Object(heap.exception_of(
        class,
        vec![message],
        None,
    )?))
}

fn serialization_error_repr(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let info = heap.exception_info(receiver(heap, env)?)?;
    Ok(Value::from(format!(
        "PydanticSerializationError({})",
        info.message
    )))
}

fn unexpected_new(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let (class, call) = constructor_arguments(call)?;
    if !call.varkw.is_empty() || call.varargs.len() > 4 {
        return Err(RuntimeError::TypeError(
            "PydanticSerializationUnexpectedValue takes at most four positional arguments".into(),
        ));
    }
    let mut fields = call.varargs.clone();
    fields.resize(4, Value::None);
    for (name, value) in ["message", "field_name", "field_type"]
        .into_iter()
        .zip(&fields)
    {
        if *value != Value::None {
            unicode(heap, value, name)?;
        }
    }
    new_error(heap, class, &call, fields)
}

fn unexpected_message(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let fields = error_fields(heap, env)?;
    let mut text = heap
        .native_unicode(&fields[0])?
        .map_or(String::new(), |text| text.to_string());
    if let Some(kind) = heap.native_unicode(&fields[2])? {
        if !text.is_empty() {
            text.push_str(": ");
        }
        text.push_str(&format!("Expected `{kind}`"));
        if fields[3] != Value::None {
            text.push_str(" - serialized value may not be as expected");
        }
    }
    if fields[3] != Value::None {
        let kind = heap.type_metadata(heap.type_of(&fields[3])?)?.name;
        let value = representation_value(heap, &fields[3])?;
        text.push_str(" [");
        if let Some(name) = heap.native_unicode(&fields[1])? {
            text.push_str(&format!("field_name='{name}', "));
        }
        text.push_str(&format!("input_value={value}, input_type={kind}]"));
    }
    if text.is_empty() {
        text.push_str("Unexpected Value");
    }
    Ok(Value::from(text))
}

fn unexpected_repr(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let Value::Unicode(message) = unexpected_message(heap, env, args)? else {
        unreachable!()
    };
    Ok(Value::from(format!(
        "PydanticSerializationUnexpectedValue({message})"
    )))
}

pub(super) fn initialize(heap: &Heap, module: ObjectHandle) -> RuntimeResult<()> {
    for (name, new) in [
        ("PydanticCustomError", custom_new as NativeCode),
        ("PydanticKnownError", known_new),
    ] {
        let error = class(heap, module, name, BuiltinType::ValueError, Some(new))?;
        install_getter(heap, error, "type", error_type)?;
        install_getter(heap, error, "message_template", message_template)?;
        install_getter(heap, error, "context", error_context)?;
        install_methods(
            heap,
            error,
            &[
                ("message", error_message),
                ("__str__", error_message),
                ("__repr__", error_repr),
            ],
        )?;
    }
    let error = class(
        heap,
        module,
        "PydanticSerializationError",
        BuiltinType::ValueError,
        Some(serialization_error_new),
    )?;
    install_methods(heap, error, &[("__repr__", serialization_error_repr)])?;
    let error = class(
        heap,
        module,
        "PydanticSerializationUnexpectedValue",
        BuiltinType::ValueError,
        Some(unexpected_new),
    )?;
    install_methods(
        heap,
        error,
        &[
            ("__str__", unexpected_message),
            ("__repr__", unexpected_repr),
        ],
    )
}
