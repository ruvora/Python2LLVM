//! Independent Rust reference for the bounded A7-B stock and reservation workload.
use pyrustc_runtime::Bytes;
use pyrustc_web_runtime::{
    Reply, Request, TransportError, TransportHandler, TransportResult, bind_transport, request_body_ref,
    response_new, response_with_header, serve_fastapi_transport,
};
use pyrustc_web_runtime::fastapi_routes::{RouteSpec, Routes, Selection};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

static ROUTES: &[RouteSpec<'static>] = &[
    RouteSpec { id: "stock", path: "/stock/{sku}", methods: &["GET"] },
    RouteSpec { id: "reserve", path: "/reservations", methods: &["POST"] },
];

#[derive(Default)]
struct Dependencies {
    calls: i64,
    cached: Option<i64>,
}

impl Dependencies {
    fn visit(&mut self, cache: bool) -> i64 {
        if cache && let Some(value) = self.cached {
            return value;
        }
        self.calls += 1;
        self.cached.get_or_insert(self.calls);
        self.calls
    }

    fn resolve(mut self) -> [i64; 3] {
        [self.visit(true), self.visit(true), self.visit(false)]
    }
}

fn reply(status: i64, body: Value, allow: Option<&str>) -> TransportResult<Reply> {
    let error = |err: pyrustc_runtime::PyError| TransportError::Protocol(err.to_string());
    let response = response_new(status, Bytes::from_vec(body.to_string().into_bytes())).map_err(error)?;
    let mut response =
        response_with_header(response, "content-type".into(), Bytes::from_slice(b"application/json")).map_err(error)?;
    if let Some(method) = allow {
        response = response_with_header(response, "allow".into(), Bytes::from_slice(method.as_bytes())).map_err(error)?;
    }
    Ok(Reply::Buffered(response))
}

fn validation(kind: &str, field: &str, message: &str, input: &Value) -> Value {
    json!({"type": kind, "loc": ["body", field], "msg": message, "input": input})
}

fn units(input: &Value) -> Result<i64, (&'static str, &'static str)> {
    if let Some(count) = input.as_i64() {
        return Ok(count);
    }
    match input {
        Value::Bool(value) => Ok(i64::from(*value)),
        Value::String(value) => value.trim().parse().map_err(|_| (
            "int_parsing", "Input should be a valid integer, unable to parse string as an integer",
        )),
        Value::Number(value) if value.is_f64() => {
            let count = value.as_f64().expect("finite JSON number");
            if count.fract() != 0.0 {
                Err(("int_from_float", "Input should be a valid integer, got a number with a fractional part"))
            } else if (i64::MIN as f64..-(i64::MIN as f64)).contains(&count) {
                Ok(count as i64)
            } else {
                Err(("int_parsing_size", "Unable to parse input string as an integer, exceeded maximum size"))
            }
        }
        _ => Err(("int_type", "Input should be a valid integer")),
    }
}

fn bind(value: &Value) -> Result<(&str, i64), Value> {
    let Some(fields) = value.as_object() else {
        return Err(json!({"detail": [{"type": "model_attributes_type", "loc": ["body"],
            "msg": "Input should be a valid dictionary or object to extract fields from", "input": value}]}));
    };
    let mut errors = Vec::new();
    let sku = match fields.get("sku") {
        None => {
            errors.push(validation("missing", "sku", "Field required", value));
            None
        }
        Some(input) => match input.as_str() {
            Some("") => {
                let mut error = validation("string_too_short", "sku", "String should have at least 1 character", input);
                error["ctx"] = json!({"min_length": 1});
                errors.push(error);
                None
            }
            Some(text) => Some(text),
            None => {
                errors.push(validation("string_type", "sku", "Input should be a valid string", input));
                None
            }
        },
    };
    let units = match fields.get("units") {
        None => {
            errors.push(validation("missing", "units", "Field required", value));
            None
        }
        Some(input) => match units(input) {
            Ok(count) if count >= 1 => Some(count),
            Ok(_) => {
                let mut error = validation("greater_than_equal", "units", "Input should be greater than or equal to 1", input);
                error["ctx"] = json!({"ge": 1});
                errors.push(error);
                None
            }
            Err((kind, message)) => {
                errors.push(validation(kind, "units", message, input));
                None
            }
        },
    };
    for (field, input) in fields {
        if field != "sku" && field != "units" {
            errors.push(validation("extra_forbidden", field, "Extra inputs are not permitted", input));
        }
    }
    if errors.is_empty() {
        Ok((sku.expect("validated sku"), units.expect("validated units")))
    } else {
        Err(json!({"detail": errors}))
    }
}

type Inventory = Mutex<HashMap<String, i64>>;

fn get_stock(inventory: &Inventory, sku: &str) -> TransportResult<Reply> {
    let available = inventory.lock().expect("inventory lock").get(sku).copied();
    if let Some(available) = available {
        let _internal_visits = Dependencies::default().resolve();
        reply(200, json!({"sku": sku, "available": available}), None)
    } else {
        reply(404, json!({"detail": "unknown item"}), None)
    }
}

async fn reserve(inventory: &Inventory, request: &Request) -> TransportResult<Reply> {
    let Ok(value) = serde_json::from_slice(request_body_ref(request)) else {
        return reply(501, json!({"detail": "Outside the A7-B Rust workload"}), None);
    };
    let visits = Dependencies::default().resolve();
    let (sku, count) = match bind(&value) {
        Ok(bound) => bound,
        Err(body) => return reply(422, body, None),
    };
    let remaining = {
        let mut inventories = inventory.lock().expect("inventory lock");
        inventories.get_mut(sku).filter(|available| **available >= count).map(|available| {
            *available -= count;
            *available
        })
    };
    if let Some(remaining) = remaining {
        reply(201, json!({"sku": sku, "reserved": count, "remaining": remaining, "visits": visits}), None)
    } else {
        reply(409, json!({"detail": "insufficient stock"}), None)
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port = std::env::args().nth(1).ok_or("expected port")?.parse()?;
    let initial = match std::env::var("PYR_A7B_BENCHMARK_INITIAL") {
        Ok(value) => value.parse::<i64>()?,
        Err(std::env::VarError::NotPresent) => 5,
        Err(error) => return Err(error.into()),
    };
    if !(1..=8192).contains(&initial) {
        return Err("inventory fixture out of range".into());
    }
    let routes = Routes::new(ROUTES, false).expect("stock routes");
    let state = Arc::new(Inventory::new(HashMap::from([("notebook".into(), initial)])));
    let handler = TransportHandler::new(move |request| {
        let state = state.clone();
        let selection = routes.select(&request);
        async move {
            match selection {
                Selection::Route { index: 0, params } => get_stock(&state, &params[0].1),
                Selection::Route { index: 1, .. } => reserve(&state, &request).await,
                Selection::MethodNotAllowed { index } =>
                    reply(405, json!({"detail": "Method Not Allowed"}), Some(ROUTES[index].methods[0])),
                _ => reply(404, json!({"detail": "Not Found"}), None),
            }
        }
    });
    serve_fastapi_transport(bind_transport("127.0.0.1", port)?, handler, 0, 1 << 20)?;
    Ok(())
}
