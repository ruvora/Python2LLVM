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

fn serialized<T>(status: i32, value: Value) -> Option<Result<T, (i32, Vec<u8>)>> {
    Some(Err((status, serde_json::to_vec(&value).ok()?)))
}

fn bind<T>(path: &[u8], query: &[u8], input: &[u8], accept: impl FnOnce(BoundOrder<'_>) -> T)
           -> Option<Result<T, (i32, Vec<u8>)>> {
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
    Some(Ok(accept(BoundOrder { item_id, quantity, name, price, note, query: q.as_deref(), labels })))
}

struct BoundOrder<'a> {
    item_id: i64,
    quantity: i64,
    name: &'a str,
    price: &'a str,
    note: Option<&'a str>,
    query: Option<&'a str>,
    labels: Vec<&'a str>,
}

#[repr(C)]
struct WireOrder {
    item_id: i64,
    quantity: i64,
    name: Span,
    price: Span,
    note: Span,
    query: Span,
    labels: *const Span,
    label_count: u64,
}

const _: () = assert!(std::mem::size_of::<WireOrder>() == 96);
type EvaluateOrder = unsafe extern "C" fn(*const WireOrder, *mut OwnedBytes) -> i32;

fn text_span(text: Option<&str>) -> Span {
    text.map_or(Span { data: std::ptr::null(), length: 0 }, |text| Span::view(text.as_bytes()))
}

fn execute(order: BoundOrder<'_>, eval: EvaluateOrder, out: &mut OwnedBytes) -> i32 {
    use super::super::{IO_ERROR, NO_MEMORY};
    let stack = std::array::from_fn::<_, 8, _>(|index| text_span(order.labels.get(index).copied()));
    let mut heap = Vec::new();
    let labels = if order.labels.len() <= stack.len() {
        &stack[..order.labels.len()]
    } else {
        if heap.try_reserve_exact(order.labels.len()).is_err() {
            return NO_MEMORY;
        }
        heap.extend(order.labels.iter().map(|label| Span::view(label.as_bytes())));
        &heap[..]
    };
    let arg = WireOrder {
        item_id: order.item_id, quantity: order.quantity, name: text_span(Some(order.name)),
        price: text_span(Some(order.price)), note: text_span(order.note), query: text_span(order.query),
        labels: labels.as_ptr(), label_count: labels.len() as u64,
    };
    // The wire spans, source Value, and raw Decimal token are live for the
    // entire callback. Its only escaping result is the owned byte buffer.
    if unsafe { eval(&arg, out) } == 0 { OK } else { IO_ERROR }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pyr_http_a3_order_execute(path: *const Span, query: *const Span, body: *const Span,
                                              eval: Option<EvaluateOrder>, out: *mut OwnedBytes) -> i32 {
    let (Some(path), Some(query), Some(body), Some(eval), Some(out)) =
        (unsafe { path.as_ref() }, unsafe { query.as_ref() }, unsafe { body.as_ref() }, eval, unsafe { out.as_mut() })
    else { return INVALID };
    *out = OwnedBytes::empty();
    let (Some(path), Some(query), Some(body)) = (unsafe { path.bytes(MAX_BODY) }, unsafe { query.bytes(MAX_BODY) },
                                              unsafe { body.bytes(MAX_BODY) }) else { return INVALID };
    if let Some(order) = bind_simple(path, query, body) {
        return execute(order, eval, out);
    }
    let (status, response) = match bind(path, query, body, |order| execute(order, eval, out)) {
        Some(Ok(status)) => return status,
        Some(Err(error)) => error,
        None => (501, br#"{"detail":"Outside the verified order input range"}"#.to_vec()),
    };
    match bytes_out(out, &response) {
        OK => status,
        error => error,
    }
}

// A successful, default-details binding with exact scalar coercion. Any other
// input is classified by the original validator before user code runs.
struct SimpleOrder<'a> {
    name: &'a str,
    price: &'a RawValue,
    quantity: i64,
}

impl<'de> Deserialize<'de> for SimpleOrder<'de> {
    fn deserialize<D: Deserializer<'de>>(source: D) -> Result<Self, D::Error> {
        use serde_core::de::Error;
        struct SimpleVisitor;
        impl<'de> Visitor<'de> for SimpleVisitor {
            type Value = SimpleOrder<'de>;

            fn expecting(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt.write_str("a unique-key, scalar order with default details")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut fields: M) -> Result<Self::Value, M::Error> {
                let mut name = None;
                let mut price = None;
                let mut quantity = None;
                while let Some(key) = fields.next_key::<&str>()? {
                    match key {
                        "title" | "name" if name.is_none() => name = Some(fields.next_value()?),
                        "price" if price.is_none() => price = Some(fields.next_value()?),
                        "quantity" if quantity.is_none() => quantity = Some(fields.next_value()?),
                        _ => return Err(M::Error::custom("requires the general order validator")),
                    }
                }
                Ok(SimpleOrder {
                    name: name.ok_or_else(|| M::Error::missing_field("title"))?,
                    price: price.ok_or_else(|| M::Error::missing_field("price"))?,
                    quantity: quantity.unwrap_or(1),
                })
            }
        }
        source.deserialize_map(SimpleVisitor)
    }
}

fn bind_simple<'a>(path: &[u8], query: &[u8], input: &'a [u8]) -> Option<BoundOrder<'a>> {
    if !query.is_empty() || path.is_empty() || !path.iter().all(|b| b.is_ascii_digit() || *b == b'-') {
        return None;
    }
    let item_id = std::str::from_utf8(path).ok()?.parse::<i64>().ok()?;
    let simple: SimpleOrder<'_> = serde_json::from_slice(input).ok()?;
    let name = simple.name.trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, '\u{1c}'..='\u{1f}'));
    if name.is_empty() || simple.quantity < 1 {
        return None;
    }
    let price = simple.price.get();
    decimal::price_cents(price)?;
    Some(BoundOrder { item_id, name, price, quantity: simple.quantity, note: None, query: None, labels: Vec::new() })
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

#[repr(C)]
struct PublicOrderWire {
    name: Span,
    price: Span,
    quantity: i64,
    labels: *const Span,
    label_count: u64,
}

const _: () = assert!(std::mem::size_of::<PublicOrderWire>() == 56);

fn write_order_response(order: &PublicOrderWire) -> Option<Vec<u8>> {
    let name = std::str::from_utf8(unsafe { order.name.bytes(MAX_BODY)? }).ok()?;
    let raw_price = std::str::from_utf8(unsafe { order.price.bytes(MAX_BODY)? }).ok()?;
    let price = decimal::price_cents(raw_price)?;
    let count = usize::try_from(order.label_count).ok()?;
    let labels = if count == 0 {
        &[]
    } else {
        if order.labels.is_null() || count > MAX_BODY / std::mem::size_of::<Span>() {
            return None;
        }
        unsafe { slice::from_raw_parts(order.labels, count) }
    };
    let mut body = Vec::with_capacity(128 + name.len());
    body.extend_from_slice(br#"{"name":"#);
    serde_json::to_writer(&mut body, name).ok()?;
    body.extend_from_slice(br#","price":"#);
    let mut formatted = String::with_capacity(32);
    decimal::push_cents(&mut formatted, price);
    body.extend_from_slice(formatted.as_bytes());
    body.extend_from_slice(br#","quantity":"#);
    serde_json::to_writer(&mut body, &order.quantity).ok()?;
    body.extend_from_slice(br#","labels":["#);
    for (index, label) in labels.iter().enumerate() {
        if index != 0 {
            body.push(b',');
        }
        let label = std::str::from_utf8(unsafe { label.bytes(MAX_BODY)? }).ok()?;
        serde_json::to_writer(&mut body, label).ok()?;
    }
    body.extend_from_slice(b"]}");
    Some(body)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pyr_http_a3_project_order(order: *const PublicOrderWire, output: *mut OwnedBytes) -> i32 {
    use super::super::WAIT;
    let (Some(order), Some(output)) = (unsafe { order.as_ref() }, unsafe { output.as_mut() }) else { return INVALID };
    *output = OwnedBytes::empty();
    match write_order_response(order) {
        Some(body) => bytes_out(output, &body),
        None => WAIT,
    }
}
