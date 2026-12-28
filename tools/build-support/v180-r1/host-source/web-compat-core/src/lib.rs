//! Interpreter-free CoreSchema subset proof of concept; not the full Pydantic core.
//!
//! Scalar validation is adapted from pydantic-core 2.50.5 (MIT). See
//! compat/web/pydantic-port/UPSTREAM-LICENSE and SOURCE_ANALYSIS.json.
//! Python/PyO3 object operations are deliberately absent.
mod scalars;

use num_bigint::BigInt;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::Arc;

pub const ABI_VERSION: u32 = 1;
type Callback = Arc<dyn Fn(Value) -> Result<Value, String> + Send + Sync>;

#[derive(Default)]
pub struct NativeCallbacks(HashMap<String, Callback>);

impl NativeCallbacks {
    pub fn register(
        &mut self,
        name: impl Into<String>,
        callback: impl Fn(Value) -> Result<Value, String> + Send + Sync + 'static,
    ) {
        self.0.insert(name.into(), Arc::new(callback));
    }
    fn invoke(&self, name: &str, value: Value) -> Result<Value, String> {
        self.0
            .get(name)
            .ok_or_else(|| format!("unbound native callback {name}"))?(value)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct LineError {
    #[serde(rename = "type")]
    pub kind: String,
    pub loc: Vec<Value>,
    pub msg: String,
    pub input: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ctx: Option<Value>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct SchemaError {
    pub path: String,
    pub reason: String,
}

impl std::fmt::Display for SchemaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path, self.reason)
    }
}
impl std::error::Error for SchemaError {}

#[derive(Debug)]
struct Node {
    kind: Kind,
    serializer: Option<String>,
    strict: bool,
}
#[derive(Debug)]
enum Kind {
    Any,
    None,
    Int(Vec<(String, BigInt)>),
    Float(scalars::FloatPlan),
    Literal(scalars::LiteralPlan),
    Str {
        min: Option<usize>,
        max: Option<usize>,
    },
    Bool,
    List(Box<Node>),
    Nullable(Box<Node>),
    Default {
        schema: Box<Node>,
        value: Value,
    },
    TypedDict {
        fields: Vec<(String, Node, bool)>,
        forbid_extra: bool,
    },
    After {
        schema: Box<Node>,
        callback: String,
    },
}

fn schema_error(path: &str, reason: impl Into<String>) -> SchemaError {
    SchemaError {
        path: path.to_owned(),
        reason: reason.into(),
    }
}

fn allowed_keys<'a>(
    keys: impl IntoIterator<Item = &'a String>,
    allowed: &[&str],
    path: &str,
) -> Result<(), SchemaError> {
    if let Some(key) = keys.into_iter().find(|k| !allowed.contains(&k.as_str())) {
        return Err(schema_error(
            path,
            format!("unsupported schema option {key:?}"),
        ));
    }
    Ok(())
}

// Pydantic uses metadata to generate its higher-level JSON schema. Validators
// and serializers neither inspect this annotation nor require a particular
// value type. Keep the supplied schema untouched for its owner.
fn allowed_schema_keys(
    object: &Map<String, Value>,
    allowed: &[&str],
    path: &str,
) -> Result<(), SchemaError> {
    allowed_keys(
        object.keys().filter(|key| key.as_str() != "metadata"),
        allowed,
        path,
    )
}

/// Integer JSON tokens are retained exactly, including values beyond i64/u64.
pub fn json_integer(value: &Value) -> Option<BigInt> {
    let text = value.as_number()?.to_string();
    if text.contains(['.', 'e', 'E']) {
        return None;
    }
    text.parse().ok()
}

pub fn bigint_json(value: &BigInt) -> Value {
    serde_json::from_str(&value.to_string()).expect("a BigInt is a valid JSON integer")
}

fn callback_symbol(
    value: &Value,
    path: &str,
    callbacks: &NativeCallbacks,
) -> Result<String, SchemaError> {
    let object = value
        .as_object()
        .ok_or_else(|| schema_error(path, "callback binding must be an object"))?;
    allowed_keys(object.keys(), &["$native_callback"], path)?;
    let symbol = object
        .get("$native_callback")
        .and_then(Value::as_str)
        .ok_or_else(|| schema_error(path, "expected explicit $native_callback binding"))?;
    if !callbacks.0.contains_key(symbol) {
        return Err(schema_error(
            path,
            format!("unbound native callback {symbol:?}"),
        ));
    }
    Ok(symbol.to_owned())
}

fn compile_node(
    raw: &Value,
    path: &str,
    callbacks: &NativeCallbacks,
    experimental_strict_only: bool,
) -> Result<Node, SchemaError> {
    let o = raw
        .as_object()
        .ok_or_else(|| schema_error(path, "schema must be an object"))?;
    let ty = o
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| schema_error(path, "schema type is missing"))?;
    let strict = match o.get("strict") {
        Some(Value::Bool(strict)) => *strict,
        None => false,
        _ => return Err(schema_error(path, "strict must be a boolean")),
    };
    if experimental_strict_only
        && matches!(ty, "int" | "float" | "str" | "bool" | "list" | "typed-dict")
        && !strict
    {
        return Err(schema_error(
            path,
            "only explicit strict=true primitive/list/dict schemas are implemented",
        ));
    }
    let child = |key: &str| -> Result<Node, SchemaError> {
        compile_node(
            o.get(key)
                .ok_or_else(|| schema_error(path, format!("missing {key}")))?,
            &format!("{path}/{key}"),
            callbacks,
            experimental_strict_only,
        )
    };
    let kind = match ty {
        "any" if !experimental_strict_only => {
            allowed_schema_keys(o, &["type", "serialization"], path)?;
            Kind::Any
        }
        "none" if !experimental_strict_only => {
            allowed_schema_keys(o, &["type", "serialization"], path)?;
            Kind::None
        }
        "int" => {
            allowed_schema_keys(
                o,
                &[
                    "type",
                    "strict",
                    "multiple_of",
                    "le",
                    "lt",
                    "ge",
                    "gt",
                    "serialization",
                ],
                path,
            )?;
            let mut rules = Vec::new();
            // Preserve upstream ConstrainedIntValidator's first-error order.
            for key in ["multiple_of", "le", "lt", "ge", "gt"] {
                if let Some(value) = o.get(key) {
                    let n = json_integer(value).ok_or_else(|| {
                        schema_error(path, format!("{key} must be a JSON integer"))
                    })?;
                    if key == "multiple_of" && n <= BigInt::from(0) {
                        return Err(schema_error(path, "multiple_of must be greater than zero"));
                    }
                    rules.push((key.to_owned(), n));
                }
            }
            Kind::Int(rules)
        }
        "float" => Kind::Float(scalars::FloatPlan::compile(o, path)?),
        "literal" if !experimental_strict_only => {
            Kind::Literal(scalars::LiteralPlan::compile(o, path)?)
        }
        "str" => {
            allowed_schema_keys(
                o,
                &[
                    "type",
                    "strict",
                    "min_length",
                    "max_length",
                    "serialization",
                ],
                path,
            )?;
            let length = |key| -> Result<Option<usize>, SchemaError> {
                o.get(key)
                    .map(|n| {
                        n.as_u64()
                            .and_then(|n| usize::try_from(n).ok())
                            .ok_or_else(|| schema_error(path, "length must be a nonnegative usize"))
                    })
                    .transpose()
            };
            Kind::Str {
                min: length("min_length")?,
                max: length("max_length")?,
            }
        }
        "bool" => {
            allowed_schema_keys(o, &["type", "strict", "serialization"], path)?;
            Kind::Bool
        }
        "list" => {
            allowed_schema_keys(
                o,
                &["type", "strict", "items_schema", "serialization"],
                path,
            )?;
            let child = if !experimental_strict_only && !o.contains_key("items_schema") {
                Node {
                    kind: Kind::Any,
                    serializer: None,
                    strict: false,
                }
            } else {
                child("items_schema")?
            };
            Kind::List(Box::new(child))
        }
        "nullable" => {
            allowed_schema_keys(o, &["type", "schema", "serialization"], path)?;
            Kind::Nullable(Box::new(child("schema")?))
        }
        "default" => {
            allowed_schema_keys(
                o,
                &[
                    "type",
                    "schema",
                    "default",
                    "validate_default",
                    "serialization",
                ],
                path,
            )?;
            if o.get("validate_default")
                .is_some_and(|v| v != &Value::Bool(false))
            {
                return Err(schema_error(
                    path,
                    "validate_default=true is not implemented",
                ));
            }
            Kind::Default {
                schema: Box::new(child("schema")?),
                value: o
                    .get("default")
                    .ok_or_else(|| schema_error(path, "only static defaults are implemented"))?
                    .clone(),
            }
        }
        "typed-dict" => {
            allowed_schema_keys(
                o,
                &[
                    "type",
                    "strict",
                    "fields",
                    "extra_behavior",
                    "total",
                    "serialization",
                ],
                path,
            )?;
            let total = match o.get("total") {
                None => true,
                Some(Value::Bool(b)) => *b,
                _ => return Err(schema_error(path, "total must be bool")),
            };
            let forbid_extra = match o.get("extra_behavior") {
                None => false,
                Some(Value::String(value)) if value == "ignore" => false,
                Some(Value::String(value)) if value == "forbid" => true,
                _ => {
                    return Err(schema_error(
                        path,
                        "extra_behavior=allow is not implemented",
                    ));
                }
            };
            let fields = o
                .get("fields")
                .and_then(Value::as_object)
                .ok_or_else(|| schema_error(path, "fields must be an object"))?;
            let mut built = Vec::new();
            for (name, field) in fields {
                let field_path = format!("{path}/fields/{name}");
                let field = field
                    .as_object()
                    .ok_or_else(|| schema_error(&field_path, "field must be an object"))?;
                allowed_schema_keys(field, &["type", "schema", "required"], &field_path)?;
                if field.get("type").and_then(Value::as_str) != Some("typed-dict-field") {
                    return Err(schema_error(&field_path, "expected typed-dict-field"));
                }
                let required = match field.get("required") {
                    None => total,
                    Some(Value::Bool(v)) => *v,
                    _ => return Err(schema_error(&field_path, "required must be bool")),
                };
                let node = compile_node(
                    field
                        .get("schema")
                        .ok_or_else(|| schema_error(&field_path, "field schema missing"))?,
                    &format!("{field_path}/schema"),
                    callbacks,
                    experimental_strict_only,
                )?;
                if required && matches!(node.kind, Kind::Default { .. }) {
                    return Err(schema_error(
                        &field_path,
                        "required field cannot have a default",
                    ));
                }
                built.push((name.clone(), node, required));
            }
            Kind::TypedDict {
                fields: built,
                forbid_extra,
            }
        }
        "function-after" => {
            allowed_schema_keys(o, &["type", "function", "schema", "serialization"], path)?;
            let f = o
                .get("function")
                .and_then(Value::as_object)
                .ok_or_else(|| schema_error(path, "missing function binding"))?;
            allowed_keys(f.keys(), &["type", "function"], path)?;
            if f.get("type").and_then(Value::as_str) != Some("no-info") {
                return Err(schema_error(
                    path,
                    "only no-info after callbacks are implemented",
                ));
            }
            Kind::After {
                schema: Box::new(child("schema")?),
                callback: callback_symbol(
                    f.get("function")
                        .ok_or_else(|| schema_error(path, "missing callback"))?,
                    path,
                    callbacks,
                )?,
            }
        }
        _ => {
            return Err(schema_error(
                path,
                format!("unsupported CoreSchema type {ty:?}"),
            ));
        }
    };
    let serializer = if let Some(raw) = o.get("serialization") {
        let s = raw
            .as_object()
            .ok_or_else(|| schema_error(path, "serialization must be an object"))?;
        allowed_schema_keys(
            s,
            &[
                "type",
                "function",
                "info_arg",
                "is_field_serializer",
                "return_schema",
            ],
            path,
        )?;
        if s.get("type").and_then(Value::as_str) != Some("function-plain")
            || s.get("info_arg").is_some_and(|v| v != &Value::Bool(false))
            || s.get("is_field_serializer")
                .is_some_and(|v| v != &Value::Bool(false))
        {
            return Err(schema_error(
                path,
                "only no-info, non-field plain native serializers are implemented",
            ));
        }
        if let Some(ret) = s.get("return_schema") {
            let plain_str = ret.as_object().is_some_and(|schema| {
                schema.get("type").and_then(Value::as_str) == Some("str")
                    && allowed_schema_keys(schema, &["type"], path).is_ok()
            });
            if !plain_str {
                return Err(schema_error(
                    path,
                    "only a str return_schema is supported for callback serialization",
                ));
            }
        }
        Some(callback_symbol(
            s.get("function")
                .ok_or_else(|| schema_error(path, "serializer callback missing"))?,
            path,
            callbacks,
        )?)
    } else {
        None
    };
    Ok(Node {
        kind,
        serializer,
        strict,
    })
}

fn error(
    kind: &str,
    msg: impl Into<String>,
    input: &Value,
    loc: &[Value],
    ctx: Option<Value>,
) -> LineError {
    LineError {
        kind: kind.to_owned(),
        loc: loc.to_vec(),
        msg: msg.into(),
        input: input.clone(),
        ctx,
    }
}

fn validate(
    node: &Node,
    input: &Value,
    loc: &[Value],
    callbacks: &NativeCallbacks,
    strict_override: Option<bool>,
) -> Result<Value, Vec<LineError>> {
    let type_error = |kind, msg| Err(vec![error(kind, msg, input, loc, None)]);
    let strict = strict_override.unwrap_or(node.strict);
    match &node.kind {
        Kind::Any => Ok(input.clone()),
        Kind::None => {
            if input.is_null() {
                Ok(Value::Null)
            } else {
                type_error("none_required", "Input should be None")
            }
        }
        Kind::Int(rules) => {
            let n = if let Some(number) = json_integer(input) {
                number
            } else if !strict {
                match input {
                    Value::Bool(value) => BigInt::from(u8::from(*value)),
                    Value::String(value) => match parse_lax_integer(value) {
                        Ok(integer) => integer,
                        Err(true) => {
                            return type_error(
                                "int_parsing_size",
                                "Unable to parse input string as an integer, exceeded maximum size",
                            );
                        }
                        Err(false) => {
                            return type_error(
                                "int_parsing",
                                "Input should be a valid integer, unable to parse string as an integer",
                            );
                        }
                    },
                    Value::Number(number) => {
                        let Some(value) = number.as_f64().filter(|value| value.is_finite()) else {
                            return type_error("finite_number", "Input should be a finite number");
                        };
                        if value.fract() != 0.0 {
                            return type_error(
                                "int_from_float",
                                "Input should be a valid integer, got a number with a fractional part",
                            );
                        }
                        if !((i64::MIN as f64) < value && value < (i64::MAX as f64)) {
                            return type_error(
                                "int_parsing_size",
                                "Unable to parse input string as an integer, exceeded maximum size",
                            );
                        }
                        BigInt::from(value as i64)
                    }
                    _ => return type_error("int_type", "Input should be a valid integer"),
                }
            } else {
                return type_error("int_type", "Input should be a valid integer");
            };
            for (key, bound) in rules {
                let invalid = match key.as_str() {
                    "multiple_of" => &n % bound != BigInt::from(0),
                    "le" => &n > bound,
                    "lt" => &n >= bound,
                    "ge" => &n < bound,
                    "gt" => &n <= bound,
                    _ => unreachable!(),
                };
                if invalid {
                    let (kind, message) = match key.as_str() {
                        "multiple_of" => (
                            "multiple_of",
                            format!("Input should be a multiple of {bound}"),
                        ),
                        "le" => (
                            "less_than_equal",
                            format!("Input should be less than or equal to {bound}"),
                        ),
                        "lt" => ("less_than", format!("Input should be less than {bound}")),
                        "ge" => (
                            "greater_than_equal",
                            format!("Input should be greater than or equal to {bound}"),
                        ),
                        "gt" => (
                            "greater_than",
                            format!("Input should be greater than {bound}"),
                        ),
                        _ => unreachable!(),
                    };
                    let mut ctx = Map::new();
                    ctx.insert(key.clone(), bigint_json(bound));
                    return Err(vec![error(
                        kind,
                        message,
                        input,
                        loc,
                        Some(Value::Object(ctx)),
                    )]);
                }
            }
            Ok(bigint_json(&n))
        }
        Kind::Float(plan) => plan.validate(input, loc, strict),
        Kind::Literal(plan) => plan.validate(input, loc),
        Kind::Str { min, max } => {
            let Some(text) = input.as_str() else {
                return type_error("string_type", "Input should be a valid string");
            };
            let length = text.chars().count();
            for (bound, short) in [(min, true), (max, false)] {
                if let Some(bound) = bound {
                    if (short && length < *bound) || (!short && length > *bound) {
                        let (kind, key, qualifier) = if short {
                            ("string_too_short", "min_length", "at least")
                        } else {
                            ("string_too_long", "max_length", "at most")
                        };
                        let suffix = if *bound == 1 { "" } else { "s" };
                        let mut ctx = Map::new();
                        ctx.insert(key.to_owned(), json!(bound));
                        return Err(vec![error(
                            kind,
                            format!("String should have {qualifier} {bound} character{suffix}"),
                            input,
                            loc,
                            Some(Value::Object(ctx)),
                        )]);
                    }
                }
            }
            Ok(input.clone())
        }
        Kind::Bool => {
            if input.is_boolean() {
                Ok(input.clone())
            } else if !strict {
                let value = match input {
                    Value::String(text) => match text.to_ascii_lowercase().as_str() {
                        "0" | "f" | "n" | "no" | "off" | "false" => Some(false),
                        "1" | "t" | "y" | "on" | "yes" | "true" => Some(true),
                        _ => None,
                    },
                    Value::Number(number) => {
                        let Some(value) = number.as_f64().filter(|value| {
                            value.fract() == 0.0
                                && i64::MIN as f64 <= *value
                                && *value < i64::MAX as f64
                        }) else {
                            return type_error("bool_type", "Input should be a valid boolean");
                        };
                        if value == 0.0 {
                            Some(false)
                        } else if value == 1.0 {
                            Some(true)
                        } else {
                            None
                        }
                    }
                    _ => return type_error("bool_type", "Input should be a valid boolean"),
                };
                value.map(Value::Bool).map_or_else(
                    || {
                        type_error(
                            "bool_parsing",
                            "Input should be a valid boolean, unable to interpret input",
                        )
                    },
                    Ok,
                )
            } else {
                type_error("bool_type", "Input should be a valid boolean")
            }
        }
        Kind::Nullable(schema) => {
            if input.is_null() {
                Ok(Value::Null)
            } else {
                validate(schema, input, loc, callbacks, strict_override)
            }
        }
        Kind::Default { schema, .. } => validate(schema, input, loc, callbacks, strict_override),
        Kind::List(schema) => {
            let Some(items) = input.as_array() else {
                return type_error("list_type", "Input should be a valid list");
            };
            let mut output = Vec::new();
            let mut errors = Vec::new();
            for (index, value) in items.iter().enumerate() {
                let mut path = loc.to_vec();
                path.push(json!(index));
                match validate(schema, value, &path, callbacks, strict_override) {
                    Ok(v) => output.push(v),
                    Err(e) => errors.extend(e),
                }
            }
            if errors.is_empty() {
                Ok(Value::Array(output))
            } else {
                Err(errors)
            }
        }
        Kind::TypedDict {
            fields,
            forbid_extra,
        } => {
            let Some(values) = input.as_object() else {
                return type_error("dict_type", "Input should be a valid dictionary");
            };
            let mut output = Map::new();
            let mut errors = Vec::new();
            for (name, schema, required) in fields {
                let mut path = loc.to_vec();
                path.push(json!(name));
                if let Some(value) = values.get(name) {
                    match validate(schema, value, &path, callbacks, strict_override) {
                        Ok(v) => {
                            output.insert(name.clone(), v);
                        }
                        Err(e) => errors.extend(e),
                    }
                } else if let Kind::Default { value, .. } = &schema.kind {
                    output.insert(name.clone(), value.clone());
                } else if *required {
                    errors.push(error("missing", "Field required", input, &path, None));
                }
            }
            if *forbid_extra {
                for (name, value) in values {
                    if !fields.iter().any(|(field, _, _)| field == name) {
                        let mut path = loc.to_vec();
                        path.push(json!(name));
                        errors.push(error(
                            "extra_forbidden",
                            "Extra inputs are not permitted",
                            value,
                            &path,
                            None,
                        ));
                    }
                }
            }
            if errors.is_empty() {
                Ok(Value::Object(output))
            } else {
                Err(errors)
            }
        }
        Kind::After { schema, callback } => {
            let result = validate(schema, input, loc, callbacks, strict_override)?;
            callbacks.invoke(callback, result).map_err(|message| {
                vec![error(
                    "value_error",
                    format!("Value error, {message}"),
                    input,
                    loc,
                    Some(json!({"error":message})),
                )]
            })
        }
    }
}

fn serialize(
    node: &Node,
    value: &Value,
    callbacks: &NativeCallbacks,
    exclude_none: bool,
) -> Result<Value, String> {
    if let Some(symbol) = &node.serializer {
        return callbacks.invoke(symbol, value.clone());
    }
    match (&node.kind, value) {
        (Kind::TypedDict { fields, .. }, Value::Object(values)) => {
            let mut output = Map::new();
            for (name, schema, _) in fields {
                if let Some(value) = values.get(name).filter(|value| !exclude_none || !value.is_null()) {
                    output.insert(name.clone(), serialize(schema, value, callbacks, exclude_none)?);
                }
            }
            Ok(Value::Object(output))
        }
        (Kind::List(schema), Value::Array(values)) => values
            .iter()
            .map(|v| serialize(schema, v, callbacks, exclude_none))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        (Kind::Nullable(_), Value::Null) => Ok(Value::Null),
        (Kind::Nullable(schema) | Kind::Default { schema, .. } | Kind::After { schema, .. }, _) => {
            serialize(schema, value, callbacks, exclude_none)
        }
        _ => Ok(value.clone()),
    }
}

pub struct NativeSchema {
    root: Node,
    callbacks: NativeCallbacks,
}

impl NativeSchema {
    pub fn compile(schema: &Value, callbacks: NativeCallbacks) -> Result<Self, SchemaError> {
        Ok(Self {
            root: compile_node(schema, "$", &callbacks, true)?,
            callbacks,
        })
    }
    /// The native Python adapter has explicit lax conversions for the
    /// supported JSON-domain scalar types. The original strict ABI remains
    /// available to callers of `compile`.
    pub fn compile_for_python(schema: &Value) -> Result<Self, SchemaError> {
        let callbacks = NativeCallbacks::default();
        let root = compile_node(schema, "$", &callbacks, false)?;
        Ok(Self { root, callbacks })
    }
    pub fn validate(&self, input: &Value) -> Result<Value, Vec<LineError>> {
        self.validate_with_strict(input, None)
    }
    pub fn validate_with_strict(
        &self,
        input: &Value,
        strict: Option<bool>,
    ) -> Result<Value, Vec<LineError>> {
        validate(&self.root, input, &[], &self.callbacks, strict)
    }
    /// Caller must pass the validated result; this is not a second validation operation.
    pub fn to_json(&self, validated: &Value) -> Result<String, String> {
        serde_json::to_string(&self.serialize_value(validated)?).map_err(|e| e.to_string())
    }
    pub fn serialize_value(&self, value: &Value) -> Result<Value, String> {
        self.serialize_value_with_exclude_none(value, false)
    }

    pub fn serialize_value_with_exclude_none(
        &self,
        value: &Value,
        exclude_none: bool,
    ) -> Result<Value, String> {
        serialize(&self.root, value, &self.callbacks, exclude_none)
    }

    pub fn default_value(&self) -> Option<&Value> {
        match &self.root.kind {
            Kind::Default { value, .. } => Some(value),
            _ => None,
        }
    }
}

/// Decimal text conversion adapted from pydantic-core input/shared.rs (MIT).
/// `Err(true)` distinguishes the integer size bound from malformed text.
fn parse_lax_integer(text: &str) -> Result<BigInt, bool> {
    let raw = text.strip_prefix('-').unwrap_or(text);
    if !raw.is_empty() && raw.bytes().all(|byte| byte.is_ascii_digit()) && raw.len() > 4300 {
        return Err(true);
    }
    let mut text = text.trim();
    let negative = text.starts_with('-');
    if text.starts_with(['-', '+']) {
        text = &text[1..];
    }
    let Some(first) = text.as_bytes().first() else {
        return Err(false);
    };
    if !first.is_ascii_digit() {
        return Err(false);
    }

    if *first == b'0' {
        let suffix = text.trim_start_matches(['0', '_']);
        if suffix.starts_with('.') {
            let offset = text.len() - suffix.len();
            text = &text[offset - 1..];
        } else if suffix.is_empty() {
            text = &text[text.len() - 1..];
        } else {
            text = suffix;
        }
    }
    if let Some((integer, fraction)) = text.split_once('.') {
        if fraction.is_empty() || !fraction.bytes().all(|byte| byte == b'0') {
            return Err(false);
        }
        text = integer;
    }
    if text.starts_with('_') || text.ends_with('_') || text.contains("__") {
        return Err(false);
    }
    let digits = text.replace('_', "");
    if digits.is_empty() || digits.len() > 4300 || !digits.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(false);
    }
    let value = BigInt::parse_bytes(digits.as_bytes(), 10).ok_or(false)?;
    Ok(if negative { -value } else { value })
}
