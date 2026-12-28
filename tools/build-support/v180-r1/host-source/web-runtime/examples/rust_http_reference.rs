//! The SDK control uses the same request and response adapter as compiled Python.
//! The Hyper control keeps the socket policy, body policy and routes, and uses
//! Hyper's buffered response body directly. SDK lifecycle accounting lives in
//! the SDK control.
use bytes::Bytes as WireBytes;
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hyper::{
    Method, Request as WireRequest, Response as WireResponse, StatusCode,
    body::Incoming,
    header::{CONTENT_TYPE, HeaderValue},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use pyrustc_runtime::{Bytes, Callable, PyResult};
use pyrustc_web_runtime::{
    Request, Response, bind_transport, request_body, request_method, request_target, response_new,
    response_with_header, serve, shutdown_signal,
};
use std::{convert::Infallible, error::Error, io, time::Duration};
use tokio::{
    net::TcpListener,
    sync::watch,
    task::{JoinSet, LocalSet},
};

const ADDRESS: (&str, u16) = ("0.0.0.0", 8080);
const MAX_BODY: usize = 1_048_576;
const MAX_CONNECTIONS: usize = 256;
const JSON: &str = "application/json";
const BINARY: &str = "application/octet-stream";
const TEXT: &str = "text/plain; charset=utf-8";
const HEALTH: &[u8] = br#"{"ok":true}"#;
const NOT_FOUND: &[u8] = b"Not Found";

fn checksum(body: &[u8]) -> String {
    let sum: u64 = body.iter().map(|&octet| u64::from(octet)).sum();
    format!("{{\"sum\":{sum}}}")
}

fn sdk_handler((request,): (Request,)) -> PyResult<Response> {
    let method = request_method(request.clone())?;
    let target = request_target(request.clone())?;
    let (status, body, content_type) = match (method.as_str(), target.as_str()) {
        ("GET", "/health") => (200, Bytes::from_slice(HEALTH), JSON),
        ("POST", "/echo") => (200, request_body(request)?, BINARY),
        ("POST", "/checksum") => {
            let body = request_body(request)?;
            (
                200,
                Bytes::from_slice(checksum(body.as_slice()).as_bytes()),
                JSON,
            )
        }
        _ => (404, Bytes::from_slice(NOT_FOUND), TEXT),
    };
    response_with_header(
        response_new(status, body)?,
        "content-type".to_owned(),
        Bytes::from_slice(content_type.as_bytes()),
    )
}

fn wire_response(
    status: StatusCode,
    body: WireBytes,
    content_type: Option<&'static str>,
) -> WireResponse<Full<WireBytes>> {
    let mut response = WireResponse::new(Full::new(body));
    *response.status_mut() = status;
    if let Some(content_type) = content_type {
        response
            .headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    }
    response
}

async fn hyper_handler(
    request: WireRequest<Incoming>,
) -> Result<WireResponse<Full<WireBytes>>, Infallible> {
    let (parts, body) = request.into_parts();
    let body = match tokio::time::timeout(
        Duration::from_secs(30),
        Limited::new(body, MAX_BODY).collect(),
    )
    .await
    {
        Ok(Ok(body)) => body.to_bytes(),
        Ok(Err(error)) if error.is::<LengthLimitError>() => {
            return Ok(wire_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                WireBytes::from_static(b"Body exceeds limit"),
                None,
            ));
        }
        Ok(Err(_)) => {
            return Ok(wire_response(
                StatusCode::BAD_REQUEST,
                WireBytes::from_static(b"Invalid HTTP body"),
                None,
            ));
        }
        Err(_) => {
            return Ok(wire_response(
                StatusCode::REQUEST_TIMEOUT,
                WireBytes::from_static(b"HTTP body timed out"),
                None,
            ));
        }
    };
    let target = parts
        .uri
        .path_and_query()
        .filter(|_| parts.uri.scheme().is_none() && parts.uri.authority().is_none())
        .map(|target| target.as_str());
    let (status, body, content_type) = match (parts.method, target) {
        (Method::GET, Some("/health")) => (StatusCode::OK, WireBytes::from_static(HEALTH), JSON),
        (Method::POST, Some("/echo")) => (StatusCode::OK, body, BINARY),
        (Method::POST, Some("/checksum")) => {
            (StatusCode::OK, WireBytes::from(checksum(&body)), JSON)
        }
        _ => (
            StatusCode::NOT_FOUND,
            WireBytes::from_static(NOT_FOUND),
            TEXT,
        ),
    };
    Ok(wire_response(status, body, Some(content_type)))
}

async fn hyper_server() -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(ADDRESS).await?;
    let (shutdown, _) = watch::channel(false);
    let mut connections = JoinSet::new();
    let signal = shutdown_signal();
    tokio::pin!(signal);
    loop {
        tokio::select! {
            _ = &mut signal => break,
            completed = connections.join_next(), if !connections.is_empty() => {
                if let Some(result) = completed {
                    result?;
                }
            }
            accepted = listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                let (stream, _) = accepted?;
                let mut stopping = shutdown.subscribe();
                connections.spawn_local(async move {
                    let connection = http1::Builder::new()
                        .timer(TokioTimer::new())
                        .header_read_timeout(Duration::from_secs(10))
                        .serve_connection(TokioIo::new(stream), service_fn(hyper_handler));
                    tokio::pin!(connection);
                    tokio::select! {
                        _ = &mut connection => {},
                        _ = stopping.changed() => {
                            connection.as_mut().graceful_shutdown();
                            let _ = tokio::time::timeout(Duration::from_secs(5), &mut connection).await;
                        }
                    }
                });
            }
        }
    }
    drop(listener);
    let _ = shutdown.send(true);
    while let Some(completed) = connections.join_next().await {
        completed?;
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    match std::env::args().nth(1).as_deref() {
        Some("sdk") => {
            let listener = bind_transport(ADDRESS.0, ADDRESS.1)?;
            serve(listener, Callable::new(sdk_handler), 0, MAX_BODY as i64)?;
            Ok(())
        }
        Some("hyper") => {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            LocalSet::new().block_on(&runtime, hyper_server())
        }
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, "use sdk or hyper").into()),
    }
}
