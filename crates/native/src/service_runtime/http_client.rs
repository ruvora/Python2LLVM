//! Finite HTTP exchanges on the reactor used by the Native service host.

use super::operation::{Outcome, operation_fault, text, timeout};
use crate::{hir::{Fault, HttpOperation, ServiceOperation}, mir::service::{
    binding::ResponseBytes, handoff::{SqlArgument, SqlArgumentKind as Kind},
}};
use pyrustc_web_runtime::{RequestLife, service_io::{OperationError, run_owned}};
use reqwest::{Certificate, Client, Method, Url, header::{HeaderMap, HeaderName, HeaderValue}, redirect::Policy};
use std::{borrow::Cow, collections::BTreeMap, env, fmt::Write, fs::File, io::Read, slice, time::Duration};

mod proxy;

const MAX_BYTES: usize = ServiceOperation::MAX_BYTES;
const MAX_REDIRECTS: usize = 20;
const MAX_SESSIONS: u64 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Options {
    pub timeout: Duration,
    pub trust_env: bool,
    pub follow_redirects: bool,
}

pub(super) struct Request {
    pub method: Method,
    pub url: Url,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

pub(super) struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

pub(super) struct Session(Client);

pub(super) enum Command {
    Open(u64, Options),
    Exchange(u64, Request),
    Close(u64),
    Json(Vec<u8>),
    Raise(u16, Vec<u8>),
    Environment { key: String, optional: bool },
}

impl Command {
    /// Decode only while the verified producer is parked with live owners.
    pub(super) unsafe fn decode(tag: u32, arguments: &[SqlArgument]) -> Result<Self, Fault> {
        let operation = HttpOperation::from_tag(tag).ok_or(Fault::Value)?;
        match (operation, arguments) {
            (HttpOperation::Json, [response]) => return Ok(Self::Json(unsafe { copy_payload(response, 2)? })),
            (HttpOperation::Environment | HttpOperation::EnvironmentOptional, [key]) => {
                let key = unsafe { text(key, 1024)? };
                if key.is_empty() || key.contains(['=', '\0']) { return Err(Fault::Value); }
                return Ok(Self::Environment { key, optional: operation == HttpOperation::EnvironmentOptional });
            }
            (HttpOperation::Raise, [status, detail]) if status.kind == Kind::Int as u64 => {
                let status = u16::try_from(status.bits).ok().filter(|n| (200..=599).contains(n)).ok_or(Fault::Value)?;
                return Ok(Self::Raise(status, unsafe { copy_payload(detail, 0)? }));
            }
            _ => {}
        }
        let (id, rest) = arguments.split_first().ok_or(Fault::Value)?;
        if id.kind != Kind::Int as u64 || id.bits >= MAX_SESSIONS { return Err(Fault::Value); }

        match (operation, rest) {
            (HttpOperation::Open, [budget, proxy, redirect])
                if proxy.kind == Kind::Bool as u64 && redirect.kind == Kind::Bool as u64 =>
                Ok(Self::Open(id.bits, Options {
                    timeout: timeout(budget)?, trust_env: proxy.bits != 0, follow_redirects: redirect.bits != 0,
                })),
            (HttpOperation::Close, []) => Ok(Self::Close(id.bits)),
            (HttpOperation::Get, [url, keys, headers, query @ ..]) => Ok(Self::Exchange(
                id.bits, unsafe { Request::decode(Method::GET, url, keys, query, headers, None) }?,
            )),
            (HttpOperation::Post, [url, keys, headers, body, query @ ..]) => Ok(Self::Exchange(
                id.bits, unsafe { Request::decode(Method::POST, url, keys, query, headers, Some(body)) }?,
            )),
            _ => Err(Fault::Value),
        }
    }
}

unsafe fn copy_payload(argument: &SqlArgument, offset: usize) -> Result<Vec<u8>, Fault> {
    if argument.kind != Kind::Bytes as u64 || argument.length < offset || argument.length - offset > MAX_BYTES {
        return Err(Fault::Value);
    }
    if argument.length == offset { return Ok(Vec::new()); }
    if argument.data.is_null() { return Err(Fault::Value); }
    let source = unsafe { slice::from_raw_parts(argument.data.add(offset), argument.length - offset) };
    let mut owned = Vec::new();
    owned.try_reserve_exact(source.len()).map_err(|_| Fault::Memory)?;
    owned.extend_from_slice(source);
    Ok(owned)
}

impl Request {
    unsafe fn decode(method: Method, url: &SqlArgument, keys: &SqlArgument, query: &[SqlArgument],
        headers: &SqlArgument, payload: Option<&SqlArgument>,
    ) -> Result<Self, Fault> {
        let mut url = Url::parse(&unsafe { text(url, 8192)? }).map_err(|_| Fault::Value)?;
        let keys = unsafe { text(keys, 8192)? };
        let keys: Option<Vec<String>> = serde_json::from_str(&keys).map_err(|_| Fault::Value)?;
        if let Some(keys) = keys {
            if keys.len() != query.len() { return Err(Fault::Value); }
            let mut output = String::new();
            for (index, (key, value)) in keys.iter().zip(query).enumerate() {
                if index != 0 { output.push('&'); }
                encode_query(&mut output, key);
                output.push('=');
                encode_query(&mut output, &unsafe { text(value, 8192)? });
                if output.len() > 8192 { return Err(Fault::Value); }
            }
            url.set_query((!output.is_empty()).then_some(output.as_str()));
        } else if !query.is_empty() {
            return Err(Fault::Value);
        }
        let fields = unsafe { text(headers, 8192)? };
        let mut headers = HeaderMap::new();
        for (key, value) in serde_json::from_str::<Vec<(String, String)>>(&fields).map_err(|_| Fault::Value)? {
            let name = HeaderName::from_bytes(key.as_bytes()).map_err(|_| Fault::Value)?;
            if matches!(name.as_str(), "host" | "content-length" | "transfer-encoding" | "connection"
                | "upgrade" | "te" | "proxy-authorization" | "proxy-connection") {
                return Err(Fault::Value);
            }
            headers.append(name, HeaderValue::from_str(&value).map_err(|_| Fault::Value)?);
        }
        let body = match payload {
            Some(body) => unsafe { text(body, MAX_BYTES)? }.into_bytes(),
            None => Vec::new(),
        };
        Ok(Self { method, url, headers, body })
    }
}

fn encode_query(output: &mut String, value: &str) {
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' | b'~' => output.push(char::from(byte)),
            b' ' => output.push('+'),
            byte => write!(output, "%{byte:02X}").expect("writing to a String is infallible"),
        }
    }
}

#[derive(Default)]
pub(super) struct Frame {
    sessions: BTreeMap<u64, Session>,
    fault: Option<(u16, Vec<u8>)>,
}

impl Frame {
    pub(super) fn take_fault(&mut self) -> Option<(u16, Vec<u8>)> { self.fault.take() }

    pub(super) async fn run(&mut self, life: &RequestLife, command: Command) -> Result<Outcome, Fault> {
        match command {
            Command::Open(id, options) => {
                let std::collections::btree_map::Entry::Vacant(slot) = self.sessions.entry(id) else {
                    return Err(Fault::Value);
                };
                slot.insert(Session::new(options).map_err(operation_fault)?);
                Ok(Outcome::Unit)
            }
            Command::Close(id) => {
                self.sessions.remove(&id).ok_or(Fault::Value)?;
                Ok(Outcome::Unit)
            }
            Command::Exchange(id, request) => {
                let session = self.sessions.get(&id).ok_or(Fault::Value)?;
                let response = session.execute(life, request).await.map_err(operation_fault)?;
                let mut owned = Vec::new();
                owned.try_reserve_exact(2 + response.body.len()).map_err(|_| Fault::Memory)?;
                owned.extend_from_slice(&response.status.to_be_bytes());
                owned.extend_from_slice(&response.body);
                Ok(Outcome::Bytes(owned))
            }
            Command::Json(bytes) => {
                let value = decode_json(&bytes)?;
                Ok(Outcome::Bytes(ResponseBytes::external_json(&value).map_err(|_| Fault::Value)?))
            }
            Command::Environment { key, optional } => match env::var(key) {
                Ok(value) if value.len() <= MAX_BYTES => Ok(Outcome::Text(value)),
                Err(env::VarError::NotPresent) if optional => Ok(Outcome::Unit),
                _ => Err(Fault::Value),
            },
            Command::Raise(status, bytes) => {
                let detail = decode_json(&bytes)?;
                let payload = if matches!(status, 204 | 304) { Vec::new() } else {
                    ResponseBytes::external_detail(&detail).map_err(|_| Fault::Value)?
                };
                self.fault = Some((status, payload));
                Err(Fault::ServiceHttpDynamic)
            }
        }
    }
}

fn decode_json(bytes: &[u8]) -> Result<serde_json::Value, Fault> {
    use serde_json::Value;

    fn check_integer_lengths(value: &Value) -> Result<(), Fault> {
        match value {
            Value::Array(items) => items.iter().try_for_each(check_integer_lengths),
            Value::Object(items) => items.values().try_for_each(check_integer_lengths),
            Value::Number(number) if !number.as_str().contains(['.', 'e', 'E'])
                && number.as_str().trim_start_matches('-').len() > 4300 => Err(Fault::Value),
            _ => Ok(()),
        }
    }

    let source = json_text(bytes)?;
    let parsed = serde_json::from_str(&source).map_err(|_| Fault::Value)?;
    check_integer_lengths(&parsed)?;
    Ok(parsed)
}

fn json_text(bytes: &[u8]) -> Result<Cow<'_, str>, Fault> {
    // A JSON document begins with ASCII syntax or whitespace. The byte-order
    // mark wins when present, otherwise the initial NULs identify wide input.
    let (width, little_endian, data) = match bytes {
        [0, 0, 0xfe, 0xff, rest @ ..] => (4, false, rest),
        [0xff, 0xfe, 0, 0, rest @ ..] => (4, true, rest),
        [0xfe, 0xff, rest @ ..] => (2, false, rest),
        [0xff, 0xfe, rest @ ..] => (2, true, rest),
        [0, 0, _, _, ..] => (4, false, bytes),
        [_, 0, 0, 0, ..] => (4, true, bytes),
        [0, _, _, _, ..] | [0, _] => (2, false, bytes),
        [_, 0, _, _, ..] | [_, 0] => (2, true, bytes),
        _ => {
            let data = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
            return std::str::from_utf8(data).map(Cow::Borrowed).map_err(|_| Fault::Value);
        }
    };
    if data.len() % width != 0 { return Err(Fault::Value); }
    let mut text = String::new();
    text.try_reserve_exact(data.len().div_ceil(width) * if width == 2 { 3 } else { 4 })
        .map_err(|_| Fault::Memory)?;
    if width == 2 {
        let units = data.as_chunks::<2>().0.iter().map(|&unit| {
            if little_endian { u16::from_le_bytes(unit) } else { u16::from_be_bytes(unit) }
        });
        for codepoint in char::decode_utf16(units) {
            text.push(codepoint.map_err(|_| Fault::Value)?);
        }
    } else {
        for &unit in data.as_chunks::<4>().0 {
            let codepoint = if little_endian { u32::from_le_bytes(unit) } else { u32::from_be_bytes(unit) };
            text.push(char::from_u32(codepoint).ok_or(Fault::Value)?);
        }
    }
    Ok(Cow::Owned(text))
}

fn transport_error(error: reqwest::Error) -> OperationError {
    if error.is_timeout() { OperationError::Timeout } else { OperationError::Io }
}

impl Session {
    pub fn new(options: Options) -> Result<Self, OperationError> {
        // Only the explicit environment policy installs a proxy. reqwest's
        // fallback can otherwise pick up platform settings outside the profile.
        let mut builder = Client::builder()
            .connect_timeout(options.timeout)
            .read_timeout(options.timeout)
            .pool_max_idle_per_host(20)
            .pool_idle_timeout(Duration::from_secs(5))
            .cookie_store(true)
            .user_agent("python-httpx/0.28.1")
            .retry(reqwest::retry::never())
            .referer(false)
            .redirect(if options.follow_redirects { Policy::limited(MAX_REDIRECTS) } else { Policy::none() })
            .no_proxy();

        if options.trust_env {
            let proxy = proxy::from_environment().map_err(|reason| {
                eprintln!("Native HTTP proxy configuration: {reason}");
                OperationError::Io
            })?;
            if let Some(proxy) = proxy {
                builder = builder.proxy(proxy);
            }
            if let Some(path) = env::var_os("SSL_CERT_FILE") {
                let ca = File::open(path).map_err(|_| OperationError::Io)?;
                if !ca.metadata().map_err(|_| OperationError::Io)?.is_file() {
                    return Err(OperationError::Io);
                }
                let mut pem = Vec::new();
                ca.take(MAX_BYTES as u64 + 1).read_to_end(&mut pem).map_err(|_| OperationError::Io)?;
                if pem.len() > MAX_BYTES { return Err(OperationError::Limit); }
                let roots = Certificate::from_pem_bundle(&pem).map_err(transport_error)?;
                if roots.is_empty() { return Err(OperationError::Io); }
                builder = builder.tls_built_in_root_certs(false);
                for root in roots { builder = builder.add_root_certificate(root); }
            } else if env::var_os("SSL_CERT_DIR").is_some() {
                return Err(OperationError::Io);
            }
        }
        builder.build().map(Self).map_err(transport_error)
    }

    pub async fn execute(&self, life: &RequestLife, request: Request) -> Result<Response, OperationError> {
        if !matches!(request.url.scheme(), "http" | "https")
            || !request.url.username().is_empty() || request.url.password().is_some()
            || request.body.len() > MAX_BYTES
        {
            return Err(OperationError::Limit);
        }
        // HTTPX's finite timeout is per network phase, not a per-request
        // deadline. The service-wide bound still limits a repeatedly active peer.
        run_owned(life, Duration::from_secs_f64(ServiceOperation::MAX_SECONDS), async {
            let has_body = request.method == Method::POST;
            let pending = self.0.request(request.method, request.url).headers(request.headers);
            let pending = if has_body {
                pending.header(reqwest::header::CONTENT_LENGTH, request.body.len().to_string())
                    .body(request.body)
            } else {
                pending
            };
            let mut reply = pending.send().await.map_err(transport_error)?;
            let status = reply.status().as_u16();
            if reply.content_length().is_some_and(|size| size > MAX_BYTES as u64) {
                return Err(OperationError::Limit);
            }
            let mut body = Vec::new();
            while let Some(chunk) = reply.chunk().await.map_err(transport_error)? {
                if chunk.len() > MAX_BYTES - body.len() { return Err(OperationError::Limit); }
                body.try_reserve(chunk.len()).map_err(|_| OperationError::Memory)?;
                body.extend_from_slice(&chunk);
            }
            Ok(Response { status, body })
        }).await
    }
}
