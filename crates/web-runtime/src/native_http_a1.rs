//! Buffered, non-suspending adapter for the HTTP ABI v1 a1 slice.
use super::*;
use std::{ffi::{c_char, c_void}, mem::size_of, net::{Ipv4Addr, SocketAddrV4}, ptr, slice};

#[path = "native_http_a3.rs"]
mod a3;
#[path = "native_http_stream.rs"]
mod streaming;
#[path = "native_http_integrated.rs"]
mod integrated;

const ABI_VERSION: u32 = 1;
const OK: i32 = 0;
const WAIT: i32 = 1;
const END: i32 = 2;
const INVALID: i32 = -1;
const IO_ERROR: i32 = -2;
const NO_MEMORY: i32 = -3;
const MAX_BODY: usize = 1 << 20;
const BODY_ACCEPTED: u32 = 5;
const TIMER_READY: u32 = 6;
const SECOND_TIMER_READY: u32 = 7;

unsafe extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(pointer: *mut c_void);
}

#[repr(C)]
struct Span {
    data: *const u8,
    length: u64,
}

impl Span {
    fn view(data: &[u8]) -> Self {
        Self { data: data.as_ptr(), length: data.len() as u64 }
    }

    // The ABI caller keeps the span live throughout the callback.
    unsafe fn bytes(&self, limit: usize) -> Option<&[u8]> {
        if self.length == 0 {
            return Some(&[]);
        }
        let length = usize::try_from(self.length).ok()?;
        if self.data.is_null() || length > limit {
            return None;
        }
        Some(unsafe { slice::from_raw_parts(self.data, length) })
    }
}

#[repr(C)]
struct OwnedBytes {
    span: Span,
    allocation: *mut c_void,
}

impl OwnedBytes {
    fn empty() -> Self {
        Self { span: Span { data: ptr::null(), length: 0 }, allocation: ptr::null_mut() }
    }
}

#[repr(C)]
struct Header {
    name: Span,
    value: Span,
}

#[repr(C)]
struct RequestView {
    method: Span,
    path: Span,
    query: Span,
    header_count: u64,
}

#[repr(C)]
struct ResponseHead {
    headers: *const Header,
    header_count: u64,
    status: u16,
}

struct Stream {
    request: Request,
    generation: u64,
    cursor: usize,
    head: Option<Response>,
    bytes: Vec<u8>,
    finished: bool,
    fault: Fault,
    pending: Option<WireBytes>,
    queued_bytes: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    None,
    BeforeHead,
    BeforeTransfer,
    AfterTransfer,
}

#[repr(C)]
struct Host {
    version: u32,
    size: u32,
    request_view: unsafe extern "C" fn(*const Request, *mut RequestView) -> i32,
    request_header: unsafe extern "C" fn(*const Request, u64, *mut Header) -> i32,
    read_body: unsafe extern "C" fn(*mut Stream, u64, u64, *mut OwnedBytes) -> i32,
    publish_head: unsafe extern "C" fn(*mut Stream, *const ResponseHead) -> i32,
    write_body: unsafe extern "C" fn(*mut Stream, u64, *mut OwnedBytes) -> i32,
    finish_body: unsafe extern "C" fn(*mut Stream) -> i32,
    drop_bytes: unsafe extern "C" fn(*mut OwnedBytes),
}

type Start = unsafe extern "C" fn(*const Host, *const Request, *mut Stream, u64, *mut *mut c_void) -> i32;
type DropFrame = unsafe extern "C" fn(*mut c_void);
type Resume = unsafe extern "C" fn(*mut c_void, *const Event) -> i32;
type Cancel = unsafe extern "C" fn(*mut c_void, u64) -> i32;

#[repr(C)]
struct Event {
    generation: u64,
    kind: u32,
    status: i32,
}

#[repr(C)]
struct App {
    version: u32,
    size: u32,
    start: Option<Start>,
    resume: Option<Resume>,
    cancel: Option<Cancel>,
    drop_frame: Option<DropFrame>,
}

unsafe extern "C" fn request_view(request: *const Request, out: *mut RequestView) -> i32 {
    if out.is_null() {
        return INVALID;
    }
    let Some(request) = (unsafe { request.as_ref() }) else {
        unsafe { ptr::write_bytes(out, 0, 1) };
        return INVALID;
    };
    unsafe { out.write(RequestView {
        method: Span::view(request_method_ref(request).as_bytes()),
        path: Span::view(request_raw_path(request)),
        query: Span::view(request_query_string(request)),
        header_count: request.0.headers.len() as u64,
    }) };
    OK
}

unsafe extern "C" fn request_header(request: *const Request, index: u64, out: *mut Header) -> i32 {
    if out.is_null() {
        return INVALID;
    }
    let Some((name, value)) = (unsafe { request.as_ref() })
        .and_then(|request| usize::try_from(index).ok().and_then(|i| request.0.header_list().get(i))) else {
        unsafe { ptr::write_bytes(out, 0, 1) };
        return INVALID;
    };
    unsafe { out.write(Header { name: Span::view(name.as_bytes()), value: Span::view(value.as_slice()) }) };
    OK
}

unsafe extern "C" fn read_body(stream: *mut Stream, generation: u64, limit: u64, out: *mut OwnedBytes) -> i32 {
    if out.is_null() {
        return INVALID;
    }
    unsafe { out.write(OwnedBytes::empty()) };
    let Some(stream) = (unsafe { stream.as_mut() }) else { return INVALID };
    if stream.generation != generation || limit == 0 || stream.head.is_some() {
        return INVALID;
    }
    let body = &request_body_ref(&stream.request)[stream.cursor..];
    if body.is_empty() {
        return END;
    }
    let count = body.len().min(usize::try_from(limit).unwrap_or(usize::MAX));
    let allocation = unsafe { malloc(count) };
    if allocation.is_null() {
        return NO_MEMORY;
    }
    unsafe {
        ptr::copy_nonoverlapping(body.as_ptr(), allocation.cast(), count);
        out.write(OwnedBytes { span: Span { data: allocation.cast(), length: count as u64 }, allocation });
    }
    stream.cursor += count;
    OK
}

unsafe extern "C" fn publish_head(stream: *mut Stream, head: *const ResponseHead) -> i32 {
    unsafe { publish_checked_head(stream, head, false) }
}

unsafe fn publish_checked_head(stream: *mut Stream, head: *const ResponseHead, allow_length: bool) -> i32 {
    let (Some(stream), Some(head)) = (unsafe { (stream.as_mut(), head.as_ref()) }) else { return INVALID };
    if stream.head.is_some() || head.header_count > 64 {
        return INVALID;
    }
    if stream.fault == Fault::BeforeHead {
        return IO_ERROR;
    }
    if !(200..=599).contains(&head.status) {
        return INVALID;
    }
    let headers = match head.header_count {
        0 => &[],
        _ if head.headers.is_null() => return INVALID,
        count => unsafe { slice::from_raw_parts(head.headers, count as usize) },
    };
    let mut fields = Vec::with_capacity(headers.len());
    let mut has_length = false;
    for header in headers {
        let Some(name) = (unsafe { header.name.bytes(256) }).and_then(|name| std::str::from_utf8(name).ok()) else { return INVALID };
        let Some(value) = (unsafe { header.value.bytes(16 * 1024) }) else { return INVALID };
        let Ok(name) = HeaderName::try_from(name) else { return INVALID };
        if HeaderValue::from_bytes(value).is_err() || name == hyper::header::TRANSFER_ENCODING {
            return INVALID;
        }
        if name == hyper::header::CONTENT_LENGTH {
            if !allow_length || has_length || value.is_empty() || !value.iter().all(u8::is_ascii_digit)
                || std::str::from_utf8(value).ok().and_then(|text| text.parse::<usize>().ok())
                    .is_none_or(|length| length > MAX_BODY)
            {
                return INVALID;
            }
            has_length = true;
        }
        fields.push((name.to_string(), Bytes::from_slice(value)));
    }
    stream.head = Some(Response(Arc::new(ResponseData {
        status: head.status, body: Bytes::default(), headers: fields,
    })));
    OK
}

unsafe extern "C" fn write_body(stream: *mut Stream, generation: u64, input: *mut OwnedBytes) -> i32 {
    let (Some(stream), Some(input)) = (unsafe { (stream.as_mut(), input.as_mut()) }) else { return INVALID };
    if stream.generation != generation || stream.head.is_none() || stream.finished {
        return INVALID;
    }
    if stream.fault == Fault::BeforeTransfer {
        return IO_ERROR;
    }
    let Some(bytes) = (unsafe { input.span.bytes(MAX_BODY - stream.bytes.len()) }) else { return INVALID };
    if stream.bytes.try_reserve(bytes.len()).is_err() {
        return NO_MEMORY;
    }
    stream.bytes.extend_from_slice(bytes);
    unsafe { drop_bytes(input) };
    OK
}

unsafe extern "C" fn finish_body(stream: *mut Stream) -> i32 {
    let Some(stream) = (unsafe { stream.as_mut() }) else { return INVALID };
    if stream.head.is_none() || stream.finished {
        return INVALID;
    }
    if stream.fault == Fault::AfterTransfer {
        return IO_ERROR;
    }
    stream.finished = true;
    OK
}

unsafe extern "C" fn drop_bytes(input: *mut OwnedBytes) {
    if let Some(input) = unsafe { input.as_mut() } {
        let old = std::mem::replace(input, OwnedBytes::empty());
        if !old.allocation.is_null() {
            unsafe { free(old.allocation) };
        }
    }
}

static HOST: Host = Host {
    version: ABI_VERSION, size: size_of::<Host>() as u32, request_view, request_header,
    read_body, publish_head, write_body, finish_body, drop_bytes,
};

impl Stream {
    fn new(request: &Request, generation: u64, fault: Fault) -> Self {
        Self { request: request.clone(), generation, cursor: 0, head: None, bytes: Vec::new(), finished: false, fault,
               pending: None, queued_bytes: 0 }
    }
}

fn execute(request: Request, generation: u64, start: Start, drop_frame: DropFrame, fault: Fault) -> TransportResult<Reply> {
    let mut stream = Stream::new(&request, generation, fault);
    let mut frame = ptr::null_mut();
    let status = unsafe { start(&HOST, &request, &mut stream, generation, &mut frame) };
    if !frame.is_null() {
        unsafe { drop_frame(frame) };
    }
    buffered_reply(&mut stream, status)
}

fn buffered_reply(stream: &mut Stream, status: i32) -> TransportResult<Reply> {
    match stream.head.take() {
        Some(mut response) if status == OK && stream.finished => {
            let body = Bytes::from_slice(&stream.bytes);
            if let Some(data) = Arc::get_mut(&mut response.0) {
                data.body = body;
                return Ok(Reply::Buffered(response));
            }
            Ok(Reply::Buffered(Response(Arc::new(ResponseData {
                status: response.0.status, headers: response.0.headers.clone(), body,
            }))))
        }
        Some(response) => {
            // A committed head keeps its original status. Feed the failure
            // through the transport body instead of the fresh-500 path.
            let (sender, reply) = streaming_response(i64::from(response.0.status), response.0.headers.clone(), MAX_BODY)?;
            sender.abort("application failed after response publication");
            Ok(reply)
        }
        None => Ok(Reply::Buffered(response_new(500, Bytes::from_slice(b"Internal Server Error"))
            .map_err(|error| TransportError::Protocol(error.to_string()))?)),
    }
}

unsafe fn checked_app<'a>(app: *const App) -> Option<&'a App> {
    if app.is_null() {
        return None;
    }
    // Read the version header before using any of the function slots.
    let header = app.cast::<u32>();
    if unsafe { header.read() != ABI_VERSION || header.add(1).read() < size_of::<App>() as u32 } {
        return None;
    }
    Some(unsafe { &*app })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pyr_http_serve_a1(app: *const App, port: u16, requests: i64) -> i32 {
    unsafe { pyr_http_serve_a1_ipv4(app, Ipv4Addr::LOCALHOST.into(), port, requests) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pyr_http_legacy_parse_listen(
    argc: i32, argv: *const *const c_char, ip: *mut u32, port: *mut u16,
) -> i32 {
    match unsafe { listen::from_argv(argc, argv) } {
        Ok(address) => {
            unsafe {
                ip.write(u32::from(*address.ip()));
                port.write(address.port());
            }
            0
        }
        Err(error) => {
            eprintln!("service: {error}\n{}", listen::USAGE);
            2
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pyr_http_serve_a1_ipv4(
    app: *const App, ip: u32, port: u16, requests: i64,
) -> i32 {
    let Some(app) = (unsafe { checked_app(app) }) else { return INVALID };
    let (Some(start), Some(drop_frame), Some(_), Some(_)) = (app.start, app.drop_frame, app.resume, app.cancel) else { return INVALID };
    let fault = match std::env::var("PYR_HTTP_A1_FAULT").as_deref() {
        Ok("before-head") => Fault::BeforeHead,
        Ok("before-transfer") => Fault::BeforeTransfer,
        Ok("after-transfer") => Fault::AfterTransfer,
        _ => Fault::None,
    };
    let generations = AtomicUsize::new(1);
    let handler = TransportHandler::new(move |request| {
        let generation = generations.try_update(Ordering::Relaxed, Ordering::Relaxed, |value| value.checked_add(1));
        async move {
            let generation = generation.map_err(|_| TransportError::Protocol("HTTP generation exhausted".into()))?;
            execute(request, generation as u64, start, drop_frame, fault)
        }
    });
    serve_a1_transport(SocketAddrV4::new(ip.into(), port), requests, handler)
}

fn serve_a1_transport(address: SocketAddrV4, requests: i64, handler: TransportHandler) -> i32 {
    let listener = match listen::bind(address) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("{error}");
            return IO_ERROR;
        }
    };
    eprintln!("pyr_http_a1 listening {}", listener.0.address.port());
    match serve_fastapi_transport(listener, handler, requests, MAX_BODY as i64) {
        Ok(_) => OK,
        Err(error) => { eprintln!("{error}"); IO_ERROR }
    }
}

struct SuspendedFrame {
    frame: *mut c_void,
    generation: u64,
    resume: Resume,
    cancel: Cancel,
    drop_frame: DropFrame,
    delivered: bool,
    _request: Box<Request>,
    stream: Box<Stream>,
}

impl Drop for SuspendedFrame {
    fn drop(&mut self) {
        if !self.delivered {
            unsafe { (self.cancel)(self.frame, self.generation) };
        }
        unsafe { (self.drop_frame)(self.frame) };
    }
}

fn execute_scoped(request: Request, generation: u64, start: Start, resume: Resume, cancel: Cancel,
                  drop_frame: DropFrame, hold: Duration) -> TransportResult<Reply> {
    let life = request_life(&request);
    let request = Box::new(request);
    let mut stream = Box::new(Stream::new(&request, generation, Fault::None));
    let mut frame = ptr::null_mut();
    let status = unsafe { start(&HOST, &*request, &mut *stream, generation, &mut frame) };
    if status != WAIT || frame.is_null() {
        if !frame.is_null() {
            unsafe { drop_frame(frame) };
        }
        return buffered_reply(&mut stream, status);
    }

    // Keep both opaque handles and the application frame stable across the await.
    // Only the connection's local executor can resume or destroy this frame.
    let mut owner = SuspendedFrame { frame, generation, resume, cancel, drop_frame,
                                     delivered: false, _request: request, stream };
    if !owner.stream.finished || owner.stream.head.is_none() {
        return buffered_reply(&mut owner.stream, INVALID);
    }
    let head = owner.stream.head.take().expect("checked head");
    let (sender, reply) = streaming_response(i64::from(head.0.status), head.0.headers.clone(), MAX_BODY)?;
    tokio::task::spawn_local(async move {
        if !hold.is_zero() {
            tokio::select! {
                _ = life.disconnected() => return,
                _ = tokio::time::sleep(hold) => {}
            }
        }
        let body = std::mem::take(&mut owner.stream.bytes);
        let Ok(ack) = sender.begin_send_owned(body, true) else { return };
        tokio::select! {
            biased;
            result = ack => {
                if result.is_ok() {
                    owner.delivered = true;
                    let event = Event { generation, kind: BODY_ACCEPTED, status: OK };
                    let status = unsafe { (owner.resume)(owner.frame, &event) };
                    if status != OK {
                        eprintln!("HTTP guest cleanup after final body: {status}");
                    }
                }
            }
            _ = life.disconnected() => {}
        }
    });
    Ok(reply)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pyr_http_serve_a2(app: *const App, port: u16, requests: i64) -> i32 {
    let Some(app) = (unsafe { checked_app(app) }) else { return INVALID };
    let (Some(start), Some(resume), Some(cancel), Some(drop_frame)) =
        (app.start, app.resume, app.cancel, app.drop_frame) else { return INVALID };
    let hold = std::env::var("PYR_HTTP_A2_HOLD_BODY_MS").ok().and_then(|value| value.parse::<u64>().ok())
        .map_or(Duration::ZERO, |milliseconds| Duration::from_millis(milliseconds.min(5_000)));
    let generations = AtomicUsize::new(1);
    let handler = TransportHandler::new(move |request| {
        let generation = generations.try_update(Ordering::Relaxed, Ordering::Relaxed, |value| value.checked_add(1));
        async move {
            let generation = generation.map_err(|_| TransportError::Protocol("HTTP generation exhausted".into()))?;
            execute_scoped(request, generation as u64, start, resume, cancel, drop_frame, hold)
        }
    });
    serve_a1_transport(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port), requests, handler)
}

enum TimerDispatch {
    Ready(TransportResult<Reply>),
    Waiting(tokio::sync::oneshot::Receiver<TransportResult<Reply>>),
}

fn execute_timer(request: Request, generation: u64, callbacks: (Start, Resume, Cancel, DropFrame),
                 schedule: [(Duration, u32); 2], fail: Option<u32>) -> TimerDispatch {
    let (start, resume, cancel, drop_frame) = callbacks;
    let life = request_life(&request);
    let request = Box::new(request);
    let mut stream = Box::new(Stream::new(&request, generation, Fault::None));
    let mut frame = ptr::null_mut();
    let status = unsafe { start(&HOST, &*request, &mut *stream, generation, &mut frame) };
    if status != WAIT || frame.is_null() {
        if !frame.is_null() {
            unsafe { drop_frame(frame) };
        }
        return TimerDispatch::Ready(buffered_reply(&mut stream, status));
    }
    let owner = SuspendedFrame { frame, generation, resume, cancel, drop_frame, delivered: false,
                                 _request: request, stream };
    if owner.stream.head.is_some() {
        return TimerDispatch::Ready(Err(TransportError::Protocol("HTTP timer suspended after head".into())));
    }
    let (mut send, receive) = tokio::sync::oneshot::channel();
    tokio::task::spawn_local(async move {
        let mut owner = owner;
        for (duration, kind) in schedule.into_iter().filter(|(_, kind)| *kind != 0) {
            tokio::select! {
                biased;
                _ = life.disconnected() => return,
                _ = send.closed() => return,
                _ = tokio::time::sleep(duration) => {}
            };
            let event = Event { generation, kind, status: if fail == Some(kind) { IO_ERROR } else { OK } };
            let status = unsafe { (owner.resume)(owner.frame, &event) };
            if status != WAIT {
                owner.delivered = true;
                let response = buffered_reply(&mut owner.stream, status);
                drop(owner);
                let _ = send.send(response);
                return;
            }
            if owner.stream.head.is_some() || event.status != OK {
                break;
            }
        }
        let _ = send.send(Err(TransportError::Protocol("invalid subsequent HTTP timer".into())));
    });
    TimerDispatch::Waiting(receive)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pyr_http_serve_a3_timer(app: *const App, port: u16, microseconds: u64) -> i32 {
    let schedule = [(Duration::from_micros(microseconds), TIMER_READY), (Duration::ZERO, 0)];
    unsafe { serve_timer_schedule(app, port, schedule, None) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pyr_http_serve_a3_two_timers(app: *const App, port: u16, microseconds: u64) -> i32 {
    let duration = Duration::from_micros(microseconds);
    let schedule = [(duration, TIMER_READY), (duration, SECOND_TIMER_READY)];
    let fail = match std::env::var("PYR_HTTP_A3_INJECT_TIMER").as_deref() {
        Ok("first") => Some(TIMER_READY),
        Ok("second") => Some(SECOND_TIMER_READY),
        _ => None,
    };
    unsafe { serve_timer_schedule(app, port, schedule, fail) }
}

unsafe fn serve_timer_schedule(app: *const App, port: u16, schedule: [(Duration, u32); 2],
                               fail: Option<u32>) -> i32 {
    let Some(app) = (unsafe { checked_app(app) }) else { return INVALID };
    let (Some(start), Some(resume), Some(cancel), Some(drop_frame)) =
        (app.start, app.resume, app.cancel, app.drop_frame) else { return INVALID };
    let generations = AtomicUsize::new(1);
    let handler = TransportHandler::new(move |request| {
        let generation = generations.try_update(Ordering::Relaxed, Ordering::Relaxed, |value| value.checked_add(1));
        async move {
            let generation = generation.map_err(|_| TransportError::Protocol("HTTP generation exhausted".into()))?;
            match execute_timer(request, generation as u64, (start, resume, cancel, drop_frame), schedule, fail) {
                TimerDispatch::Ready(reply) => reply,
                TimerDispatch::Waiting(reply) => reply.await.map_err(|_| TransportError::Closed)?,
            }
        }
    });
    serve_a1_transport(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port), 0, handler)
}
