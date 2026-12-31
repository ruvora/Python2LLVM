//! Native HTTP/1 foundation. This module is not a FastAPI/Django replacement.
//! Local callbacks remain on their owner thread. Bytes and duplicate headers
//! cross the transport boundary without conversion to text.
use bytes::Bytes as WireBytes;
use http_body_util::{BodyExt, LengthLimitError, Limited};
use hyper::{
    HeaderMap, Method, Request as WireRequest, Response as WireResponse, StatusCode, Uri,
    body::Incoming,
    header::{HeaderName, HeaderValue},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use pyrustc_runtime::{
    Bytes, Callable, ErrorKind, GraphId, List, PyDisplay, PyEq, PyError, PyGraph, PyIdentity,
    PyResult, PyTransfer, PyTruth,
};
use std::{
    cell::RefCell,
    convert::Infallible,
    future::Future,
    net::{SocketAddr, TcpListener, ToSocketAddrs},
    rc::Rc,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Notify, watch},
    task::{JoinSet, LocalSet},
};
mod request_region;
mod transport;
#[cfg(feature = "native-http-v1-a1")]
mod native_http_a1;
pub use request_region::{NativeCallFrame, NativeRequestPlan, RequestRegion};
pub mod fastapi_routes;
pub mod fastapi_item;
pub mod listen;
pub mod service_io;
use transport::{Completion, ConnectionLife, WireBody};
pub use transport::{
    BodyHandoff, HttpBody, NativeHttpHost, Reply, RequestLife, StreamSender, TransportError, TransportFuture, TransportHandler,
    ServicePhase, TransportResult, streaming_response,
};

fn value_error(message: impl std::fmt::Display) -> PyError {
    PyError::new(ErrorKind::ValueError, message.to_string())
}
fn io_error(error: impl std::fmt::Display) -> PyError {
    PyError::new(ErrorKind::IOError, error.to_string())
}
fn lock_error() -> PyError {
    PyError::runtime("HTTP listener lock was poisoned")
}

#[derive(Clone)]
pub struct Request(Arc<RequestData>);

/// A request borrowed for an immediate transport call.
#[derive(Clone, Copy)]
pub struct RequestRef<'a>(&'a RequestData);

impl<'a> RequestRef<'a> {
    pub fn method(self) -> &'a str {
        self.0.method.as_str()
    }

    pub fn raw_path(self) -> &'a [u8] {
        self.0.target.path().as_bytes()
    }

    pub fn query(self) -> &'a [u8] {
        self.0.target.query().unwrap_or("").as_bytes()
    }

    pub fn body(self) -> &'a [u8] {
        self.0.body.as_slice()
    }

    pub fn headers(self) -> impl Iterator<Item = (&'a [u8], &'a [u8])> {
        self.0.headers.iter().map(|(name, value)| (name.as_str().as_bytes(), value.as_bytes()))
    }

    pub fn header(self, name: &str) -> Option<&'a [u8]> {
        self.0.headers.get(name).map(HeaderValue::as_bytes)
    }

    pub fn server(self) -> SocketAddr {
        self.0.server
    }
}

impl Request {
    pub fn borrowed(&self) -> RequestRef<'_> {
        RequestRef(&self.0)
    }
}

enum RequestBody {
    Runtime(Bytes),
    Wire(WireBytes),
}

impl RequestBody {
    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Runtime(body) => body.as_slice(),
            Self::Wire(body) => body.as_ref(),
        }
    }
}

struct RequestData {
    method: Method,
    target: Uri,
    headers: HeaderMap,
    header_list: OnceLock<Vec<(String, Bytes)>>,
    body: RequestBody,
    version: &'static str,
    client: SocketAddr,
    server: SocketAddr,
    life: RequestLife,
}

impl RequestData {
    fn header_list(&self) -> &[(String, Bytes)] {
        self.header_list.get_or_init(|| {
            self.headers.iter()
                .map(|(name, value)| (name.to_string(), Bytes::from_slice(value.as_bytes())))
                .collect()
        })
    }
}

#[derive(Clone)]
pub struct Response(Arc<ResponseData>);
struct ResponseData {
    status: u16,
    headers: Vec<(String, Bytes)>,
    body: Bytes,
}
#[derive(Clone)]
pub struct Listener(Arc<ListenerData>);
struct ListenerData {
    socket: Mutex<Option<TcpListener>>,
    address: SocketAddr,
    closed: AtomicBool,
    stop: Notify,
}

macro_rules! handle {
    ($name:ty,$label:literal) => {
        impl PyDisplay for $name {
            fn py_repr(&self) -> PyResult<String> {
                Ok($label.into())
            }
        }
        impl PyTruth for $name {
            fn truthy(&self) -> PyResult<bool> {
                Ok(true)
            }
        }
        impl PyEq for $name {
            fn py_eq(&self, other: &Self) -> PyResult<bool> {
                Ok(Arc::ptr_eq(&self.0, &other.0))
            }
        }
        impl PyIdentity for $name {
            fn py_is(&self, other: &Self) -> PyResult<bool> {
                self.py_eq(other)
            }
        }
        impl PyGraph for $name {
            const MAY_REACH: bool = false;
            fn reaches(&self, _: GraphId) -> PyResult<bool> {
                Ok(false)
            }
        }
        impl PyTransfer for $name {
            const ALWAYS_TRANSFERABLE: bool = true;
            fn ensure_transferable(&self) -> PyResult<()> {
                Ok(())
            }
        }
    };
}
handle!(Request, "<HTTP Request>");
handle!(Response, "<HTTP Response>");
handle!(Listener, "<HTTP Listener>");

pub fn request_method(request: Request) -> PyResult<String> {
    Ok(request_method_ref(&request).to_owned())
}
pub fn request_method_ref(request: &Request) -> &str {
    request.0.method.as_str()
}
pub fn request_target(request: Request) -> PyResult<String> {
    Ok(request.0.target.to_string())
}
pub fn request_body(request: Request) -> PyResult<Bytes> {
    Ok(match &request.0.body {
        RequestBody::Runtime(body) => body.clone(),
        RequestBody::Wire(body) => Bytes::from_slice(body),
    })
}
pub fn request_body_ref(request: &Request) -> &[u8] {
    request.0.body.as_slice()
}
/// Publish the single consumed body into the unique request passed to a host.
pub fn with_host_body(mut request: Request, body: Bytes) -> TransportResult<Request> {
    let data = Arc::get_mut(&mut request.0)
        .ok_or_else(|| TransportError::Protocol("request escaped before body publication".into()))?;
    data.body = RequestBody::Runtime(body);
    Ok(request)
}
pub fn request_headers(request: Request) -> PyResult<List<(String, Bytes)>> {
    Ok(List::from_vec(request.0.header_list().to_vec()))
}
pub fn request_http_version(request: &Request) -> &str {
    request.0.version
}
pub fn request_raw_path(request: &Request) -> &[u8] {
    request.0.target.path().as_bytes()
}
pub fn request_query_string(request: &Request) -> &[u8] {
    request.0.target.query().unwrap_or("").as_bytes()
}
pub fn request_header_values_ref<'a>(
    request: &'a Request,
    name: &'a str,
) -> impl Iterator<Item = &'a [u8]> {
    request.0.headers.get_all(name).into_iter().map(HeaderValue::as_bytes)
}
pub fn request_header_items(request: &Request) -> impl Iterator<Item = (&[u8], &[u8])> {
    request.0.headers.iter().map(|(name, value)| (name.as_str().as_bytes(), value.as_bytes()))
}
pub fn request_client(request: &Request) -> SocketAddr {
    request.0.client
}
pub fn request_server(request: &Request) -> SocketAddr {
    request.0.server
}
pub fn request_life(request: &Request) -> RequestLife {
    request.0.life.clone()
}
/// Yield a suspended request to the executor and stop if its connection closed.
pub async fn request_checkpoint(life: &RequestLife) -> TransportResult<()> {
    tokio::select! {
        biased;
        _ = life.disconnected() => Err(TransportError::Closed),
        _ = tokio::task::yield_now() => Ok(()),
    }
}

pub fn request_header_values(request: Request, name: String) -> PyResult<List<Bytes>> {
    let name = HeaderName::try_from(name).map_err(value_error)?;
    Ok(List::from_vec(
        request
            .0
            .header_list()
            .iter()
            .filter(|(key, _)| key == name.as_str())
            .map(|(_, value)| value.clone())
            .collect(),
    ))
}
pub fn response_new(status: i64, body: Bytes) -> PyResult<Response> {
    if !(200..=599).contains(&status) {
        return Err(value_error(
            "final HTTP response status must be between 200 and 599",
        ));
    }
    let status = u16::try_from(status)
        .ok()
        .and_then(|n| StatusCode::from_u16(n).ok())
        .ok_or_else(|| value_error("invalid HTTP status"))?;
    Ok(Response(Arc::new(ResponseData {
        status: status.as_u16(),
        body,
        headers: Vec::new(),
    })))
}

pub fn buffered_transport_response(
    status: u16,
    body: Vec<u8>,
    headers: &[(&str, &[u8])],
) -> TransportResult<Reply> {
    if !(200..=599).contains(&status) {
        return Err(TransportError::Protocol("final HTTP response status must be between 200 and 599".into()));
    }
    transport_response(status, WireBytes::from(body), headers)
}

pub fn owned_transport_response<T: AsRef<[u8]> + Send + 'static>(
    status: u16,
    body: T,
    headers: &[(&str, &[u8])],
) -> TransportResult<Reply> {
    transport_response(status, WireBytes::from_owner(body), headers)
}

fn transport_response(
    status: u16,
    body: WireBytes,
    headers: &[(&str, &[u8])],
) -> TransportResult<Reply> {
    let protocol = |error: &dyn std::fmt::Display| TransportError::Protocol(error.to_string());
    let status = StatusCode::from_u16(status).map_err(|error| protocol(&error))?;
    let mut fields = hyper::HeaderMap::with_capacity(headers.len());
    for &(name, value) in headers {
        let name = HeaderName::try_from(name).map_err(|error| protocol(&error))?;
        if matches!(name.as_str(), "content-length" | "transfer-encoding") {
            return Err(TransportError::Protocol("HTTP transport owns response framing".into()));
        }
        fields.append(name, HeaderValue::from_bytes(value).map_err(|error| protocol(&error))?);
    }
    Ok(Reply::OwnedBuffered(transport::OwnedBufferedResponse {
        status, headers: fields, body, handoff: None,
    }))
}
pub fn response_status(response: Response) -> PyResult<i64> {
    Ok(i64::from(response.0.status))
}
pub fn response_body(response: Response) -> PyResult<Bytes> {
    Ok(response.0.body.clone())
}
pub fn response_body_len(response: &Response) -> usize {
    response.0.body.as_slice().len()
}
pub fn response_with_header(response: Response, name: String, value: Bytes) -> PyResult<Response> {
    let name = HeaderName::try_from(name).map_err(value_error)?;
    HeaderValue::from_bytes(value.as_slice()).map_err(value_error)?;
    // Hyper owns framing; accepting mismatched lengths would permit truncated
    // or ambiguous messages. A richer streaming API will own that contract.
    if matches!(name.as_str(), "content-length" | "transfer-encoding") {
        return Err(value_error(
            "HTTP transport owns content-length and transfer-encoding",
        ));
    }
    let mut headers = response.0.headers.clone();
    headers.push((name.to_string(), value));
    Ok(Response(Arc::new(ResponseData {
        status: response.0.status,
        body: response.0.body.clone(),
        headers,
    })))
}
pub fn bind(host: String, port: i64) -> PyResult<Listener> {
    let port = u16::try_from(port).map_err(|_| value_error("port must be between 0 and 65535"))?;
    bind_transport(&host, port).map_err(io_error)
}
pub fn bind_transport(host: &str, port: u16) -> std::io::Result<Listener> {
    bind_address((host, port))
}

fn bind_address(address: impl ToSocketAddrs) -> std::io::Result<Listener> {
    let socket = TcpListener::bind(address)?;
    socket.set_nonblocking(true)?;
    let address = socket.local_addr()?;
    Ok(Listener(Arc::new(ListenerData {
        socket: Mutex::new(Some(socket)),
        address,
        closed: AtomicBool::new(false),
        stop: Notify::new(),
    })))
}
pub fn listener_address(listener: Listener) -> PyResult<String> {
    Ok(listener.0.address.to_string())
}
pub fn listener_close(listener: Listener) -> PyResult<()> {
    listener.0.closed.store(true, Ordering::Release);
    listener.0.socket.lock().map_err(|_| lock_error())?.take();
    listener.0.stop.notify_one();
    Ok(())
}

/// Owns a local reactor for a synchronous compiled callback. max_requests=0
/// means run until close/SIGINT/SIGTERM. Errors are propagated after draining.
pub fn serve(
    listener: Listener,
    handler: Callable<(Request,), Response>,
    max_requests: i64,
    max_body_bytes: i64,
) -> PyResult<i64> {
    serve_handler(
        listener,
        Handler::Typed(handler),
        max_requests,
        max_body_bytes,
    )
}
/// Run only a Send transport adapter on this thread. The adapter transports
/// bytes/channels; its Python owner may run on a distinct local reactor.
pub fn serve_transport(
    listener: Listener,
    handler: TransportHandler,
    max_requests: i64,
    max_body_bytes: i64,
) -> PyResult<i64> {
    serve_handler(
        listener,
        Handler::Transport(handler),
        max_requests,
        max_body_bytes,
    )
}

/// Bounded HTTP/1.1 ingress for the initial FastAPI transport. The application
/// adapter receives only complete requests and owns routing and model validation.
pub fn serve_fastapi_transport(
    listener: Listener,
    handler: TransportHandler,
    max_requests: i64,
    max_body_bytes: i64,
) -> PyResult<i64> {
    serve_handler(listener, Handler::FastApiTransport(handler), max_requests, max_body_bytes)
}

enum Handler {
    Typed(Callable<(Request,), Response>),
    Transport(TransportHandler),
    FastApiTransport(TransportHandler),
}
impl Handler {
    async fn call(&self, request: Request, body: Option<HttpBody>) -> PyResult<Reply> {
        match self {
            Self::Typed(handler) => handler.call((request,)).map(Reply::Buffered),
            Self::Transport(handler) | Self::FastApiTransport(handler) => handler
                .call(request, body)
                .await
                .map_err(|e| PyError::runtime(e.to_string())),
        }
    }
}
#[derive(Debug)]
pub enum LifespanServeError {
    Bind(String),
    Runtime(PyError),
}

/// Run startup before opening a listener. Once startup succeeds, run shutdown
/// after the serving attempt, including when opening the listener fails.
pub fn serve_fastapi_with_lifespan<Fut>(
    handler: TransportHandler,
    max_requests: i64,
    max_body_bytes: i64,
    lifecycle: impl Fn(ServicePhase, RequestLife) -> Fut,
    open_listener: impl FnOnce() -> Result<Listener, String>,
) -> Result<i64, LifespanServeError>
where
    Fut: Future<Output = TransportResult<()>>,
{
    use LifespanServeError::{Bind, Runtime};

    let (max_requests, max_body_bytes) = serve_limits(max_requests, max_body_bytes).map_err(Runtime)?;
    let runtime = transport_reactor().map_err(Runtime)?;
    LocalSet::new().block_on(&runtime, async {
        run_lifecycle(&lifecycle, ServicePhase::Startup).await.map_err(Runtime)?;
        let result = match open_listener() {
            Ok(listener) => serve_bound(listener, Handler::FastApiTransport(handler), max_requests, max_body_bytes)
                .await.map_err(Runtime),
            Err(error) => Err(Bind(error)),
        };
        let shutdown = run_lifecycle(&lifecycle, ServicePhase::Shutdown).await.map_err(Runtime);
        result.and_then(|count| shutdown.map(|()| count))
    })
}

fn serve_limits(max_requests: i64, max_body_bytes: i64) -> PyResult<(usize, usize)> {
    let max_requests = usize::try_from(max_requests)
        .map_err(|_| value_error("max_requests must be nonnegative"))?;
    let max_body_bytes = usize::try_from(max_body_bytes)
        .map_err(|_| value_error("max_body_bytes must be nonnegative"))?;
    Ok((max_requests, max_body_bytes))
}

fn transport_reactor() -> PyResult<tokio::runtime::Runtime> {
    if tokio::runtime::Handle::try_current().is_ok() {
        return Err(PyError::runtime(
            "HTTP serve cannot nest an active Tokio runtime",
        ));
    }
    tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(io_error)
}

fn serve_handler(
    listener: Listener,
    handler: Handler,
    max_requests: i64,
    max_body_bytes: i64,
) -> PyResult<i64> {
    let (max_requests, max_body_bytes) = serve_limits(max_requests, max_body_bytes)?;
    let runtime = transport_reactor()?;
    LocalSet::new().block_on(&runtime, serve_bound(listener, handler, max_requests, max_body_bytes))
}

async fn serve_bound(
    listener: Listener,
    handler: Handler,
    max_requests: usize,
    max_body_bytes: usize,
) -> PyResult<i64> {
    let socket = listener
        .0
        .socket
        .lock()
        .map_err(|_| lock_error())?
        .take()
        .ok_or_else(|| PyError::runtime("listener is closed or already serving"))?;
    let drain = match &handler {
        Handler::Transport(handler) | Handler::FastApiTransport(handler) => handler.drain.clone(),
        Handler::Typed(_) => None,
    };
    let result = serve_local(listener.clone(), socket, handler, max_requests, max_body_bytes).await;
    if let Some((active, limit)) = drain {
        let _drained = active.acquire_many(limit).await;
    }
    listener.0.closed.store(true, Ordering::Release);
    result
}

async fn run_lifecycle<Fut>(
    callback: &impl Fn(ServicePhase, RequestLife) -> Fut,
    phase: ServicePhase,
) -> PyResult<()>
where
    Fut: Future<Output = TransportResult<()>>,
{
    let cancellation = ConnectionLife::new();
    let work = callback(phase, RequestLife::new(cancellation.clone()));
    tokio::pin!(work);
    let interruption = tokio::select! {
        biased;
        _ = shutdown_signal(), if matches!(phase, ServicePhase::Startup) => {
            PyError::runtime("Native service startup cancelled")
        }
        _ = tokio::time::sleep(Duration::from_secs(30)) => {
            PyError::runtime(format!("Native service {phase:?} deadline expired"))
        }
        result = &mut work => return result.map_err(|error| PyError::runtime(error.to_string())),
    };

    // Signal the operation and retain its future through cancellation, driver
    // drain and frame cleanup. The phase error still controls readiness/exit.
    cancellation.close();
    let _ = work.await;
    Err(interruption)
}

async fn serve_local(
    listener: Listener,
    socket: TcpListener,
    handler: Handler,
    max_requests: usize,
    max_body_bytes: usize,
) -> PyResult<i64> {
    let socket = tokio::net::TcpListener::from_std(socket).map_err(io_error)?;
    let log_requests = matches!(&handler, Handler::FastApiTransport(_))
        && std::env::var("PYRUSTC_HTTP_LOG").is_ok_and(|value| value == "1");
    let handler = Rc::new(handler);
    let count = Arc::new(AtomicUsize::new(0));
    let finished = Arc::new(AtomicUsize::new(0));
    let limit = Arc::new(Notify::new());
    let failure = Rc::new(RefCell::new(None));
    let (shutdown, _) = watch::channel(false);
    let mut connections = JoinSet::new();
    let signal = shutdown_signal();
    tokio::pin!(signal);
    let mut connection_error = None;
    loop {
        if listener.0.closed.load(Ordering::Acquire)
            || max_requests != 0 && finished.load(Ordering::Acquire) >= max_requests
        {
            break;
        }
        tokio::select! {
            _=&mut signal=>break,
            _=listener.0.stop.notified()=>break,
            _=limit.notified()=>break,
            completed=connections.join_next(),if !connections.is_empty()=>{
                if let Some(Err(error)) = completed {
                    connection_error = Some(PyError::runtime(format!("HTTP task failed: {error}")));
                    break;
                }
            },
            accepted=socket.accept(),if connections.len()<256=>{
                let (stream, peer) = match accepted {
                    Ok(connection) => connection,
                    Err(error) => {
                        connection_error = Some(io_error(error));
                        break;
                    }
                };
                let local = if listener.0.address.ip().is_unspecified() {
                    match stream.local_addr() {
                        Ok(address) => address,
                        Err(error) => {
                            connection_error = Some(io_error(error));
                            break;
                        }
                    }
                } else {
                    listener.0.address
                };
                // The connection's clone keeps a live weak-view callback alive.
                let handler = match handler.as_ref() {
                    Handler::Typed(callback) => Rc::new(Handler::Typed(callback.clone())),
                    Handler::Transport(_) | Handler::FastApiTransport(_) => Rc::clone(&handler),
                };
                let fastapi_transport = matches!(handler.as_ref(), Handler::FastApiTransport(_));
                let track_request = match handler.as_ref() {
                    Handler::Typed(_) => true,
                    Handler::Transport(handler) | Handler::FastApiTransport(handler) => handler.request_checkpoints,
                };
                let cancel_on_shutdown = matches!(&*handler,
                    Handler::FastApiTransport(handler) if handler.cancel_on_shutdown);
                let count=count.clone();let finished=finished.clone();let limit=limit.clone();let failure=failure.clone();
                let mut stopping=shutdown.subscribe();
                connections.spawn_local(async move {
                    let connection_life=ConnectionLife::new();
                    let _connection_guard=connection_life.guard();
                    let cancellation = cancel_on_shutdown.then(|| connection_life.clone());
                    let service=service_fn(move |request:WireRequest<Incoming>| {
                        let handler = Rc::clone(&handler);
                        let count=count.clone();let failure=failure.clone();
                        let life = if track_request {
                            RequestLife::new(connection_life.clone())
                        } else {
                            RequestLife::for_connection(connection_life.clone())
                        };
                        let completion = (track_request || log_requests || max_requests != 0)
                            .then(|| (life.clone(), finished.clone(), limit.clone()));
                        async move {
                            let reservation = if max_requests == 0 {
                                Ok(count.fetch_add(1, Ordering::Relaxed))
                            } else {
                                count.try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                                    (n < max_requests).then(|| n + 1)
                                })
                            };
                            let Ok(previous) = reservation else {
                                return Ok::<_,Infallible>(wire_error(503,"Request limit reached"));
                            };
                            let mut completion = completion.map(|(life, finished, limit)| Completion {
                                life, finished, limit, maximum: max_requests,
                                request_log: log_requests.then(|| transport::RequestLog::new(previous + 1)),
                            });
                            let log = completion.as_mut().and_then(|state| state.request_log.as_mut());
                            let mut response=process_request(request,handler,max_body_bytes,failure,peer,local,life,
                                log).await;
                            if let Some(mut completion) = completion {
                                if let Some(log) = completion.request_log.as_mut() {
                                    log.status = Some(response.status().as_u16());
                                }
                                response.body_mut().attach(completion);
                            }
                            Ok::<_,Infallible>(response)
                        }
                    });
                    let mut builder=http1::Builder::new();
                    builder.timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(10));
                    if fastapi_transport {
                        builder.max_headers(64).max_buf_size(32 * 1024);
                    }
                    let connection=builder.serve_connection(TokioIo::new(stream),service);
                    tokio::pin!(connection);
                    tokio::select! {
                        _=&mut connection=>{},
                        _=stopping.changed()=>{
                            if let Some(life) = cancellation { life.close(); }
                            connection.as_mut().graceful_shutdown();
                            let _=tokio::time::timeout(Duration::from_secs(5),&mut connection).await;
                        }
                    }
                });
            }
        }
    }
    drop(socket);
    let _ = shutdown.send(true);
    while let Some(completed) = connections.join_next().await {
        if let Err(error) = completed {
            connection_error.get_or_insert_with(|| PyError::runtime(format!("HTTP task failed: {error}")));
        }
    }
    if let Some(error) = connection_error {
        return Err(error);
    }
    if let Some(error) = failure.borrow_mut().take() {
        return Err(error);
    }
    i64::try_from(count.load(Ordering::Acquire)).map_err(|_| PyError::overflow())
}

async fn process_request(
    request: WireRequest<Incoming>,
    handler: Rc<Handler>,
    max_body_bytes: usize,
    failure: Rc<RefCell<Option<PyError>>>,
    client: SocketAddr,
    server: SocketAddr,
    life: RequestLife,
    request_log: Option<&mut transport::RequestLog>,
) -> WireResponse<WireBody> {
    let (parts, body) = request.into_parts();
    if matches!(handler.as_ref(), Handler::FastApiTransport(_)) {
        if parts.version != hyper::Version::HTTP_11 {
            return wire_error(505, "HTTP/1.1 required");
        }
        if !parts.uri.path().starts_with('/') || parts.uri.scheme().is_some() || parts.uri.authority().is_some()
            || parts.headers.contains_key(hyper::header::TRANSFER_ENCODING) {
            return wire_error(400, "Unsupported request framing");
        }
        let lengths = parts.headers.get_all(hyper::header::CONTENT_LENGTH);
        let mut lengths = lengths.iter();
        if let Some(length) = lengths.next() {
            let raw = length.as_bytes();
            if raw.is_empty() || !raw.iter().all(u8::is_ascii_digit) || lengths.next().is_some() {
                return wire_error(400, "Invalid Content-Length");
            }
            let length = length.to_str().ok().and_then(|value| value.parse::<usize>().ok());
            if length.is_none_or(|length| length > max_body_bytes) {
                return wire_error(413, "Body exceeds limit");
            }
        }
    }
    let body = HttpBody { body, maximum: max_body_bytes };
    let (bytes, deferred) = if matches!(handler.as_ref(),
        Handler::FastApiTransport(handler) | Handler::Transport(handler) if handler.deferred_body)
    {
        (RequestBody::Runtime(Bytes::default()), Some(body))
    } else {
        match body.read_with_log(request_log).await {
            Ok(bytes) if matches!(handler.as_ref(),
                Handler::FastApiTransport(handler) | Handler::Transport(handler) if handler.shared_body
            ) => (RequestBody::Wire(bytes), None),
            Ok(bytes) => (RequestBody::Runtime(Bytes::from_slice(&bytes)), None),
            Err(TransportError::HttpBody { status, message }) => return wire_error(status, message),
            Err(_) => unreachable!("HTTP body reader only returns framed body errors"),
        }
    };
    let head = parts.method == Method::HEAD;
    let request = RequestData {
        method: parts.method,
        target: parts.uri,
        headers: parts.headers,
        header_list: OnceLock::new(),
        body: bytes,
        version: if parts.version == hyper::Version::HTTP_10 {
            "1.0"
        } else {
            "1.1"
        },
        client,
        server,
        life: life.clone(),
    };
    let immediate = match handler.as_ref() {
        Handler::Typed(_) => None,
        Handler::Transport(handler) | Handler::FastApiTransport(handler) => {
            handler.call_immediate_ref(RequestRef(&request))
                .map(|result| result.map_err(|error| PyError::runtime(error.to_string())))
        }
    };
    let async_drain = match handler.as_ref() {
        Handler::FastApiTransport(handler) if handler.async_cleanup => handler.drain.as_ref(),
        _ => None,
    };
    let reply = match (immediate, async_drain) {
        (Some(result), _) => result,
        (None, Some((active, _))) => {
            let Ok(permit) = active.clone().try_acquire_owned() else {
                return wire_error(503, "Request cleanup limit reached");
            };
            // Dropping the join handle detaches only the HTTP result. The
            // connection signal wakes the request, and the permit retains it
            // until its I/O and Native ownership cleanup have completed.
            tokio::task::spawn_local(async move {
                let _permit = permit;
                handler.call(Request(Arc::new(request)), deferred).await
            }).await.map_err(|error| PyError::runtime(format!("HTTP request task failed: {error}")))
                .and_then(|result| result)
        }
        (None, None) => handler.call(Request(Arc::new(request)), deferred).await,
    };
    let result = reply.and_then(|reply| match reply {
        Reply::Buffered(response) => wire_response(response),
        Reply::OwnedBuffered(response) => response.into_wire(|| life.is_disconnected()).map_err(io_error),
        Reply::Streaming(response) => transport::wire_stream(response, head),
    });
    match result {
        Ok(response) => response,
        Err(error) => {
            if !life.is_disconnected() && failure.borrow().is_none() {
                *failure.borrow_mut() = Some(error);
            }
            wire_error(500, "Internal Server Error")
        }
    }
}
fn wire_error(status: u16, text: &str) -> WireResponse<WireBody> {
    let mut response =
        WireResponse::new(WireBody::full(WireBytes::copy_from_slice(text.as_bytes())));
    *response.status_mut() = StatusCode::from_u16(status).expect("static status");
    response
}
struct ResponseBodyOwner(Bytes);

impl AsRef<[u8]> for ResponseBodyOwner {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

fn wire_body_bytes(body: &Bytes) -> WireBytes {
    // Retain an owner for larger responses to avoid copying their payload.
    if body.as_slice().len() < 4096 {
        WireBytes::copy_from_slice(body.as_slice())
    } else {
        WireBytes::from_owner(ResponseBodyOwner(body.clone()))
    }
}

fn wire_response(response: Response) -> PyResult<WireResponse<WireBody>> {
    let mut wire = WireResponse::new(WireBody::full(wire_body_bytes(&response.0.body)));
    *wire.status_mut() = StatusCode::from_u16(response.0.status).map_err(value_error)?;
    for (name, value) in &response.0.headers {
        wire.headers_mut().append(
            HeaderName::try_from(name.as_str()).map_err(value_error)?,
            HeaderValue::from_bytes(value.as_slice()).map_err(value_error)?,
        );
    }
    Ok(wire)
}
pub async fn shutdown_signal() {
    #[cfg(unix)]
    {
        if let Ok(mut terminate) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            tokio::select! {_=terminate.recv()=>{},_=tokio::signal::ctrl_c()=>{}};
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_metadata_preserves_duplicate_headers_and_raw_uri() {
        let mut headers = HeaderMap::new();
        headers.append("x-test", HeaderValue::from_static("first"));
        headers.append("x-test", HeaderValue::from_bytes(&[0xff]).unwrap());
        let address = "127.0.0.1:80".parse().unwrap();
        let request = Request(Arc::new(RequestData {
            method: Method::POST,
            target: "/cards/%2F?q=%FF".parse().unwrap(),
            headers,
            header_list: OnceLock::new(),
            body: RequestBody::Runtime(Bytes::default()),
            version: "1.1",
            client: address,
            server: address,
            life: RequestLife::new(ConnectionLife::new()),
        }));
        let expected: &[&[u8]] = &[b"first", &[0xff]];
        assert_eq!(request_method_ref(&request), "POST");
        assert_eq!(request_raw_path(&request), b"/cards/%2F");
        assert_eq!(request_query_string(&request), b"q=%FF");
        assert_eq!(request_target(request.clone()).unwrap(), "/cards/%2F?q=%FF");
        assert_eq!(request_header_values_ref(&request, "X-Test").collect::<Vec<_>>(), expected);
        assert!(request.0.header_list.get().is_none());
        let headers = request.0.header_list();
        assert_eq!(headers.iter().map(|(_, value)| value.as_slice()).collect::<Vec<_>>(), expected);
    }

    #[tokio::test]
    async fn checkpoint_yields_and_observes_disconnect_before_resume() {
        use std::task::{Context, Poll, Waker};

        let connection = ConnectionLife::new();
        let guard = connection.guard();
        let life = RequestLife::new(connection);
        let mut checkpoint = std::pin::pin!(request_checkpoint(&life));
        let mut context = Context::from_waker(Waker::noop());
        assert!(checkpoint.as_mut().poll(&mut context).is_pending());
        drop(guard);
        assert!(matches!(
            checkpoint.as_mut().poll(&mut context),
            Poll::Ready(Err(TransportError::Closed))
        ));
    }

    #[test]
    fn large_buffered_response_keeps_the_original_body_allocation() {
        let body = Bytes::from_vec(vec![0xa5; 64 * 1024]);
        let wire = wire_body_bytes(&body);
        assert_eq!(wire.as_ptr(), body.as_slice().as_ptr());
        drop(body);
        assert_eq!(wire.len(), 64 * 1024);
        assert!(wire.iter().all(|byte| *byte == 0xa5));
    }
}
