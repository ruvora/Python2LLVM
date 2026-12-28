//! Standalone, explicitly scoped proof profile for the original reference app.
use pyrustc_runtime::Bytes;
use pyrustc_web_runtime as web;
use std::sync::{Arc, Mutex, MutexGuard};
use web::{NativeCallFrame, NativeHttpHost, NativeRequestPlan, Reply, TransportError, TransportResult};

#[path = "../src/reference_leaf.rs"]
mod reference_leaf;

include!(concat!(env!("OUT_DIR"), "/reference_init.rs"));
mod frames {
    include!(concat!(env!("OUT_DIR"), "/reference_http.rs"));
}

struct Application {
    state: Mutex<AppState>,
    order: reference_leaf::ReferencePlan,
    stream_audit: Mutex<StreamAudit>,
    #[cfg(feature = "reference-native-fault-injection")]
    fail_stream_allocation: std::sync::atomic::AtomicBool,
}

#[derive(Default)]
struct StreamAudit {
    opened: usize,
    parent_dropped: usize,
    child_dropped: usize,
    child_exhausted: usize,
}

impl Application {
    fn state(&self) -> MutexGuard<'_, AppState> {
        self.state.lock().expect("application state")
    }

    async fn call(self: Arc<Self>, request: web::Request, body: web::HttpBody) -> TransportResult<Reply> {
        let received = if web::request_method_ref(&request) == reference_leaf::METHOD
            && web::request_raw_path(&request).starts_with(reference_leaf::PATH_PREFIX.as_bytes())
        {
            frames::generated_http_order(&mut ReadHost(Some(body))).await
        } else {
            body.read().await
        };
        let request = match received {
            Ok(body) => web::with_host_body(request, body)?,
            Err(TransportError::HttpBody { status, message }) => return web::response_new(
                i64::from(status), Bytes::from_slice(message.as_bytes())
            ).map(Reply::Buffered).map_err(protocol),
            Err(error) => return Err(error),
        };
        let method = web::request_method_ref(&request);
        let path = web::request_raw_path(&request);
        if method == HEALTH_METHOD && path == HEALTH_PATH.as_bytes() {
            return buffered(200, HEALTH_BODY);
        }
        if method == STREAM_METHOD && path == STREAM_PATH.as_bytes() {
            return stream_response(self, web::request_life(&request));
        }
        match reference_leaf::bind_request(&request) {
            Ok(args) => self.order.execute(NativeCallFrame {
                region: &web::RequestRegion::default(),
                args,
            }).map(Reply::Buffered),
            Err(reason) => rejected(&request, reason),
        }
    }
}

fn protocol(error: pyrustc_runtime::PyError) -> TransportError {
    TransportError::Protocol(error.to_string())
}

fn buffered(status: i64, body: &str) -> TransportResult<Reply> {
    let response = web::response_new(status, Bytes::from_slice(body.as_bytes())).map_err(protocol)?;
    let response = web::response_with_header(response, "content-type".into(),
        Bytes::from_slice(b"application/json")).map_err(protocol)?;
    web::response_with_header(response, reference_leaf::MIDDLEWARE_HEADER.into(),
        Bytes::from_slice(reference_leaf::MIDDLEWARE_VALUE.as_bytes()))
        .map(Reply::Buffered).map_err(protocol)
}

fn rejected(request: &web::Request, reason: reference_leaf::Fallback) -> TransportResult<Reply> {
    use web::fastapi_routes::{Routes, Selection};
    let routes = Routes::new(HTTP_REGISTRATIONS, true).expect("verified route table");
    match routes.select(request) {
        Selection::NotFound => buffered(404, r#"{"detail":"Not Found"}"#),
        Selection::MethodNotAllowed { index } => {
            let allowed = routes.route(index).methods.join(", ");
            let Reply::Buffered(response) = buffered(405, r#"{"detail":"Method Not Allowed"}"#)? else {
                unreachable!("buffered error")
            };
            web::response_with_header(response, "allow".into(), Bytes::from_slice(allowed.as_bytes()))
                .map(Reply::Buffered).map_err(protocol)
        }
        Selection::Route { index, .. } => {
            if routes.route(index).path == ORDER_ROUTE {
                if let Some(response) = standard_order_error(request, &reason) {
                    return response;
                }
            }
            outside_profile(reason)
        }
        Selection::Redirect => outside_profile(reason),
    }
}

fn outside_profile(reason: reference_leaf::Fallback) -> TransportResult<Reply> {
    buffered(501, &format!(
        r#"{{"detail":"Outside the verified Native profile","reason":"{}"}}"#, reason.label()
    ))
}

fn standard_order_error(request: &web::Request, reason: &reference_leaf::Fallback) -> Option<TransportResult<Reply>> {
    if !matches!(reason, reference_leaf::Fallback::JsonSyntax) {
        return None;
    }
    let body = web::request_body_ref(request);
    let path = web::request_raw_path(request).strip_prefix(reference_leaf::PATH_PREFIX.as_bytes())?;
    if body.is_empty() && !path.is_empty() && path.iter().all(u8::is_ascii_digit) {
        return Some(buffered(422, r#"{"detail":[{"type":"missing","loc":["body"],"msg":"Field required","input":null}]}"#));
    }
    let mut content_types = web::request_header_values_ref(request, "content-type");
    if !content_types.next().is_some_and(|value| value.eq_ignore_ascii_case(b"application/json"))
        || content_types.next().is_some()
    {
        return None;
    }
    let error = serde_json::from_slice::<serde_json::Value>(body).err()?;
    if !error.to_string().starts_with("trailing comma") {
        return None;
    }
    let offset = reference_leaf::syntax_error_offset(body)?;
    let cause = match body.get(offset)? {
        b'}' => "Illegal trailing comma before end of object",
        b']' => "Illegal trailing comma before end of array",
        _ => return None,
    };
    let comma = body.get(..offset)?.iter().rposition(|byte| !matches!(byte, b' ' | b'\r' | b'\n' | b'\t'))?;
    if body[comma] != b',' {
        return None;
    }
    let position = std::str::from_utf8(body.get(..comma)?).ok()?.chars().count();
    Some(buffered(422, &format!(
        r#"{{"detail":[{{"type":"json_invalid","loc":["body",{position}],"msg":"JSON decode error","input":{{}},"ctx":{{"error":"{cause}"}}}}]}}"#
    )))
}

struct ReadHost(Option<web::HttpBody>);

impl NativeHttpHost for ReadHost {
    fn bytes(&mut self, value: &[u8]) -> TransportResult<Bytes> { owned_bytes(value) }

    async fn read(&mut self) -> TransportResult<Bytes> {
        self.0.take().ok_or_else(|| TransportError::Protocol("HTTP body already read".into()))?.read().await
    }

    async fn write(&mut self, _: Bytes) -> TransportResult<Bytes> {
        Err(TransportError::Protocol("write outside HTTP response host".into()))
    }
}

fn owned_bytes(value: &[u8]) -> TransportResult<Bytes> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(value.len())
        .map_err(|_| TransportError::Protocol("HTTP frame bytes allocation failed".into()))?;
    bytes.extend_from_slice(value);
    Ok(Bytes::from_vec(bytes))
}

#[cfg(feature = "reference-native-fault-injection")]
mod allocation_fault {
    use std::{alloc::{GlobalAlloc, Layout, System}, cell::Cell};

    thread_local! { static FAIL: Cell<bool> = const { Cell::new(false) }; }

    struct FaultAllocator;

    // All non-injected operations preserve the exact System allocation layout.
    unsafe impl GlobalAlloc for FaultAllocator {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            if FAIL.try_with(|flag| flag.replace(false)).unwrap_or(false) {
                return std::ptr::null_mut();
            }
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: FaultAllocator = FaultAllocator;

    pub(super) fn arm() {
        FAIL.with(|flag| flag.set(true));
    }
}

struct WriteHost {
    app: Arc<Application>,
    sender: web::StreamSender,
    entered: bool,
}

impl NativeHttpHost for WriteHost {
    fn bytes(&mut self, value: &[u8]) -> TransportResult<Bytes> {
        #[cfg(feature = "reference-native-fault-injection")]
        if !value.is_empty() && self.app.fail_stream_allocation.swap(false, std::sync::atomic::Ordering::Relaxed) {
            allocation_fault::arm();
        }
        owned_bytes(value)
    }

    async fn read(&mut self) -> TransportResult<Bytes> {
        Err(TransportError::Protocol("read outside HTTP request host".into()))
    }

    async fn write(&mut self, bytes: Bytes) -> TransportResult<Bytes> {
        self.entered = true;
        compiled_stream_enter(&mut self.app.state());
        self.sender.begin_send_shared(bytes, false)?.await?;
        // Resume the original anyio.sleep(0) after the transport accepts the yield.
        tokio::task::yield_now().await;
        Ok(Bytes::default())
    }
}

impl Drop for WriteHost {
    fn drop(&mut self) {
        if self.entered {
            compiled_stream_close(&mut self.app.state());
        }
        self.app.stream_audit.lock().expect("stream audit").child_dropped += 1;
    }
}

struct StreamParent(Arc<Application>);

impl Drop for StreamParent {
    fn drop(&mut self) {
        self.0.stream_audit.lock().expect("stream audit").parent_dropped += 1;
    }
}

fn stream_response(app: Arc<Application>, life: web::RequestLife) -> TransportResult<Reply> {
    let (sender, response) = web::streaming_response(200, vec![
        ("content-type".into(), Bytes::from_slice(STREAM_CONTENT_TYPE.as_bytes())),
        (reference_leaf::MIDDLEWARE_HEADER.into(), Bytes::from_slice(reference_leaf::MIDDLEWARE_VALUE.as_bytes())),
    ], 4096)?;
    app.stream_audit.lock().expect("stream audit").opened += 1;
    let parent = StreamParent(Arc::clone(&app));
    let mut host = WriteHost { app, sender: sender.clone(), entered: false };
    tokio::task::spawn_local(async move {
        let _parent = parent;
        tokio::select! {
            biased;
            _ = life.disconnected() => return,
            result = frames::generated_http_stream(&mut host) => {
                if let Err(error) = result {
                    sender.abort(error.to_string());
                    return;
                }
            },
        }
        host.app.stream_audit.lock().expect("stream audit").child_exhausted += 1;
        // Run the child finally before publishing end-of-body.
        drop(host);
        if let Ok(ack) = sender.begin_send_owned(Vec::new(), true) {
            tokio::select! { _ = life.disconnected() => {}, _ = ack => {} }
        }
    });
    Ok(response)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let Some("native") = args.next().as_deref() else {
        return Err("usage: fastapi_native_profile native PORT [HOST] [MAX_REQUESTS]".into());
    };
    let port = args.next().ok_or("missing port")?.parse()?;
    let host = args.next().unwrap_or_else(|| "127.0.0.1".into());
    let maximum = args.next().map_or(Ok(0), |value| value.parse::<i64>())?;
    if args.next().is_some() || maximum < 0 {
        return Err("invalid Native profile arguments".into());
    }
    if reference_leaf::PROOF != REQUEST_PROOF {
        return Err("Native initialization and request proofs do not match".into());
    }

    let app = Arc::new(Application {
        state: Mutex::new(compiled_factory()),
        order: reference_leaf::ReferencePlan::new(),
        stream_audit: Mutex::new(StreamAudit::default()),
        #[cfg(feature = "reference-native-fault-injection")]
        fail_stream_allocation: std::sync::atomic::AtomicBool::new(
            std::env::var_os("PYRUSTC_FAIL_HTTP_ALLOCATION").is_some()
        ),
    });
    let listener = web::bind_transport(&host, port)?;
    compiled_startup(&mut app.state());
    let handler_app = Arc::clone(&app);
    let handler = web::TransportHandler::with_host_body(move |request, body| Arc::clone(&handler_app).call(request, body));
    let served = web::serve_fastapi_transport(listener, handler, maximum, 64 * 1024);
    let mut state = app.state();
    compiled_shutdown(&mut state);
    if std::env::var_os("PYRUSTC_TRACE_NATIVE_PROFILE").is_some() {
        eprintln!("pyrustc_native_initialization {} {}", INIT_PROOF, compiled_snapshot(&state));
        let audit = app.stream_audit.lock().expect("stream audit");
        eprintln!("pyrustc_native_streams {}", serde_json::json!({
            "opened": audit.opened, "parent_dropped": audit.parent_dropped,
            "child_dropped": audit.child_dropped, "child_exhausted": audit.child_exhausted,
        }));
    }
    served?;
    Ok(())
}
