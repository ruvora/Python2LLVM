use super::{Heap, NativeCodeMetadata, RuntimeError, RuntimeResult};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestPhase {
    Other,
    AsgiReceive,
    Middleware,
    Routing,
    RouteHandler,
    Dependencies,
    ParameterBinding,
    Validation,
    Endpoint,
    Serialization,
    AsgiSend,
    CompatibilityCall,
    GcMark,
    GcSweep,
    GcCallbacks,
    Reporting,
}

impl RequestPhase {
    const ALL: [Self; 16] = [
        Self::Other, Self::AsgiReceive, Self::Middleware, Self::Routing, Self::RouteHandler,
        Self::Dependencies, Self::ParameterBinding, Self::Validation, Self::Endpoint,
        Self::Serialization, Self::AsgiSend, Self::CompatibilityCall, Self::GcMark,
        Self::GcSweep, Self::GcCallbacks, Self::Reporting,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Other => "other",
            Self::AsgiReceive => "asgi_receive",
            Self::Middleware => "middleware",
            Self::Routing => "routing",
            Self::RouteHandler => "route_handler",
            Self::Dependencies => "dependencies",
            Self::ParameterBinding => "parameter_binding",
            Self::Validation => "validation",
            Self::Endpoint => "endpoint",
            Self::Serialization => "serialization",
            Self::AsgiSend => "asgi_send",
            Self::CompatibilityCall => "compatibility_call",
            Self::GcMark => "gc_mark",
            Self::GcSweep => "gc_sweep",
            Self::GcCallbacks => "gc_callbacks",
            Self::Reporting => "reporting",
        }
    }

    pub(super) fn from_code(code: &NativeCodeMetadata) -> Option<Self> {
        let file = code.filename.as_str();
        let qualname = code.qualname.as_str();
        let name = code.name.as_str();
        if file == "<native:pyrustc_web>" {
            return match name {
                "receive" => Some(Self::AsgiReceive),
                "send" => Some(Self::AsgiSend),
                _ => None,
            };
        }
        if file.ends_with("fastapi/routing.py") {
            return match name {
                "serialize_response" => Some(Self::Serialization),
                "run_endpoint_function" | "_run_sync_endpoint" => Some(Self::Endpoint),
                "app" if qualname.starts_with("get_request_handler.") => Some(Self::RouteHandler),
                _ => None,
            };
        }
        if file.ends_with("fastapi/dependencies/utils.py") {
            return match name {
                "solve_dependencies" => Some(Self::Dependencies),
                "request_params_to_args" | "request_body_to_args" | "_extract_form_body" => {
                    Some(Self::ParameterBinding)
                }
                "_validate_value_with_model_field" => Some(Self::Validation),
                _ => None,
            };
        }
        if file.ends_with("starlette/routing.py") && matches!(name, "app" | "matches" | "handle" | "__call__") {
            return Some(Self::Routing);
        }
        if file.contains("starlette/middleware/") {
            return Some(Self::Middleware);
        }
        if file.ends_with("fastapi_reference/app.py") && name == "request_middleware" {
            return Some(Self::Middleware);
        }
        None
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PhaseActivity {
    pub cpu_ns: u64,
    pub object_allocations: u64,
    pub root_registrations: u64,
    pub object_roots: u64,
    pub call_root_slots: u64,
    pub frame_pins: u64,
    pub frames: u64,
    pub handle_checks: u64,
    pub dynamic_calls: u64,
    pub rooted_value_copies: u64,
    pub lexical_value_copies: u64,
    pub binding_value_copies: u64,
    pub exact_positional_binds: u64,
    pub borrowed_integer_operations: u64,
    pub container_snapshot_values: u64,
    pub container_selected_values: u64,
    pub compat_to_json: u64,
    pub json_to_compat: u64,
    pub collections: u64,
    pub marked_objects: u64,
    pub queued_edges: u64,
    pub native_boundary_attempts: u64,
    pub native_boundary_completed: u64,
    pub native_unboxed_values: u64,
    pub native_boxed_values: u64,
    pub native_record_writes: u64,
    pub native_projection_completed: u64,
    pub native_projection_field_reads: u64,
}

pub(super) struct RequestProfile {
    active: Vec<(u64, RequestPhase)>,
    next_span: u64,
    last_ns: u64,
    totals: [PhaseActivity; RequestPhase::ALL.len()],
}

impl RequestProfile {
    fn new() -> Self {
        Self { active: Vec::new(), next_span: 0, last_ns: cpu_now_ns(), totals: Default::default() }
    }

    fn phase(&self) -> usize {
        self.active.last().map_or(RequestPhase::Other, |span| span.1) as usize
    }

    fn settle_cpu(&mut self) {
        let now = cpu_now_ns();
        let phase = self.phase();
        self.totals[phase].cpu_ns += now.saturating_sub(self.last_ns);
        self.last_ns = now;
    }

    pub(super) fn note(&mut self, record: impl FnOnce(&mut PhaseActivity)) {
        let phase = self.phase();
        record(&mut self.totals[phase]);
    }
}

/// A synchronous phase scope. Drop before yielding to the owner-thread scheduler.
pub struct RequestPhaseGuard(Option<(Rc<RefCell<RequestProfile>>, u64)>);

impl RequestPhaseGuard {
    pub(super) fn enter(profile: Option<&Rc<RefCell<RequestProfile>>>, phase: RequestPhase) -> Self {
        Self(profile.map(|profile| {
            let mut active = profile.borrow_mut();
            active.settle_cpu();
            let id = active.next_span;
            active.next_span += 1;
            active.active.push((id, phase));
            (profile.clone(), id)
        }))
    }

    pub(super) fn switch(&mut self, phase: RequestPhase) {
        if let Some((profile, id)) = &self.0 {
            let mut active = profile.borrow_mut();
            active.settle_cpu();
            if let Some(span) = active.active.iter_mut().rev().find(|span| span.0 == *id) {
                span.1 = phase;
            }
        }
    }
}

impl Drop for RequestPhaseGuard {
    fn drop(&mut self) {
        if let Some((profile, id)) = &self.0 {
            let mut active = profile.borrow_mut();
            active.settle_cpu();
            if active.active.last().is_some_and(|span| span.0 == *id) {
                active.active.pop();
            } else {
                active.active.retain(|span| span.0 != *id);
            }
        }
    }
}

impl Heap {
    pub fn enable_request_profile(&self) -> RuntimeResult<()> {
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        state.request_profile.get_or_insert_with(|| Rc::new(RefCell::new(RequestProfile::new())));
        Ok(())
    }

    pub fn request_phase(&self, phase: RequestPhase) -> RequestPhaseGuard {
        match self.state.try_borrow() {
            Ok(state) => RequestPhaseGuard::enter(state.request_profile.as_ref(), phase),
            Err(_) => RequestPhaseGuard(None),
        }
    }

    pub(crate) fn record_request_profile(&self, record: impl FnOnce(&mut PhaseActivity)) {
        if let Ok(state) = self.state.try_borrow() {
            state.record_request_profile(record);
        }
    }

    pub fn request_profile_snapshot(&self) -> RuntimeResult<Vec<(RequestPhase, PhaseActivity)>> {
        let state = self.state.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        let Some(profile) = &state.request_profile else { return Ok(Vec::new()) };
        let mut profile = profile.borrow_mut();
        profile.settle_cpu();
        Ok(RequestPhase::ALL.into_iter().zip(profile.totals).collect())
    }

    #[doc(hidden)]
    pub fn write_language_profile(&self) -> RuntimeResult<()> {
        let mut total = PhaseActivity::default();
        for (_, row) in self.request_profile_snapshot()? {
            total.dynamic_calls += row.dynamic_calls;
            total.frames += row.frames;
            total.native_boundary_attempts += row.native_boundary_attempts;
            total.native_boundary_completed += row.native_boundary_completed;
            total.native_unboxed_values += row.native_unboxed_values;
            total.native_boxed_values += row.native_boxed_values;
            total.native_record_writes += row.native_record_writes;
            total.native_projection_completed += row.native_projection_completed;
            total.native_projection_field_reads += row.native_projection_field_reads;
            total.object_allocations += row.object_allocations;
            total.root_registrations += row.root_registrations;
            total.handle_checks += row.handle_checks;
            total.rooted_value_copies += row.rooted_value_copies;
            total.lexical_value_copies += row.lexical_value_copies;
            total.binding_value_copies += row.binding_value_copies;
            total.exact_positional_binds += row.exact_positional_binds;
            total.borrowed_integer_operations += row.borrowed_integer_operations;
            total.container_snapshot_values += row.container_snapshot_values;
            total.container_selected_values += row.container_selected_values;
        }
        eprintln!(
            "pyrustc_language_profile allocations={} roots={} handle_checks={} rooted_value_copies={} lexical_value_copies={} binding_value_copies={} exact_positional_binds={} borrowed_integer_operations={} container_snapshot_values={} container_selected_values={} dynamic_calls={} frames={} native_boundary_attempts={} native_boundary_completed={} native_unboxed_values={} native_boxed_values={} native_record_writes={} native_projection_completed={} native_projection_field_reads={}",
            total.object_allocations, total.root_registrations, total.handle_checks, total.rooted_value_copies,
            total.lexical_value_copies, total.binding_value_copies, total.exact_positional_binds, total.borrowed_integer_operations,
            total.container_snapshot_values, total.container_selected_values, total.dynamic_calls, total.frames,
            total.native_boundary_attempts, total.native_boundary_completed, total.native_unboxed_values,
            total.native_boxed_values, total.native_record_writes,
            total.native_projection_completed, total.native_projection_field_reads,
        );
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn cpu_now_ns() -> u64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // CLOCK_THREAD_CPUTIME_ID writes a timespec for the calling thread.
    let result = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    if result == 0 {
        time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64
    } else {
        0
    }
}

// Counts are still available elsewhere. CPU values are only reported on Linux.
#[cfg(not(target_os = "linux"))]
fn cpu_now_ns() -> u64 { 0 }
