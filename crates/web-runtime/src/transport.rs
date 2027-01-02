//! Send-only HTTP transport values. Python callbacks and heaps stay outside
//! this boundary; queued frames contain owned bytes and acknowledgement ports.
use super::*;
use hyper::body::{Body, Frame, SizeHint};
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};
use tokio::sync::{mpsc, oneshot};

#[derive(Clone, Debug)]
pub enum TransportError {
    Protocol(String),
    Closed,
    Timeout,
    HttpBody { status: u16, message: &'static str },
}
impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Protocol(s) => f.write_str(s),
            Self::Closed => f.write_str("HTTP connection is closed"),
            Self::Timeout => f.write_str("HTTP write timed out"),
            Self::HttpBody { message, .. } => f.write_str(message),
        }
    }
}
impl std::error::Error for TransportError {}
pub type TransportResult<T> = Result<T, TransportError>;
pub type TransportFuture = Pin<Box<dyn Future<Output = TransportResult<Reply>> + Send>>;

#[derive(Clone, Copy, Debug)]
pub enum ServicePhase { Startup, Shutdown }

#[derive(Clone)]
enum TransportCallback {
    Async(Arc<dyn Fn(Request, Option<HttpBody>) -> TransportFuture + Send + Sync>),
    Immediate(Arc<dyn Fn(Request) -> TransportResult<Reply> + Send + Sync>),
    ImmediateRef(Arc<dyn Fn(RequestRef<'_>) -> TransportResult<Reply> + Send + Sync>),
}

#[derive(Clone)]
pub struct TransportHandler {
    callback: TransportCallback,
    pub(super) deferred_body: bool,
    pub(super) shared_body: bool,
    pub(super) request_checkpoints: bool,
    pub(super) cancel_on_shutdown: bool,
    pub(super) async_cleanup: bool,
    pub(super) drain: Option<(Arc<tokio::sync::Semaphore>, u32)>,
}
impl TransportHandler {
    pub fn new<F, Fut>(handler: F) -> Self
    where
        F: Fn(Request) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = TransportResult<Reply>> + Send + 'static,
    {
        Self {
            callback: TransportCallback::Async(Arc::new(move |request, _| Box::pin(handler(request)))),
            deferred_body: false,
            shared_body: false,
            request_checkpoints: true,
            cancel_on_shutdown: false,
            async_cleanup: false,
            drain: None,
        }
    }

    pub fn with_host_body<F, Fut>(handler: F) -> Self
    where
        F: Fn(Request, HttpBody) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = TransportResult<Reply>> + Send + 'static,
    {
        Self {
            callback: TransportCallback::Async(Arc::new(move |request, body| {
                Box::pin(handler(request, body.expect("host request body")))
            })),
            deferred_body: true,
            shared_body: false,
            request_checkpoints: true,
            cancel_on_shutdown: false,
            async_cleanup: false,
            drain: None,
        }
    }

    /// Run a non-suspending handler on the reactor without allocating a request future.
    pub fn immediate<F>(handler: F) -> Self
    where
        F: Fn(Request) -> TransportResult<Reply> + Send + Sync + 'static,
    {
        Self {
            callback: TransportCallback::Immediate(Arc::new(handler)),
            deferred_body: false,
            shared_body: true,
            request_checkpoints: false,
            cancel_on_shutdown: false,
            async_cleanup: false,
            drain: None,
        }
    }

    /// Run a non-suspending handler with a borrow of the reactor's request.
    pub fn immediate_ref<F>(handler: F) -> Self
    where
        F: Fn(RequestRef<'_>) -> TransportResult<Reply> + Send + Sync + 'static,
    {
        Self {
            callback: TransportCallback::ImmediateRef(Arc::new(handler)),
            deferred_body: false,
            shared_body: true,
            request_checkpoints: false,
            cancel_on_shutdown: false,
            async_cleanup: false,
            drain: None,
        }
    }

    /// Keep collected HTTP bytes available for handlers that bind through a request view.
    pub fn with_shared_request_body(mut self) -> Self {
        self.shared_body = true;
        self
    }

    /// Signal suspended work at shutdown before draining its request.
    pub fn with_shutdown_cancellation(mut self) -> Self {
        self.cancel_on_shutdown = true;
        self
    }

    /// Retain request work that must finish asynchronous cancellation after
    /// Hyper drops its service future. The same host reactor joins it on drain.
    pub fn with_async_request_cleanup(mut self) -> Self {
        const LIMIT: u32 = 256;
        self.async_cleanup = true;
        self.cancel_on_shutdown = true;
        self.drain = Some((Arc::new(tokio::sync::Semaphore::new(LIMIT as usize)), LIMIT));
        self
    }

    pub(super) fn call_immediate_ref(&self, request: RequestRef<'_>) -> Option<TransportResult<Reply>> {
        match &self.callback {
            TransportCallback::ImmediateRef(handler) => Some(handler(request)),
            _ => None,
        }
    }

    pub(super) async fn call(&self, request: Request, body: Option<HttpBody>) -> TransportResult<Reply> {
        match &self.callback {
            TransportCallback::Async(handler) => handler(request, body).await,
            TransportCallback::Immediate(handler) => handler(request),
            TransportCallback::ImmediateRef(handler) => handler(request.borrowed()),
        }
    }
}

/// A single-use HTTP receive capability for a generated coroutine.
pub struct HttpBody {
    pub(super) body: Incoming,
    pub(super) maximum: usize,
}

impl HttpBody {
    pub async fn read(self) -> TransportResult<Bytes> {
        self.read_with_log(None).await.map(|body| Bytes::from_slice(&body))
    }

    pub(super) async fn read_with_log(self, log: Option<&mut RequestLog>) -> TransportResult<WireBytes> {
        if self.body.is_end_stream() {
            return Ok(WireBytes::new());
        }
        match tokio::time::timeout(Duration::from_secs(30), Limited::new(self.body, self.maximum).collect()).await {
            Ok(Ok(body)) => Ok(body.to_bytes()),
            Ok(Err(error)) if error.is::<LengthLimitError>() =>
                Err(TransportError::HttpBody { status: 413, message: "Body exceeds limit" }),
            Ok(Err(error)) => {
                if let Some(log) = log {
                    let mut cause: Option<&dyn std::error::Error> = Some(error.as_ref());
                    while let Some(error) = cause {
                        if error.downcast_ref::<hyper::Error>().is_some_and(|error| {
                            error.is_closed() || error.is_incomplete_message()
                        }) || error.downcast_ref::<std::io::Error>().is_some_and(|error| {
                            matches!(error.kind(), std::io::ErrorKind::ConnectionReset
                                | std::io::ErrorKind::ConnectionAborted | std::io::ErrorKind::UnexpectedEof
                                | std::io::ErrorKind::BrokenPipe)
                        }) {
                            log.interrupted_ingress = true;
                            break;
                        }
                        cause = error.source();
                    }
                }
                Err(TransportError::HttpBody { status: 400, message: "Invalid HTTP body" })
            }
            Err(_) => Err(TransportError::HttpBody { status: 408, message: "HTTP body timed out" }),
        }
    }
}

/// Host operations allowed by the bounded VerifiedMir HTTP exporter.
pub trait NativeHttpHost {
    fn bytes(&mut self, value: &[u8]) -> TransportResult<Bytes>;
    fn read(&mut self) -> impl Future<Output = TransportResult<Bytes>> + Send;
    fn write(&mut self, bytes: Bytes) -> impl Future<Output = TransportResult<Bytes>> + Send;
}
pub enum Reply {
    Buffered(Response),
    OwnedBuffered(OwnedBufferedResponse),
    Streaming(StreamingResponse),
}
pub struct OwnedBufferedResponse {
    pub(super) status: StatusCode,
    pub(super) headers: hyper::HeaderMap,
    pub(super) body: WireBytes,
    pub(super) handoff: Option<BufferedHandoff>,
}

impl OwnedBufferedResponse {
    pub(super) fn into_wire(self, disconnected: impl FnOnce() -> bool) -> TransportResult<WireResponse<WireBody>> {
        if self.handoff.is_some() && disconnected() {
            return Err(TransportError::Closed);
        }
        let mut wire = WireResponse::new(WireBody::full(self.body));
        *wire.status_mut() = self.status;
        *wire.headers_mut() = self.headers;
        if let Some(handoff) = self.handoff {
            handoff.accept();
        }
        Ok(wire)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BodyHandoff {
    Accepted,
    Abandoned,
}

pub(super) struct BufferedHandoff(pub Option<Box<dyn FnOnce(BodyHandoff) + Send>>);

impl BufferedHandoff {
    pub(super) fn accept(mut self) {
        if let Some(callback) = self.0.take() {
            callback(BodyHandoff::Accepted);
        }
    }
}

impl Drop for BufferedHandoff {
    fn drop(&mut self) {
        if let Some(callback) = self.0.take() {
            callback(BodyHandoff::Abandoned);
        }
    }
}

impl Reply {
    /// Update a buffered reply before body handoff, preserving its owner.
    pub fn set_buffered_header(&mut self, name: &str, value: &[u8], append: bool) -> TransportResult<()> {
        let Self::OwnedBuffered(response) = self else {
            return Err(TransportError::Protocol("middleware requires an owned buffered response".into()));
        };
        let name = hyper::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|error| TransportError::Protocol(error.to_string()))?;
        if matches!(name.as_str(), "content-length" | "transfer-encoding" | "connection" | "upgrade" | "trailer") {
            return Err(TransportError::Protocol("HTTP transport owns response framing".into()));
        }
        let value = hyper::header::HeaderValue::from_bytes(value)
            .map_err(|error| TransportError::Protocol(error.to_string()))?;
        if append { response.headers.append(name, value); } else { response.headers.insert(name, value); }
        Ok(())
    }

    pub fn add_buffered_vary(&mut self, field: &[u8]) -> TransportResult<()> {
        let Self::OwnedBuffered(response) = self else {
            return Err(TransportError::Protocol("middleware requires an owned buffered response".into()));
        };
        let mut value = Vec::new();
        for previous in response.headers.get_all(hyper::header::VARY) {
            value.extend_from_slice(previous.as_bytes());
            value.extend_from_slice(b", ");
        }
        value.extend_from_slice(field);
        self.set_buffered_header("vary", &value, false)
    }

    /// Observe the final buffered body entering the HTTP transport. This
    /// acknowledges ownership transfer, independently of socket delivery.
    pub fn on_body_handoff(self, callback: impl FnOnce(BodyHandoff) + Send + 'static) -> TransportResult<Self> {
        let handoff = BufferedHandoff(Some(Box::new(callback)));
        match self {
            Self::OwnedBuffered(mut response) if response.handoff.is_none() => {
                response.handoff = Some(handoff);
                Ok(Self::OwnedBuffered(response))
            }
            _ => Err(TransportError::Protocol("body handoff requires an owned buffered response".into())),
        }
    }
}
pub struct StreamingResponse {
    status: u16,
    headers: Vec<(String, Bytes)>,
    receiver: mpsc::UnboundedReceiver<StreamFrame>,
    expected: Option<u64>,
}
#[derive(Clone)]
pub struct StreamSender(Arc<Mutex<StreamState>>);
struct StreamState {
    sender: mpsc::UnboundedSender<StreamFrame>,
    total: u64,
    expected: Option<u64>,
    maximum: u64,
    ended: bool,
}
enum Ack {
    Async(oneshot::Sender<TransportResult<()>>),
    Sync(std::sync::mpsc::Sender<TransportResult<()>>),
}
impl Ack {
    fn accepted(self) {
        match self {
            Self::Async(s) => {
                let _ = s.send(Ok(()));
            }
            Self::Sync(s) => {
                let _ = s.send(Ok(()));
            }
        }
    }
}
enum StreamFrame {
    Data {
        body: WireBytes,
        last: bool,
        ack: Ack,
    },
    Abort(String),
}

pub fn streaming_response(
    status: i64,
    headers: Vec<(String, Bytes)>,
    maximum: usize,
) -> TransportResult<(StreamSender, Reply)> {
    if !(200..=599).contains(&status) {
        return Err(TransportError::Protocol(
            "final HTTP status must be between 200 and 599".into(),
        ));
    }
    let mut expected = None;
    for (name, value) in &headers {
        let name = HeaderName::try_from(name.as_str())
            .map_err(|e| TransportError::Protocol(e.to_string()))?;
        HeaderValue::from_bytes(value.as_slice())
            .map_err(|e| TransportError::Protocol(e.to_string()))?;
        if name == hyper::header::TRANSFER_ENCODING {
            return Err(TransportError::Protocol(
                "HTTP transport owns transfer-encoding".into(),
            ));
        }
        if name == hyper::header::CONTENT_LENGTH {
            if expected.is_some() {
                return Err(TransportError::Protocol("duplicate content-length".into()));
            }
            let raw = std::str::from_utf8(value.as_slice())
                .map_err(|_| TransportError::Protocol("invalid content-length".into()))?;
            if raw.is_empty() || !raw.bytes().all(|v| v.is_ascii_digit()) {
                return Err(TransportError::Protocol("invalid content-length".into()));
            }
            expected = Some(
                raw.parse::<u64>()
                    .map_err(|_| TransportError::Protocol("invalid content-length".into()))?,
            );
        }
    }
    if expected.is_some_and(|n| n > maximum as u64) {
        return Err(TransportError::Protocol(
            "response exceeds configured byte limit".into(),
        ));
    }
    let (sender, receiver) = mpsc::unbounded_channel();
    let state = StreamState {
        sender,
        total: 0,
        expected,
        maximum: maximum as u64,
        ended: false,
    };
    Ok((
        StreamSender(Arc::new(Mutex::new(state))),
        Reply::Streaming(StreamingResponse {
            status: status as u16,
            headers,
            receiver,
            expected,
        }),
    ))
}
impl StreamSender {
    fn enqueue(&self, length: usize, body: impl FnOnce() -> WireBytes, last: bool, ack: Ack)
        -> TransportResult<()>
    {
        let mut state = self
            .0
            .lock()
            .map_err(|_| TransportError::Protocol("HTTP stream lock poisoned".into()))?;
        if state.ended {
            return Err(TransportError::Protocol(
                "HTTP response body is already complete".into(),
            ));
        }
        let total = state
            .total
            .checked_add(length as u64)
            .ok_or_else(|| TransportError::Protocol("response size overflow".into()))?;
        if total > state.maximum || state.expected.is_some_and(|n| total > n) {
            return Err(TransportError::Protocol(
                "HTTP response exceeds declared or configured byte limit".into(),
            ));
        }
        if last && state.expected.is_some_and(|n| n != total) {
            return Err(TransportError::Protocol(
                "HTTP response body does not match content-length".into(),
            ));
        }
        state
            .sender
            .send(StreamFrame::Data { body: body(), last, ack })
            .map_err(|_| TransportError::Closed)?;
        state.total = total;
        state.ended = last;
        Ok(())
    }
    /// Commit a frame to the response stream before waiting for its transport acknowledgement.
    pub fn begin_send(
        &self,
        body: Bytes,
        last: bool,
    ) -> TransportResult<impl Future<Output = TransportResult<()>> + use<>> {
        let rx = self.begin_send_wire(body.as_slice().len(), || WireBytes::copy_from_slice(body.as_slice()), last)?;
        Ok(async move { rx.await.map_err(|_| TransportError::Closed)? })
    }
    /// Give the queued HTTP frame ownership of the buffer independently of the waiter.
    pub fn begin_send_owned(
        &self,
        body: Vec<u8>,
        last: bool,
    ) -> TransportResult<impl Future<Output = TransportResult<()>> + use<>> {
        let rx = self.begin_send_wire(body.len(), || WireBytes::from(body), last)?;
        Ok(async move { rx.await.map_err(|_| TransportError::Closed)? })
    }

    pub(super) fn begin_send_transport_bytes(
        &self, body: WireBytes, last: bool,
    ) -> TransportResult<impl Future<Output = TransportResult<()>> + use<>> {
        let rx = self.begin_send_wire(body.len(), || body, last)?;
        Ok(async move { rx.await.map_err(|_| TransportError::Closed)? })
    }

    /// Give an immutable native owner to the wire frame without copying its payload.
    pub fn begin_send_shared(
        &self,
        body: Bytes,
        last: bool,
    ) -> TransportResult<impl Future<Output = TransportResult<()>> + use<>> {
        let rx = self.begin_send_wire(body.as_slice().len(), || WireBytes::from_owner(ResponseBodyOwner(body)), last)?;
        Ok(async move { rx.await.map_err(|_| TransportError::Closed)? })
    }
    fn begin_send_wire(
        &self,
        length: usize,
        body: impl FnOnce() -> WireBytes,
        last: bool,
    ) -> TransportResult<oneshot::Receiver<TransportResult<()>>> {
        let (tx, rx) = oneshot::channel();
        self.enqueue(length, body, last, Ack::Async(tx))?;
        Ok(rx)
    }
    pub async fn send(&self, body: Bytes, last: bool) -> TransportResult<()> {
        self.begin_send(body, last)?.await
    }
    /// WSGI's synchronous write waits for the independent transport reactor.
    /// No heap or Python callback is moved to that reactor.
    pub fn write_blocking(&self, body: Bytes) -> TransportResult<()> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.enqueue(body.as_slice().len(), || WireBytes::copy_from_slice(body.as_slice()), false, Ack::Sync(tx))?;
        rx.recv_timeout(Duration::from_secs(30))
            .map_err(|e| match e {
                std::sync::mpsc::RecvTimeoutError::Timeout => TransportError::Timeout,
                _ => TransportError::Closed,
            })?
    }
    pub fn abort(&self, message: impl Into<String>) {
        if let Ok(mut state) = self.0.lock() {
            let _ = state.sender.send(StreamFrame::Abort(message.into()));
            state.ended = true;
        }
    }
}

#[cfg(test)]
mod owned_send_tests {
    use super::*;

    #[test]
    fn buffered_body_handoff_separates_cleanup_from_delivery() {
        for disconnected in [false, true] {
            let (send, events) = std::sync::mpsc::channel();
            let reply = buffered_transport_response(200, vec![1, 2, 3], &[]).unwrap()
                .on_body_handoff(move |outcome| send.send(outcome).unwrap()).unwrap();
            let Reply::OwnedBuffered(response) = reply else { unreachable!() };
            assert!(events.try_recv().is_err());
            let wire = response.into_wire(|| disconnected);
            if disconnected {
                assert!(matches!(wire, Err(TransportError::Closed)));
                assert_eq!(events.try_recv().unwrap(), BodyHandoff::Abandoned);
            } else {
                assert_eq!(events.try_recv().unwrap(), BodyHandoff::Accepted);
                let mut body = wire.unwrap().into_body();
                let mut cx = Context::from_waker(std::task::Waker::noop());
                let Poll::Ready(Some(Ok(frame))) = Pin::new(&mut body).poll_frame(&mut cx) else {
                    panic!("expected independently owned buffered body");
                };
                assert_eq!(frame.into_data().unwrap().as_ref(), &[1, 2, 3]);
                drop(body);
            }
            assert!(events.try_recv().is_err());
        }
    }

    #[test]
    fn committed_body_outlives_its_cancelled_acknowledgement() {
        let (sender, reply) = streaming_response(200, vec![], 5).unwrap();
        let Reply::Streaming(mut response) = reply else { unreachable!() };
        let body = vec![1, 2, 3];
        let allocation = body.as_ptr();
        let waiter = sender.begin_send_owned(body, false).unwrap();
        drop(waiter);

        let StreamFrame::Data { body, last, ack } = response.receiver.try_recv().unwrap() else {
            panic!("expected the committed frame");
        };
        assert_eq!(body.as_ptr(), allocation);
        assert_eq!(body.as_ref(), &[1, 2, 3]);
        assert!(!last);
        ack.accepted();
        drop(response);
        assert!(matches!(sender.begin_send_owned(vec![4], true), Err(TransportError::Closed)));
    }
}

struct Signal {
    closed: AtomicBool,
    changed: Notify,
}
#[derive(Clone)]
pub(super) struct ConnectionLife(Arc<Signal>);
impl ConnectionLife {
    pub(super) fn new() -> Self {
        Self(Arc::new(Signal {
            closed: AtomicBool::new(false),
            changed: Notify::new(),
        }))
    }
    pub(super) fn guard(&self) -> ConnectionGuard {
        ConnectionGuard(self.clone())
    }

    pub(super) fn close(&self) {
        self.0.closed.store(true, Ordering::Release);
        self.0.changed.notify_waiters();
    }
}
pub(super) struct ConnectionGuard(ConnectionLife);
impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.0.close();
    }
}
#[derive(Clone)]
pub struct RequestLife {
    request: Option<Arc<Signal>>,
    connection: ConnectionLife,
}
impl RequestLife {
    pub(super) fn new(connection: ConnectionLife) -> Self {
        Self {
            request: Some(Arc::new(Signal {
                closed: AtomicBool::new(false),
                changed: Notify::new(),
            })),
            connection,
        }
    }
    pub(super) fn for_connection(connection: ConnectionLife) -> Self {
        Self { request: None, connection }
    }
    pub fn is_disconnected(&self) -> bool {
        self.request.as_ref().is_some_and(|request| request.closed.load(Ordering::Acquire))
            || self.connection.0.closed.load(Ordering::Acquire)
    }
    pub async fn disconnected(&self) {
        let Some(request_signal) = &self.request else {
            let connection = self.connection.0.changed.notified();
            tokio::pin!(connection);
            connection.as_mut().enable();
            if !self.is_disconnected() {
                connection.await;
            }
            return;
        };
        loop {
            let request = request_signal.changed.notified();
            let connection = self.connection.0.changed.notified();
            tokio::pin!(request);
            tokio::pin!(connection);
            request.as_mut().enable();
            connection.as_mut().enable();
            if self.is_disconnected() {
                return;
            }
            tokio::select! {_=&mut request=>{},_=&mut connection=>{}}
        }
    }
    fn complete(&self) {
        if let Some(request) = &self.request {
            request.closed.store(true, Ordering::Release);
            request.changed.notify_waiters();
        }
    }
}
pub(super) struct RequestLog {
    id: usize,
    pub(super) status: Option<u16>,
    outcome: &'static str,
    interrupted_ingress: bool,
}

impl RequestLog {
    pub(super) fn new(id: usize) -> Self {
        Self { id, status: None, outcome: "cancelled", interrupted_ingress: false }
    }

    fn accepted(&mut self) {
        self.outcome = if self.interrupted_ingress {
            "cancelled"
        } else if self.status.is_some_and(|status| status >= 400) {
            "http_error"
        } else {
            "completed"
        };
    }
}

impl Drop for RequestLog {
    fn drop(&mut self) {
        use std::io::Write;
        let mut stderr = std::io::stderr().lock();
        if let Some(status) = self.status {
            let _ = writeln!(stderr, "pyrustc_http request={} outcome={} status={status}", self.id, self.outcome);
        } else {
            let _ = writeln!(stderr, "pyrustc_http request={} outcome={} status=none", self.id, self.outcome);
        }
    }
}

pub(super) struct Completion {
    pub(super) life: RequestLife,
    pub(super) finished: Arc<AtomicUsize>,
    pub(super) limit: Arc<Notify>,
    pub(super) maximum: usize,
    pub(super) request_log: Option<RequestLog>,
}
impl Drop for Completion {
    fn drop(&mut self) {
        self.life.complete();
        if self.maximum != 0 {
            let n = self.finished.fetch_add(1, Ordering::AcqRel) + 1;
            if n >= self.maximum {
                self.limit.notify_one();
            }
        }
    }
}

async fn drain_response(mut receiver: mpsc::UnboundedReceiver<StreamFrame>, mut completion: Option<Completion>) {
    let accepted = loop {
        match receiver.recv().await {
            Some(StreamFrame::Data { ack, last, .. }) => {
                ack.accepted();
                if last {
                    break true;
                }
            }
            Some(StreamFrame::Abort(_)) | None => break false,
        }
    };
    if let Some(state) = completion.as_mut() {
        if let Some(log) = state.request_log.as_mut() {
            if accepted {
                log.accepted();
            } else if !state.life.is_disconnected() {
                log.outcome = "transport_error";
            }
        }
    }
}
enum Payload {
    Full(Option<WireBytes>),
    Stream {
        receiver: mpsc::UnboundedReceiver<StreamFrame>,
        remaining: Option<u64>,
        ended: bool,
    },
    Discard(Option<mpsc::UnboundedReceiver<StreamFrame>>),
}
pub(super) struct WireBody {
    payload: Payload,
    completion: Option<Completion>,
}
impl WireBody {
    pub(super) fn full(body: WireBytes) -> Self {
        Self {
            payload: Payload::Full(Some(body)),
            completion: None,
        }
    }
    pub(super) fn attach(&mut self, mut completion: Completion) {
        if let Payload::Discard(receiver) = &mut self.payload {
            if let Some(receiver) = receiver.take() {
                tokio::task::spawn_local(drain_response(receiver, Some(completion)));
                return;
            }
        }
        if let Some(log) = completion.request_log.as_mut() {
            if self.is_end_stream() {
                log.accepted();
            }
        }
        self.completion = Some(completion);
    }
}
impl Body for WireBody {
    type Data = WireBytes;
    type Error = std::io::Error;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<WireBytes>, Self::Error>>> {
        let polled = match &mut self.payload {
            Payload::Full(body) => Poll::Ready(
                body.take()
                    .filter(|b| !b.is_empty())
                    .map(|b| Ok(Frame::data(b))),
            ),
            Payload::Discard(_) => Poll::Ready(None),
            Payload::Stream {
                receiver,
                remaining,
                ended,
            } => {
                if *ended {
                    return Poll::Ready(None);
                }
                loop {
                    match Pin::new(&mut *receiver).poll_recv(cx) {
                        Poll::Pending => return Poll::Pending,
                        Poll::Ready(None) => {
                            *ended = true;
                            break Poll::Ready(Some(Err(std::io::Error::new(
                                std::io::ErrorKind::UnexpectedEof,
                                "application ended before final response body",
                            ))));
                        }
                        Poll::Ready(Some(StreamFrame::Abort(message))) => {
                            *ended = true;
                            break Poll::Ready(Some(Err(std::io::Error::other(message))));
                        }
                        Poll::Ready(Some(StreamFrame::Data { body, last, ack })) => {
                            if let Some(left) = remaining {
                                *left = left.saturating_sub(body.len() as u64);
                            }
                            *ended = last;
                            ack.accepted();
                            if !body.is_empty() {
                                break Poll::Ready(Some(Ok(Frame::data(body))));
                            }
                            if last {
                                break Poll::Ready(None);
                            }
                        }
                    }
                }
            }
        };
        // Hyper may stop polling at the exact declared length. The native app
        // still owns its final empty body/iterable close; acknowledge it on the
        // reactor without extending HTTP bytes or completing admission early.
        if let Payload::Stream {
            receiver,
            remaining: Some(0),
            ended,
        } = &mut self.payload
        {
            if !*ended {
                *ended = true;
                let receiver = std::mem::replace(receiver, mpsc::unbounded_channel().1);
                let completion = self.completion.take();
                tokio::task::spawn_local(drain_response(receiver, completion));
            }
        }
        let ended = self.completion.as_ref().is_some_and(|state| state.request_log.is_some())
            && self.is_end_stream();
        if let Some(completion) = self.completion.as_mut() {
            if let Some(log) = completion.request_log.as_mut() {
                match &polled {
                    Poll::Ready(Some(Err(_))) if !completion.life.is_disconnected() => log.outcome = "transport_error",
                    Poll::Ready(Some(Err(_))) => {}
                    _ if ended => log.accepted(),
                    _ => {}
                }
            }
        }
        polled
    }
    fn is_end_stream(&self) -> bool {
        match &self.payload {
            Payload::Full(body) => body.as_ref().is_none_or(|b| b.is_empty()),
            Payload::Discard(_) => true,
            Payload::Stream { ended, .. } => *ended,
        }
    }
    fn size_hint(&self) -> SizeHint {
        let mut size = SizeHint::new();
        match &self.payload {
            Payload::Full(body) => size.set_exact(body.as_ref().map_or(0, |b| b.len() as u64)),
            Payload::Discard(_) => size.set_exact(0),
            Payload::Stream {
                remaining: Some(n), ..
            } => size.set_exact(*n),
            _ => {}
        }
        size
    }
}
pub(super) fn wire_stream(
    response: StreamingResponse,
    head: bool,
) -> PyResult<WireResponse<WireBody>> {
    let discard = head || matches!(response.status, 204 | 304) || response.expected == Some(0);
    let payload = if discard {
        Payload::Discard(Some(response.receiver))
    } else {
        Payload::Stream {
            receiver: response.receiver,
            remaining: response.expected,
            ended: false,
        }
    };
    let mut wire = WireResponse::new(WireBody {
        payload,
        completion: None,
    });
    *wire.status_mut() = StatusCode::from_u16(response.status).map_err(value_error)?;
    for (name, value) in response.headers {
        wire.headers_mut().append(
            HeaderName::try_from(name.as_str()).map_err(value_error)?,
            HeaderValue::from_bytes(value.as_slice()).map_err(value_error)?,
        );
    }
    Ok(wire)
}
