//! Independent serde-based reference for the bounded A7-A HTTP 422 workload.
use pyrustc_runtime::Bytes;
use pyrustc_web_runtime::{
    Reply, Request, TransportError, TransportHandler, TransportResult, bind_transport, request_body_ref,
    response_new, response_with_header, serve_fastapi_transport,
};
use pyrustc_web_runtime::fastapi_routes::{RouteSpec, Routes, Selection};
use serde_json::{Value, json};

fn problem(kind: &str, loc: Value, message: &str, input: &Value, ctx: Option<Value>) -> Value {
    let mut error = json!({"type": kind, "loc": loc, "msg": message, "input": input});
    if let Some(ctx) = ctx {
        error["ctx"] = ctx;
    }
    error
}

fn field(kind: &str, name: &str, message: &str, input: &Value, ctx: Option<Value>) -> Value {
    problem(kind, json!(["body", name]), message, input, ctx)
}

// Serde reports byte columns. FastAPI uses the CPython character offset and
// diagnostic text. Recover quote/escape boundaries from the original line.
fn quote_and_escape(bytes: &[u8], until: usize) -> (Option<usize>, Option<usize>) {
    let mut quote = None;
    let mut escape = None;
    let mut escaped = false;
    for (index, &byte) in bytes.iter().take(until).enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match byte {
            b'"' => {
                quote = if quote.is_some() { None } else { Some(index) };
                escape = None;
            }
            b'\\' if quote.is_some() => {
                escape = Some(index);
                escaped = true;
            }
            _ => {}
        }
    }
    (quote, escape)
}

fn json_syntax(bytes: &[u8], error: &serde_json::Error) -> Value {
    let line_start: usize = bytes.split_inclusive(|&byte| byte == b'\n')
        .take(error.line().saturating_sub(1)).map(<[u8]>::len).sum();
    let mut offset = if error.is_eof() { bytes.len() } else {
        (line_start + error.column().saturating_sub(1)).min(bytes.len())
    };
    let detail = error.to_string();
    let message = if detail.starts_with("trailing comma") {
        let close = bytes.get(offset);
        if let Some(comma) = bytes[..offset].iter().rposition(|b| !b.is_ascii_whitespace()) {
            offset = comma;
        }
        if close == Some(&b'}') { "Illegal trailing comma before end of object" }
        else { "Illegal trailing comma before end of array" }
    } else if detail.starts_with("EOF while parsing a string") {
        offset = quote_and_escape(bytes, offset).0.unwrap_or(offset);
        "Unterminated string starting at"
    } else if detail.starts_with("control character") {
        "Invalid control character at"
    } else if detail.starts_with("invalid escape") || detail.starts_with("invalid unicode code point") {
        let escape = quote_and_escape(bytes, offset.saturating_add(1)).1.unwrap_or(offset);
        if bytes.get(escape + 1) == Some(&b'u') {
            offset = escape + 1;
            "Invalid \\uXXXX escape"
        } else {
            offset = escape;
            "Invalid \\escape"
        }
    } else if detail.starts_with("key must be a string") {
        "Expecting property name enclosed in double quotes"
    } else if detail.starts_with("expected `:`") {
        "Expecting ':' delimiter"
    } else if detail.starts_with("expected `,` or") {
        "Expecting ',' delimiter"
    } else if detail.starts_with("trailing characters") {
        "Extra data"
    } else if detail.starts_with("invalid number") {
        let prefix = &bytes[..offset];
        let token_start = prefix.iter().rposition(|&b| !b.is_ascii_digit() && !b".-+eE".contains(&b))
            .map_or(0, |at| at + 1);
        if let Some(exponent) = prefix[token_start..].iter().rposition(|&b| b == b'e' || b == b'E') {
            offset = token_start + exponent;
            "Expecting ',' delimiter"
        } else {
            "Expecting value"
        }
    } else {
        "Expecting value"
    };
    let position = String::from_utf8_lossy(&bytes[..offset]).chars().count();
    problem("json_invalid", json!(["body", position]), "JSON decode error", &json!({}), Some(json!({"error": message})))
}

pub(crate) fn integer(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| match value {
        Value::Bool(value) => Some(i64::from(*value)),
        Value::String(value) => value.trim().parse().ok(),
        Value::Number(value) => {
            let real = value.as_f64()?;
            (real.fract() == 0.0 && (i64::MIN as f64..-(i64::MIN as f64)).contains(&real)).then_some(real as i64)
        }
        _ => None,
    })
}

fn details(value: &Value, errors: &mut Vec<Value>) {
    let Some(map) = value.as_object() else {
        errors.push(field("model_attributes_type", "details",
                          "Input should be a valid dictionary or object to extract fields from", value, None));
        return;
    };
    if let Some(labels) = map.get("labels") {
        if let Some(labels) = labels.as_array() {
            for (index, label) in labels.iter().enumerate() {
                if !label.is_string() {
                    errors.push(problem("string_type", json!(["body", "details", "labels", index]),
                                        "Input should be a valid string", label, None));
                }
            }
        } else {
            errors.push(problem("list_type", json!(["body", "details", "labels"]), "Input should be a valid list", labels, None));
        }
    }
    if let Some(note) = map.get("note").filter(|note| !note.is_null() && !note.is_string()) {
        errors.push(problem("string_type", json!(["body", "details", "note"]), "Input should be a valid string", note, None));
    }
    for (key, value) in map {
        if key != "labels" && key != "note" {
            errors.push(problem("extra_forbidden", json!(["body", "details", key]),
                                "Extra inputs are not permitted", value, None));
        }
    }
}

pub(crate) fn bind_order(item: &str, bytes: &[u8]) -> Result<Value, Vec<Value>> {
    let input = if bytes.is_empty() { Value::Null } else {
        match serde_json::from_slice(bytes) {
            Ok(input) => input,
            Err(error) => return Err(vec![json_syntax(bytes, &error)]),
        }
    };
    let mut errors = Vec::new();
    if item.trim().parse::<i64>().is_err() {
        errors.push(problem("int_parsing", json!(["path", "item_id"]),
                            "Input should be a valid integer, unable to parse string as an integer", &json!(item), None));
    }
    if bytes.is_empty() {
        errors.push(problem("missing", json!(["body"]), "Field required", &Value::Null, None));
        return Err(errors);
    }
    let Some(map) = input.as_object() else {
        errors.push(problem("model_attributes_type", json!(["body"]),
                            "Input should be a valid dictionary or object to extract fields from", &input, None));
        return Err(errors);
    };
    let alias = if map.contains_key("title") { "title" } else { "name" };
    match map.get(alias) {
        None => errors.push(field("missing", "title", "Field required", &input, None)),
        Some(value) => match value.as_str() {
            None => errors.push(field("string_type", alias, "Input should be a valid string", value, None)),
            Some("") => errors.push(field("string_too_short", alias, "String should have at least 1 character",
                                          value, Some(json!({"min_length":1})))),
            Some(name) if name.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)).is_empty() =>
                errors.push(field("value_error", alias, "Value error, name cannot be blank", value, Some(json!({"error":{}})))),
            _ => {}
        }
    }
    match map.get("price") {
        None => errors.push(field("missing", "price", "Field required", &input, None)),
        Some(value) if !value.is_number() && !value.is_string() => errors.push(field("decimal_type", "price",
            "Decimal input should be an integer, float, string or Decimal object", value, None)),
        Some(value) => match value.as_f64().or_else(|| value.as_str()?.trim().parse().ok()) {
            None => errors.push(field("decimal_parsing", "price", "Input should be a valid decimal", value, None)),
            Some(price) if !price.is_finite() => errors.push(field("finite_number", "price",
                                                                 "Input should be a finite number", value, None)),
            Some(price) if price < 0.0 => errors.push(field("greater_than_equal", "price",
                "Input should be greater than or equal to 0", value, Some(json!({"ge":0})))),
            _ => {}
        }
    }
    if let Some(value) = map.get("quantity") {
        match integer(value) {
            Some(number) if number < 1 => errors.push(field("greater_than_equal", "quantity",
                "Input should be greater than or equal to 1", value, Some(json!({"ge":1})))),
            Some(_) => {}
            None if value.is_string() => errors.push(field("int_parsing", "quantity",
                "Input should be a valid integer, unable to parse string as an integer", value, None)),
            None => errors.push(field("int_type", "quantity", "Input should be a valid integer", value, None)),
        }
    }
    if let Some(value) = map.get("details") {
        details(value, &mut errors);
    }
    for (key, value) in map {
        if key != alias && !matches!(key.as_str(), "price" | "quantity" | "details") {
            errors.push(field("extra_forbidden", key, "Extra inputs are not permitted", value, None));
        }
    }
    if errors.is_empty() { Ok(input) } else { Err(errors) }
}

pub(crate) fn respond(status: i64, value: Value, allow: bool) -> TransportResult<Reply> {
    let map = |err: pyrustc_runtime::PyError| TransportError::Protocol(err.to_string());
    let response = response_new(status, Bytes::from_vec(value.to_string().into_bytes())).map_err(map)?;
    let response = response_with_header(response, "content-type".into(), Bytes::from_slice(b"application/json"))
        .map_err(map)?;
    let response = response_with_header(response, "x-reference-framework".into(), Bytes::from_slice(b"fastapi"))
        .map_err(map)?;
    Ok(Reply::Buffered(if allow {
        response_with_header(response, "allow".into(), Bytes::from_slice(b"POST")).map_err(map)?
    } else { response }))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    static ROUTES: &[RouteSpec<'static>] = &[RouteSpec { id: "orders", path: "/v1/items/{item_id}", methods: &["POST"] }];
    let port = std::env::args().nth(1).ok_or("expected port")?.parse()?;
    let routes = Routes::new(ROUTES, false).expect("order route");
    let handler = TransportHandler::new(move |request: Request| {
        let selection = routes.select(&request);
        async move {
            match selection {
                Selection::Route { params, .. } => {
                    match bind_order(&params[0].1, request_body_ref(&request)) {
                        Ok(_) => respond(501, json!({"detail": "Outside the G05 validation workload"}), false),
                        Err(errors) => respond(422, json!({"detail": errors}), false),
                    }
                }
                Selection::MethodNotAllowed { .. } => respond(405, json!({"detail": "Method Not Allowed"}), true),
                _ => respond(404, json!({"detail": "Not Found"}), false),
            }
        }
    });
    serve_fastapi_transport(bind_transport("127.0.0.1", port)?, handler, 0, 1 << 20)?;
    Ok(())
}
