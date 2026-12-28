use crate::session::{HeadPort, Kind, Phase, Session};
use crate::*;
use pyrustc_web_compat_runtime::*;
use pyrustc_web_runtime as web;
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot};
use tokio::task::{JoinSet, LocalSet};

// Collect after allocation pressure at request safepoints. Sparse traffic
// gets an idle sweep so that request cycles don't wait for more allocations.
const REQUEST_GC_ALLOCATIONS: usize = 8_192;
const REQUEST_GC_IDLE: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Interface {
    Asgi,
    Wsgi,
    FastApiReference,
}
impl Interface {
    pub(crate) fn is_asgi(self) -> bool {
        self != Self::Wsgi
    }
}
struct Job {
    request: web::Request,
    head: HeadPort,
}

type TransportPlan = Arc<dyn Fn(&web::Request) -> Option<web::TransportResult<web::Reply>> + Send + Sync>;

fn planned_reply<P: web::NativeRequestPlan>(
    plan: &P,
    request: &web::Request,
    max_response_bytes: usize,
) -> Option<web::TransportResult<web::Reply>> {
    let args = plan.select(request)?;
    let region = web::RequestRegion::default();
    Some(plan.execute(web::NativeCallFrame { region: &region, args }).and_then(|response| {
        if web::response_body_len(&response) > max_response_bytes {
            return Err(web::TransportError::Protocol("response exceeds configured byte limit".into()));
        }
        Ok(web::Reply::Buffered(response))
    }))
}

struct NoNativePlan;

impl web::NativeRequestPlan for NoNativePlan {
    type Input<'request> = std::convert::Infallible;

    fn select<'request>(&'request self, _: &'request web::Request) -> Option<Self::Input<'request>> {
        None
    }

    fn execute<'request>(
        &'request self,
        frame: web::NativeCallFrame<'_, Self::Input<'request>>,
    ) -> web::TransportResult<web::Response> {
        match frame.args {}
    }
}

struct Server {
    heap: Heap,
    module: ObjectHandle,
    app: Value,
    config: ServerConfig,
    interface: Interface,
    shared: ObjectHandle,
    context: ObjectHandle,
    sessions: RefCell<Vec<Weak<Session>>>,
    error: RefCell<Option<CapturedFlow>>,
    trace_gc: bool,
    trace_heap_memory: bool,
    memory_collection_seen: Cell<bool>,
    trace_activity: bool,
    trace_phases: bool,
    profile_sequence: Cell<u64>,
    _roots: Vec<RootGuard>,
}
impl Server {
    fn trace_arena(&self, safepoint: &str, collected: Option<(Collection, Duration)>) {
        if !self.trace_gc {
            return;
        }
        let Ok(stats) = self.heap.arena_stats() else {
            return;
        };
        let collection = if let Some((collection, elapsed)) = collected {
            format!(
                " elapsed_ms={:.3} before={} live={} reclaimed={}",
                elapsed.as_secs_f64() * 1_000.0,
                collection.before,
                collection.retained,
                collection.reclaimed
            )
        } else {
            String::new()
        };
        eprintln!(
            "pyrustc_web_gc safepoint={safepoint} slots={} capacity={} free={} slot_bytes={}{}",
            stats.slots, stats.capacity, stats.free, stats.slot_bytes, collection
        );
    }

    fn collect_garbage(&self, safepoint: &str, minimum: usize) {
        let started = self.trace_gc.then(Instant::now);
        if let Ok(Some(collected)) = self.heap.collect_if_allocated(minimum) {
            if let Some(started) = started {
                self.trace_arena(safepoint, Some((collected, started.elapsed())));
            }
            if self.trace_heap_memory {
                let first = !self.memory_collection_seen.replace(true);
                if first || matches!(safepoint, "idle" | "drain") {
                    self.trace_memory(if first { "first_collection" } else { safepoint });
                }
            }
        }
        self.trace_activity(safepoint);
    }

    fn trace_memory(&self, point: &str) {
        if self.trace_heap_memory {
            let _ = self.heap.trace_memory_profile(point);
        }
    }

    fn trace_activity(&self, safepoint: &str) {
        if self.trace_activity && let Ok(Some(activity)) = self.heap.activity_counters() {
            eprintln!(
                "pyrustc_web_activity scope=heap_total safepoint={safepoint} object_allocations={} root_registrations={} frame_pins={} collection_calls={}",
                activity.object_allocations, activity.root_registrations, activity.frame_pins, activity.collection_calls,
            );
        }
    }

    fn trace_phases(&self, point: &str) {
        if !self.trace_phases { return }
        let Ok(rows) = self.heap.request_profile_snapshot() else { return };
        let _phase = self.heap.request_phase(RequestPhase::Reporting);
        let sequence = self.profile_sequence.get();
        self.profile_sequence.set(sequence + 1);
        for (phase, m) in rows {
            eprintln!(
                "pyrustc_web_phase point={point} seq={sequence} phase={} cpu_ns={} allocations={} roots={} object_roots={} call_root_slots={} pins={} frames={} handle_checks={} dynamic_calls={} rooted_value_copies={} compat_to_json={} json_to_compat={} collections={} marked={} queued_edges={} native_boundary_attempts={} native_boundary_completed={} native_unboxed_values={} native_boxed_values={} native_record_writes={} native_projection_completed={} native_projection_field_reads={}",
                phase.name(), m.cpu_ns, m.object_allocations, m.root_registrations, m.object_roots, m.call_root_slots,
                m.frame_pins, m.frames, m.handle_checks, m.dynamic_calls, m.rooted_value_copies,
                m.compat_to_json, m.json_to_compat, m.collections, m.marked_objects, m.queued_edges,
                m.native_boundary_attempts, m.native_boundary_completed, m.native_unboxed_values,
                m.native_boxed_values, m.native_record_writes,
                m.native_projection_completed, m.native_projection_field_reads,
            );
        }
    }

    fn record_session(&self, session: &Session, error: RuntimeError) {
        // Rendering can call a source exception's __str__. Its executor
        // context must be the same as the application that raised it.
        if self
            .heap
            .context_scope(session.context, |_| {
                self.record(error.clone());
                Ok(())
            })
            .is_err()
        {
            self.record(error);
        }
    }
    fn record(&self, error: RuntimeError) {
        if self.error.borrow().is_none() {
            if let Ok(captured) = self
                .heap
                .native_host_scope(|heap| CapturedFlow::new(heap, Err(error.clone())))
            {
                *self.error.borrow_mut() = Some(captured);
            }
        } else if let RuntimeError::Raised(exception) = &error {
            let _ = self.heap.clear_exception(*exception);
        }
        if let Ok(text) = self
            .heap
            .native_host_scope(|heap| Ok(heap.render_error(&error)))
        {
            eprintln!("{text}");
        }
    }
    fn session(
        &self,
        request: Option<web::Request>,
        head: Option<HeadPort>,
        kind: Kind,
    ) -> RuntimeResult<Rc<Session>> {
        let _phase = self.heap.request_phase(RequestPhase::AsgiReceive);
        let (scope, context) = self.heap.native_host_scope(|heap| {
            let scope = if kind == Kind::Wsgi {
                crate::wsgi::environ(
                    heap,
                    request
                        .as_ref()
                        .ok_or_else(|| protocol_error("WSGI has no request"))?,
                )
            } else {
                crate::asgi::scope(heap, request.as_ref(), self.shared, self.interface == Interface::FastApiReference)
            }?;
            Ok((scope, heap.context_copy(self.context)?))
        })?;
        let session = Session::new(
            &self.heap,
            self.module,
            scope,
            context,
            kind,
            request,
            head,
            self.config.clone(),
        )?;
        session.state.borrow_mut().track_transport_closed =
            kind == Kind::Http && self.interface == Interface::FastApiReference;
        {
            let mut sessions = self.sessions.borrow_mut();
            sessions.retain(|s| s.strong_count() != 0);
            sessions.push(Rc::downgrade(&session));
        }
        Ok(session)
    }
    // Returns true when the compatibility runtime handled the request and
    // the owner loop should consider an idle collection.
    async fn request<P: web::NativeRequestPlan>(self: Rc<Self>, job: Job, plan: Rc<P>) -> bool {
        if job.head.is_closed() {
            return false;
        }
        if let Some(reply) = planned_reply(plan.as_ref(), &job.request, self.config.max_response_bytes) {
            let outcome = if reply.is_ok() { "completed" } else { "error" };
            let _ = job.head.send(reply);
            if self.trace_phases {
                eprintln!("pyrustc_web_execution path=native outcome={outcome}");
            }
            self.trace_phases("request_end");
            return false;
        }
        let kind = if self.interface.is_asgi() {
            Kind::Http
        } else {
            Kind::Wsgi
        };
        let session = match self.session(Some(job.request), Some(job.head), kind) {
            Ok(session) => session,
            Err(error) => {
                self.record(error);
                return true;
            }
        };
        let result = if kind == Kind::Http {
            run_asgi(&session, self.app.clone()).await
        } else {
            crate::wsgi::run(&session, self.app.clone()).await
        };
        match result {
            Ok(()) => {
                let disconnected = session
                    .request
                    .as_ref()
                    .is_some_and(|request| web::request_life(request).is_disconnected());
                if session.has_pending_io() {
                    let error = protocol_error(
                        "application returned with an unawaited native receive/send operation",
                    );
                    session.abort(error.to_string());
                    self.record_session(&session, error);
                } else if !session.state.borrow().final_body && !disconnected {
                    let error =
                        protocol_error("application returned before completing its HTTP response");
                    session.abort(error.to_string());
                    self.record_session(&session, error);
                }
            }
            Err(error) => {
                if self.interface == Interface::FastApiReference && session.is_transport_closed(&error) {
                    if let RuntimeError::Raised(exception) = error {
                        let _ = self.heap.clear_exception(exception);
                    }
                } else {
                    let text = session
                        .heap_step(|heap| Ok(heap.render_error(&error)))
                        .unwrap_or_else(|_| error.to_string());
                    session.abort(text);
                    self.record_session(&session, error);
                }
            }
        }
        session.retire();
        drop(session);
        self.collect_garbage("pressure", REQUEST_GC_ALLOCATIONS);
        self.trace_phases("request_end");
        true
    }
    async fn lifespan(
        self: Rc<Self>,
    ) -> RuntimeResult<(Rc<Session>, tokio::task::JoinHandle<RuntimeResult<()>>)> {
        let session = self.session(None, None, Kind::Lifespan)?;
        let driver = session.clone();
        let app = self.app.clone();
        let handle = tokio::task::spawn_local(async move {
            let result = run_asgi(&driver, app).await;
            if let Err(error) = &result {
                let message = driver
                    .heap_step(|heap| Ok(heap.render_error(error)))
                    .unwrap_or_else(|_| error.to_string());
                driver.state.borrow_mut().lifespan_error = Some(message);
            }
            driver.state.borrow_mut().retired = true;
            driver.changed.notify_waiters();
            result
        });
        let started = tokio::time::timeout(
            self.config.shutdown_timeout,
            wait_phase(&session, Phase::Running),
        )
        .await;
        match started {
            Ok(Ok(())) => Ok((session, handle)),
            other => {
                handle.abort();
                let ended = handle.await;
                session.retire();
                Err(match ended {
                    Ok(Err(error)) => error,
                    _ => match other {
                        Ok(Err(error)) => error,
                        _ => protocol_error("ASGI lifespan startup timed out"),
                    },
                })
            }
        }
    }
}
async fn wait_phase(session: &Session, phase: Phase) -> RuntimeResult<()> {
    loop {
        let changed = session.changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        let (current, retired, message) = {
            let state = session.state.borrow();
            (state.phase, state.retired, state.lifespan_error.clone())
        };
        if current == phase {
            return Ok(());
        }
        if current == Phase::Failed || retired {
            return Err(protocol_error(message.unwrap_or_else(|| {
                "ASGI lifespan ended without the required acknowledgement".into()
            })));
        }
        changed.await;
    }
}

/// Entry from the owner's native callback. Only the HTTP transport moves to
/// another thread; every application/iterator/coroutine step stays here.
pub fn serve(
    heap: &Heap,
    module: ObjectHandle,
    app: Value,
    config: ServerConfig,
    interface: Interface,
) -> RuntimeResult<i64> {
    serve_with_plan(heap, module, app, config, interface, NoNativePlan, None)
}

/// Runs the original ASGI application and its lifespan, admitting requests to
/// a validated, immutable native plan before materializing their ASGI scope.
pub fn serve_asgi_with_native_plan(
    heap: &Heap,
    module: ObjectHandle,
    app: Value,
    config: ServerConfig,
    plan: impl web::NativeRequestPlan,
) -> RuntimeResult<i64> {
    serve_with_plan(heap, module, app, config, Interface::Asgi, plan, None)
}

/// A fully native plan can run on the transport thread. The Send + Sync bound
/// keeps the owner-thread compatibility heap out of the admitted path.
pub fn serve_asgi_with_transport_plan(
    heap: &Heap,
    module: ObjectHandle,
    app: Value,
    config: ServerConfig,
    plan: impl web::NativeRequestPlan + Send + Sync,
) -> RuntimeResult<i64> {
    serve_transport_plan(heap, module, app, config, Interface::Asgi, plan)
}

#[cfg(pyrustc_reference_leaf)]
pub(crate) fn serve_fastapi_with_transport_plan(
    heap: &Heap,
    module: ObjectHandle,
    app: Value,
    config: ServerConfig,
    plan: impl web::NativeRequestPlan + Send + Sync,
) -> RuntimeResult<i64> {
    serve_transport_plan(heap, module, app, config, Interface::FastApiReference, plan)
}

fn serve_transport_plan(
    heap: &Heap,
    module: ObjectHandle,
    app: Value,
    config: ServerConfig,
    interface: Interface,
    plan: impl web::NativeRequestPlan + Send + Sync,
) -> RuntimeResult<i64> {
    let max_response_bytes = config.max_response_bytes;
    let transport: TransportPlan = Arc::new(move |request| planned_reply(&plan, request, max_response_bytes));
    serve_with_plan(heap, module, app, config, interface, NoNativePlan, Some(transport))
}

fn serve_with_plan<P: web::NativeRequestPlan>(
    heap: &Heap,
    module: ObjectHandle,
    app: Value,
    config: ServerConfig,
    interface: Interface,
    plan: P,
    transport_plan: Option<TransportPlan>,
) -> RuntimeResult<i64> {
    if tokio::runtime::Handle::try_current().is_ok() {
        return Err(protocol_error(
            "native HTTP serve cannot nest an active Tokio runtime",
        ));
    }
    let _backend = if interface.is_asgi() {
        crate::anyio_backend::begin(heap, module)?
    } else {
        None
    };
    let listener = web::bind_transport(&config.host, config.port).map_err(|error| {
        heap.native_host_scope(|heap| io_error(heap, error))
            .unwrap_or_else(|e| e)
    })?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| {
            heap.native_host_scope(|heap| io_error(heap, e))
                .unwrap_or_else(|e| e)
        })?;
    let roots = heap.native_host_scope(|heap| {
        let shared = heap.dict()?;
        let context = heap.copy_context()?;
        let context_handle = context.get()?.object().expect("copied context");
        Ok((
            shared,
            vec![
                heap.root(app.clone())?,
                heap.root(Value::Object(module))?,
                heap.root(Value::Object(shared))?,
                context,
            ],
            context_handle,
        ))
    })?;
    let trace_activity = std::env::var_os("PYRUSTC_TRACE_WEB_ACTIVITY").is_some_and(|value| value == "1");
    let trace_phases = std::env::var_os("PYRUSTC_TRACE_WEB_PHASES").is_some_and(|value| value == "1");
    if trace_activity {
        heap.enable_activity_counters()?;
    }
    if trace_phases {
        heap.enable_request_profile()?;
    }
    let server = Rc::new(Server {
        heap: heap.clone(),
        module,
        app,
        config: config.clone(),
        interface,
        shared: roots.0,
        context: roots.2,
        sessions: RefCell::new(vec![]),
        error: RefCell::new(None),
        trace_gc: std::env::var_os("PYRUSTC_TRACE_WEB_GC").is_some_and(|value| value == "1"),
        trace_heap_memory: std::env::var_os("PYRUSTC_TRACE_HEAP_MEMORY").is_some_and(|value| value == "1"),
        memory_collection_seen: Cell::new(false),
        trace_activity,
        trace_phases,
        profile_sequence: Cell::new(0),
        _roots: roots.1,
    });
    let plan = Rc::new(plan);
    LocalSet::new().block_on(&runtime,async move {
        server.trace_memory("before_lifespan");
        let lifespan=if interface.is_asgi()&&config.lifespan {Some(server.clone().lifespan().await?)}else{None};
        server.heap.finish_startup_allocation_profile()?;
        server.trace_memory("ready");
        server.trace_arena("ready", None);
        server.trace_activity("ready");
        server.trace_phases("ready");
        let(jobs,mut incoming)=mpsc::unbounded_channel::<Job>();
        let(done,mut completed)=oneshot::channel();
        let maximum=i64::try_from(config.max_requests).map_err(|_|protocol_error("request limit exceeds native range"))?;
        let body_limit=i64::try_from(config.max_body_bytes).map_err(|_|protocol_error("body limit exceeds native range"))?;
        let network=std::thread::spawn(move||{
            let handler=web::TransportHandler::new(move|request|{
                let reply = match transport_plan.as_ref().and_then(|plan| plan(&request)) {
                    Some(reply) => {
                        if trace_phases {
                            let outcome = if reply.is_ok() { "completed" } else { "error" };
                            eprintln!("pyrustc_web_execution path=transport_native outcome={outcome}");
                        }
                        Ok(reply)
                    }
                    None => {
                        let (head, reply) = oneshot::channel();
                        Err(jobs.send(Job { request, head }).map(|_| reply))
                    }
                };
                async move {
                    match reply {
                        Ok(replied) => replied,
                        Err(Ok(queued)) => queued.await.map_err(|_| web::TransportError::Closed)?,
                        Err(Err(_)) => Err(web::TransportError::Closed),
                    }
                }
            });
            let result=if interface==Interface::FastApiReference {
                web::serve_fastapi_transport(listener,handler,maximum,body_limit)
            }else{
                web::serve_transport(listener,handler,maximum,body_limit)
            }.map_err(|e|e.to_string());let _=done.send(result);
        });
        let mut tasks=JoinSet::new();
        let idle_collection = tokio::time::sleep(REQUEST_GC_IDLE);
        tokio::pin!(idle_collection);
        let mut idle_armed = false;
        let mut compatibility_since_idle = false;
        let network_result = loop {
            tokio::select! {
                result = &mut completed => {
                    break result.map_err(|_| protocol_error("HTTP transport stopped without a result"))?;
                }
                job = incoming.recv() => {
                    if let Some(job) = job {
                        idle_armed = false;
                        tasks.spawn_local(server.clone().request(job, plan.clone()));
                    }
                }
                finished = tasks.join_next(), if !tasks.is_empty() => {
                    match finished {
                        Some(Ok(used_compatibility)) => compatibility_since_idle |= used_compatibility,
                        Some(Err(error)) => {
                            compatibility_since_idle = true;
                            server.record(protocol_error(format!("native application task failed: {error}")));
                        }
                        None => {}
                    }
                    if tasks.is_empty() && compatibility_since_idle {
                        idle_collection.as_mut().reset(tokio::time::Instant::now() + REQUEST_GC_IDLE);
                        idle_armed = true;
                    }
                }
                () = &mut idle_collection, if idle_armed => {
                    idle_armed = false;
                    compatibility_since_idle = false;
                    server.collect_garbage("idle", 1);
                }
            }
        };
        drop(incoming);
        for session in server.sessions.borrow().iter().filter_map(Weak::upgrade) {if session.kind!=Kind::Lifespan {session.disconnect();}}
        let drained=tokio::time::timeout(config.shutdown_timeout,async{while let Some(result)=tasks.join_next().await {if let Err(error)=result {server.record(protocol_error(format!("native application task failed: {error}")));}}}).await;
        if drained.is_err(){tasks.abort_all();while tasks.join_next().await.is_some(){}server.record(protocol_error("native HTTP application shutdown timed out"));}
        server.collect_garbage("drain", 1);
        if let Some((session,mut handle))=lifespan {
            session.shutdown_lifespan();
            let stopped=tokio::time::timeout(config.shutdown_timeout,wait_phase(&session,Phase::Complete)).await;
            if !matches!(stopped,Ok(Ok(()))) {server.record_session(&session,protocol_error("ASGI lifespan shutdown failed or timed out"));handle.abort();}
            match tokio::time::timeout(config.shutdown_timeout,&mut handle).await {Ok(Ok(Ok(())))=>{},Ok(Ok(Err(error)))=>server.record_session(&session,error),_=>{handle.abort();server.record_session(&session,protocol_error("ASGI lifespan did not finish after shutdown"));}}
            session.retire();
        }
        network.join().map_err(|_|protocol_error("HTTP transport thread panicked"))?;
        server.trace_arena("stopped", None);
        server.trace_activity("stopped");
        server.trace_phases("stopped");
        let first_error=server.error.borrow().as_ref().and_then(CapturedFlow::error);
        if let Some(error)=first_error {return Err(server.heap.native_host_scope(|heap|heap.prepare_error(error))?);}
        network_result.map_err(protocol_error)
    })
}

async fn run_asgi(session: &Rc<Session>, app: Value) -> RuntimeResult<()> {
    crate::asgi_tasks::run_asgi(session.clone(), app).await
}
