//! Prebuilt HTTP adapter for verified route objects and compiled binding tables.

use crate::SemanticType as Ty;
use crate::mir::service::{
    binding::{PathValue, Rejection, RequestView},
    handoff::{LIFESPAN_SERVICE_TABLE_ABI, NativeEntryPoint, OutputSlot, RuntimeEntry,
              SERVICE_TABLE_ABI, SequentialGate},
};
use pyrustc_web_runtime as web;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    ffi::{CStr, c_char, c_void},
    ptr, slice,
    sync::{Arc, Mutex},
};
use web::fastapi_routes::{PathParameter, RoutePattern, Selection, select_compiled};
use web::{Reply, Request, TransportError, TransportHandler, TransportResult};

#[derive(Deserialize)]
struct Route {
    path: String,
    method: String,
    entry: RuntimeEntry,
}

#[derive(Deserialize)]
struct FrameworkRoute {
    path: String,
    methods: Vec<String>,
}

#[derive(Deserialize)]
struct ServiceTable {
    abi: u32,
    root_path: String,
    redirect_slashes: bool,
    framework_routes: Vec<FrameworkRoute>,
    routes: Vec<Route>,
    lifespan: Option<[Route; 2]>,
}

type NewState = unsafe extern "C" fn(*mut *mut c_void, *mut c_void) -> i32;
type DropState = unsafe extern "C" fn(*mut c_void);
type DropBody = unsafe extern "C" fn(*mut OutputSlot);

#[derive(Clone, Copy)]
#[repr(C)]
pub struct RouteSymbols {
    call: Option<NativeEntryPoint>,
    dependencies: Option<NativeEntryPoint>,
    body_drop: Option<DropBody>,
    module_new: Option<NewState>,
    module_drop: Option<DropState>,
    application_new: Option<NewState>,
    application_drop: Option<DropState>,
    request_new: Option<NewState>,
    request_drop: Option<DropState>,
    request_cleanup: Option<NativeEntryPoint>,
}

struct State {
    handle: *mut c_void,
    drop: Option<DropState>,
}

impl State {
    fn new(factory: Option<(NewState, DropState)>, parent: *mut c_void) -> Result<Self, String> {
        let mut handle = ptr::null_mut();
        if let Some((create, drop)) = factory {
            let code = unsafe { create(&mut handle, parent) };
            if code != 0 || handle.is_null() {
                return Err(format!(
                    "Native service state initialization failed ({code})"
                ));
            }
            return Ok(Self {
                handle,
                drop: Some(drop),
            });
        }
        Ok(Self { handle, drop: None })
    }
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(drop) = self.drop {
            unsafe { drop(self.handle) };
        }
    }
}

struct Application {
    app: State,
    module: State,
    gate: SequentialGate,
}

impl Application {
    fn frames(&self, entry: &RuntimeEntry) -> [*mut c_void; 2] {
        self.frame_handles(entry.state_scopes())
    }

    fn frame_handles(&self, (module, app): (bool, bool)) -> [*mut c_void; 2] {
        [
            if module { self.module.handle } else { ptr::null_mut() },
            if app { self.app.handle } else { ptr::null_mut() },
        ]
    }
}

// The generated state is owned exclusively by the service executor mutex.
// All generated mutations and destruction are serialized through that owner.
unsafe impl Send for Application {}

struct RequestResources {
    frame: Option<State>,
    application: Arc<Mutex<Application>>,
    scopes: (bool, bool),
    cleanup: NativeEntryPoint,
}

// The frame has one owner. The executor serializes the cleanup's use of
// shared state, and releasing the frame never destroys that shared state.
unsafe impl Send for RequestResources {}

impl RequestResources {
    fn run(&mut self) -> (i32, OutputSlot) {
        let mut output = OutputSlot::default();
        let Some(frame) = self.frame.take() else {
            return (0, output);
        };
        let application = self.application.lock().unwrap_or_else(|error| error.into_inner());
        let [module, app] = application.frame_handles(self.scopes);
        let code = unsafe { (self.cleanup)(&mut output, ptr::null(), module, app, frame.handle) };
        drop(frame);
        (code, output)
    }

    fn finish(mut self, handoff: web::BodyHandoff) {
        let (code, _) = self.run();
        if code != 0 {
            eprintln!("Native request cleanup failed after body handoff {handoff:?} ({code})");
        }
    }
}

impl Drop for RequestResources {
    fn drop(&mut self) {
        self.run();
    }
}

struct Body {
    slot: OutputSlot,
    release: DropBody,
}

// The completed response owns an independent C allocation and its release
// callback is part of the same static executable. No request or state is
// retained by this value.
unsafe impl Send for Body {}

impl AsRef<[u8]> for Body {
    fn as_ref(&self) -> &[u8] {
        unsafe { self.slot.body() }
    }
}

impl Drop for Body {
    fn drop(&mut self) {
        unsafe { (self.release)(&mut self.slot) };
    }
}

fn protocol(detail: impl ToString) -> TransportError {
    TransportError::Protocol(detail.to_string())
}

enum Dispatch {
    Route(usize, BTreeMap<String, PathValue>),
    MethodNotAllowed(String),
    UnsupportedPath,
    Redirect,
    NotFound,
}

impl ServiceTable {
    fn registrations(&self) -> impl Iterator<Item = (&str, &[String])> + Clone {
        self.framework_routes.iter().map(|route| (route.path.as_str(), route.methods.as_slice()))
            .chain(self.routes.iter().map(|route| (route.path.as_str(), std::slice::from_ref(&route.method))))
    }

    fn select(&self, patterns: &[RoutePattern], request: &Request) -> Dispatch {
        let reserved = self.framework_routes.len();
        let raw = web::request_raw_path(request);
        let path = raw
            .strip_prefix(self.root_path.as_bytes())
            .filter(|rest| rest.starts_with(b"/"))
            .unwrap_or(raw);
        let routes = patterns.iter().zip(self.registrations().map(|(_, methods)| methods));
        match select_compiled(routes, self.redirect_slashes, web::request_method_ref(request), path) {
            // A selected framework route retains its place in matching,
            // even though the public Native profile does not serve its UI.
            Selection::Route { index, .. } if index < reserved => Dispatch::NotFound,
            Selection::Route { index, params } => {
                let mut path = BTreeMap::new();
                for (name, value) in params {
                    let value = match value {
                        PathParameter::Text(value) => PathValue::Text(value),
                        PathParameter::Integer(value) => PathValue::Integer(value),
                        PathParameter::OutOfRange => return Dispatch::UnsupportedPath,
                    };
                    path.insert(name.into(), value);
                }
                Dispatch::Route(index - reserved, path)
            }
            Selection::MethodNotAllowed { index } => {
                let methods = if index < reserved {
                    self.framework_routes[index].methods.join(", ")
                } else {
                    self.routes[index - reserved].method.clone()
                };
                Dispatch::MethodNotAllowed(methods)
            }
            Selection::Redirect => Dispatch::Redirect,
            Selection::NotFound => Dispatch::NotFound,
        }
    }

    async fn dispatch(
        &self,
        patterns: &[RoutePattern],
        callbacks: &[RouteSymbols],
        state: &Arc<Mutex<Application>>,
        request: Request,
    ) -> TransportResult<Reply> {
        match self.select(patterns, &request) {
            Dispatch::Route(index, path) => {
                let route = &self.routes[index].entry;
                let symbols = &callbacks[index];
                if route.initial_yields() == 0 {
                    return invoke_immediate(route, symbols, state, &request, &path);
                }
                let headers = request_headers(route, &request);
                let call = symbols
                    .call
                    .ok_or_else(|| protocol("missing compiled route"))?;
                let life = web::request_life(&request);
                // Keep only owned binding results across the checkpoint.
                let prepared = route.prepare_checkpoint(request_view(&request, &path, &headers));
                drop(request);
                drop(headers);
                drop(path);
                let result = match prepared {
                    Err(rejection) => Err(rejection),
                    Ok(prepared) => {
                        for _ in 0..route.initial_yields() {
                            web::request_checkpoint(&life).await?;
                        }
                        let state = state.lock().map_err(|_| protocol("Native service executor is poisoned"))?;
                        unsafe { route.resume_checkpoint(call, prepared, state.frames(route), &state.gate) }
                    }
                };
                route_reply(route, symbols, result)
            }
            missing => dispatch_error(missing, &request),
        }
    }

    fn dispatch_immediate(
        &self,
        patterns: &[RoutePattern],
        callbacks: &[RouteSymbols],
        state: &Arc<Mutex<Application>>,
        request: Request,
    ) -> TransportResult<Reply> {
        match self.select(patterns, &request) {
            Dispatch::Route(index, path) => {
                invoke_immediate(&self.routes[index].entry, &callbacks[index], state, &request, &path)
            }
            missing => dispatch_error(missing, &request),
        }
    }
}

fn request_headers(route: &RuntimeEntry, request: &Request) -> Vec<(Vec<u8>, Vec<u8>)> {
    if route.needs_headers() {
        web::request_header_items(request)
            .map(|(name, value)| (name.to_vec(), value.to_vec()))
            .collect()
    } else {
        Vec::new()
    }
}

fn request_view<'a>(
    request: &'a Request,
    path: &'a BTreeMap<String, PathValue>,
    headers: &'a [(Vec<u8>, Vec<u8>)],
) -> RequestView<'a> {
    let body = web::request_body_ref(request);
    RequestView {
        path,
        query: web::request_query_string(request),
        headers,
        content_type: if body.is_empty() { None } else {
            web::request_header_values_ref(request, "content-type").next()
        },
        body,
    }
}

fn invoke_immediate(
    route: &RuntimeEntry,
    symbols: &RouteSymbols,
    state: &Arc<Mutex<Application>>,
    request: &Request,
    path: &BTreeMap<String, PathValue>,
) -> TransportResult<Reply> {
    debug_assert_eq!(route.initial_yields(), 0);
    let call = symbols.call.ok_or_else(|| protocol("missing compiled route"))?;
    let headers = request_headers(route, request);
    let view = request_view(request, path, &headers);
    let resources = if let Some(cleanup) = symbols.request_cleanup {
        let frame = State::new(symbols.request_new.zip(symbols.request_drop), ptr::null_mut());
        let Ok(frame) = frame else {
            return web::buffered_transport_response(
                500, b"Internal Server Error".to_vec(),
                &[("content-type", b"text/plain; charset=utf-8")],
            );
        };
        Some(RequestResources {
            frame: Some(frame),
            application: Arc::clone(state),
            scopes: route.state_scopes(),
            cleanup,
        })
    } else {
        None
    };
    let frame = resources.as_ref().and_then(|resources| resources.frame.as_ref())
        .map_or(ptr::null_mut(), |frame| frame.handle);
    let result = {
        let state = state.lock().map_err(|_| protocol("Native service executor is poisoned"))?;
        let [module, app] = state.frames(route);
        unsafe { route.invoke_http(call, symbols.dependencies, view, [module, app, frame], &state.gate) }
    };
    let Some(mut resources) = resources else {
        return route_reply(route, symbols, result);
    };
    if matches!(&result, Ok((0, _))) {
        return match route_reply(route, symbols, result) {
            Ok(reply) => reply.on_body_handoff(move |handoff| resources.finish(handoff)),
            Err(error) => {
                let result = resources.run();
                if result.0 != 0 { route_reply(route, symbols, Ok(result)) } else { Err(error) }
            }
        };
    }
    // Validation and execution errors unwind before framework error
    // publication. An exception raised by cleanup supersedes the old one.
    let cleanup = resources.run();
    route_reply(route, symbols, if cleanup.0 == 0 { result } else { Ok(cleanup) })
}

fn route_reply(route: &RuntimeEntry, symbols: &RouteSymbols, result: Result<(i32, OutputSlot), Rejection>)
    -> TransportResult<Reply>
{
    let response = match result {
        Ok((0, output)) if *route.result() == Ty::Bytes => {
            let owner = Body {
                slot: output,
                release: symbols.body_drop.ok_or_else(|| protocol("missing compiled response destructor"))?,
            };
            return web::owned_transport_response(route.response_status(), owner, &[("content-type", b"application/json")]);
        }
        Ok((status, output)) => route.project_response(status, &output, &[]).map_err(protocol)?,
        Err(rejection) => match rejection.response().map_err(protocol)? {
            Some(response) => response,
            None => return unsupported_input(),
        },
    };
    let header = response.content_type.map(|value| ("content-type", value.as_bytes()));
    web::buffered_transport_response(response.status, response.body, header.as_slice())
}

fn dispatch_error(missing: Dispatch, request: &Request) -> TransportResult<Reply> {
    match missing {
        Dispatch::MethodNotAllowed(allow) => web::buffered_transport_response(
            405,
            br#"{"detail":"Method Not Allowed"}"#.to_vec(),
            &[
                ("content-type", b"application/json"),
                ("allow", allow.as_bytes()),
            ],
        ),
        Dispatch::NotFound => web::buffered_transport_response(
            404,
            br#"{"detail":"Not Found"}"#.to_vec(),
            &[("content-type", b"application/json")],
        ),
        Dispatch::Redirect => redirect(request),
        Dispatch::UnsupportedPath => unsupported_input(),
        Dispatch::Route(..) => unreachable!("route was selected"),
    }
}

fn unsupported_input() -> TransportResult<Reply> {
    web::buffered_transport_response(
        400,
        b"Request input is outside the compiled Native profile".to_vec(),
        &[("content-type", b"text/plain; charset=utf-8")],
    )
}

fn redirect(request: &Request) -> TransportResult<Reply> {
    let address = web::request_server(request).to_string();
    let authority = web::request_header_values_ref(request, "host")
        .next()
        .unwrap_or(address.as_bytes());
    let mut location = b"http://".to_vec();
    location.extend_from_slice(authority);
    let path = web::request_raw_path(request);
    if path.ends_with(b"/") {
        let end = path
            .iter()
            .rposition(|byte| *byte != b'/')
            .map_or(0, |end| end + 1);
        location.extend_from_slice(&path[..end]);
    } else {
        location.extend_from_slice(path);
        location.push(b'/');
    }
    let query = web::request_query_string(request);
    if !query.is_empty() {
        location.push(b'?');
        location.extend_from_slice(query);
    }
    web::buffered_transport_response(307, Vec::new(), &[("location", &location)])
}

fn serve(table: ServiceTable, callbacks: Vec<RouteSymbols>, port: u16) -> Result<(), String> {
    let (abi, extra) = if table.lifespan.is_some() {
        (LIFESPAN_SERVICE_TABLE_ABI, 2)
    } else {
        (SERVICE_TABLE_ABI, 0)
    };
    if table.abi != abi || table.routes.len() + extra != callbacks.len() || table.routes.is_empty() {
        return Err("compiled service table is incompatible with its Native host".into());
    }
    let patterns = table.registrations().map(|(path, methods)| {
        if methods.is_empty() { None } else { RoutePattern::compile(path) }
    }).collect::<Option<Vec<_>>>().ok_or("invalid compiled route table")?;
    let mut module_factory = None;
    let mut application_factory = None;
    let all = table.routes.iter().chain(table.lifespan.iter().flatten());
    for (route, symbols) in all.zip(&callbacks) {
        let (module, application) = route.entry.state_scopes();
        if symbols.call.is_none()
            || (*route.entry.result() == Ty::Bytes && symbols.body_drop.is_none())
            || (route.entry.dependencies_on_invalid != symbols.dependencies.is_some())
            || route.entry.request_cleanup != symbols.request_cleanup.is_some()
            || route.entry.request_cleanup != symbols.request_new.is_some()
            || route.entry.request_cleanup != symbols.request_drop.is_some()
            || (route.entry.request_cleanup && route.entry.initial_yields() != 0)
        {
            return Err("compiled service route has incomplete Native callbacks".into());
        }
        if module && module_factory.is_none() {
            module_factory = Some(
                symbols
                    .module_new
                    .zip(symbols.module_drop)
                    .ok_or("compiled service is missing its module factory")?,
            );
        }
        if application && application_factory.is_none() {
            application_factory = Some(
                symbols
                    .application_new
                    .zip(symbols.application_drop)
                    .ok_or("compiled service is missing its application factory")?,
            );
        }
    }
    let module = State::new(module_factory, ptr::null_mut())?;
    let app = State::new(application_factory, module.handle)?;
    let state = Arc::new(Mutex::new(Application {
        app,
        module,
        gate: SequentialGate::default(),
    }));
    let checkpoints = table.routes.iter().any(|route| route.entry.initial_yields() != 0);
    let service = Arc::new((table, patterns, callbacks, state));
    if let Some([start, _]) = &service.0.lifespan {
        invoke_lifespan("startup", &start.entry, &service.2[service.0.routes.len()], &service.3)?;
    }
    let dispatch = Arc::clone(&service);
    let handler = if checkpoints {
        TransportHandler::new(move |request| {
            let service = Arc::clone(&dispatch);
            async move {
                let (table, patterns, callbacks, state) = service.as_ref();
                table.dispatch(patterns, callbacks, state, request).await
            }
        }).with_shared_request_body()
    } else {
        TransportHandler::immediate(move |request| {
            let (table, patterns, callbacks, state) = dispatch.as_ref();
            table.dispatch_immediate(patterns, callbacks, state, request)
        })
    };
    let result = (|| {
        let listener = web::bind_transport("127.0.0.1", port).map_err(|error| error.to_string())?;
        eprintln!(
            "Python2LLVM service listening {}",
            web::listener_address(listener.clone()).map_err(|error| error.to_string())?
        );
        web::serve_fastapi_transport(listener, handler, 0, 1 << 20)
            .map(|_| ())
            .map_err(|error| error.to_string())
    })();
    if let Some([_, stop]) = &service.0.lifespan
        && let Err(error) = invoke_lifespan(
            "shutdown", &stop.entry, &service.2[service.0.routes.len() + 1], &service.3,
        )
    {
        eprintln!("{error}");
    }
    result
}

fn invoke_lifespan(
    phase: &str,
    entry: &RuntimeEntry,
    symbols: &RouteSymbols,
    state: &Mutex<Application>,
) -> Result<(), String> {
    if entry.result() != &Ty::None || entry.initial_yields() != 0 || symbols.dependencies.is_some() {
        return Err(format!("invalid Native lifespan {phase} callback"));
    }
    let callback = symbols.call.ok_or_else(|| format!("missing Native lifespan {phase} callback"))?;
    let state = state.lock().map_err(|_| "Native service executor is poisoned".to_owned())?;
    let view = RequestView {
        path: &BTreeMap::new(), query: b"", headers: &[], content_type: None, body: &[],
    };
    let result = unsafe {
        let [module, app] = state.frames(entry);
        entry.invoke_http(callback, None, view, [module, app, ptr::null_mut()], &state.gate)
    };
    match result {
        Ok((0, _)) => Ok(()),
        Ok((status, _)) => Err(format!("Native lifespan {phase} failed ({status})")),
        Err(_) => Err(format!("Native lifespan {phase} input was rejected")),
    }
}

/// # Safety
/// The executable must supply compiler-emitted metadata and callbacks for
/// this ABI version. Both slices must be readable for the given lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyr_service_run(
    argc: i32,
    argv: *const *const c_char,
    callbacks: *const RouteSymbols,
    count: usize,
    metadata: *const u8,
    length: usize,
) -> i32 {
    const USAGE: &str = "usage: service [--listen 127.0.0.1:PORT]";
    let port = match argc {
        1 => Some(8000),
        3 if !argv.is_null() => unsafe {
            if CStr::from_ptr(*argv.add(1)).to_bytes() != b"--listen" {
                None
            } else {
                CStr::from_ptr(*argv.add(2))
                    .to_str()
                    .ok()
                    .and_then(|address| address.strip_prefix("127.0.0.1:"))
                    .and_then(|port| port.parse().ok())
            }
        },
        _ => None,
    };
    let Some(port) = port else {
        eprintln!("{USAGE}");
        return 2;
    };
    if metadata.is_null() || length == 0 || callbacks.is_null() || count == 0 {
        eprintln!("compiled service has no Native routes");
        return 3;
    }
    let metadata = unsafe { slice::from_raw_parts(metadata, length) };
    let table: ServiceTable = match serde_json::from_slice(metadata) {
        Ok(table) => table,
        Err(error) => {
            eprintln!("invalid compiled service table: {error}");
            return 3;
        }
    };
    if !matches!(table.abi, SERVICE_TABLE_ABI | LIFESPAN_SERVICE_TABLE_ABI) {
        eprintln!("compiled service table is incompatible with its Native host");
        return 3;
    }
    let callbacks = unsafe { slice::from_raw_parts(callbacks, count) }.to_vec();
    // The generated C entry does not run Rust's process startup. A peer
    // reset must fail its own send without terminating the listener.
    if unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) } == libc::SIG_ERR {
        eprintln!("could not configure Native HTTP socket signal handling");
        return 3;
    }
    let result = serve(table, callbacks, port);
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{error}");
            3
        }
    }
}
