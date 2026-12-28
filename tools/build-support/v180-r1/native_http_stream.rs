//! Request-local streaming adapter for HTTP ABI v1.
use super::*;
use std::ptr::NonNull;

const WRITE_READY: u32 = 2;
const TRANSPORT_DONE: u32 = 3;
const CANCELLED: i32 = 3;

struct GuestBody {
    data: NonNull<u8>,
    allocation: NonNull<c_void>,
    length: usize,
}

// The ABI gives the transport the sole ownership token and a read-only span.
// The last Byte owner can free the allocation on any thread.
unsafe impl Send for GuestBody {}

impl AsRef<[u8]> for GuestBody {
    fn as_ref(&self) -> &[u8] {
        unsafe { slice::from_raw_parts(self.data.as_ptr(), self.length) }
    }
}

impl Drop for GuestBody {
    fn drop(&mut self) {
        unsafe { free(self.allocation.as_ptr()) };
    }
}

unsafe extern "C" fn write_stream_body(stream: *mut Stream, generation: u64, input: *mut OwnedBytes) -> i32 {
    let (Some(stream), Some(input)) = (unsafe { (stream.as_mut(), input.as_mut()) }) else { return INVALID };
    if stream.generation != generation || stream.finished || stream.head.is_none() {
        return INVALID;
    }
    if stream.pending.is_some() {
        return WAIT;
    }
    let available = MAX_BODY - stream.queued_bytes;
    let Some(bytes) = (unsafe { input.span.bytes(available) }) else { return INVALID };
    let length = bytes.len();
    let payload = match (NonNull::new(input.allocation), NonNull::new(input.span.data.cast_mut())) {
        (Some(allocation), Some(data)) => {
            let owner = GuestBody { allocation, data, length };
            *input = OwnedBytes::empty();
            WireBytes::from_owner(owner)
        }
        (Some(_), None) => return INVALID,
        (None, _) => {
            let copy = WireBytes::copy_from_slice(bytes);
            *input = OwnedBytes::empty();
            copy
        }
    };
    stream.queued_bytes += length;
    stream.pending = Some(payload);
    OK
}

unsafe extern "C" fn publish_stream_head(stream: *mut Stream, head: *const ResponseHead) -> i32 {
    unsafe { publish_checked_head(stream, head, true) }
}

static STREAM_HOST: Host = Host { publish_head: publish_stream_head, write_body: write_stream_body, ..HOST };

#[derive(Clone, Copy)]
pub(super) struct Delivery {
    hold: Duration,
    fail_frame: Option<usize>,
    trace: bool,
}

impl Delivery {
    pub(super) fn from_env() -> Self {
        Self {
            hold: Duration::from_millis(std::env::var("PYR_HTTP_A4_HOLD_MS").ok()
                .and_then(|value| value.parse::<u64>().ok()).unwrap_or(0).min(1000)),
            fail_frame: std::env::var("PYR_HTTP_A4_FAIL_FRAME").ok().and_then(|value| value.parse().ok()),
            trace: std::env::var_os("PYR_HTTP_A4_TRACE").is_some(),
        }
    }
}

fn finish_disconnected(owner: &mut SuspendedFrame, final_body: bool) {
    if !final_body {
        return;
    }
    // The final send returns after a peer disconnect in the reference
    // transport. Signal that result without claiming body acceptance.
    let event = Event { generation: owner.generation, kind: TRANSPORT_DONE, status: CANCELLED };
    owner.delivered = true;
    let status = unsafe { (owner.resume)(owner.frame, &event) };
    if status != OK {
        eprintln!("HTTP guest reported a disconnect completion error: {status}");
    }
}

async fn pump(mut owner: SuspendedFrame, sender: StreamSender, life: RequestLife, delivery: Delivery) {
    let mut step = 0;
    let disconnected = life.disconnected();
    tokio::pin!(disconnected);
    loop {
        let last = owner.stream.finished;
        let body = match owner.stream.pending.take() {
            Some(body) => body,
            None if last => WireBytes::new(),
            None => {
                sender.abort("HTTP guest did not stage the next body");
                return;
            }
        };
        step += 1;
        if delivery.trace {
            eprintln!("wire:queued:{step}:{}", body.len());
        }
        if delivery.fail_frame == Some(step) {
            sender.abort("injected transport failure before body handoff");
            return;
        }
        if !delivery.hold.is_zero() {
            tokio::select! {
                _ = &mut disconnected => {
                    finish_disconnected(&mut owner, last);
                    return;
                }
                _ = tokio::time::sleep(delivery.hold) => {}
            };
        }
        let Ok(ack) = sender.begin_send_transport_bytes(body, last) else {
            if life.is_disconnected() {
                finish_disconnected(&mut owner, last);
            }
            return;
        };
        tokio::select! {
            biased;
            result = ack => {
                if result.is_err() {
                    if life.is_disconnected() {
                        finish_disconnected(&mut owner, last);
                    }
                    return;
                }
            }
            _ = &mut disconnected => {
                finish_disconnected(&mut owner, last);
                return;
            }
        }
        if delivery.trace {
            if last { eprintln!("wire:final-accepted:{step}"); }
            else { eprintln!("wire:accepted:{step}"); }
        }
        let event = Event { generation: owner.generation, kind: if last { BODY_ACCEPTED } else { WRITE_READY }, status: OK };
        let result = unsafe { (owner.resume)(owner.frame, &event) };
        if last {
            owner.delivered = true;
            if result != OK {
                eprintln!("HTTP guest reported a post-body error: {result}");
            }
            return;
        }
        if result != WAIT {
            owner.delivered = true;
            sender.abort("HTTP guest failed after response publication");
            return;
        }
    }
}

pub(super) fn execute_stream(request: Request, generation: u64, callbacks: (Start, Resume, Cancel, DropFrame),
                  delivery: Delivery, guard: tokio::sync::OwnedSemaphorePermit) -> TransportResult<Reply> {
    let (start, resume, cancel, drop_frame) = callbacks;
    let life = request_life(&request);
    let request = Box::new(request);
    let mut stream = Box::new(Stream::new(&request, generation, Fault::None));
    let mut frame = ptr::null_mut();
    let status = unsafe { start(&STREAM_HOST, &*request, &mut *stream, generation, &mut frame) };
    if status != WAIT || frame.is_null() {
        if !frame.is_null() {
            unsafe { drop_frame(frame) };
        }
        if status == OK && stream.finished {
            if let Some(body) = stream.pending.take() {
                // The non-suspending error route uses the existing buffered path.
                stream.bytes.extend_from_slice(&body);
            }
        }
        return buffered_reply(&mut stream, status);
    }
    let mut owner = SuspendedFrame { frame, generation, resume, cancel, drop_frame, delivered: false,
                                     _request: request, stream };
    let Some(head) = owner.stream.head.as_mut() else {
        return buffered_reply(&mut owner.stream, INVALID);
    };
    // The stored head marks publication for subsequent ABI calls. Only the
    // transport needs its headers from this point onward.
    let status = head.0.status;
    let headers = match Arc::get_mut(&mut head.0) {
        Some(head) => std::mem::take(&mut head.headers),
        None => head.0.headers.clone(),
    };
    let (sender, reply) = streaming_response(i64::from(status), headers, MAX_BODY)?;
    tokio::task::spawn_local(async move {
        let _active = guard;
        pump(owner, sender, life, delivery).await;
    });
    Ok(reply)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pyr_http_serve_a4(app: *const App, port: u16) -> i32 {
    let Some(app) = (unsafe { checked_app(app) }) else { return INVALID };
    let (Some(start), Some(resume), Some(cancel), Some(drop_frame)) =
        (app.start, app.resume, app.cancel, app.drop_frame) else { return INVALID };
    let delivery = Delivery::from_env();
    let generations = AtomicUsize::new(1);
    let limit = 256;
    let active = Arc::new(tokio::sync::Semaphore::new(limit));
    let request_slots = active.clone();
    let mut handler = TransportHandler::new(move |request| {
        let guard = request_slots.clone().try_acquire_owned();
        let generation = generations.try_update(Ordering::Relaxed, Ordering::Relaxed, |value| value.checked_add(1));
        async move {
            let Ok(guard) = guard else {
                return response_new(503, Bytes::from_slice(b"HTTP stream limit reached")).map(Reply::Buffered)
                    .map_err(|error| TransportError::Protocol(error.to_string()));
            };
            let generation = generation.map_err(|_| TransportError::Protocol("HTTP generation exhausted".into()))?;
            execute_stream(request, generation as u64, (start, resume, cancel, drop_frame), delivery, guard)
        }
    });
    handler.drain = Some((active, limit as u32));
    let Ok(listener) = bind_transport("127.0.0.1", port) else { return IO_ERROR };
    #[cfg(target_os = "linux")]
    if let Some(size) = std::env::var("PYR_HTTP_A4_TEST_SNDBUF").ok()
        .and_then(|value| value.parse::<i32>().ok()).filter(|size| (1024..=1024 * 1024).contains(size))
    {
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn setsockopt(fd: i32, level: i32, name: i32, data: *const c_void, len: u32) -> i32;
        }
        let Ok(socket) = listener.0.socket.lock() else { return IO_ERROR };
        let Some(socket) = socket.as_ref() else { return IO_ERROR };
        // Linux SOL_SOCKET / SO_SNDBUF. Accepted sockets inherit this option.
        if unsafe { setsockopt(socket.as_raw_fd(), 1, 7, ptr::from_ref(&size).cast(), 4) } != 0 {
            return IO_ERROR;
        }
    }
    eprintln!("pyr_http_a4 listening {}", listener.0.address.port());
    match serve_fastapi_transport(listener, handler, 0, MAX_BODY as i64) {
        Ok(_) => OK,
        Err(error) => { eprintln!("{error}"); IO_ERROR }
    }
}
