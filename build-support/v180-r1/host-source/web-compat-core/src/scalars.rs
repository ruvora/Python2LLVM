//! Finite floats and JSON literals for the native Python adapter. Validation
//! follows the pydantic-core 2.50.5 float and literal validators and
//! input/shared.rs (MIT, see compat/web/pydantic-port/UPSTREAM-LICENSE).
use super::{LineError, SchemaError, allowed_schema_keys, error, schema_error};
use serde_json::{Map, Number, Value, json};

#[derive(Debug)]
pub(super) struct FloatPlan {
    greater_than: Option<f64>,
}

impl FloatPlan {
    pub(super) fn compile(options: &Map<String, Value>, path: &str) -> Result<Self, SchemaError> {
        allowed_schema_keys(options, &["type", "strict", "gt", "allow_inf_nan", "serialization"], path)?;
        if options.get("allow_inf_nan").is_some_and(|value| *value != Value::Bool(false)) {
            return Err(schema_error(path, "the native JSON float schema supports only finite results"));
        }
        let greater_than = options.get("gt")
            .map(|value| value.as_f64().filter(|number| number.is_finite())
                .ok_or_else(|| schema_error(path, "gt must be a finite JSON number")))
            .transpose()?;
        Ok(Self { greater_than })
    }

    pub(super) fn validate(
        &self,
        input: &Value,
        loc: &[Value],
        strict: bool,
    ) -> Result<Value, Vec<LineError>> {
        let fail = |kind, msg| vec![error(kind, msg, input, loc, None)];
        let value = match input {
            Value::Number(number) => number.as_f64(),
            Value::Bool(value) if !strict => Some(f64::from(u8::from(*value))),
            Value::String(text) if !strict => Some(parse_float(text).ok_or_else(|| fail(
                "float_parsing", "Input should be a valid number, unable to parse string as a number",
            ))?),
            _ => return Err(fail("float_type", "Input should be a valid number")),
        };
        let value = value.filter(|value| value.is_finite())
            .ok_or_else(|| fail("finite_number", "Input should be a finite number"))?;
        if let Some(bound) = self.greater_than
            && value <= bound
        {
            return Err(vec![error(
                "greater_than",
                format!("Input should be greater than {bound}"),
                input,
                loc,
                Some(json!({"gt":bound})),
            )]);
        }
        Ok(Value::Number(Number::from_f64(value).expect("validated finite float")))
    }
}

fn parse_float(text: &str) -> Option<f64> {
    if let Ok(value) = text.trim().parse() {
        return Some(value);
    }
    if text.starts_with('_') || text.ends_with('_') || !text.contains('_') || text.contains("__") {
        return None;
    }
    text.replace('_', "").parse().ok()
}

#[derive(Debug)]
pub(super) struct LiteralPlan {
    values: Vec<Value>,
    description: String,
}

impl LiteralPlan {
    pub(super) fn compile(options: &Map<String, Value>, path: &str) -> Result<Self, SchemaError> {
        allowed_schema_keys(options, &["type", "expected", "serialization"], path)?;
        let values = options.get("expected").and_then(Value::as_array)
            .filter(|values| !values.is_empty())
            .ok_or_else(|| schema_error(path, "literal expected must be a nonempty array"))?;
        let parts = values.iter().map(|value| match value {
            Value::Null => Ok("None".to_owned()),
            Value::Bool(value) => Ok(if *value { "True" } else { "False" }.to_owned()),
            Value::Number(value) => value.as_i64().map(|value| value.to_string())
                .ok_or_else(|| schema_error(path, "native literal numbers must be i64 integers")),
            Value::String(value) if value.is_ascii() => Ok(ascii_repr(value)),
            _ => Err(schema_error(path, "native literal values must be ASCII strings, i64 integers, booleans, or null")),
        }).collect::<Result<Vec<_>, _>>()?;
        let (last, preceding) = parts.split_last().expect("nonempty literal");
        let description = if preceding.is_empty() {
            last.clone()
        } else {
            format!("{} or {last}", preceding.join(", "))
        };
        Ok(Self { values: values.clone(), description })
    }

    pub(super) fn validate(&self, input: &Value, loc: &[Value]) -> Result<Value, Vec<LineError>> {
        // Match the exact bool/int/string group first. The upstream secondary
        // Python equality lookup visits bool keys before numeric primitive keys.
        let direct = match input {
            Value::Number(number) => number.as_i64().and_then(|number| self.integer(number)),
            Value::Null | Value::Bool(_) | Value::String(_) => self.values.iter().find(|value| *value == input),
            _ => None,
        };
        if let Some(value) = direct {
            return Ok(value.clone());
        }
        if let Some(key) = numeric_literal_key(input) {
            let from_boolean = match key {
                0 => self.values.iter().find(|value| value.as_bool() == Some(false)),
                1 => self.values.iter().find(|value| value.as_bool() == Some(true)),
                _ => None,
            };
            if let Some(value) = from_boolean.or_else(|| self.integer(key)) {
                return Ok(value.clone());
            }
        }
        Err(vec![error(
            "literal_error",
            format!("Input should be {}", self.description),
            input,
            loc,
            Some(json!({"expected":self.description})),
        )])
    }

    fn integer(&self, expected: i64) -> Option<&Value> {
        self.values.iter().find(|value| value.as_i64() == Some(expected))
    }
}

fn numeric_literal_key(input: &Value) -> Option<i64> {
    if let Some(value) = input.as_bool() {
        return Some(if value { 1 } else { 0 });
    }
    let number = input.as_number()?;
    if let Some(value) = number.as_i64() {
        return Some(value);
    }
    // Integers outside i64 must not be rounded into an existing literal key.
    if !number.to_string().contains(['.', 'e', 'E']) {
        return None;
    }
    let value = number.as_f64()?;
    (value.fract() == 0.0 && value >= i64::MIN as f64 && value < -(i64::MIN as f64))
        .then(|| value as i64)
}

fn ascii_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') { '"' } else { '\'' };
    let mut output = String::from(quote);
    for character in text.chars() {
        match character {
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\\' => output.push_str("\\\\"),
            value if value == quote => {
                output.push('\\');
                output.push(value);
            }
            value if value.is_ascii_control() => output.push_str(&format!("\\x{:02x}", value as u32)),
            value => output.push(value),
        }
    }
    output.push(quote);
    output
}
