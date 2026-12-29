//! Prebuilt HTTP adapter for verified route objects and compiled binding tables.

use crate::SemanticType as Ty;
use crate::mir::service::{
    binding::{PathValue, Rejection, RequestView},
    handoff::{NativeEntryPoint, OutputSlot, RuntimeEntry, SERVICE_TABLE_ABI, SequentialGate},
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
        let (module, app) = entry.state_scopes();
        [
            if module { self.module.handle } else { ptr::null_mut() },
            if app { self.app.handle } else { ptr::null_mut() },
        ]
    }
}

// The generated state is owned exclusively by the service executor mutex.
// All generated mutations and destruction are serialized through that owner.
unsafe impl Send for Application {}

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
        state: &Mutex<Application>,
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
        state: &Mutex<Application>,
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
    state: &Mutex<Application>,
    request: &Request,
    path: &BTreeMap<String, PathValue>,
) -> TransportResult<Reply> {
    debug_assert_eq!(route.initial_yields(), 0);
    let call = symbols.call.ok_or_else(|| protocol("missing compiled route"))?;
    let headers = request_headers(route, request);
    let view = request_view(request, path, &headers);
    let result = {
        let state = state.lock().map_err(|_| protocol("Native service executor is poisoned"))?;
        unsafe { route.invoke_http(call, symbols.dependencies, view, state.frames(route), &state.gate) }
    };
    route_reply(route, symbols, result)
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
    if table.abi != SERVICE_TABLE_ABI || table.routes.len() != callbacks.len() || callbacks.is_empty() {
        return Err("compiled service table is incompatible with its Native host".into());
    }
    let patterns = table.registrations().map(|(path, methods)| {
        if methods.is_empty() { None } else { RoutePattern::compile(path) }
    }).collect::<Option<Vec<_>>>().ok_or("invalid compiled route table")?;
    let mut module_factory = None;
    let mut application_factory = None;
    for (route, symbols) in table.routes.iter().zip(&callbacks) {
        let (module, application) = route.entry.state_scopes();
        if symbols.call.is_none()
            || (*route.entry.result() == Ty::Bytes && symbols.body_drop.is_none())
            || (route.entry.dependencies_on_invalid != symbols.dependencies.is_some())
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
    let state = Mutex::new(Application {
        app,
        module,
        gate: SequentialGate::default(),
    });
    let checkpoints = table.routes.iter().any(|route| route.entry.initial_yields() != 0);
    let service = Arc::new((table, patterns, callbacks, state));
    let handler = if checkpoints {
        TransportHandler::new(move |request| {
            let service = Arc::clone(&service);
            async move {
                let (table, patterns, callbacks, state) = service.as_ref();
                table.dispatch(patterns, callbacks, state, request).await
            }
        }).with_shared_request_body()
    } else {
        TransportHandler::immediate(move |request| {
            let (table, patterns, callbacks, state) = service.as_ref();
            table.dispatch_immediate(patterns, callbacks, state, request)
        })
    };
    let listener = web::bind_transport("127.0.0.1", port).map_err(|error| error.to_string())?;
    eprintln!(
        "Python2LLVM service listening {}",
        web::listener_address(listener.clone()).map_err(|error| error.to_string())?
    );
    web::serve_fastapi_transport(listener, handler, 0, 1 << 20)
        .map(|_| ())
        .map_err(|error| error.to_string())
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
    let callbacks = unsafe { slice::from_raw_parts(callbacks, count) }.to_vec();
    // The generated C entry does not run Rust's process startup. A peer
    // reset must fail its own send without terminating the listener.
    if unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) } == libc::SIG_ERR {
        eprintln!("could not configure Native HTTP socket signal handling");
        return 3;
    }
    let result = serde_json::from_slice(metadata)
        .map_err(|error| error.to_string())
        .and_then(|table| serve(table, callbacks, port));
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{error}");
            3
        }
    }
}
