use crate::session::{Head, Kind, ParsedSend};
use crate::*;
use pyrustc_web_compat_runtime::*;
use pyrustc_web_runtime as web;

fn dictionary(heap: &Heap, values: Vec<(&str, Value)>) -> RuntimeResult<ObjectHandle> {
    let result = heap.dict()?;
    for (name, value) in values {
        heap.dict_set(result, Value::from(name), value)?;
    }
    Ok(result)
}
fn tuple(heap: &Heap, values: Vec<Value>) -> RuntimeResult<Value> {
    heap.tuple(values).map(Value::Object)
}
pub(crate) fn scope(
    heap: &Heap,
    request: Option<&web::Request>,
    state: ObjectHandle,
    project_fastapi_item: bool,
) -> RuntimeResult<RootGuard> {
    let asgi = dictionary(
        heap,
        vec![
            ("version", Value::from("3.0")),
            (
                "spec_version",
                Value::from(if request.is_some() { "2.4" } else { "2.0" }),
            ),
        ],
    )?;
    let shared = heap.dict()?;
    if request.is_some() {
        for (key, value) in heap.dict_items(state)? {
            heap.dict_set(shared, key, value)?;
        }
    }
    let shared = if request.is_some() { shared } else { state };
    let result = dictionary(
        heap,
        vec![
            (
                "type",
                Value::from(if request.is_some() {
                    "http"
                } else {
                    "lifespan"
                }),
            ),
            ("asgi", Value::Object(asgi)),
            ("state", Value::Object(shared)),
        ],
    )?;
    if let Some(request) = request {
        let headers = web::request_headers(request.clone())
            .map_err(py_error)?
            .iter()
            .collect::<Result<Vec<_>, _>>()
            .map_err(py_error)?;
        let mut pairs = Vec::new();
        for (name, value) in headers {
            pairs.push(tuple(
                heap,
                vec![
                    Value::from(name.into_bytes()),
                    Value::from(value.as_slice().to_vec()),
                ],
            )?);
        }
        let headers = heap.list(pairs)?;
        let client = web::request_client(request);
        let server = web::request_server(request);
        let extensions = heap.dict()?;
        if project_fastapi_item && let Some(item) = web::fastapi_item::select(request) {
            let value = fastapi_item(heap, item)?;
            heap.dict_set(extensions, Value::from(web::fastapi_item::SCOPE_EXTENSION), value)?;
        }
        for (name, value) in [
            (
                "http_version",
                Value::from(web::request_http_version(request)),
            ),
            (
                "method",
                Value::from(web::request_method(request.clone()).map_err(py_error)?),
            ),
            ("scheme", Value::from("http")),
            (
                "path",
                Value::from(
                    String::from_utf8_lossy(&unquote(web::request_raw_path(request))).into_owned(),
                ),
            ),
            (
                "raw_path",
                Value::from(web::request_raw_path(request).to_vec()),
            ),
            (
                "query_string",
                Value::from(web::request_query_string(request).to_vec()),
            ),
            ("root_path", Value::from("")),
            ("headers", Value::Object(headers)),
            (
                "client",
                tuple(
                    heap,
                    vec![
                        Value::from(client.ip().to_string()),
                        Value::from(i64::from(client.port())),
                    ],
                )?,
            ),
            (
                "server",
                tuple(
                    heap,
                    vec![
                        Value::from(server.ip().to_string()),
                        Value::from(i64::from(server.port())),
                    ],
                )?,
            ),
            ("extensions", Value::Object(extensions)),
        ] {
            heap.dict_set(result, Value::from(name), value)?;
        }
    }
    heap.root(Value::Object(result))
}

fn fastapi_item(heap: &Heap, item: web::fastapi_item::ItemInput) -> RuntimeResult<Value> {
    let mut fields = vec![("name", Value::from(item.name)), ("price_token", Value::from(item.price_token.get()))];
    if let Some(quantity) = item.quantity {
        fields.push(("quantity", Value::from(quantity)));
    }
    if let Some(details) = item.details {
        let mut prepared = Vec::new();
        if let Some(labels) = details.labels {
            prepared.push(("labels", Value::Object(heap.list(labels.into_iter().map(Value::from).collect())?)));
        }
        if let Some(note) = details.note {
            prepared.push(("note", note.map(Value::from).unwrap_or(Value::None)));
        }
        fields.push(("details", Value::Object(dictionary(heap, prepared)?)));
    }
    dictionary(heap, fields).map(Value::Object)
}
pub(crate) fn unquote(raw: &[u8]) -> Vec<u8> {
    let digit = |v: u8| match v {
        b'0'..=b'9' => Some(v - b'0'),
        b'a'..=b'f' => Some(v - b'a' + 10),
        b'A'..=b'F' => Some(v - b'A' + 10),
        _ => None,
    };
    let mut result = Vec::with_capacity(raw.len());
    let mut index = 0;
    while index < raw.len() {
        if raw[index] == b'%' && index + 2 < raw.len() {
            if let (Some(a), Some(b)) = (digit(raw[index + 1]), digit(raw[index + 2])) {
                result.push(a * 16 + b);
                index += 3;
                continue;
            }
        }
        result.push(raw[index]);
        index += 1;
    }
    result
}
fn field(heap: &Heap, dictionary: ObjectHandle, name: &str) -> RuntimeResult<Option<Value>> {
    heap.dict_get(dictionary, &Value::from(name))
}
fn required(heap: &Heap, dictionary: ObjectHandle, name: &str) -> RuntimeResult<Value> {
    field(heap, dictionary, name)?
        .ok_or_else(|| protocol_error(format!("ASGI message is missing {name}")))
}
fn boolean(value: Value, name: &str) -> RuntimeResult<bool> {
    match value {
        Value::Bool(value) => Ok(value),
        _ => Err(RuntimeError::TypeError(format!("{name} must be bool"))),
    }
}
pub(crate) fn parse_send(heap: &Heap, message: Value, kind: Kind) -> RuntimeResult<ParsedSend> {
    let object = message
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Dict))
        .ok_or_else(|| RuntimeError::TypeError("ASGI send message must be dict".into()))?;
    let event = unicode(&required(heap, object, "type")?, "ASGI message type")?;
    if kind == Kind::Lifespan {
        let message = field(heap, object, "message")?
            .map(|v| unicode(&v, "lifespan message"))
            .transpose()?;
        return Ok(ParsedSend::Life { event, message });
    }
    match event.as_str() {
        "http.response.start" => {
            if boolean(
                field(heap, object, "trailers")?.unwrap_or(Value::Bool(false)),
                "trailers",
            )? {
                return Err(RuntimeError::Unsupported(
                    "HTTP response trailers are not implemented",
                ));
            }
            let status = required(heap, object, "status")?;
            let status = match heap.native_integer(&status)? {
                Some(value) => value.to_string().parse::<i64>().map_err(|_| {
                    RuntimeError::OverflowError("HTTP status is out of range".into())
                })?,
                None => integer(&status, "HTTP status")?,
            };
            if !(200..=599).contains(&status) {
                return Err(protocol_error(
                    "final HTTP status must be between 200 and 599",
                ));
            }
            let mut headers = Vec::new();
            if let Some(values) = field(heap, object, "headers")? {
                let iterator = get_iterator(heap, values)?;
                while let Some(pair) = iterator_next(heap, &iterator.get()?)? {
                    if headers.len() >= 1024 {
                        return Err(protocol_error("too many HTTP response headers"));
                    }
                    let pair = get_iterator(heap, pair.get()?)?;
                    let mut values = Vec::new();
                    for _ in 0..3 {
                        match iterator_next(heap, &pair.get()?)? {
                            Some(value) => values.push(value.get()?),
                            None => break,
                        }
                    }
                    if values.len() != 2 {
                        return Err(RuntimeError::TypeError(
                            "ASGI header must contain two byte strings".into(),
                        ));
                    }
                    let name = bytes(&values[0], "ASGI header name")?;
                    let value = bytes(&values[1], "ASGI header value")?;
                    let name = String::from_utf8(name)
                        .map_err(|_| protocol_error("HTTP header names must be ASCII"))?
                        .to_ascii_lowercase();
                    // ASGI delegates transfer framing to the protocol server.
                    if name == "transfer-encoding" {
                        continue;
                    }
                    headers.push((name, pyrustc_runtime::Bytes::from_slice(&value)));
                }
            }
            Ok(ParsedSend::Start(Head { status, headers }))
        }
        "http.response.body" => Ok(ParsedSend::Body {
            body: bytes(
                &field(heap, object, "body")?.unwrap_or_else(|| Value::from(Vec::<u8>::new())),
                "ASGI body",
            )?,
            last: !boolean(
                field(heap, object, "more_body")?.unwrap_or(Value::Bool(false)),
                "more_body",
            )?,
        }),
        _ => Err(protocol_error(format!(
            "unsupported ASGI HTTP event {event}"
        ))),
    }
}
