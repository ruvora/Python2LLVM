//! Practical Rust reference for the A7-A dependency lifetime workload.
use pyrustc_runtime::Bytes;
use pyrustc_web_runtime::{
    Reply, Request, TransportError, TransportHandler, TransportResult, bind_transport, request_life,
    request_method_ref, request_raw_path, response_new, response_with_header, serve_fastapi_transport,
    streaming_response,
};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Copy)]
struct Witness {
    enabled: bool,
    hold: Duration,
}

impl Witness {
    fn event(self, event: &str) {
        if self.enabled {
            eprintln!("{event}");
        }
    }
}

struct Scope {
    trace: Witness,
    exit: &'static str,
}

impl Scope {
    fn open(trace: Witness, enter: &str, exit: &'static str) -> Self {
        trace.event(enter);
        Self { trace, exit }
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        self.trace.event(self.exit);
    }
}

fn regular(status: i64, value: Value, allow_get: bool) -> TransportResult<Reply> {
    let protocol = |err: pyrustc_runtime::PyError| TransportError::Protocol(err.to_string());
    let body = Bytes::from_vec(value.to_string().into_bytes());
    let response = response_new(status, body).map_err(protocol)?;
    let response = response_with_header(response, "content-type".into(), Bytes::from_slice(b"application/json"))
        .map_err(protocol)?;
    let response = response_with_header(response, "x-reference-framework".into(), Bytes::from_slice(b"fastapi"))
        .map_err(protocol)?;
    Ok(Reply::Buffered(if allow_get {
        response_with_header(response, "allow".into(), Bytes::from_slice(b"GET")).map_err(protocol)?
    } else { response }))
}

fn lifetime(request: &Request, trace: Witness, generation: i64, scope: Scope) -> TransportResult<Reply> {
    let function = Scope::open(trace, "function:enter", "function:exit");
    trace.event("handler");
    let body = json!({"request": "request-resource", "function": "function-resource", "generation": generation})
        .to_string().into_bytes();
    drop(function);
    let len = body.len();
    let (sender, reply) = streaming_response(200, vec![
        ("content-type".into(), Bytes::from_slice(b"application/json")),
        ("content-length".into(), Bytes::from_vec(len.to_string().into_bytes())),
        ("x-reference-framework".into(), Bytes::from_slice(b"fastapi")),
    ], len)?;
    let life = request_life(request);
    trace.event("lifetime:head:200");
    tokio::spawn(async move {
        // The request dependency outlives the returned response head and
        // remains owned until body acknowledgement or cancellation.
        let _scope = scope;
        if !trace.hold.is_zero() {
            tokio::select! {
                biased;
                _ = life.disconnected() => return,
                _ = tokio::time::sleep(trace.hold) => {}
            }
        }
        if life.is_disconnected() {
            return;
        }
        if let Ok(ack) = sender.begin_send_owned(body, true) && ack.await.is_ok() {
            trace.event("wire:final-accepted:1");
        }
    });
    Ok(reply)
}

fn route(request: Request, trace: Witness, generation: i64) -> TransportResult<Reply> {
    let path = request_raw_path(&request);
    if !matches!(path, b"/lifetime" | b"/lifetime-error" | b"/health") {
        return regular(404, json!({"detail": "Not Found"}), false);
    }
    if request_method_ref(&request) != "GET" {
        return regular(405, json!({"detail": "Method Not Allowed"}), true);
    }
    if path == b"/health" {
        return regular(200, json!({"ok": true, "framework": "fastapi"}), false);
    }
    let scope = Scope::open(trace, "request:enter", "request:exit");
    if path == b"/lifetime-error" {
        drop(scope);
        trace.event("lifetime:head:409");
        return regular(409, json!({"detail": "reference failure"}), false);
    }
    lifetime(&request, trace, generation, scope)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port = std::env::args().nth(1).ok_or("expected port")?.parse()?;
    let enabled = std::env::var_os("PYR_HTTP_A4_TRACE").is_some();
    let hold = if enabled {
        std::env::var("PYR_HTTP_A4_HOLD_MS").ok().map(|value| value.parse()).transpose()?.unwrap_or(0)
    } else { 0 };
    let trace = Witness { enabled, hold: Duration::from_millis(hold) };
    let generation = 1;
    let _resource = Scope::open(trace, "resource:startup", "resource:shutdown");
    let _application = Scope::open(trace, "app:startup", "app:shutdown");
    let handler = TransportHandler::new(move |request| async move { route(request, trace, generation) });
    serve_fastapi_transport(bind_transport("127.0.0.1", port)?, handler, 0, 1 << 20)?;
    Ok(())
}
