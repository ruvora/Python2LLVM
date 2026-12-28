use crate::session::{Head, Session};
use crate::*;
use pyrustc_web_compat_runtime::*;
use pyrustc_web_runtime as web;
use std::rc::Rc;

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| char::from(*byte)).collect()
}
pub(crate) fn environ(heap: &Heap, request: &web::Request) -> RuntimeResult<RootGuard> {
    let result = heap.dict()?;
    let root = heap.root(Value::Object(result))?;
    let body = web::request_body(request.clone()).map_err(py_error)?;
    let input = wsgi_io::input(heap, body.as_slice().to_vec())?;
    let errors = wsgi_io::errors(heap)?;
    let server = web::request_server(request);
    let client = web::request_client(request);
    for (name, value) in [
        (
            "REQUEST_METHOD",
            Value::from(web::request_method(request.clone()).map_err(py_error)?),
        ),
        ("SCRIPT_NAME", Value::from("")),
        (
            "PATH_INFO",
            Value::from(latin1(&crate::asgi::unquote(web::request_raw_path(
                request,
            )))),
        ),
        (
            "QUERY_STRING",
            Value::from(latin1(web::request_query_string(request))),
        ),
        ("SERVER_NAME", Value::from(server.ip().to_string())),
        ("SERVER_PORT", Value::from(server.port().to_string())),
        (
            "SERVER_PROTOCOL",
            Value::from(format!("HTTP/{}", web::request_http_version(request))),
        ),
        ("REMOTE_ADDR", Value::from(client.ip().to_string())),
        ("REMOTE_PORT", Value::from(client.port().to_string())),
        (
            "CONTENT_LENGTH",
            Value::from(body.as_slice().len().to_string()),
        ),
        (
            "wsgi.version",
            Value::Object(heap.tuple(vec![Value::from(1), Value::from(0)])?),
        ),
        ("wsgi.url_scheme", Value::from("http")),
        ("wsgi.input", input.get()?),
        ("wsgi.errors", errors.get()?),
        ("wsgi.multithread", Value::Bool(false)),
        ("wsgi.multiprocess", Value::Bool(false)),
        ("wsgi.run_once", Value::Bool(false)),
    ] {
        heap.dict_set(result, Value::from(name), value)?;
    }
    for (name, value) in web::request_headers(request.clone())
        .map_err(py_error)?
        .iter()
        .collect::<Result<Vec<_>, _>>()
        .map_err(py_error)?
    {
        let name = match name.as_str() {
            "content-type" => "CONTENT_TYPE".into(),
            "content-length" => "CONTENT_LENGTH".into(),
            _ => format!("HTTP_{}", name.to_ascii_uppercase().replace('-', "_")),
        };
        let value = latin1(value.as_slice());
        let value = if name.starts_with("HTTP_") {
            match heap.dict_get(result, &Value::from(name.clone()))? {
                Some(Value::Unicode(old)) => format!(
                    "{old}{}{value}",
                    if name == "HTTP_COOKIE" { "; " } else { "," }
                ),
                _ => value,
            }
        } else {
            value
        };
        heap.dict_set(result, Value::from(name), Value::from(value))?;
    }
    Ok(root)
}
fn response_headers(
    heap: &Heap,
    headers: Value,
) -> RuntimeResult<Vec<(String, pyrustc_runtime::Bytes)>> {
    let iterator = get_iterator(heap, headers)?;
    let mut result = Vec::new();
    while let Some(pair) = iterator_next(heap, &iterator.get()?)? {
        if result.len() >= 1024 {
            return Err(protocol_error("too many WSGI response headers"));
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
                "WSGI headers must contain string pairs".into(),
            ));
        }
        let name = unicode(&values[0], "WSGI header name")?;
        let value = unicode(&values[1], "WSGI header value")?;
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "connection"
                | "keep-alive"
                | "proxy-authenticate"
                | "proxy-authorization"
                | "te"
                | "trailer"
                | "transfer-encoding"
                | "upgrade"
        ) {
            return Err(protocol_error(
                "WSGI application supplied a hop-by-hop header",
            ));
        }
        let mut encoded = Vec::new();
        for ch in value.chars() {
            encoded.push(u8::try_from(u32::from(ch)).map_err(|_| {
                RuntimeError::ValueError("WSGI header values must be Latin-1".into())
            })?);
        }
        result.push((name, pyrustc_runtime::Bytes::from_slice(&encoded)));
    }
    Ok(result)
}
pub(crate) fn start_response(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let session = crate::session::lookup(
        heap,
        env.ok_or_else(|| protocol_error("start_response has no session"))?,
    )?;
    let exc = args.get("exc_info").cloned().unwrap_or(Value::None);
    let provided = !matches!(exc, Value::None);
    if provided && session.state.borrow().committed {
        let tuple = exc.object().ok_or_else(|| {
            RuntimeError::TypeError("exc_info must be an exception triple".into())
        })?;
        let values = heap.tuple_items(tuple)?;
        if values.len() != 3 {
            return Err(RuntimeError::TypeError(
                "exc_info must be an exception triple".into(),
            ));
        }
        let exception = values[1]
            .object()
            .ok_or_else(|| RuntimeError::TypeError("exc_info must contain an exception".into()))?;
        heap.exception_info(exception)?;
        let traceback = match values[2] {
            Value::None => None,
            Value::Object(h) if heap.kind(h)? == ObjectKind::Traceback => Some(h),
            _ => {
                return Err(RuntimeError::TypeError(
                    "exc_info traceback must be traceback or None".into(),
                ));
            }
        };
        heap.set_exception_traceback(exception, traceback)?;
        return Err(heap.trace_explicit_raise(heap.prepare_error(heap.raise(exception)?)?)?);
    }
    {
        let mut state = session.state.borrow_mut();
        if state.retired {
            return Err(protocol_error("WSGI request has ended"));
        }
        if state.start_called && !provided {
            return Err(protocol_error(
                "start_response called twice without exc_info",
            ));
        }
        state.start_called = true;
    }
    let status = unicode(
        args.get("status")
            .ok_or_else(|| protocol_error("start_response requires status"))?,
        "WSGI status",
    )?;
    if status.len() < 4
        || status.as_bytes()[3] != b' '
        || !status.as_bytes()[..3].iter().all(u8::is_ascii_digit)
        || status
            .chars()
            .any(|c| c == '\r' || c == '\n' || u32::from(c) > 255)
    {
        return Err(RuntimeError::ValueError(
            "WSGI status must contain three digits and a reason phrase".into(),
        ));
    }
    let code = status[..3]
        .parse::<i64>()
        .map_err(|_| RuntimeError::ValueError("invalid WSGI status".into()))?;
    let headers = response_headers(
        heap,
        args.get("response_headers")
            .ok_or_else(|| protocol_error("start_response requires headers"))?
            .clone(),
    )?;
    // Validate framing and header syntax before retaining the replacement head.
    web::streaming_response(code, headers.clone(), session.config.max_response_bytes)
        .map_err(|e| transport_error(heap, e))?;
    session.state.borrow_mut().head = Some(Head {
        status: code,
        headers,
    });
    Ok(Value::Object(session.send))
}
pub(crate) fn write(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let session = crate::session::lookup(
        heap,
        env.ok_or_else(|| protocol_error("WSGI write has no session"))?,
    )?;
    let data = bytes(
        args.get("data")
            .ok_or_else(|| protocol_error("WSGI write requires bytes"))?,
        "WSGI body",
    )?;
    let sender = session.ensure_stream()?;
    sender
        .write_blocking(pyrustc_runtime::Bytes::from_slice(&data))
        .map_err(|e| transport_error(heap, e))?;
    Ok(Value::None)
}
struct Close {
    session: Rc<Session>,
    value: Value,
    _root: RootGuard,
    done: bool,
}
fn close_result(heap: &mut Heap, value: Value, result: RuntimeResult<()>) -> RuntimeResult<()> {
    let error = result.err().map(|error| heap.contextual_error(error));
    let _active = match &error {
        Some(RuntimeError::Raised(e)) => Some(heap.enter_exception(*e)?),
        _ => None,
    };
    let closed = match heap.get_attribute(value, "close") {
        Ok(close) => {
            let value = close.get()?;
            heap.call(
                value.object().ok_or_else(|| {
                    RuntimeError::TypeError("WSGI iterable close is not callable".into())
                })?,
                CallArgs::default(),
            )
            .map(|_| ())
        }
        Err(error) if heap.error_matches(&error, BuiltinType::AttributeError)? => {
            if let RuntimeError::Raised(e) = error {
                heap.clear_exception(e)?;
            }
            Ok(())
        }
        Err(error) => Err(error),
    };
    let closed = closed.map_err(|error| heap.contextual_error(error));
    drop(_active);
    match (error, closed) {
        (Some(RuntimeError::Raised(old)), Err(new)) => {
            if !matches!(new,RuntimeError::Raised(h)if h==old) {
                heap.clear_exception(old)?;
            }
            Err(new)
        }
        (Some(original), Err(new)) => {
            if let RuntimeError::Raised(e) = new {
                heap.clear_exception(e)?;
            }
            Err(original)
        }
        (Some(error), Ok(())) => Err(error),
        (None, result) => result,
    }
}
impl Drop for Close {
    fn drop(&mut self) {
        if !self.done {
            if let Err(RuntimeError::Raised(e)) = self
                .session
                .heap_step(|heap| close_result(heap, self.value.clone(), Ok(())))
            {
                let _ = self.session.heap.clear_exception(e);
            }
        }
    }
}
pub(crate) async fn run(session: &Rc<Session>, app: Value) -> RuntimeResult<()> {
    let returned = session.heap_step(|heap| {
        heap.call(
            app.object()
                .ok_or_else(|| RuntimeError::TypeError("WSGI app must be callable".into()))?,
            CallArgs {
                arguments: vec![
                    Argument::Positional(Value::Object(session.scope)),
                    Argument::Positional(Value::Object(session.receive)),
                ],
            },
        )
    })?;
    let value = session.heap_step(|_| returned.get())?;
    let mut close = Close {
        session: session.clone(),
        value: value.clone(),
        _root: returned,
        done: false,
    };
    let result = async {
        let iterator = session.heap_step(|heap| get_iterator(heap, value))?;
        loop {
            let chunk = session.heap_step(|heap| match iterator_next(heap, &iterator.get()?)? {
                Some(value) => bytes(&value.get()?, "WSGI body chunk").map(Some),
                None => Ok(None),
            })?;
            let Some(chunk) = chunk else {
                break;
            };
            // PEP 3333 keeps start_response replaceable through empty yields;
            // headers commit on the first nonempty output or exhaustion.
            if chunk.is_empty() {
                tokio::task::yield_now().await;
                continue;
            }
            let sender = session.ensure_stream()?;
            sender
                .send(pyrustc_runtime::Bytes::from_slice(&chunk), false)
                .await
                .map_err(|e| transport_error(&session.heap, e))?;
            tokio::task::yield_now().await;
        }
        session
            .ensure_stream()?
            .send(pyrustc_runtime::Bytes::default(), true)
            .await
            .map_err(|e| transport_error(&session.heap, e))?;
        session.state.borrow_mut().final_body = true;
        Ok(())
    }
    .await;
    close.done = true;
    session.heap_step(|heap| close_result(heap, close.value.clone(), result))
}
