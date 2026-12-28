//! Practical Rust service for the bounded V179 A7-A workload.
#[allow(dead_code)]
#[path = "v178_validation_rust.rs"]
mod validation;

use pyrustc_runtime::Bytes;
use pyrustc_web_runtime::fastapi_routes::{RouteSpec, Routes, Selection};
use pyrustc_web_runtime::{
    Reply, Request, TransportError, TransportHandler, TransportResult, bind_transport,
    request_body_ref, request_header_values_ref, request_life, request_query_string, response_with_header,
    serve_fastapi_transport, streaming_response,
};
use serde_json::{Value, json};
use std::{borrow::Cow, sync::{Arc, Mutex}, time::Duration};

static ROUTES: &[RouteSpec<'static>] = &[
    RouteSpec { id: "order", path: "/v1/items/{item_id}", methods: &["POST"] },
    RouteSpec { id: "protected", path: "/protected", methods: &["GET"] },
    RouteSpec { id: "stream", path: "/stream", methods: &["GET"] },
    RouteSpec { id: "health", path: "/health", methods: &["GET"] },
];

fn python_trim(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

// Bounded decimal coefficient, with the source formatter's half-even cents.
fn price_text(value: &Value) -> Option<String> {
    let number = match value {
        Value::String(text) => Cow::Borrowed(python_trim(text)),
        Value::Number(number) if number.is_f64() => {
            Cow::Owned(number.as_f64()?.to_string())
        }
        Value::Number(number) => Cow::Owned(number.to_string()),
        _ => return None,
    };
    let unsigned = number.strip_prefix(['+', '-']).unwrap_or(number.as_ref());
    let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, exponent.parse::<i32>().ok()?),
        None => (unsigned, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let coefficient = format!("{whole}{fraction}").parse::<u128>().ok()?;
    let shift = exponent.checked_add(2)?.checked_sub(i32::try_from(fraction.len()).ok()?)?;
    let cents = if coefficient == 0 {
        0
    } else if shift >= 0 {
        coefficient.checked_mul(10_u128.checked_pow(shift as u32)?)?
    } else if let Some(divisor) = 10_u128.checked_pow(shift.unsigned_abs()) {
        let integer = coefficient / divisor;
        let remainder = coefficient % divisor;
        integer + u128::from(remainder > divisor / 2 || (remainder == divisor / 2 && integer % 2 != 0))
    } else {
        0
    };
    let sign = if number.starts_with('-') { "-" } else { "" };
    Some(format!("{sign}{}.{:02}", cents / 100, cents % 100))
}

fn form_text(mut raw: &[u8]) -> String {
    let mut decoded = Vec::with_capacity(raw.len());
    while let Some((&byte, tail)) = raw.split_first() {
        match byte {
            b'+' => decoded.push(b' '),
            b'%' if tail.len() >= 2 && tail[..2].iter().all(u8::is_ascii_hexdigit) => {
                let hex = std::str::from_utf8(&tail[..2]).expect("ASCII hexadecimal");
                decoded.push(u8::from_str_radix(hex, 16).expect("validated escape"));
                raw = &tail[2..];
                continue;
            }
            _ => decoded.push(byte),
        }
        raw = tail;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

fn order(item: &str, request: &Request) -> TransportResult<Reply> {
    let input = match validation::bind_order(item, request_body_ref(request)) {
        Ok(input) => input,
        Err(errors) => return validation::respond(422, json!({"detail": errors}), false),
    };
    let alias = input.get("title").unwrap_or(&input["name"]);
    let name = python_trim(alias.as_str().expect("validated name"));
    let price = price_text(&input["price"])
        .ok_or_else(|| TransportError::Protocol("price outside the qualified decimal range".into()))?;
    let quantity = input.get("quantity").map_or(1, |value| validation::integer(value).expect("validated quantity"));
    let labels = input["details"]["labels"].as_array().map_or(&[][..], Vec::as_slice);
    let _q = request_query_string(request).split(|byte| *byte == b'&').rev().find_map(|field| {
        let mut pair = field.splitn(2, |byte| *byte == b'=');
        (form_text(pair.next().unwrap_or_default()) == "q").then(|| form_text(pair.next().unwrap_or_default()))
    });
    validation::respond(200, json!({"name": name, "price": price, "quantity": quantity, "labels": labels}), false)
}

fn protected(request: &Request) -> TransportResult<Reply> {
    let authorization = request_header_values_ref(request, "authorization").next()
        .map(|raw| std::str::from_utf8(raw).unwrap_or_default()).unwrap_or_default();
    let (scheme, token) = authorization.split_once(' ').unwrap_or((authorization, ""));
    if scheme.eq_ignore_ascii_case("bearer") {
        match token {
            "reader-token" => return validation::respond(200,
                json!({"subject": "reference-user", "scopes": ["items:read"]}), false),
            "guest-token" => return validation::respond(403,
                json!({"detail": "insufficient reference scope"}), false),
            _ => {}
        }
    }
    let message = if scheme.eq_ignore_ascii_case("bearer") { "invalid reference token" } else { "Not authenticated" };
    let Reply::Buffered(response) = validation::respond(401, json!({"detail": message}), false)? else {
        unreachable!("JSON response is buffered")
    };
    let response = response_with_header(response, "www-authenticate".into(), Bytes::from_slice(b"Bearer"))
        .map_err(|error| TransportError::Protocol(error.to_string()))?;
    Ok(Reply::Buffered(response))
}

#[derive(Clone)]
struct StreamJournal {
    events: Arc<Mutex<Vec<&'static str>>>,
    witness: bool,
}

impl StreamJournal {
    fn event(&self, value: &'static str) {
        self.events.lock().expect("application event journal").push(value);
        if self.witness {
            eprintln!("{value}");
        }
    }
}

struct StreamScope(StreamJournal);

impl Drop for StreamScope {
    fn drop(&mut self) {
        self.0.event("stream:closed");
    }
}

fn stream(request: &Request, journal: StreamJournal, hold: Duration, pressure: bool) -> TransportResult<Reply> {
    let (sender, reply) = streaming_response(200, vec![
        ("content-type".into(), Bytes::from_slice(b"text/plain; charset=utf-8")),
        ("x-reference-framework".into(), Bytes::from_slice(b"fastapi")),
    ], 1 << 20)?;
    let life = request_life(request);
    tokio::task::spawn_local(async move {
        let scope = StreamScope(journal);
        for (index, chunk) in [b"first\n".as_slice(), b"second\n", b"third\n"].into_iter().enumerate() {
            scope.0.event("stream:chunk");
            if index > 0 && !hold.is_zero() {
                tokio::select! {
                    _ = life.disconnected() => return,
                    _ = tokio::time::sleep(hold) => {}
                }
            }
            let body = if pressure {
                let (byte, len) = [(b'A', 262_144), (b'B', 262_144), (b'C', 32_768)][index];
                Bytes::from_vec(vec![byte; len])
            } else {
                Bytes::from_slice(chunk)
            };
            if sender.send(body, false).await.is_err() {
                return;
            }
            tokio::task::yield_now().await;
        }
        drop(scope);
        let _ = sender.send(Bytes::from_vec(Vec::new()), true).await;
    });
    Ok(reply)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port = std::env::args().nth(1).ok_or("expected port")?.parse()?;
    let witness = std::env::var_os("PYR_HTTP_A4_TRACE").is_some();
    let pressure = std::env::var_os("PYR_V179_STREAM_PRESSURE").is_some();
    let hold = std::env::var("PYR_V179_STREAM_HOLD_MS").ok().map(|value| value.parse()).transpose()?.unwrap_or(0);
    let journal = StreamJournal { events: Arc::new(Mutex::new(Vec::new())), witness };
    journal.event("resource:startup");
    journal.event("app:startup");
    let routes = Routes::new(ROUTES, false).expect("A7-A routes");
    let app_journal = journal.clone();
    let handler = TransportHandler::new(move |request: Request| {
        let selection = routes.select(&request);
        let journal = app_journal.clone();
        async move {
            match selection {
                Selection::Route { index: 0, params } => order(&params[0].1, &request),
                Selection::Route { index: 1, .. } => protected(&request),
                Selection::Route { index: 2, .. } => stream(&request, journal, Duration::from_millis(hold), pressure),
                Selection::Route { .. } => validation::respond(200, json!({"ok": true, "framework": "fastapi"}), false),
                _ => validation::respond(404, json!({"detail": "Not Found"}), false),
            }
        }
    });
    serve_fastapi_transport(bind_transport("127.0.0.1", port)?, handler, 0, 1 << 20)?;
    journal.event("app:shutdown");
    journal.event("resource:shutdown");
    Ok(())
}
