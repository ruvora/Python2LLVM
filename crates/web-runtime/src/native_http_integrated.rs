//! Run independently lowered native route components on one ABI v1 listener.
use super::*;

#[repr(C)]
struct RouteEntry {
    path: *const Span,
    app: *const App,
    kind: u32,
    prefix: u32,
    micros: u64,
}

type Callbacks = (Start, Resume, Cancel, DropFrame);

#[derive(Clone, Copy)]
enum Dispatch {
    Buffered,
    Timer(Duration),
    Stream,
}

struct Route {
    path: Vec<u8>,
    prefix: bool,
    callbacks: Callbacks,
    dispatch: Dispatch,
}

impl Route {
    fn matches(&self, path: &[u8]) -> bool {
        if self.prefix {
            path.strip_prefix(self.path.as_slice())
                .is_some_and(|suffix| !suffix.is_empty() && !suffix.contains(&b'/'))
        } else {
            path == self.path
        }
    }
}

unsafe fn callbacks(app: *const App) -> Option<Callbacks> {
    let app = unsafe { checked_app(app) }?;
    Some((app.start?, app.resume?, app.cancel?, app.drop_frame?))
}

unsafe fn load_routes(table: *const RouteEntry, count: usize) -> Option<Vec<Route>> {
    if table.is_null() || !(1..=64).contains(&count) {
        return None;
    }
    let table = unsafe { slice::from_raw_parts(table, count) };
    let mut routes: Vec<Route> = Vec::with_capacity(count);
    for entry in table {
        let path = unsafe { entry.path.as_ref()?.bytes(4096) }?;
        if !path.starts_with(b"/") || entry.prefix > 1 ||
            routes.iter().any(|route| route.path == path && route.prefix == (entry.prefix == 1))
        {
            return None;
        }
        let dispatch = match entry.kind {
            0 if entry.micros == 0 => Dispatch::Buffered,
            1 if entry.micros <= 60_000_000 => Dispatch::Timer(Duration::from_micros(entry.micros)),
            2 if entry.micros == 0 => Dispatch::Stream,
            _ => return None,
        };
        routes.push(Route {
            path: path.to_vec(), prefix: entry.prefix == 1,
            callbacks: unsafe { callbacks(entry.app) }?, dispatch,
        });
    }
    Some(routes)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pyr_http_serve_a5(table: *const RouteEntry, count: usize,
                                       fallback: *const App, port: u16) -> i32 {
    unsafe { pyr_http_serve_a5_ipv4(table, count, fallback, Ipv4Addr::LOCALHOST.into(), port) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pyr_http_serve_a5_ipv4(
    table: *const RouteEntry, count: usize, fallback: *const App, ip: u32, port: u16,
) -> i32 {
    let Some(routes) = (unsafe { load_routes(table, count) }) else { return INVALID };
    let Some(fallback) = (unsafe { callbacks(fallback) }) else { return INVALID };
    let generations = AtomicUsize::new(1);
    let active = Arc::new(tokio::sync::Semaphore::new(256));
    let slots = active.clone();
    let delivery = streaming::Delivery::from_env();
    let mut handler = TransportHandler::new(move |request| {
        let selected = routes.iter().find(|route| route.matches(request_raw_path(&request)));
        let ((start, resume, cancel, drop_frame), dispatch) = selected
            .map_or((fallback, Dispatch::Buffered), |route| (route.callbacks, route.dispatch));
        let generation = generations.try_update(Ordering::Relaxed, Ordering::Relaxed, |value| value.checked_add(1));
        let permit = matches!(dispatch, Dispatch::Stream).then(|| slots.clone().try_acquire_owned());
        async move {
            let generation = generation.map_err(|_| TransportError::Protocol("HTTP generation exhausted".into()))? as u64;
            match dispatch {
                Dispatch::Buffered => execute(request, generation, start, drop_frame, Fault::None),
                Dispatch::Timer(duration) => {
                    let schedule = [(duration, TIMER_READY), (Duration::ZERO, 0)];
                    match execute_timer(request, generation, (start, resume, cancel, drop_frame), schedule, None) {
                        TimerDispatch::Ready(reply) => reply,
                        TimerDispatch::Waiting(reply) => reply.await.map_err(|_| TransportError::Closed)?,
                    }
                }
                Dispatch::Stream => {
                    let Some(Ok(permit)) = permit else {
                        return response_new(503, Bytes::from_slice(b"HTTP stream limit reached")).map(Reply::Buffered)
                            .map_err(|error| TransportError::Protocol(error.to_string()));
                    };
                    streaming::execute_stream(request, generation, (start, resume, cancel, drop_frame), delivery, permit)
                }
            }
        }
    });
    handler.drain = Some((active, 256));
    serve_a1_transport(SocketAddrV4::new(ip.into(), port), 0, handler)
}
