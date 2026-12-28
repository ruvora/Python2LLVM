//! Practical Rust control for A7-A request context and dependency caching.
use pyrustc_runtime::Bytes;
use pyrustc_web_runtime::{
    Reply, Request, TransportError, TransportHandler, TransportResult, bind_transport, request_header_values_ref,
    request_life, request_method_ref, request_raw_path, response_new, response_with_header, serve_fastapi_transport,
};
use serde_json::{Value, json};
use std::time::Duration;

tokio::task_local! {
    static REQUEST_TOKEN: String;
}

#[derive(Default)]
struct Dependencies {
    visits: i64,
    cached_visit: Option<i64>,
}

impl Dependencies {
    fn value(&mut self, use_cache: bool, witness: bool) -> i64 {
        if use_cache && let Some(value) = self.cached_visit {
            return value;
        }
        self.visits += 1;
        trace(witness, "dependencies:callback");
        self.cached_visit.get_or_insert(self.visits);
        self.visits
    }
}

fn reply(status: i64, body: Value, allow_get: bool) -> TransportResult<Reply> {
    let protocol = |err: pyrustc_runtime::PyError| TransportError::Protocol(err.to_string());
    let body = Bytes::from_vec(body.to_string().into_bytes());
    let response = response_new(status, body).map_err(protocol)?;
    let response = response_with_header(response, "content-type".into(), Bytes::from_slice(b"application/json"))
        .map_err(protocol)?;
    let response = response_with_header(response, "x-reference-framework".into(), Bytes::from_slice(b"fastapi"))
        .map_err(protocol)?;
    let response = if allow_get {
        response_with_header(response, "allow".into(), Bytes::from_slice(b"GET")).map_err(protocol)?
    } else {
        response
    };
    Ok(Reply::Buffered(response))
}

fn trace(enabled: bool, event: &str) {
    if enabled {
        eprintln!("{event}");
    }
}

struct ContextWitness {
    enabled: bool,
    resumed: bool,
}

impl Drop for ContextWitness {
    fn drop(&mut self) {
        if self.enabled {
            assert!(REQUEST_TOKEN.try_with(|_| ()).is_err());
            if !self.resumed {
                trace(true, "a3-timer:cancel");
            }
            trace(true, "context:restored");
        }
    }
}

async fn context(request: &Request, delay: Duration, witness: bool) -> TransportResult<Reply> {
    let token = request_header_values_ref(request, "x-request-id")
        .next().map(|value| value.iter().map(|byte| char::from(*byte)).collect())
        .unwrap_or_default();
    let life = request_life(request);
    // The transport may drop the pending future upon disconnect without
    // polling its cancellation branch again.
    let mut scope_exit = ContextWitness { enabled: witness, resumed: false };
    REQUEST_TOKEN.scope(token, async {
        let before = REQUEST_TOKEN.with(Clone::clone);
        trace(witness, "a3-timer:wait");
        tokio::select! {
            // Closed peers cannot resume the application callback.
            biased;
            _ = life.disconnected() => Err(TransportError::Closed),
            _ = tokio::time::sleep(delay) => {
                scope_exit.resumed = true;
                trace(witness, "a3-timer:resume");
                let after = REQUEST_TOKEN.with(Clone::clone);
                reply(200, json!({"before": before, "after": after}), false)
            }
        }
    }).await
}

async fn route(request: Request, delay: Duration, witness: bool) -> TransportResult<Reply> {
    let path = request_raw_path(&request);
    if !matches!(path, b"/context" | b"/dependencies" | b"/health") {
        return reply(404, json!({"detail": "Not Found"}), false);
    }
    if request_method_ref(&request) != "GET" {
        return reply(405, json!({"detail": "Method Not Allowed"}), true);
    }
    match path {
        b"/context" => context(&request, delay, witness).await,
        b"/dependencies" => {
            let mut state = Dependencies::default();
            let first = state.value(true, witness);
            let second = state.value(true, witness);
            let third = state.value(false, witness);
            if witness {
                assert_eq!(state.cached_visit, Some(first));
                eprintln!("dependencies:visits:{}", state.visits);
            }
            reply(200, json!({"first": first, "second": second, "third": third}), false)
        }
        _ => reply(200, json!({"ok": true, "framework": "fastapi"}), false),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port = std::env::args().nth(1).ok_or("expected port")?.parse()?;
    let witness = std::env::var_os("PYR_HTTP_A3_TRACE").is_some();
    let delay = if witness {
        std::env::var("PYR_RS_CONTEXT_WITNESS_MS").ok().map(|value| value.parse()).transpose()?.unwrap_or(1)
    } else { 1 };
    let handler = TransportHandler::new(move |request| route(request, Duration::from_millis(delay), witness));
    serve_fastapi_transport(bind_transport("127.0.0.1", port)?, handler, 0, 1 << 20)?;
    Ok(())
}
