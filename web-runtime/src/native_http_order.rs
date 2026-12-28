//! Bound wire binding and response projection for the verified A7-A Item schema.
use super::{int_value, path_part, bytes_out, python_json};
use super::super::{Span, OwnedBytes, MAX_BODY, INVALID, OK};
use serde_core::de::{Deserialize, Deserializer, IgnoredAny, MapAccess, Visitor};
use serde_json::{Value, json};
use serde_json::value::RawValue;
use std::{fmt, slice};

#[path = "reference_decimal.rs"]
mod decimal;

fn error(kind: &str, location: Value, message: &str, input: &Value) -> Value {
    json!({"type": kind, "loc": location, "msg": message, "input": input})
}

fn extras(fields: &serde_json::Map<String, Value>, allowed: &[&str],
          prefix: &[&str], errors: &mut Vec<Value>) {
    // The native HTTP feature enables insertion order. A duplicate value
    // replaces the previous value without moving its original key.
    for (name, input) in fields.iter().filter(|(name, _)| !allowed.contains(&name.as_str())) {
        let mut loc: Vec<_> = prefix.to_vec();
        loc.push(name);
        errors.push(error("extra_forbidden", json!(loc), "Extra inputs are not permitted", input));
    }
}

struct PriceField<'a>(Option<&'a RawValue>);

impl<'de> Deserialize<'de> for PriceField<'de> {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct PriceVisitor;
        impl<'de> Visitor<'de> for PriceVisitor {
            type Value = PriceField<'de>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an order object")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut price = None;
                while let Some(key) = map.next_key::<String>()? {
                    if key == "price" {
                        price = Some(map.next_value()?);
                    } else {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(PriceField(price))
            }
        }
        input.deserialize_map(PriceVisitor)
    }
}

fn field_ordered_error(kind: &str, field: &str, message: &str, input: &Value) -> Value {
    error(kind, json!(["body", field]), message, input)
}

fn labels<'a>(details: &'a Value, errors: &mut Vec<Value>) -> (Vec<&'a str>, Option<&'a str>) {
    let mut labels = Vec::new();
    let mut note = None;
    let Some(fields) = details.as_object() else {
        errors.push(field_ordered_error("model_attributes_type", "details",
            "Input should be a valid dictionary or object to extract fields from", details));
        return (labels, note);
    };
    if let Some(value) = fields.get("labels") {
        if let Some(items) = value.as_array() {
            for (index, item) in items.iter().enumerate() {
                if let Some(text) = item.as_str() {
                    labels.push(text);
                } else {
                    errors.push(error("string_type", json!(["body", "details", "labels", index]),
                                      "Input should be a valid string", item));
                }
            }
        } else {
            errors.push(error("list_type", json!(["body", "details", "labels"]), "Input should be a valid list", value));
        }
    }
    if let Some(value) = fields.get("note").filter(|value| !value.is_null()) {
        if let Some(text) = value.as_str() {
            note = Some(text);
        } else {
            errors.push(error("string_type", json!(["body", "details", "note"]), "Input should be a valid string", value));
        }
    }
    extras(fields, &["labels", "note"], &["body", "details"], errors);
    (labels, note)
}

fn serialized(status: i32, value: Value) -> Option<(i32, Vec<u8>)> {
    Some((status, serde_json::to_vec(&value).ok()?))
}

fn bind(path: &[u8], query: &[u8], input: &[u8]) -> Option<(i32, Vec<u8>)> {
    let path = path_part(path);
    if path.is_empty() || path.contains('/') {
        return serialized(404, json!({"detail": "Not Found"}));
    }
    // A decode error from the complete body precedes path and model validation.
    let body: Value = if input.is_empty() { Value::Null } else {
        match serde_json::from_slice(input) {
            Ok(value) => value,
            Err(_) => return serialized(422, python_json::syntax_error(input)?),
        }
    };
    let mut errors = Vec::new();
    let item_id = match int_value(&json!(path)) {
        Ok(number) => number,
        Err((kind, message)) => {
            errors.push(error(kind, json!(["path", "item_id"]), message, &json!(path)));
            0
        }
    };
    if input.is_empty() {
        errors.extend(python_json::missing_body()["detail"].as_array()?.iter().cloned());
        return serialized(422, json!({"detail": errors}));
    }
    let Some(fields) = body.as_object() else {
        errors.push(error("model_attributes_type", json!(["body"]),
            "Input should be a valid dictionary or object to extract fields from", &body));
        return serialized(422, json!({"detail": errors}));
    };
    let alias = if fields.contains_key("title") { "title" } else { "name" };
    let mut name = "";
    match fields.get(alias) {
        None => errors.push(field_ordered_error("missing", "title", "Field required", &body)),
        Some(value) => match value.as_str() {
            Some("") => {
                let mut item = field_ordered_error("string_too_short", alias, "String should have at least 1 character", value);
                item["ctx"] = json!({"min_length": 1});
                errors.push(item);
            }
            Some(text) => {
                name = text.trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, '\u{1c}'..='\u{1f}'));
                if name.is_empty() {
                    let mut item = field_ordered_error("value_error", alias, "Value error, name cannot be blank", value);
                    item["ctx"] = json!({"error": {}});
                    errors.push(item);
                }
            }
            None => errors.push(field_ordered_error("string_type", alias, "Input should be a valid string", value)),
        }
    }
    let mut price = "";
    let mut outside = false;
    match fields.get("price") {
        None => errors.push(field_ordered_error("missing", "price", "Field required", &body)),
        Some(value) if !value.is_string() && !value.is_number() => errors.push(field_ordered_error(
            "decimal_type", "price", "Decimal input should be an integer, float, string or Decimal object", value)),
        Some(value) => {
            let raw: PriceField<'_> = serde_json::from_slice(input).ok()?;
            price = raw.0?.get();
            let text = value.as_str().unwrap_or(price);
            let number = text.parse::<f64>();
            if number.as_ref().is_ok_and(|val| val.is_finite() && *val < 0.0) {
                let mut item = field_ordered_error("greater_than_equal", "price",
                    "Input should be greater than or equal to 0", value);
                item["ctx"] = json!({"ge": 0});
                errors.push(item);
            } else if number.as_ref().is_ok_and(|val| !val.is_finite()) {
                errors.push(field_ordered_error("finite_number", "price", "Input should be a finite number", value));
            } else if number.is_err() && !text.is_empty() &&
                      text.chars().all(|ch| ch.is_ascii_alphabetic()) {
                errors.push(field_ordered_error("decimal_parsing", "price", "Input should be a valid decimal", value));
            } else if decimal::price_cents(price).is_none() {
                outside = true;
            }
        }
    }
    let mut quantity = 1;
    if let Some(value) = fields.get("quantity") {
        match int_value(value) {
            Ok(number) if number >= 1 => quantity = number,
            Ok(_) => {
                let mut item = field_ordered_error("greater_than_equal", "quantity",
                    "Input should be greater than or equal to 1", value);
                item["ctx"] = json!({"ge": 1});
                errors.push(item);
            }
            Err((kind, message)) => errors.push(field_ordered_error(kind, "quantity", message, value)),
        }
    }
    let (labels, note) = fields.get("details").map_or_else(|| (Vec::new(), None), |value|
        labels(value, &mut errors));
    extras(fields, &[alias, "price", "quantity", "details"], &["body"], &mut errors);
    if !errors.is_empty() {
        return serialized(422, json!({"detail": errors}));
    }
    if outside {
        return None;
    }
    let q = query.split(|byte| *byte == b'&').filter_map(|pair| {
        let mut parts = pair.splitn(2, |byte| *byte == b'=');
        let name = parts.next()?;
        (path_part(name) == "q").then(|| {
            let value: Vec<_> = parts.next().unwrap_or_default().iter()
                .map(|&byte| if byte == b'+' { b' ' } else { byte }).collect();
            path_part(&value)
        })
    }).last();
    // The generated entry consumes this object. Write the fixed schema
    // directly so the normalized values do not create a second JSON tree.
    let mut args = Vec::with_capacity(input.len().min(512) + 96);
    args.extend_from_slice(b"{\"item_id\":");
    serde_json::to_writer(&mut args, &item_id).ok()?;
    args.extend_from_slice(b",\"item\":{\"name\":");
    serde_json::to_writer(&mut args, &name).ok()?;
    args.extend_from_slice(b",\"price\":");
    serde_json::to_writer(&mut args, &price).ok()?;
    args.extend_from_slice(b",\"quantity\":");
    serde_json::to_writer(&mut args, &quantity).ok()?;
    args.extend_from_slice(b",\"details\":{\"labels\":[");
    for (index, label) in labels.iter().enumerate() {
        if index != 0 {
            args.push(b',');
        }
        args.extend_from_slice(b"{\"value\":");
        serde_json::to_writer(&mut args, label).ok()?;
        args.push(b'}');
    }
    args.extend_from_slice(b"],\"note\":");
    serde_json::to_writer(&mut args, &note).ok()?;
    args.extend_from_slice(b"}},\"q\":");
    serde_json::to_writer(&mut args, &q).ok()?;
    args.push(b'}');
    Some((OK, args))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pyr_http_a3_order_bind(path: *const Span, query: *const Span, body: *const Span,
                                           out: *mut OwnedBytes) -> i32 {
    let (Some(path), Some(query), Some(body), Some(out)) =
        (unsafe { (path.as_ref(), query.as_ref(), body.as_ref(), out.as_mut()) }) else { return INVALID };
    *out = OwnedBytes::empty();
    let (Some(path), Some(query), Some(body)) =
        (unsafe { (path.bytes(MAX_BODY), query.bytes(MAX_BODY), body.bytes(MAX_BODY)) }) else { return INVALID };
    let (status, body) = bind(path, query, body)
        .unwrap_or_else(|| (501, br#"{"detail":"Outside the verified order input range"}"#.to_vec()));
    match bytes_out(out, &body) {
        OK => status,
        error => error,
    }
}

#[repr(C)]
struct Field {
    name: Span,
    kind: u32,
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pyr_http_project_json(input: *const Span, fields: *const Field, count: u64,
                                          out: *mut OwnedBytes) -> i32 {
    let (Some(input), Some(out)) = (unsafe { (input.as_ref(), out.as_mut()) }) else { return INVALID };
    *out = OwnedBytes::empty();
    let Some(input) = (unsafe { input.bytes(MAX_BODY) }) else { return INVALID };
    let Ok(record) = serde_json::from_slice::<Value>(input) else { return INVALID };
    if fields.is_null() || count == 0 || count > 64 {
        return INVALID;
    }
    let fields = unsafe { slice::from_raw_parts(fields, count as usize) };
    let project = || -> Option<Vec<u8>> {
        let mut body = Vec::with_capacity(input.len());
        body.push(b'{');
        for (index, field) in fields.iter().enumerate() {
            let name = std::str::from_utf8(unsafe { field.name.bytes(256) }?).ok()?;
            let value = record.get(name)?;
            if index != 0 {
                body.push(b',');
            }
            serde_json::to_writer(&mut body, name).ok()?;
            body.push(b':');
            match field.kind {
                0 => serde_json::to_writer(&mut body, value).ok()?,
                1 => {
                    let mut text = String::with_capacity(32);
                    decimal::push_cents(&mut text, decimal::price_cents(value.as_str()?)?);
                    body.extend_from_slice(text.as_bytes());
                }
                2 => {
                    body.push(b'[');
                    for (index, label) in value.as_array()?.iter().enumerate() {
                        if index != 0 {
                            body.push(b',');
                        }
                        serde_json::to_writer(&mut body, label.get("value")?).ok()?;
                    }
                    body.push(b']');
                }
                _ => return None,
            }
        }
        body.push(b'}');
        Some(body)
    };
    let Some(body) = project() else { return INVALID };
    bytes_out(out, &body)
}
