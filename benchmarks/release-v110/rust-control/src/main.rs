use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio::task::JoinSet;

type Reply = Response<Full<Bytes>>;

fn response(status: StatusCode, value: impl Serialize) -> Reply {
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(serde_json::to_vec(&value).unwrap())))
        .unwrap()
}

fn detail(status: StatusCode, text: &str) -> Reply {
    response(status, json!({"detail": text}))
}

fn validation(issues: Vec<Value>) -> Reply {
    response(StatusCode::UNPROCESSABLE_ENTITY, json!({"detail": issues}))
}

fn issue(kind: &str, location: &[&str], message: &str, input: &Value, context: Option<Value>) -> Value {
    let mut value = json!({"type": kind, "loc": location, "msg": message, "input": input});
    if let Some(context) = context {
        value["ctx"] = context;
    }
    value
}

fn missing(path: &[&str], parent: &Value) -> Value {
    issue("missing", path, "Field required", parent, None)
}

fn int_error(path: &[&str], value: &Value) -> Value {
    if value.is_string() {
        issue("int_parsing", path,
            "Input should be a valid integer, unable to parse string as an integer", value, None)
    } else {
        issue("int_type", path, "Input should be a valid integer", value, None)
    }
}

fn integer(value: &Value) -> Option<i64> {
    value.as_i64()
        .or_else(|| value.as_bool().map(i64::from))
        .or_else(|| value.as_str().and_then(|value| value.trim().parse().ok()))
        .or_else(|| value.as_f64().filter(|v| {
            v.fract() == 0.0 && *v >= i64::MIN as f64 && *v < -(i64::MIN as f64)
        }).map(|v| v as i64))
}

fn decode_path(path: &str) -> String {
    let mut input = path.as_bytes().iter().copied().peekable();
    let mut decoded = Vec::with_capacity(path.len());
    while let Some(byte) = input.next() {
        let hex = |byte: u8| char::from(byte).to_digit(16).map(|value| value as u8);
        if byte == b'%' {
            let mut next = input.clone();
            if let (Some(hi), Some(lo)) = (next.next().and_then(hex), next.next().and_then(hex)) {
                decoded.push(hi * 16 + lo);
                input = next;
                continue;
            }
        }
        decoded.push(byte);
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

struct Card {
    label: String,
    count: i64,
    // The source keeps the entire validated request model in application state.
    _note: Option<String>,
    _tags: Vec<String>,
}

#[derive(Serialize)]
struct CardView<'a> {
    key: &'a str,
    label: &'a str,
    count: i64,
}

impl Card {
    fn view<'a>(&'a self, key: &'a str) -> CardView<'a> {
        CardView { key, label: &self.label, count: self.count }
    }
}

fn card_input(value: &Value) -> Result<Card, Vec<Value>> {
    let mut issues = Vec::new();
    let mut label = String::new();
    let mut note = None;
    let mut count = 1;
    let mut tags = Vec::new();
    match value.get("details") {
        Some(details @ Value::Object(_)) => {
            let path = ["body", "details", "label"];
            match details.get("label") {
                Some(Value::String(text)) if text.chars().count() >= 2 => label = text.clone(),
                Some(input @ Value::String(_)) => issues.push(issue(
                    "string_too_short", &path, "String should have at least 2 characters",
                    input, Some(json!({"min_length": 2})),
                )),
                Some(input) => issues.push(issue("string_type", &path, "Input should be a valid string", input, None)),
                None => issues.push(missing(&path, details)),
            }
            match details.get("note") {
                Some(Value::String(text)) => note = Some(text.clone()),
                Some(Value::Null) | None => {}
                Some(input) => issues.push(issue(
                    "string_type", &["body", "details", "note"], "Input should be a valid string", input, None,
                )),
            }
        }
        Some(input) => issues.push(issue(
            "model_attributes_type", &["body", "details"], "Input should be a valid dictionary or object to extract fields from", input, None,
        )),
        None => issues.push(missing(&["body", "details"], value)),
    }
    if let Some(input) = value.get("count") {
        let path = ["body", "count"];
        match integer(input) {
            Some(number) if number >= 1 => count = number,
            Some(_) => issues.push(issue("greater_than_equal", &path, "Input should be greater than or equal to 1",
                input, Some(json!({"ge": 1})))),
            None => issues.push(int_error(&path, input)),
        }
    }
    match value.get("tags") {
        Some(Value::Array(items)) => {
            for (index, value) in items.iter().enumerate() {
                if let Some(text) = value.as_str() {
                    tags.push(text.into());
                } else {
                    let mut error = issue("string_type", &["body", "tags"], "Input should be a valid string", value, None);
                    error["loc"].as_array_mut().unwrap().push(json!(index));
                    issues.push(error);
                }
            }
        }
        None => {}
        Some(input) => issues.push(issue("list_type", &["body", "tags"], "Input should be a valid list", input, None)),
    }
    if issues.is_empty() {
        Ok(Card { label, count, _note: note, _tags: tags })
    } else {
        Err(issues)
    }
}

#[derive(Serialize)]
struct Product {
    id: i64,
    name: String,
    description: String,
    price: f64,
    quantity: i64,
}

impl Product {
    fn new(id: i64, name: &str, description: &str, price: f64, quantity: i64) -> Self {
        Self { id, name: name.into(), description: description.into(), price, quantity }
    }
}

fn product_input(value: &Value) -> Result<Product, Vec<Value>> {
    let mut issues = Vec::new();
    let mut result = Product::new(0, "", "", 0.0, 0);
    for name in ["id", "name", "description", "price", "quantity"] {
        let loc = ["body", name];
        let Some(input) = value.get(name) else {
            issues.push(missing(&loc, value));
            continue;
        };
        match name {
            "id" | "quantity" => match integer(input) {
                Some(number) if name == "id" => result.id = number,
                Some(number) => result.quantity = number,
                None => issues.push(int_error(&loc, input)),
            },
            "name" | "description" => match input.as_str() {
                Some(text) if name == "name" => result.name = text.into(),
                Some(text) => result.description = text.into(),
                None => issues.push(issue("string_type", &loc, "Input should be a valid string", input, None)),
            },
            "price" => {
                let number = input.as_f64()
                    .or_else(|| input.as_bool().map(|value| if value { 1.0 } else { 0.0 }))
                    .or_else(|| input.as_str().and_then(|value| value.trim().parse().ok()))
                    .filter(|n| n.is_finite());
                if let Some(number) = number {
                    result.price = number;
                } else if input.is_string() {
                    issues.push(issue("float_parsing", &loc, "Input should be a valid number, unable to parse string as a number",
                        input, None));
                } else {
                    issues.push(issue("float_type", &loc, "Input should be a valid number", input, None));
                }
            }
            _ => unreachable!(),
        }
    }
    if issues.is_empty() { Ok(result) } else { Err(issues) }
}

enum Service {
    Cards(HashMap<String, Card>),
    Products(Vec<Product>),
}

fn method_error(allow: &'static str) -> Reply {
    let mut reply = detail(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed");
    reply.headers_mut().insert("allow", hyper::header::HeaderValue::from_static(allow));
    reply
}

fn empty_response(status: StatusCode) -> Reply {
    Response::builder().status(status).header("content-type", "application/json")
        .body(Full::new(Bytes::new())).unwrap()
}

fn cards(state: &mut HashMap<String, Card>, method: &Method, path: &str, input: Option<&Value>) -> Reply {
    let Some(key) = path.strip_prefix("/api/v1/cards/").filter(|name| !name.is_empty() && !name.contains('/')) else {
        return detail(StatusCode::NOT_FOUND, "Not Found");
    };
    if key == "summary" && *method == Method::GET {
        return response(StatusCode::OK, json!({"size": state.len()}));
    }
    match *method {
        Method::GET => state.get(key)
            .map_or_else(|| detail(StatusCode::NOT_FOUND, "card not found"),
                |card| response(StatusCode::OK, card.view(key))),
        Method::POST | Method::PUT => {
            let Some(raw) = input else {
                return validation(vec![missing(&["body"], &Value::Null)]);
            };
            let card = match card_input(raw) {
                Ok(card) => card,
                Err(issues) => return validation(issues),
            };
            if *method == Method::POST && state.contains_key(key) {
                return detail(StatusCode::CONFLICT, "card exists");
            }
            if *method == Method::PUT && !state.contains_key(key) {
                return detail(StatusCode::NOT_FOUND, "card not found");
            }
            let status = if *method == Method::POST { StatusCode::CREATED } else { StatusCode::OK };
            let reply = response(status, card.view(key));
            state.insert(key.into(), card);
            reply
        }
        Method::DELETE => {
            if state.remove(key).is_some() {
                empty_response(StatusCode::NO_CONTENT)
            } else {
                detail(StatusCode::NOT_FOUND, "card not found")
            }
        }
        _ => method_error(if key == "summary" { "GET" } else { "POST" }),
    }
}

fn products(state: &mut Vec<Product>, method: &Method, path: &str, input: Option<&Value>) -> Reply {
    match (method, path) {
        (&Method::GET, "/") => response(StatusCode::OK, "Hello world"),
        (&Method::GET, "/products/") => response(StatusCode::OK, &*state),
        (&Method::POST, "/products/") => {
            let Some(raw) = input else {
                return validation(vec![missing(&["body"], &Value::Null)]);
            };
            let product = match product_input(raw) {
                Ok(product) => product,
                Err(issues) => return validation(issues),
            };
            #[derive(Serialize)]
            struct Created<'a> { message: &'static str, product: &'a Product }
            state.push(product);
            response(StatusCode::OK, Created {
                message: "Product created successfully",
                product: state.last().unwrap(),
            })
        }
        (_, "/") => method_error("GET"),
        (_, "/products/") => method_error("GET"),
        (&Method::GET, target) if target.starts_with("/products/") && !target[10..].contains('/') => {
            let path = &target[10..];
            let Ok(id) = path.parse::<i64>() else {
                return validation(vec![int_error(&["path", "product_id"], &Value::String(path.into()))]);
            };
            state.iter().find(|p| p.id == id).map_or_else(
                || response(StatusCode::OK, json!({"error": "Product not found"})),
                |product| response(StatusCode::OK, product),
            )
        }
        (_, target) if target.starts_with("/products/") && !target[10..].contains('/') => method_error("GET"),
        _ => detail(StatusCode::NOT_FOUND, "Not Found"),
    }
}

async fn dispatch(state: Arc<Mutex<Service>>, request: Request<Incoming>) -> Result<Reply, Infallible> {
    let path = decode_path(request.uri().path());
    let method = request.method().clone();
    let parse = matches!(method, Method::POST | Method::PUT);
    let input = if parse {
        let data = match Limited::new(request.into_body(), 1 << 20).collect().await {
            Ok(data) => data.to_bytes(),
            Err(_) => return Ok(detail(StatusCode::BAD_REQUEST, "Invalid HTTP body")),
        };
        if data.is_empty() {
            None
        } else {
            match serde_json::from_slice(&data) {
                Ok(value) => Some(value),
                Err(_) => return Ok(detail(StatusCode::BAD_REQUEST, "Invalid JSON body")),
            }
        }
    } else {
        None
    };
    // Stateful handlers execute on the same sequential boundary as the fixture.
    let reply = match &mut *state.lock().unwrap() {
        Service::Cards(state) => cards(state, &method, &path, input.as_ref()),
        Service::Products(state) => products(state, &method, &path, input.as_ref()),
    };
    Ok(reply)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    let state = match args.get(1).map(String::as_str) {
        Some("a8a") => Service::Cards(HashMap::new()),
        Some("a8b") => Service::Products(vec![
            Product::new(1, "Phone", "A smartphone", 699.99, 50),
            Product::new(2, "Laptop", "A powerful laptop", 999.99, 30),
            Product::new(3, "Pen", "A blue ink pen", 1.99, 100),
            Product::new(4, "Table", "A wooden table", 199.99, 20),
        ]),
        _ => return Err("expected a8a or a8b".into()),
    };
    let port = args.get(2).ok_or("expected port")?.parse::<u16>()?;
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let state = Arc::new(Mutex::new(state));
    let mut stop = signal(SignalKind::terminate())?;
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            _ = stop.recv() => break,
            _ = connections.join_next(), if !connections.is_empty() => {},
            accepted = listener.accept() => {
                let (socket, _) = accepted?;
                let state = Arc::clone(&state);
                connections.spawn(async move {
                    let mut connection = http1::Builder::new();
                    connection.keep_alive(false).max_headers(64).max_buf_size(32 * 1024);
                    let app = service_fn(move |request| dispatch(Arc::clone(&state), request));
                    let _ = connection.serve_connection(TokioIo::new(socket), app).await;
                });
            }
        }
    }
    Ok(())
}
