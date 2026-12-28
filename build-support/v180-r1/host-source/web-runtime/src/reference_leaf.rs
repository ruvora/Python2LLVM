//! Narrow native FastAPI request adapter. The endpoint and response projection
//! are generated from the chosen original route, then linked into this module.
use pyrustc_runtime::Bytes;
use pyrustc_web_runtime as web;
use std::borrow::Cow;
use std::fmt::Write as _;

use web::{NativeCallFrame, NativeRequestPlan, TransportError, TransportResult};

#[path = "reference_decimal.rs"]
mod decimal;
use decimal::{Price, price_cents, push_cents};

include!(concat!(env!("OUT_DIR"), "/reference_leaf.rs"));

unsafe extern "C" {
    fn pyr_native_json_syntax_offset(data: *const u8, length: usize) -> i64;
}

pub(crate) struct ReferencePlan {
    trace: bool,
}

impl ReferencePlan {
    pub(crate) fn new() -> Self {
        Self { trace: std::env::var("PYRUSTC_TRACE_WEB_PHASES").is_ok_and(|value| value == "1") }
    }

}

struct Item {
    name: String,
    price: Price,
    quantity: i64,
    details: Details,
}

struct Details {
    labels: Vec<String>,
}

pub(crate) struct Args<'a> {
    item_id: i64,
    item: Item,
    q: Option<Cow<'a, str>>,
}

pub(crate) enum Bound<'a> {
    Endpoint(Args<'a>),
    Errors(ValidationErrors<'a>),
}

pub(crate) struct ValidationErrors<'a> {
    path: Option<&'a str>,
    name: Option<(String, bool)>,
    quantity: Option<i64>,
}

impl ValidationErrors<'_> {
    fn render(self) -> String {
        let mut body = String::from("{\"detail\":[");
        for error in [
            self.path.map(|value| (PATH_ERROR_BEFORE, PATH_ERROR_AFTER, ErrorInput::Text(value))),
            self.name.as_ref().map(|(value, alias)| {
                let (before, after) = match (*alias, value.is_empty()) {
                    (true, true) => (EMPTY_TITLE_ERROR_BEFORE, EMPTY_TITLE_ERROR_AFTER),
                    (false, true) => (EMPTY_NAME_ERROR_BEFORE, EMPTY_NAME_ERROR_AFTER),
                    (true, false) => (TITLE_ERROR_BEFORE, TITLE_ERROR_AFTER),
                    (false, false) => (NAME_ERROR_BEFORE, NAME_ERROR_AFTER),
                };
                (before, after, ErrorInput::Text(value))
            }),
            self.quantity.map(|value| (QUANTITY_ERROR_BEFORE, QUANTITY_ERROR_AFTER, ErrorInput::Integer(value))),
        ].into_iter().flatten() {
            if !body.ends_with('[') {
                body.push(',');
            }
            let (before, after, value) = error;
            body.push_str(before);
            match value {
                ErrorInput::Text(value) => push_string(&mut body, value),
                ErrorInput::Integer(value) => write!(body, "{value}").expect("String write"),
            }
            body.push_str(after);
        }
        body.push_str("]}");
        body
    }
}

enum ErrorInput<'a> {
    Text(&'a str),
    Integer(i64),
}

impl NativeRequestPlan for ReferencePlan {
    type Input<'a> = Bound<'a>;

    fn select<'a>(&'a self, request: &'a web::Request) -> Option<Bound<'a>> {
        match bind_request(request) {
            Ok(bound) => Some(bound),
            Err(reason) => {
                if self.trace {
                    eprintln!("pyrustc_web_execution path=compatibility reason={}", reason.label());
                }
                None
            }
        }
    }

    fn execute<'a>(&'a self, frame: NativeCallFrame<'_, Bound<'a>>) -> TransportResult<web::Response> {
        let (status, body) = match frame.args {
            Bound::Endpoint(Args { item_id, item, q }) => (200, compiled_endpoint(item_id, item, q.as_deref())),
            Bound::Errors(errors) => (422, errors.render()),
        };
        let convert = |error: pyrustc_runtime::PyError| TransportError::Protocol(error.to_string());
        let reply = web::response_new(status, Bytes::from_vec(body.into_bytes())).map_err(convert)?;
        let reply = web::response_with_header(reply, "content-type".into(), Bytes::from_vec(b"application/json".to_vec()))
            .map_err(convert)?;
        web::response_with_header(reply, MIDDLEWARE_HEADER.into(), Bytes::from_vec(MIDDLEWARE_VALUE.as_bytes().to_vec()))
            .map_err(convert)
    }
}

pub(crate) enum Fallback {
    Route,
    Path,
    Query,
    BodyLimit,
    JsonSyntax,
    Model,
    Price,
}

impl Fallback {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::Route => "route",
            Self::Path => "path",
            Self::Query => "query",
            Self::BodyLimit => "body_limit",
            Self::JsonSyntax => "json_syntax",
            Self::Model => "model",
            Self::Price => "price",
        }
    }
}

pub(crate) fn bind_request(request: &web::Request) -> Result<Bound<'_>, Fallback> {
    if web::request_method_ref(request) != METHOD {
        return Err(Fallback::Route);
    }
    let id = web::request_raw_path(request).strip_prefix(PATH_PREFIX.as_bytes()).ok_or(Fallback::Route)?;
    if id.is_empty() || id.len() > 18 {
        return Err(Fallback::Path);
    }
    let id = std::str::from_utf8(id).map_err(|_| Fallback::Path)?;
    let item_id = if id.bytes().all(|byte| byte.is_ascii_digit()) {
        Some(id.parse::<i64>().map_err(|_| Fallback::Path)?)
    } else if id.bytes().all(|byte| byte.is_ascii_alphabetic()) {
        None
    } else {
        return Err(Fallback::Path);
    };
    let q = match web::request_query_string(request) {
        [] => None,
        raw => Some(decode_query(raw.strip_prefix(b"q=").ok_or(Fallback::Query)?)?),
    };
    let body = web::request_body_ref(request);
    if body.len() > 4096 {
        return Err(Fallback::BodyLimit);
    }
    if syntax_error_offset(body).is_some() {
        return Err(Fallback::JsonSyntax);
    }
    let item = web::fastapi_item::select(request).ok_or(Fallback::Model)?;
    let price = price_cents(item.price_token.get()).ok_or(Fallback::Price)?;
    let quantity = item.quantity.unwrap_or(DEFAULT_QUANTITY);
    let mut name = item.name;
    let blank_name = name.trim_matches(python_space).is_empty();
    let invalid_quantity = quantity < MIN_QUANTITY;
    if item_id.is_none() || blank_name || invalid_quantity {
        return Ok(Bound::Errors(ValidationErrors {
            path: item_id.is_none().then_some(id),
            name: blank_name.then_some((name, item.name_uses_alias)),
            quantity: invalid_quantity.then_some(quantity),
        }));
    }
    let first = name.len() - name.trim_start_matches(python_space).len();
    name.truncate(name.trim_end_matches(python_space).len());
    name.drain(..first);
    let labels = item.details.and_then(|details| details.labels).unwrap_or_default();
    let item = Item { name, price, quantity, details: Details { labels } };
    Ok(Bound::Endpoint(Args { item_id: item_id.expect("validated path"), item, q }))
}

pub(crate) fn syntax_error_offset(body: &[u8]) -> Option<usize> {
    // The V175 syntax routine borrows this slice synchronously.
    usize::try_from(unsafe { pyr_native_json_syntax_offset(body.as_ptr(), body.len()) }).ok()
}

fn decode_query(raw: &[u8]) -> Result<Cow<'_, str>, Fallback> {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte);
    if raw.iter().copied().all(plain) {
        return std::str::from_utf8(raw).map(Cow::Borrowed).map_err(|_| Fallback::Query);
    }
    let mut source = raw.iter().copied();
    let mut decoded = String::with_capacity(raw.len());
    while let Some(byte) = source.next() {
        let value = match byte {
            b'%' => {
                let high = source.next().and_then(|b| char::from(b).to_digit(16)).ok_or(Fallback::Query)?;
                let low = source.next().and_then(|b| char::from(b).to_digit(16)).ok_or(Fallback::Query)?;
                (high * 16 + low) as u8
            }
            b'+' => b' ',
            byte => byte,
        };
        if !plain(value) && value != b' ' {
            return Err(Fallback::Query);
        }
        decoded.push(char::from(value));
    }
    Ok(Cow::Owned(decoded))
}

fn python_space(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '\u{1c}'..='\u{1f}')
}

fn push_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0'..='\x1f' => write!(out, "\\u{:04x}", u32::from(ch)).expect("String write"),
            _ => out.push(ch),
        }
    }
    out.push('"');
}

fn push_labels(out: &mut String, labels: &[String]) {
    out.push('[');
    for (index, label) in labels.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        push_string(out, label);
    }
    out.push(']');
}
