//! Prebuilt HTTP adapter for verified route objects and compiled binding tables.

use crate::SemanticType as Ty;
use crate::hir::Fault;
mod middleware;
mod operation;
#[cfg(feature = "service-runtime-http-client")]
mod http_client;
use middleware::{Boundary, Entrance, Failure, Pipeline};
use operation::{Operation, Outcome};
#[cfg(feature = "service-runtime")]
mod postgres;
#[cfg(feature = "service-runtime")]
use postgres::Scope;

#[cfg(not(feature = "service-runtime"))]
mod postgres {
    use super::{Fault, Scope};

    #[derive(Default)]
    pub(super) struct Database;

    impl Database {
        pub(super) async fn close(&self, _: tokio::time::Instant) -> Result<(), Fault> {
            Err(Fault::PostgresState)
        }
    }

    pub(super) struct Frame;

    impl Frame {
        pub(super) fn new(_: Scope) -> Self { Self }
        pub(super) async fn finish(self) {}
    }
}

#[cfg(not(feature = "service-runtime"))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope { Request, Startup, Shutdown }
use crate::mir::service::{
    binding::{BindingFailure, PathValues, Rejection, RequestHeaders, RequestView},
    handoff::{
        COROUTINE_SERVICE_TABLE_ABI, CoroutineSlot, EXTERNAL_IO_SERVICE_TABLE_ABI, HTTP_CLIENT_SERVICE_TABLE_ABI, InputSlot,
        LIFESPAN_SERVICE_TABLE_ABI, NativeEntryPoint, OutputSlot, Packet, POSTGRES_ROWS_SERVICE_TABLE_ABI, POSTGRES_SERVICE_TABLE_ABI, RuntimeEntry, SERVICE_TABLE_ABI,
        SequentialGate,
    },
};
use pyrustc_web_runtime as web;
use serde::Deserialize;
use std::{
    ffi::{c_char, c_void},
    net::SocketAddrV4,
    ptr::{self, NonNull},
    slice,
    sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}},
};
use web::fastapi_routes::{PathParameter, RoutePattern, Selection, select_compiled};
use web::{Reply, Request, RequestRef, TransportError, TransportHandler, TransportResult};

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
    #[serde(default)]
    requires_disabled_dotenv: bool,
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
    database: Option<Arc<postgres::Database>>,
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

#[cfg(feature = "service-runtime-http-client")]
unsafe extern "C" fn drop_dynamic_http(slot: *mut OutputSlot) {
    let slot = unsafe { &mut *slot };
    unsafe { libc::free(slot.take_body_owner()) };
}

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

enum Dispatch<'a> {
    Route(usize, Vec<(&'a str, PathParameter)>),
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

    fn select<'a>(&'a self, patterns: &'a [RoutePattern], request: RequestRef<'_>) -> Dispatch<'a> {
        let reserved = self.framework_routes.len();
        let raw = request.raw_path();
        let path = raw
            .strip_prefix(self.root_path.as_bytes())
            .filter(|rest| rest.starts_with(b"/"))
            .unwrap_or(raw);
        let routes = patterns.iter().zip(self.registrations().map(|(_, methods)| methods));
        match select_compiled(routes, self.redirect_slashes, request.method(), path) {
            // A selected framework route retains its place in matching,
            // even though the public Native profile does not serve its UI.
            Selection::Route { index, .. } if index < reserved => Dispatch::NotFound,
            Selection::Route { index, params } => {
                if params.iter().any(|(_, value)| matches!(value, PathParameter::OutOfRange)) {
                    return Dispatch::UnsupportedPath;
                }
                Dispatch::Route(index - reserved, params)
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

    async fn dispatch<const WRAPPED: bool>(
        &self,
        patterns: &[RoutePattern],
        callbacks: &[RouteSymbols],
        state: &Arc<Mutex<Application>>,
        request: Request,
        boundary: Option<&mut Boundary<'_>>,
    ) -> TransportResult<Reply> {
        match self.select(patterns, request.borrowed()) {
            Dispatch::Route(index, path) => {
                let route = &self.routes[index].entry;
                let symbols = &callbacks[index];
                if route.coroutine {
                    return invoke_coroutine::<WRAPPED>(route, symbols, state, &request, &path, boundary).await;
                }
                if route.initial_yields() == 0 {
                    return invoke_immediate::<WRAPPED>(route, symbols, state, request.borrowed(), &path, boundary);
                }
                let call = symbols
                    .call
                    .ok_or_else(|| protocol("missing compiled route"))?;
                let life = web::request_life(&request);
                // Keep only owned binding results across the checkpoint.
                let prepared = route.prepare_checkpoint(request_view(request.borrowed(), &path));
                drop(request);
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
                route_reply::<WRAPPED>(route, symbols, result, boundary)
            }
            missing => dispatch_error::<WRAPPED>(missing, request.borrowed(), boundary),
        }
    }

    fn dispatch_immediate<const WRAPPED: bool>(
        &self,
        patterns: &[RoutePattern],
        callbacks: &[RouteSymbols],
        state: &Arc<Mutex<Application>>,
        request: RequestRef<'_>,
        boundary: Option<&mut Boundary<'_>>,
    ) -> TransportResult<Reply> {
        match self.select(patterns, request) {
            Dispatch::Route(index, path) => {
                invoke_immediate::<WRAPPED>(&self.routes[index].entry, &callbacks[index], state, request, &path, boundary)
            }
            missing => dispatch_error::<WRAPPED>(missing, request, boundary),
        }
    }
}

fn request_view<'a>(
    request: RequestRef<'a>,
    path: &'a [(&'a str, PathParameter)],
) -> RequestView<'a> {
    let body = request.body();
    RequestView {
        path: PathValues::Captures(path),
        query: request.query(),
        headers: RequestHeaders::Transport(request),
        content_type: if body.is_empty() { None } else {
            request.header("content-type")
        },
        body,
    }
}

fn invoke_immediate<const WRAPPED: bool>(
    route: &RuntimeEntry,
    symbols: &RouteSymbols,
    state: &Arc<Mutex<Application>>,
    request: RequestRef<'_>,
    path: &[(&str, PathParameter)],
    boundary: Option<&mut Boundary<'_>>,
) -> TransportResult<Reply> {
    debug_assert_eq!(route.initial_yields(), 0);
    let call = symbols.call.ok_or_else(|| protocol("missing compiled route"))?;
    let view = request_view(request, path);
    let resources = match request_resources(route, symbols, state) {
        Ok(resources) => resources,
        Err(error) => return server_failure::<WRAPPED>(boundary, error),
    };
    let frame = request_frame(&resources);
    let result = {
        let state = state.lock().map_err(|_| protocol("Native service executor is poisoned"))?;
        let [module, app] = state.frames(route);
        unsafe { route.invoke_http(call, symbols.dependencies, view, [module, app, frame], &state.gate) }
    };
    complete_response::<WRAPPED>(route, symbols, result, resources, boundary)
}

fn request_resources(
    route: &RuntimeEntry,
    symbols: &RouteSymbols,
    state: &Arc<Mutex<Application>>,
) -> Result<Option<RequestResources>, TransportResult<Reply>> {
    let Some(cleanup) = symbols.request_cleanup else {
        return Ok(None);
    };
    let frame = State::new(symbols.request_new.zip(symbols.request_drop), ptr::null_mut())
        .map_err(|_| web::buffered_transport_response(
            500, b"Internal Server Error".to_vec(),
            &[("content-type", b"text/plain; charset=utf-8")],
        ))?;
    Ok(Some(RequestResources {
        frame: Some(frame),
        application: Arc::clone(state),
        scopes: route.state_scopes(),
        cleanup,
    }))
}

fn request_frame(resources: &Option<RequestResources>) -> *mut c_void {
    resources.as_ref().and_then(|resources| resources.frame.as_ref())
        .map_or(ptr::null_mut(), |frame| frame.handle)
}

fn complete_response<const WRAPPED: bool>(
    route: &RuntimeEntry,
    symbols: &RouteSymbols,
    result: Result<(i32, OutputSlot), Rejection>,
    resources: Option<RequestResources>,
    mut boundary: Option<&mut Boundary<'_>>,
) -> TransportResult<Reply> {
    let Some(mut resources) = resources else {
        return route_reply::<WRAPPED>(route, symbols, result, boundary);
    };
    if matches!(&result, Ok((0, _))) {
        return match route_reply::<WRAPPED>(route, symbols, result, boundary.as_deref_mut()) {
            Ok(reply) => reply.on_body_handoff(move |handoff| resources.finish(handoff)),
            Err(error) => {
                let result = resources.run();
                if result.0 != 0 { route_reply::<WRAPPED>(route, symbols, Ok(result), boundary) } else { Err(error) }
            }
        };
    }
    // Validation and execution errors unwind before framework error
    // publication. An exception raised by cleanup supersedes the old one.
    let cleanup = resources.run();
    if cleanup.0 != 0 {
        #[cfg(feature = "service-runtime-http-client")]
        if let Ok((status, mut output)) = result {
            if status == Fault::ServiceHttpDynamic as i32 {
                unsafe { drop_dynamic_http(&mut output) };
            }
        }
        return route_reply::<WRAPPED>(route, symbols, Ok(cleanup), boundary);
    }
    route_reply::<WRAPPED>(route, symbols, result, boundary)
}

// A wakeup grants exactly one step to the frame that issued it.
#[derive(Clone, Copy, PartialEq, Eq)]
struct ResumeTicket {
    request: u64,
    generation: u64,
}

struct ResumeGate {
    next: ResumeTicket,
    pending: Option<ResumeTicket>,
}

impl ResumeGate {
    fn new() -> Self {
        static NEXT_REQUEST: AtomicU64 = AtomicU64::new(0);
        let request = NEXT_REQUEST.try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .expect("Native coroutine request identifiers exhausted");
        Self { next: ResumeTicket { request, generation: 0 }, pending: None }
    }

    fn suspend(&mut self) -> ResumeTicket {
        self.next.generation = self.next.generation.checked_add(1)
            .expect("Native coroutine resume identifiers exhausted");
        self.pending = Some(self.next);
        self.next
    }

    fn take(&mut self, ticket: ResumeTicket) -> bool {
        if self.pending != Some(ticket) {
            return false;
        }
        self.pending = None;
        true
    }
}

const COROUTINE_PENDING: i32 = -1;

// The generated frame can retain pointers into the entire slot across calls.
struct OwnedCoroutineSlot(NonNull<CoroutineSlot>);

impl Default for OwnedCoroutineSlot {
    fn default() -> Self {
        let slot = Box::into_raw(Box::new(CoroutineSlot::default()));
        Self(NonNull::new(slot).expect("Box returned a null coroutine slot"))
    }
}

impl OwnedCoroutineSlot {
    fn active(&self) -> bool {
        unsafe { !(*self.0.as_ptr()).continuation.is_null() }
    }

    fn cancel(&mut self) {
        unsafe { (*self.0.as_ptr()).cancelled = 1 };
    }

    fn callback_ptr(&self) -> *mut OutputSlot {
        // OutputSlot is the first field, and a pointer cast preserves the
        // provenance of the full allocation used by the coroutine ABI.
        self.0.as_ptr().cast()
    }

    fn take_operation(&mut self) -> Option<Result<Operation, Fault>> {
        let slot = unsafe { ptr::replace(ptr::addr_of_mut!((*self.0.as_ptr()).operation), Default::default()) };
        (slot.kind != 0).then(|| unsafe { Operation::decode(&slot) })
    }

    fn finish_operation(&mut self, outcome: Result<Outcome, Fault>) {
        let slot = unsafe { ptr::addr_of_mut!((*self.0.as_ptr()).operation) };
        unsafe {
            match outcome.and_then(Outcome::into_mailbox) {
                Ok((bits, body, present)) => {
                    (*slot).scalars[0] = bits;
                    if present { (*slot).scalars[1] = 1; }
                    (*slot).result = body;
                }
                Err(fault) => (*slot).status = fault as i32,
            }
        }
    }

    fn has_owned_output(&self) -> bool {
        unsafe { (*self.0.as_ptr()).output.has_owned_body() }
    }

    fn take_output(&mut self) -> OutputSlot {
        assert!(!self.active(), "coroutine output is still in use");
        unsafe { ptr::replace(self.callback_ptr(), OutputSlot::default()) }
    }
}

impl Drop for OwnedCoroutineSlot {
    fn drop(&mut self) {
        assert!(!self.active(), "coroutine slot dropped with a live continuation");
        // CoroutineRequest has already completed or cancelled the frame.
        unsafe { drop(Box::from_raw(self.0.as_ptr())) };
    }
}

struct CoroutineRequest<'a> {
    slot: OwnedCoroutineSlot,
    packet: Box<Packet<'a>>,
    application: &'a Arc<Mutex<Application>>,
    resources: &'a Option<RequestResources>,
    scopes: (bool, bool),
    callback: NativeEntryPoint,
    body_drop: Option<DropBody>,
    resume: ResumeGate,
}

// The slot has one owner and the generated frames never run concurrently.
// The packet and request resources outlive the final native step.
unsafe impl Send for CoroutineRequest<'_> {}

impl CoroutineRequest<'_> {
    fn step(&mut self, start: bool) -> i32 {
        let application = self.application.lock().unwrap_or_else(|error| error.into_inner());
        let [module, app] = application.frame_handles(self.scopes);
        let input: *const InputSlot = if start { self.packet.as_ptr() } else { ptr::null() };
        unsafe {
            (self.callback)(self.slot.callback_ptr(), input, module, app, request_frame(self.resources))
        }
    }

    fn resume(&mut self, ticket: ResumeTicket, result: Result<Outcome, Fault>) -> TransportResult<i32> {
        if !self.resume.take(ticket) {
            return Err(protocol("stale or duplicate Native coroutine resume"));
        }
        self.slot.finish_operation(result);
        Ok(self.step(false))
    }
}

impl Drop for CoroutineRequest<'_> {
    fn drop(&mut self) {
        if self.slot.active() {
            self.resume.pending = None;
            self.slot.cancel();
            // Unwind through the generated MIR so that its cleanup edges run.
            while self.step(false) == COROUTINE_PENDING {}
        }
        if let Some(release) = self.body_drop && self.slot.has_owned_output() {
            unsafe { release(self.slot.callback_ptr()) };
        }
    }
}

async fn invoke_coroutine<const WRAPPED: bool>(
    route: &RuntimeEntry,
    symbols: &RouteSymbols,
    state: &Arc<Mutex<Application>>,
    request: &Request,
    path: &[(&str, PathParameter)],
    boundary: Option<&mut Boundary<'_>>,
) -> TransportResult<Reply> {
    let callback = symbols.call.ok_or_else(|| protocol("missing compiled coroutine route"))?;
    let resources = match request_resources(route, symbols, state) {
        Ok(resources) => resources,
        Err(error) => return server_failure::<WRAPPED>(boundary, error),
    };
    let view = request_view(request.borrowed(), path);
    let captures = view.path;
    let bound = match route.bind_coroutine(view) {
        Ok(bound) => bound,
        Err(BindingFailure::Preflight(rejection)) => {
            return complete_response::<WRAPPED>(route, symbols, Err(rejection), resources, boundary);
        }
        Err(BindingFailure::Arguments(rejection)) => {
            let result = if symbols.dependencies.is_some() {
                let application = state.lock().map_err(|_| protocol("Native service executor is poisoned"))?;
                let [module, app] = application.frames(route);
                unsafe { route.invoke_invalid(
                    symbols.dependencies, captures, [module, app, request_frame(&resources)],
                    &application.gate, rejection,
                ) }
            } else {
                Err(rejection)
            };
            return complete_response::<WRAPPED>(route, symbols, result, resources, boundary);
        }
    };
    let packet = match route.pack_request(Some(&bound), Some(captures)) {
        Ok(packet) => Box::new(packet),
        Err(rejection) => return complete_response::<WRAPPED>(route, symbols, Err(rejection), resources, boundary),
    };
    let life = web::request_life(request);
    let result = drive_coroutine(CoroutineRequest {
        slot: OwnedCoroutineSlot::default(), packet, application: state, resources: &resources,
        scopes: route.state_scopes(), callback, body_drop: symbols.body_drop,
        resume: ResumeGate::new(),
    }, &life, route.postgresql, Scope::Request).await?;
    complete_response::<WRAPPED>(route, symbols, Ok(result), resources, boundary)
}

async fn drive_coroutine(
    mut frame: CoroutineRequest<'_>,
    life: &web::RequestLife,
    uses_database: bool,
    scope: Scope,
) -> TransportResult<(i32, OutputSlot)> {
    let database = if uses_database {
        frame.application.lock().map_err(|_| protocol("Native service executor is poisoned"))?.database.clone()
    } else {
        None
    };
    let mut lease = postgres::Frame::new(scope);
    #[cfg(feature = "service-runtime-http-client")]
    let mut http = http_client::Frame::default();
    let result = async {
        let mut status = frame.step(true);
        while status == COROUTINE_PENDING {
            let ticket = frame.resume.suspend();
            let result = match frame.slot.take_operation() {
                Some(Ok(operation)) => operation.run(
                    life, database.as_deref(), &mut lease,
                    #[cfg(feature = "service-runtime-http-client")]
                    &mut http,
                ).await,
                Some(Err(error)) => Err(error),
                None => {
                    web::request_checkpoint(life).await?;
                    Ok(Outcome::Unit)
                }
            };
            // Pending driver work is drained or the session is retired before
            // cancelling or reentering the generated frame.
            if matches!(result, Err(Fault::PostgresCommitUnknown)) && life.is_disconnected() {
                eprintln!("Native PostgreSQL request disconnected with an unknown commit outcome");
            }
            if matches!(result, Err(Fault::ServiceCancelled)) || life.is_disconnected() {
                return Err(TransportError::Closed);
            }
            status = frame.resume(ticket, result)?;
        }
        Ok(status)
    }.await;
    lease.finish().await;
    let status = result?;
    #[cfg(feature = "service-runtime-http-client")]
    if status == Fault::ServiceHttpDynamic as i32 {
        let (code, payload) = http.take_fault().ok_or_else(|| protocol("missing dynamic HTTP exception detail"))?;
        let mut output = frame.slot.take_output();
        return Ok(match operation::body(payload) {
            Ok(body) => {
                output.set_dynamic_http(code, body);
                (status, output)
            }
            Err(fault) => (fault as i32, output),
        });
    }
    Ok((status, frame.slot.take_output()))
}

#[cfg(test)]
mod coroutine_tests {
    use super::*;

    #[derive(Default)]
    struct CallbackTrace {
        resumes: usize,
        returned: usize,
        cancelled: usize,
    }

    struct RetainedPointers {
        slot: *mut CoroutineSlot,
        result: *mut u64,
        cancelled: *const u8,
    }

    unsafe extern "C" fn retaining_callback(
        output: *mut OutputSlot,
        input: *const InputSlot,
        module: *mut c_void,
        _app: *mut c_void,
        _request: *mut c_void,
    ) -> i32 {
        let slot = output.cast::<CoroutineSlot>();
        unsafe {
            if !input.is_null() {
                assert!((*slot).continuation.is_null());
                let frame = Box::new(RetainedPointers {
                    slot,
                    result: &raw mut (*slot).output.bits,
                    cancelled: &raw const (*slot).cancelled,
                });
                (*slot).continuation = Box::into_raw(frame).cast();
                return COROUTINE_PENDING;
            }

            let frame = (*slot).continuation.cast::<RetainedPointers>();
            assert_eq!((*frame).slot, slot);
            // Read and write through the pointers saved by the first call.
            *(*frame).result += 1;
            let cancelled = *(*frame).cancelled != 0;
            let trace = &mut *module.cast::<CallbackTrace>();
            trace.resumes += 1;
            if !cancelled && trace.resumes < 3 {
                return COROUTINE_PENDING;
            }

            (*slot).continuation = ptr::null_mut();
            drop(Box::from_raw(frame));
            if cancelled {
                trace.cancelled += 1;
                crate::hir::Fault::ServiceCancelled as i32
            } else {
                trace.returned += 1;
                0
            }
        }
    }

    #[test]
    fn native_slot_retains_first_call_pointers_through_resume_and_cancel() {
        for cancel_after in [None, Some(0), Some(1), Some(2)] {
            let mut trace = CallbackTrace::default();
            let application = Arc::new(Mutex::new(Application {
                app: State { handle: ptr::null_mut(), drop: None },
                module: State { handle: (&raw mut trace).cast(), drop: None },
                gate: SequentialGate::default(),
                database: None,
            }));
            let mut request = CoroutineRequest {
                slot: OwnedCoroutineSlot::default(),
                packet: Box::default(),
                application: &application,
                resources: &None,
                scopes: (true, false),
                callback: retaining_callback,
                body_drop: None,
                resume: ResumeGate::new(),
            };
            assert_eq!(request.step(true), COROUTINE_PENDING);
            let mut previous = None;
            for _ in 0..cancel_after.unwrap_or(2) {
                let ticket = request.resume.suspend();
                if let Some(stale) = previous {
                    assert!(request.resume(stale, Ok(Outcome::Bytes(vec![99]))).is_err());
                    assert!(unsafe { (*request.slot.0.as_ptr()).operation.result.owner.is_null() });
                }
                assert_eq!(request.resume(ticket, Ok(Outcome::Unit)).unwrap(), COROUTINE_PENDING);
                previous = Some(ticket);
            }

            if let Some(waiting) = cancel_after {
                drop(request);
                assert_eq!((trace.resumes, trace.returned, trace.cancelled), (waiting + 1, 0, 1));
            } else {
                let ticket = request.resume.suspend();
                assert_eq!(request.resume(ticket, Ok(Outcome::Unit)).unwrap(), 0);
                assert_eq!(request.slot.take_output().bits, 3);
                drop(request);
                assert_eq!((trace.resumes, trace.returned, trace.cancelled), (3, 1, 0));
            }
        }
    }

    #[test]
    fn tickets_are_request_scoped_and_one_shot() {
        let mut first = ResumeGate::new();
        let mut second = ResumeGate::new();
        let old = first.suspend();
        let unrelated = second.suspend();
        assert!(!first.take(unrelated));
        assert!(first.take(old));
        assert!(!first.take(old));
        let current = first.suspend();
        assert!(!first.take(old));
        assert!(first.take(current));
        assert!(second.take(unrelated));
    }
}

fn server_failure<const WRAPPED: bool>(
    boundary: Option<&mut Boundary<'_>>,
    default: TransportResult<Reply>,
) -> TransportResult<Reply> {
    if WRAPPED && let Some(boundary) = boundary && let Some(response) = boundary.handle(Failure::Server) {
        return response;
    }
    default
}

fn route_reply<const WRAPPED: bool>(
    route: &RuntimeEntry,
    symbols: &RouteSymbols,
    result: Result<(i32, OutputSlot), Rejection>,
    boundary: Option<&mut Boundary<'_>>,
) -> TransportResult<Reply> {
    #[cfg(feature = "service-runtime-http-client")]
    let result = match result {
        Ok((status, output)) if status == Fault::ServiceHttpDynamic as i32 => {
            let code = output.bits as u16;
            let owner = Body { slot: output, release: drop_dynamic_http };
            if WRAPPED && let Some(boundary) = boundary
                && let Some(response) = boundary.handle(Failure::EndpointHttp(code)) {
                return response;
            }
            let headers: &[(&str, &[u8])] = if matches!(code, 204 | 304) { &[] }
                else { &[("content-type", b"application/json")] };
            return web::owned_transport_response(code, owner, headers);
        }
        other => other,
    };
    if WRAPPED && let Some(boundary) = boundary {
        let failure = match &result {
            Ok((0, _)) => None,
            Ok((status, output)) if *status == Fault::ServiceHttp as i32 => {
                Some(Failure::EndpointHttp(route.http_exception_status(output).map_err(protocol)?))
            }
            Ok(_) => Some(Failure::Server),
            Err(rejection) if rejection.status == Some(422) => Some(Failure::Validation),
            Err(rejection) if rejection.status == Some(400) => Some(Failure::FrameworkHttp(400)),
            Err(_) => None,
        };
        if let Some(response) = failure.and_then(|failure| boundary.handle(failure)) {
            return response;
        }
    }
    let response = match result {
        Ok((0, output)) if *route.result() == Ty::Bytes => {
            let owner = Body {
                slot: output,
                release: symbols.body_drop.ok_or_else(|| protocol("missing compiled response destructor"))?,
            };
            return web::owned_transport_response(route.response_status(), owner, &[("content-type", b"application/json")]);
        }
        Ok((status, _)) if status == Fault::PostgresCommitUnknown as i32 => {
            return web::buffered_transport_response(
                500,
                br#"{"detail":"PostgreSQL commit outcome is unknown"}"#.to_vec(),
                &[("content-type", b"application/json")],
            );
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

fn dispatch_error<const WRAPPED: bool>(
    missing: Dispatch<'_>,
    request: RequestRef<'_>,
    boundary: Option<&mut Boundary<'_>>,
) -> TransportResult<Reply> {
    if WRAPPED && let Some(boundary) = boundary {
        let status = match &missing {
            Dispatch::MethodNotAllowed(_) => Some(405),
            Dispatch::NotFound => Some(404),
            _ => None,
        };
        if let Some(response) = status.and_then(|status| boundary.handle(Failure::FrameworkHttp(status))) {
            return response;
        }
    }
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

fn redirect(request: RequestRef<'_>) -> TransportResult<Reply> {
    let address = request.server().to_string();
    let authority = request.header("host").unwrap_or(address.as_bytes());
    let mut location = b"http://".to_vec();
    location.extend_from_slice(authority);
    let path = request.raw_path();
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
    let query = request.query();
    if !query.is_empty() {
        location.push(b'?');
        location.extend_from_slice(query);
    }
    web::buffered_transport_response(307, Vec::new(), &[("location", &location)])
}

enum ServeError {
    Bind(String),
    Runtime(String),
}

impl From<String> for ServeError {
    fn from(error: String) -> Self {
        Self::Runtime(error)
    }
}

impl From<&str> for ServeError {
    fn from(error: &str) -> Self {
        error.to_owned().into()
    }
}

fn serve<const WRAPPED: bool>(
    table: ServiceTable,
    callbacks: Vec<RouteSymbols>,
    address: SocketAddrV4,
    pipeline: Option<Pipeline>,
) -> Result<(), ServeError> {
    let extra = if table.lifespan.is_some() { 2 } else { 0 };
    let mut entries = table.routes.iter().chain(table.lifespan.iter().flatten());
    let coroutines = entries.clone().any(|route| route.entry.coroutine);
    let external_io = entries.clone().any(|route| route.entry.external_io);
    let http_client = entries.clone().any(|route| route.entry.http_client);
    let postgres_rows = entries.clone().any(|route| route.entry.postgres_rows);
    let postgresql = entries.any(|route| route.entry.postgresql);
    if postgresql && !cfg!(feature = "service-runtime") {
        return Err("compiled service requires its PostgreSQL Native host".into());
    }
    if external_io && !cfg!(feature = "service-runtime-io") {
        return Err("compiled service requires its external I/O Native host".into());
    }
    if http_client && (!cfg!(feature = "service-runtime-http-client") || postgresql) {
        return Err("compiled service requires its external HTTP Native host".into());
    }
    let async_lifespan = table.lifespan.as_ref().is_some_and(|phases| phases.iter().any(|route| route.entry.coroutine));
    let abi = if http_client {
        HTTP_CLIENT_SERVICE_TABLE_ABI
    } else if postgres_rows {
        POSTGRES_ROWS_SERVICE_TABLE_ABI
    } else if postgresql {
        POSTGRES_SERVICE_TABLE_ABI
    } else if external_io {
        EXTERNAL_IO_SERVICE_TABLE_ABI
    } else if coroutines {
        COROUTINE_SERVICE_TABLE_ABI
    } else if extra != 0 {
        LIFESPAN_SERVICE_TABLE_ABI
    } else {
        SERVICE_TABLE_ABI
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
            || (route.entry.external_io && !route.entry.coroutine)
            || (route.entry.http_client && !route.entry.external_io)
            || (route.entry.dependencies_on_invalid != symbols.dependencies.is_some())
            || route.entry.request_cleanup != symbols.request_cleanup.is_some()
            || route.entry.request_cleanup != symbols.request_new.is_some()
            || route.entry.request_cleanup != symbols.request_drop.is_some()
            || ((route.entry.request_cleanup || route.entry.coroutine) && route.entry.initial_yields() != 0)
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
        database: postgresql.then(|| Arc::new(postgres::Database::default())),
    }));
    let checkpoints = coroutines || table.routes.iter().any(|route| route.entry.initial_yields() != 0);
    let service = Arc::new((table, patterns, callbacks, state));
    if !async_lifespan && let Some([start, _]) = &service.0.lifespan {
        invoke_lifespan("startup", &start.entry, &service.2[service.0.routes.len()], &service.3)?;
    }
    let dispatch = Arc::clone(&service);
    let handler = if WRAPPED {
        let pipeline = pipeline.ok_or("compiled service is missing its middleware plan")?;
        let pipeline = Arc::new(pipeline);
        if checkpoints {
            TransportHandler::new(move |request| {
                let service = Arc::clone(&dispatch);
                let pipeline = Arc::clone(&pipeline);
                async move {
                    let (table, patterns, callbacks, state) = service.as_ref();
                    let view = request.borrowed();
                    match pipeline.enter(view) {
                        Entrance::Continue => {
                            let mut boundary = Boundary::new(&pipeline);
                            let result = table.dispatch::<true>(patterns, callbacks, state, request.clone(), Some(&mut boundary)).await;
                            if boundary.unhandled { result } else { pipeline.leave(view, result, None) }
                        }
                        Entrance::ShortCircuit(index, reply) => pipeline.leave(view, reply, Some(index)),
                        Entrance::ServerFailure => pipeline.server_failure(),
                    }
                }
            }).with_shared_request_body()
        } else {
            TransportHandler::immediate_ref(move |request| {
                let (table, patterns, callbacks, state) = dispatch.as_ref();
                match pipeline.enter(request) {
                    Entrance::Continue => {
                        let mut boundary = Boundary::new(&pipeline);
                        let result = table.dispatch_immediate::<true>(patterns, callbacks, state, request, Some(&mut boundary));
                        if boundary.unhandled { result } else { pipeline.leave(request, result, None) }
                    }
                    Entrance::ShortCircuit(index, reply) => pipeline.leave(request, reply, Some(index)),
                    Entrance::ServerFailure => pipeline.server_failure(),
                }
            })
        }
    } else if checkpoints {
        TransportHandler::new(move |request| {
            let service = Arc::clone(&dispatch);
            async move {
                let (table, patterns, callbacks, state) = service.as_ref();
                table.dispatch::<false>(patterns, callbacks, state, request, None).await
            }
        }).with_shared_request_body()
    } else {
        TransportHandler::immediate_ref(move |request| {
            let (table, patterns, callbacks, state) = dispatch.as_ref();
            table.dispatch_immediate::<false>(patterns, callbacks, state, request, None)
        })
    };
    let handler = if postgresql {
        handler.with_async_request_cleanup()
    } else if external_io {
        handler.with_shutdown_cancellation()
    } else {
        handler
    };
    let open_listener = || {
        let listener = web::listen::bind(address)?;
        let address = web::listener_address(listener.clone()).map_err(|error| error.to_string())?;
        eprintln!("Python2LLVM service listening {address}");
        Ok(listener)
    };
    if async_lifespan {
        return web::serve_fastapi_with_lifespan(handler, 0, 1 << 20, |phase, life| {
            let service = &service;
            async move {
                let [start, stop] = service.0.lifespan.as_ref().expect("known lifespan");
                let (index, entry, label) = match phase {
                    web::ServicePhase::Startup => (0, &start.entry, "startup"),
                    web::ServicePhase::Shutdown => (1, &stop.entry, "shutdown"),
                };
                let symbols = &service.2[service.0.routes.len() + index];
                let scope = if index == 0 { Scope::Startup } else { Scope::Shutdown };
                let result = if entry.coroutine {
                    invoke_async_lifespan(entry, symbols, &service.3, &life, scope).await
                } else {
                    invoke_lifespan(label, entry, symbols, &service.3).map_err(protocol)
                };
                if postgresql && (index == 1 || result.is_err() || life.is_disconnected()) {
                    let database = service.3.lock().map_err(|_| protocol("Native service executor is poisoned"))?.database.clone();
                    if let Some(database) = database {
                        let closed = database.close(tokio::time::Instant::now() + std::time::Duration::from_secs(1)).await;
                        return result.and_then(|()| closed.map_err(|fault| protocol(format!("PostgreSQL shutdown failed ({})", fault as i32))));
                    }
                }
                result
            }
        }, open_listener)
        .map(|_| ())
        .map_err(|error| match error {
            web::LifespanServeError::Bind(message) => ServeError::Bind(message),
            web::LifespanServeError::Runtime(error) => ServeError::Runtime(error.to_string()),
        });
    }
    let result = open_listener().map_err(ServeError::Bind).and_then(|listener| {
        web::serve_fastapi_transport(listener, handler, 0, 1 << 20)
            .map(|_| ())
            .map_err(|error| ServeError::Runtime(error.to_string()))
    });
    if let Some([_, stop]) = &service.0.lifespan
        && let Err(error) = invoke_lifespan(
            "shutdown", &stop.entry, &service.2[service.0.routes.len() + 1], &service.3,
        )
    {
        eprintln!("{error}");
    }
    result
}

fn lifespan_view() -> RequestView<'static> {
    RequestView {
        path: PathValues::Captures(&[]), query: b"", headers: RequestHeaders::Pairs(&[]), content_type: None, body: &[],
    }
}

async fn invoke_async_lifespan(
    entry: &RuntimeEntry, symbols: &RouteSymbols, state: &Arc<Mutex<Application>>,
    life: &web::RequestLife, scope: Scope,
) -> TransportResult<()> {
    if life.is_disconnected() {
        return Err(TransportError::Closed);
    }
    if entry.result() != &Ty::None || entry.initial_yields() != 0 || symbols.dependencies.is_some()
        || symbols.request_new.is_some() || symbols.request_cleanup.is_some()
    {
        return Err(protocol("invalid Native coroutine lifespan callback"));
    }
    let callback = symbols.call.ok_or_else(|| protocol("missing Native coroutine lifespan callback"))?;
    let bound = entry.bind_coroutine(lifespan_view()).map_err(|_| protocol("Native lifespan input rejected"))?;
    let packet = entry.pack_request(Some(&bound), Some(PathValues::Captures(&[])))
        .map_err(|_| protocol("Native lifespan input layout rejected"))?;
    let (status, _) = drive_coroutine(CoroutineRequest {
        slot: OwnedCoroutineSlot::default(), packet: Box::new(packet), application: state, resources: &None,
        scopes: entry.state_scopes(), callback, body_drop: None, resume: ResumeGate::new(),
    }, life, entry.postgresql, scope).await?;
    if status == 0 { Ok(()) } else { Err(protocol(format!("Native lifespan failed ({status})"))) }
}

fn invoke_lifespan(
    phase: &str,
    entry: &RuntimeEntry,
    symbols: &RouteSymbols,
    state: &Mutex<Application>,
) -> Result<(), String> {
    if entry.result() != &Ty::None || entry.initial_yields() != 0 || entry.coroutine || symbols.dependencies.is_some() {
        return Err(format!("invalid Native lifespan {phase} callback"));
    }
    let callback = symbols.call.ok_or_else(|| format!("missing Native lifespan {phase} callback"))?;
    let state = state.lock().map_err(|_| "Native service executor is poisoned".to_owned())?;
    let view = lifespan_view();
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
/// argc and argv must describe the process argument vector.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyr_service_run(
    argc: i32,
    argv: *const *const c_char,
    callbacks: *const RouteSymbols,
    count: usize,
    metadata: *const u8,
    length: usize,
) -> i32 {
    unsafe { run::<false>(argc, argv, callbacks, count, metadata, length) }
}

/// # Safety
/// The arguments follow the same compiler-owned slice and argv contract as
/// pyr_service_run, with a verified middleware plan in the table.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pyr_service_run_middleware(
    argc: i32,
    argv: *const *const c_char,
    callbacks: *const RouteSymbols,
    count: usize,
    metadata: *const u8,
    length: usize,
) -> i32 {
    unsafe { run::<true>(argc, argv, callbacks, count, metadata, length) }
}

unsafe fn run<const WRAPPED: bool>(
    argc: i32,
    argv: *const *const c_char,
    callbacks: *const RouteSymbols,
    count: usize,
    metadata: *const u8,
    length: usize,
) -> i32 {
    let address = match unsafe { web::listen::from_argv(argc, argv) } {
        Ok(address) => address,
        Err(error) => {
            eprintln!("service: {error}\n{}", web::listen::USAGE);
            return 2;
        }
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
    if !matches!(table.abi, SERVICE_TABLE_ABI | LIFESPAN_SERVICE_TABLE_ABI
        | COROUTINE_SERVICE_TABLE_ABI | EXTERNAL_IO_SERVICE_TABLE_ABI | HTTP_CLIENT_SERVICE_TABLE_ABI
        | POSTGRES_SERVICE_TABLE_ABI | POSTGRES_ROWS_SERVICE_TABLE_ABI)
    {
        eprintln!("compiled service table is incompatible with its Native host");
        return 3;
    }
    if table.requires_disabled_dotenv && !std::env::var("PYTHON_DOTENV_DISABLED").is_ok_and(|value| {
        ["1", "true", "t", "yes", "y"].iter().any(|truthy| value.eq_ignore_ascii_case(truthy))
    }) {
        eprintln!("Native service requires PYTHON_DOTENV_DISABLED=1 for its disabled dotenv profile");
        return 3;
    }
    let callbacks = unsafe { slice::from_raw_parts(callbacks, count) }.to_vec();
    // The generated C entry does not run Rust's process startup. A peer
    // reset must fail its own send without terminating the listener.
    if unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) } == libc::SIG_ERR {
        eprintln!("could not configure Native HTTP socket signal handling");
        return 3;
    }
    let pipeline = if WRAPPED {
        #[derive(Deserialize)]
        struct MiddlewareTable {
            middleware: crate::hir::service::middleware::MiddlewarePlan,
        }
        let pipeline = serde_json::from_slice::<MiddlewareTable>(metadata)
            .map_err(|error| error.to_string())
            .and_then(|table| Pipeline::new(table.middleware));
        match pipeline {
            Ok(pipeline) => Some(pipeline),
            Err(error) => {
                eprintln!("invalid compiled middleware: {error}");
                return 3;
            }
        }
    } else {
        None
    };
    let result = serve::<WRAPPED>(table, callbacks, address, pipeline);
    match result {
        Ok(()) => 0,
        Err(error) => {
            let (code, detail) = match error {
                ServeError::Bind(detail) => (1, detail),
                ServeError::Runtime(detail) => (3, detail),
            };
            eprintln!("{detail}");
            code
        }
    }
}
