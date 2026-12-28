//! Wire conversion for the bounded A7-B guest. App callbacks, state changes
//! and fault selection are compiled independently of this archive.
use super::{OwnedBytes, Span, INVALID, MAX_BODY, NO_MEMORY, OK, malloc};
use serde_core::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::{Value, json};
use std::{fmt, ptr};

#[path = "native_http_json.rs"]
mod python_json;
#[path = "native_http_order.rs"]
mod order;
#[path = "native_http_lookup.rs"]
mod lookup;

struct FieldOrder(Vec<String>);

impl<'de> Deserialize<'de> for FieldOrder {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Fields;
        impl<'de> Visitor<'de> for Fields {
            type Value = FieldOrder;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<FieldOrder, M::Error> {
                let mut keys = Vec::new();
                let mut seen = std::collections::HashSet::new();
                while let Some((key, _)) = map.next_entry::<String, serde_core::de::IgnoredAny>()? {
                    if seen.insert(key.clone()) {
                        keys.push(key);
                    }
                }
                Ok(FieldOrder(keys))
            }
        }
        input.deserialize_map(Fields)
    }
}

fn bytes_out(out: &mut OwnedBytes, bytes: &[u8]) -> i32 {
    let allocation = unsafe { malloc(bytes.len()) };
    if allocation.is_null() {
        return NO_MEMORY;
    }
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), allocation.cast(), bytes.len()) };
    *out = OwnedBytes { span: Span { data: allocation.cast(), length: bytes.len() as u64 }, allocation };
    OK
}

fn path_part(input: &[u8]) -> String {
    let digit = |b: u8| (b as char).to_digit(16).map(|n| n as u8);
    let mut result = Vec::with_capacity(input.len());
    let mut offset = 0;
    while offset < input.len() {
        if input[offset] == b'%' && offset + 2 < input.len() {
            if let (Some(high), Some(low)) = (digit(input[offset + 1]), digit(input[offset + 2])) {
                result.push(high << 4 | low);
                offset += 3;
                continue;
            }
        }
        result.push(input[offset]);
        offset += 1;
    }
    String::from_utf8_lossy(&result).into_owned()
}

fn error(kind: &str, name: &str, message: &str, input: &Value) -> Value {
    json!({"type": kind, "loc": ["body", name], "msg": message, "input": input})
}

fn int_value(value: &Value) -> Result<i64, (&'static str, &'static str)> {
    if let Some(value) = value.as_i64() {
        return Ok(value);
    }
    match value {
        Value::Bool(value) => Ok(i64::from(*value)),
        Value::String(value) => value.trim().parse::<i64>()
            .map_err(|_| ("int_parsing", "Input should be a valid integer, unable to parse string as an integer")),
        Value::Number(number) if number.is_f64() => {
            let value = number.as_f64().expect("finite JSON number");
            if value.fract() != 0.0 {
                Err(("int_from_float", "Input should be a valid integer, got a number with a fractional part"))
            } else if (i64::MIN as f64..-(i64::MIN as f64)).contains(&value) {
                Ok(value as i64)
            } else {
                Err(("int_parsing_size", "Unable to parse input string as an integer, exceeded maximum size"))
            }
        }
        _ => Err(("int_type", "Input should be a valid integer")),
    }
}

fn reservation(input: &[u8]) -> Result<(i32, Value), ()> {
    let value: Value = serde_json::from_slice(input).map_err(|_| ())?;
    let Some(fields) = value.as_object() else {
        return Ok((422, json!({"detail": [{
            "type": "model_attributes_type", "loc": ["body"],
            "msg": "Input should be a valid dictionary or object to extract fields from", "input": value
        }]})));
    };
    let mut errors = Vec::new();
    let sku = fields.get("sku").and_then(Value::as_str);
    match fields.get("sku") {
        None => errors.push(error("missing", "sku", "Field required", &value)),
        Some(input) if sku == Some("") => {
            let mut item = error("string_too_short", "sku", "String should have at least 1 character", input);
            item["ctx"] = json!({"min_length": 1});
            errors.push(item);
        }
        Some(input) if sku.is_none() => errors.push(error("string_type", "sku", "Input should be a valid string", input)),
        _ => {}
    }
    let mut units = None;
    match fields.get("units") {
        None => errors.push(error("missing", "units", "Field required", &value)),
        Some(input) => match int_value(input) {
            Ok(count) if count >= 1 => units = Some(count),
            Ok(_) => {
                let mut item = error("greater_than_equal", "units", "Input should be greater than or equal to 1", input);
                item["ctx"] = json!({"ge": 1});
                errors.push(item);
            }
            Err((kind, message)) => errors.push(error(kind, "units", message, input)),
        },
    }
    if fields.keys().any(|key| key != "sku" && key != "units") {
        let FieldOrder(keys) = serde_json::from_slice(input).map_err(|_| ())?;
        for name in keys.into_iter().filter(|name| name != "sku" && name != "units") {
            errors.push(error("extra_forbidden", &name, "Extra inputs are not permitted", &fields[&name]));
        }
    }
    if errors.is_empty() {
        Ok((OK, json!({"sku": sku, "units": units})))
    } else {
        Ok((422, json!({"detail": errors})))
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pyr_http_a3_check_input(kind: u32, input: *const Span, out: *mut OwnedBytes) -> i32 {
    let (Some(input), Some(out)) = (unsafe { (input.as_ref(), out.as_mut()) }) else { return INVALID };
    *out = OwnedBytes::empty();
    let Some(input) = (unsafe { input.bytes(MAX_BODY) }) else { return INVALID };
    let (status, value) = match kind {
        0 => {
            let sku = path_part(input);
            if sku.is_empty() || sku.contains('/') {
                (404, json!({"detail": "Not Found"}))
            } else {
                (OK, json!({"sku": sku, "units": 1}))
            }
        }
        1 if input.is_empty() => (422, python_json::missing_body()),
        1 => match reservation(input) {
            Ok(result) => result,
            Err(()) => python_json::syntax_error(input).map_or_else(
                || (501, json!({"detail": "Input outside the a3 validation scope"})), |error| (422, error)),
        },
        2 => (OK, json!({"token": input.iter().copied().map(char::from).collect::<String>()})),
        _ => return INVALID,
    };
    match bytes_out(out, value.to_string().as_bytes()) {
        OK => status,
        error => error,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pyr_http_a3_pair_input(second: u32, input: *const Span, out: *mut OwnedBytes) -> i32 {
    let (Some(input), Some(out)) = (unsafe { (input.as_ref(), out.as_mut()) }) else { return INVALID };
    *out = OwnedBytes::empty();
    let Some(input) = (unsafe { input.bytes(MAX_BODY) }) else { return INVALID };
    let text: String = input.iter().copied().map(char::from).collect();
    let value = json!(text);
    let fragment = if second == 0 { format!("{{\"first\":{value},") }
                   else { format!("\"second\":{value}}}") };
    bytes_out(out, fragment.as_bytes())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pyr_http_a3_project(kind: u32, input: *const Span, out: *mut OwnedBytes) -> i32 {
    let (Some(input), Some(out)) = (unsafe { (input.as_ref(), out.as_mut()) }) else { return INVALID };
    *out = OwnedBytes::empty();
    let Some(input) = (unsafe { input.bytes(MAX_BODY) }) else { return INVALID };
    let Ok(record) = serde_json::from_slice::<Value>(input) else { return INVALID };
    let fields: &[&str] = match kind {
        0 => &["sku", "available"],
        1 => &["sku", "reserved", "remaining", "visits"],
        _ => return INVALID,
    };
    let mut output = String::from("{");
    for (index, &name) in fields.iter().enumerate() {
        let Some(value) = record.get(name) else { return INVALID };
        if index != 0 {
            output.push(',');
        }
        output.push('"');
        output.push_str(name);
        output.push_str("\":");
        if name == "visits" {
            let Some(array) = value.as_array() else { return INVALID };
            let Some(items) = array.iter().map(|item| item.get("value").and_then(Value::as_i64))
                .collect::<Option<Vec<_>>>() else { return INVALID };
            output.push_str(&json!(items).to_string());
        } else {
            output.push_str(&value.to_string());
        }
    }
    output.push('}');
    bytes_out(out, output.as_bytes())
}
