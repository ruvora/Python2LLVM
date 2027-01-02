//! Finite HTTP exchanges on the reactor used by the Native service host.

use super::operation::{Outcome, operation_fault, text, timeout};
use crate::{hir::{Fault, HttpOperation, ServiceOperation}, mir::service::handoff::{
    SqlArgument, SqlArgumentKind as Kind,
}};
use pyrustc_web_runtime::{RequestLife, service_io::{OperationError, run_owned}};
use reqwest::{Certificate, Client, Method, NoProxy, Proxy, Url, header::{HeaderMap, HeaderName, HeaderValue}, redirect::Policy};
use std::{collections::BTreeMap, env, fmt::Write, fs::File, io::Read, slice, time::Duration};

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
    Environment(String),
}

impl Command {
    /// Decode only while the verified producer is parked with live owners.
    pub(super) unsafe fn decode(tag: u32, arguments: &[SqlArgument]) -> Result<Self, Fault> {
        let operation = HttpOperation::from_tag(tag).ok_or(Fault::Value)?;
        match (operation, arguments) {
            (HttpOperation::Json, [response]) => return Ok(Self::Json(unsafe { copy_payload(response, 2)? })),
            (HttpOperation::Environment, [key]) => {
                let key = unsafe { text(key, 1024)? };
                if key.is_empty() || key.contains(['=', '\0']) { return Err(Fault::Value); }
                return Ok(Self::Environment(key));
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
                Ok(Outcome::Bytes(serde_json::to_vec(&value).map_err(|_| Fault::Value)?))
            }
            Command::Environment(key) => {
                let value = env::var(key).map_err(|_| Fault::Value)?;
                if value.len() > MAX_BYTES { return Err(Fault::Value); }
                Ok(Outcome::Text(value))
            }
            Command::Raise(status, bytes) => {
                let detail = decode_json(&bytes)?;
                let payload = if matches!(status, 204 | 304) { Vec::new() } else {
                    serde_json::to_vec(&serde_json::json!({ "detail": detail })).map_err(|_| Fault::Value)?
                };
                self.fault = Some((status, payload));
                Err(Fault::ServiceHttpDynamic)
            }
        }
    }
}

fn decode_json(bytes: &[u8]) -> Result<serde_json::Value, Fault> {
    use serde_json::Value;

    fn normalize(value: &mut Value) -> Result<(), Fault> {
        match value {
            Value::Array(items) => items.iter_mut().try_for_each(normalize),
            Value::Object(items) => items.values_mut().try_for_each(normalize),
            Value::Number(number) => {
                let spelling = number.as_str();
                if spelling.contains(['.', 'e', 'E']) {
                    *number = number.as_f64().and_then(serde_json::Number::from_f64).ok_or(Fault::Value)?;
                } else if spelling.trim_start_matches('-').len() > 4300 {
                    return Err(Fault::Value);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    let mut parsed = serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes))
        .map_err(|_| Fault::Value)?;
    normalize(&mut parsed)?;
    Ok(parsed)
}

fn transport_error(error: reqwest::Error) -> OperationError {
    if error.is_timeout() { OperationError::Timeout } else { OperationError::Io }
}

fn from_environment(lower: &str, upper: &str) -> Option<std::ffi::OsString> {
    env::var_os(lower).or_else(|| env::var_os(upper))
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
            let no_proxy = from_environment("no_proxy", "NO_PROXY");
            let all_proxy = from_environment("all_proxy", "ALL_PROXY");
            for (scheme, proxy) in [
                ("http", from_environment("http_proxy", "HTTP_PROXY").or_else(|| all_proxy.clone())),
                ("https", from_environment("https_proxy", "HTTPS_PROXY").or(all_proxy)),
            ] {
                if let Some(proxy) = proxy {
                    let proxy = proxy.to_str().ok_or(OperationError::Io)?;
                    if proxy.is_empty() { continue; }
                    let proxy = match scheme {
                        "http" => Proxy::http(proxy),
                        _ => Proxy::https(proxy),
                    }.map_err(transport_error)?;
                    let bypass = no_proxy.as_ref().and_then(|value| value.to_str()).and_then(NoProxy::from_string);
                    builder = builder.proxy(proxy.no_proxy(bypass));
                }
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
