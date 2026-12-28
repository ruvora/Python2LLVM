//! Native synchronization objects. Heap values remain owner-thread confined;
//! the synchronization core alone can be shared by trusted Rust host code.
use crate::*;
use num_traits::ToPrimitive;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
mod bootstrap;
#[cfg(target_os = "linux")]
mod exception_hook;

#[derive(Debug)]
struct LockState {
    held: bool,
    owner: u64,
    count: u64,
}
#[derive(Debug)]
pub struct NativeThreadLock {
    reentrant: bool,
    state: Mutex<LockState>,
    changed: Condvar,
}
#[cfg(windows)]
pub fn native_thread_ident() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    unsafe { u64::from(GetCurrentThreadId()) }
}
#[cfg(unix)]
pub fn native_thread_ident() -> u64 {
    unsafe extern "C" {
        fn pthread_self() -> usize;
    }
    unsafe { pthread_self() as u64 }
}
#[cfg(not(any(windows, unix)))]
pub fn native_thread_ident() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    std::thread::current().id().hash(&mut hash);
    hash.finish()
}
pub fn native_thread_id() -> RuntimeResult<u64> {
    #[cfg(windows)]
    {
        return Ok(native_thread_ident());
    }
    #[cfg(target_os = "linux")]
    {
        unsafe extern "C" {
            fn gettid() -> std::ffi::c_int;
        }
        return Ok(unsafe { gettid() } as u64);
    }
    #[allow(unreachable_code)]
    Err(RuntimeError::Unsupported(
        "native OS thread IDs are not implemented on this target",
    ))
}
pub fn thread_timeout_max() -> f64 {
    if cfg!(windows) {
        4294967.0
    } else {
        9223372036.0
    }
}
impl NativeThreadLock {
    pub fn new(reentrant: bool) -> Self {
        Self {
            reentrant,
            state: Mutex::new(LockState {
                held: false,
                owner: 0,
                count: 0,
            }),
            changed: Condvar::new(),
        }
    }
    fn guard(&self) -> RuntimeResult<std::sync::MutexGuard<'_, LockState>> {
        self.state
            .lock()
            .map_err(|_| RuntimeError::RuntimeError("native thread lock state is poisoned".into()))
    }
    pub fn acquire(&self, blocking: bool, timeout: Option<Duration>) -> RuntimeResult<bool> {
        let mut state = self.guard()?;
        let ident = native_thread_ident();
        let deadline = timeout
            .map(|duration| {
                Instant::now()
                    .checked_add(duration)
                    .ok_or_else(|| RuntimeError::OverflowError("timeout value is too large".into()))
            })
            .transpose()?;
        loop {
            if !state.held || (self.reentrant && state.owner == ident) {
                state.count = state.count.checked_add(1).ok_or_else(|| {
                    RuntimeError::OverflowError("Internal lock count overflowed".into())
                })?;
                state.held = true;
                state.owner = ident;
                return Ok(true);
            }
            if !blocking {
                return Ok(false);
            }
            if let Some(deadline) = deadline {
                let now = Instant::now();
                if now >= deadline {
                    return Ok(false);
                }
                let (next, timed) =
                    self.changed
                        .wait_timeout(state, deadline - now)
                        .map_err(|_| {
                            RuntimeError::RuntimeError(
                                "native thread lock state is poisoned".into(),
                            )
                        })?;
                state = next;
                if timed.timed_out() && state.held {
                    return Ok(false);
                }
            } else {
                state = self.changed.wait(state).map_err(|_| {
                    RuntimeError::RuntimeError("native thread lock state is poisoned".into())
                })?;
            }
        }
    }
    pub fn release(&self) -> RuntimeResult<()> {
        let mut state = self.guard()?;
        if !state.held
            || (self.reentrant && (state.owner != native_thread_ident() || state.count == 0))
        {
            return Err(RuntimeError::RuntimeError(
                if self.reentrant {
                    "cannot release un-acquired lock"
                } else {
                    "release unlocked lock"
                }
                .into(),
            ));
        }
        if self.reentrant && state.count > 1 {
            state.count -= 1;
        } else {
            state.held = false;
            state.owner = 0;
            state.count = 0;
            self.changed.notify_one();
        }
        Ok(())
    }
    pub fn locked(&self) -> RuntimeResult<bool> {
        Ok(self.guard()?.held)
    }
    pub fn owned(&self) -> RuntimeResult<bool> {
        let s = self.guard()?;
        Ok(s.held && s.owner == native_thread_ident())
    }
    pub fn recursion_count(&self) -> RuntimeResult<u64> {
        let s = self.guard()?;
        Ok(if s.owner == native_thread_ident() {
            s.count
        } else {
            0
        })
    }
    pub fn release_save(&self) -> RuntimeResult<(u64, u64)> {
        let mut s = self.guard()?;
        if !s.held || s.count == 0 {
            return Err(RuntimeError::RuntimeError(
                "cannot release un-acquired lock".into(),
            ));
        }
        let state = (s.count, s.owner);
        s.held = false;
        s.count = 0;
        s.owner = 0;
        self.changed.notify_one();
        Ok(state)
    }
    pub fn acquire_restore(&self, count: u64, owner: u64) -> RuntimeResult<()> {
        // Acquisition waits without reentrant bypass, just as the C restore
        // operation does; it restores the saved owner token after acquiring.
        let mut s = self.guard()?;
        while s.held {
            s = self.changed.wait(s).map_err(|_| {
                RuntimeError::RuntimeError("native thread lock state is poisoned".into())
            })?;
        }
        s.held = true;
        s.count = count;
        s.owner = owner;
        Ok(())
    }
    fn snapshot(&self) -> RuntimeResult<(bool, u64, u64)> {
        let s = self.guard()?;
        Ok((s.held, s.owner, s.count))
    }
}

impl Heap {
    pub fn thread_lock(&self, reentrant: bool) -> RuntimeResult<ObjectHandle> {
        self.allocate_thread_lock(Arc::new(NativeThreadLock::new(reentrant)), reentrant)
    }
    pub(crate) fn construct_thread_lock(
        &self,
        reentrant: bool,
        arguments: &CallArgs,
    ) -> RuntimeResult<RootGuard> {
        if !reentrant {
            if arguments
                .arguments
                .iter()
                .any(|a| matches!(a, Argument::Keyword(..)))
            {
                return Err(RuntimeError::TypeError(
                    "lock() takes no keyword arguments".into(),
                ));
            }
            if !arguments.arguments.is_empty() {
                return Err(RuntimeError::TypeError(format!(
                    "lock expected 0 arguments, got {}",
                    arguments.arguments.len()
                )));
            }
        }
        self.root(Value::Object(self.thread_lock(reentrant)?))
    }
    pub(crate) fn initialize_thread_lock_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        if !matches!(kind, BuiltinType::ThreadLock | BuiltinType::ThreadRLock) {
            return Ok(());
        }
        for (name, code) in [
            ("acquire", acquire as NativeCode),
            ("release", release),
            ("locked", locked),
            ("__enter__", acquire),
            ("__exit__", exit),
        ] {
            let d = self.method_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(d))?;
        }
        if kind == BuiltinType::ThreadLock {
            for (name, code) in [
                ("acquire_lock", acquire as NativeCode),
                ("release_lock", release),
                ("locked_lock", locked),
            ] {
                let d = self.method_descriptor(class, name, None, code)?;
                self.set_attr(class, name, Value::Object(d))?;
            }
        } else {
            for (name, code) in [
                ("_is_owned", owned as NativeCode),
                ("_recursion_count", count),
                ("_release_save", release_save),
                ("_acquire_restore", restore),
            ] {
                let d = self.method_descriptor(class, name, None, code)?;
                self.set_attr(class, name, Value::Object(d))?;
            }
        }
        Ok(())
    }
    pub(crate) fn thread_lock_attribute(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let class = self.type_of(&Value::Object(handle))?;
        if name == "__class__" {
            return self.root(Value::Object(class));
        }
        if let Some(method) = self.lookup_type_attr(class, name)? {
            return self.descriptor_get(method, Some(Value::Object(handle)), class);
        }
        Err(RuntimeError::AttributeMissing {
            object: handle,
            name: name.into(),
        })
    }
    pub(crate) fn thread_lock_representation(&self, handle: ObjectHandle) -> RuntimeResult<String> {
        let state = self.thread_lock_state(handle)?;
        let (held, owner, count) = state.snapshot()?;
        let address = Arc::as_ptr(&state) as usize;
        Ok(if state.reentrant {
            format!(
                "<{} _thread.RLock object owner={owner} count={count} at 0x{address:x}>",
                if held { "locked" } else { "unlocked" }
            )
        } else {
            format!(
                "<{} _thread.lock object at 0x{address:x}>",
                if held { "locked" } else { "unlocked" }
            )
        })
    }
}
fn receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected native thread lock".into()))
}
fn exact(call: &BoundCall, n: usize) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "lock method takes no keyword arguments".into(),
        ));
    }
    if call.varargs.len() != n {
        return Err(RuntimeError::TypeError(format!(
            "expected {n} arguments, got {}",
            call.varargs.len()
        )));
    }
    Ok(())
}
fn number(heap: &Heap, value: Value) -> RuntimeResult<f64> {
    match value {
        Value::Float(n) => Ok(n),
        Value::Int(n) => n.to_f64().ok_or_else(|| {
            RuntimeError::OverflowError("timestamp out of range for C PyTime_t".into())
        }),
        Value::Bool(n) => Ok(u8::from(n) as f64),
        value => {
            if let Some(index) = invoke_special(heap, &value, "__index__", &[])? {
                return match index.get()? {
                    Value::Int(n) => n.to_f64().ok_or_else(|| {
                        RuntimeError::OverflowError("timestamp out of range for C PyTime_t".into())
                    }),
                    _ => Err(RuntimeError::TypeError("__index__ returned non-int".into())),
                };
            }
            Err(RuntimeError::TypeError(format!(
                "'{}' object cannot be interpreted as an integer or float",
                heap.type_metadata(heap.type_of(&value)?)?.name
            )))
        }
    }
}
fn acquire(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env)?;
    if call.varargs.len() > 2 {
        return Err(RuntimeError::TypeError(format!(
            "acquire() takes at most 2 arguments ({} given)",
            call.varargs.len()
        )));
    }
    let mut blocking = call.varargs.first().cloned();
    let mut timeout = call.varargs.get(1).cloned();
    for (name, value) in &call.varkw {
        let target = match name.as_str() {
            "blocking" => &mut blocking,
            "timeout" => &mut timeout,
            _ => {
                return Err(RuntimeError::TypeError(format!(
                    "acquire() got an unexpected keyword argument '{name}'"
                )));
            }
        };
        if target.is_some() {
            return Err(RuntimeError::TypeError(format!(
                "argument for acquire() given by name ('{name}') and position ({})",
                if name == "blocking" { 1 } else { 2 }
            )));
        }
        *target = Some(value.clone());
    }
    let blocking = blocking
        .map(|v| truthy(heap, &v))
        .transpose()?
        .unwrap_or(true);
    let timeout = number(heap, timeout.unwrap_or(Value::from(-1i64)))?;
    if timeout.is_nan() {
        return Err(RuntimeError::ValueError(
            "Invalid value NaN (not a number)".into(),
        ));
    }
    if !timeout.is_finite() || timeout.abs() > 9223372036.854776 {
        return Err(RuntimeError::OverflowError(
            "timestamp out of range for C PyTime_t".into(),
        ));
    }
    if !blocking && timeout != -1.0 {
        return Err(RuntimeError::ValueError(
            "can't specify a timeout for a non-blocking call".into(),
        ));
    }
    if timeout < 0.0 && timeout != -1.0 {
        return Err(RuntimeError::ValueError(
            "timeout value must be a non-negative number".into(),
        ));
    }
    if timeout > thread_timeout_max() {
        return Err(RuntimeError::OverflowError(
            "timeout value is too large".into(),
        ));
    }
    let duration = if timeout == -1.0 {
        None
    } else {
        Some(Duration::from_secs_f64(timeout))
    };
    Ok(Value::Bool(
        heap.thread_lock_state(h)?.acquire(blocking, duration)?,
    ))
}
fn release(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    heap.thread_lock_state(receiver(heap, env)?)?.release()?;
    Ok(Value::None)
}
fn locked(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    Ok(Value::Bool(
        heap.thread_lock_state(receiver(heap, env)?)?.locked()?,
    ))
}
fn owned(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    Ok(Value::Bool(
        heap.thread_lock_state(receiver(heap, env)?)?.owned()?,
    ))
}
fn count(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    Ok(Value::Int(
        heap.thread_lock_state(receiver(heap, env)?)?
            .recursion_count()?
            .into(),
    ))
}
fn exit(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 3)?;
    heap.thread_lock_state(receiver(heap, env)?)?.release()?;
    Ok(Value::None)
}
fn release_save(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    let (n, id) = heap
        .thread_lock_state(receiver(heap, env)?)?
        .release_save()?;
    Ok(Value::Object(heap.tuple(vec![
        Value::Int(n.into()),
        Value::Int(id.into()),
    ])?))
}
fn restore(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 1)?;
    let h = receiver(heap, env)?;
    let value = &call.varargs[0];
    let Some(tuple) = value
        .object()
        .filter(|t| heap.kind(*t) == Ok(ObjectKind::Tuple))
    else {
        return Err(RuntimeError::TypeError(format!(
            "_acquire_restore() argument 1 must be 2-item tuple, not {}",
            heap.type_metadata(heap.type_of(value)?)?.name
        )));
    };
    let fields = heap.tuple_items(tuple)?;
    if fields.len() != 2 {
        return Err(RuntimeError::TypeError(format!(
            "_acquire_restore() argument 1 must be tuple of length 2, not {}",
            fields.len()
        )));
    }
    let ints = fields
        .iter()
        .map(|v| match v {
            Value::Int(n) => n.to_u64().ok_or_else(|| {
                RuntimeError::OverflowError(
                    "Python int too large to convert to C unsigned long".into(),
                )
            }),
            _ => Err(RuntimeError::TypeError(format!(
                "'{}' object cannot be interpreted as an integer",
                heap.type_metadata(heap.type_of(v)?)?.name
            ))),
        })
        .collect::<RuntimeResult<Vec<_>>>()?;
    heap.thread_lock_state(h)?
        .acquire_restore(ints[0], ints[1])?;
    Ok(Value::None)
}

pub fn initialize_thread(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _call: BoundCall,
) -> RuntimeResult<Value> {
    let module =
        environment.ok_or_else(|| RuntimeError::TypeError("_thread requires a module".into()))?;
    for (name, kind) in [
        ("LockType", BuiltinType::ThreadLock),
        ("RLock", BuiltinType::ThreadRLock),
        ("error", BuiltinType::RuntimeError),
    ] {
        heap.set_attr(module, name, Value::Object(heap.builtin_type(kind)?))?;
    }
    #[cfg(target_os = "linux")]
    bootstrap::initialize(heap, module)?;
    #[cfg(target_os = "linux")]
    exception_hook::install(heap, module)?;
    heap.set_attr(module, "TIMEOUT_MAX", Value::Float(thread_timeout_max()))?;
    for (name, code) in [
        ("allocate_lock", allocate as NativeCode),
        ("allocate", allocate),
        ("get_ident", ident),
        ("get_native_id", native_id),
        #[cfg(target_os = "linux")]
        ("_get_main_thread_ident", bootstrap::main_thread_ident),
        #[cfg(not(target_os = "linux"))]
        ("_get_main_thread_ident", ident),
        ("start_new_thread", unavailable),
        ("start_new", unavailable),
        ("start_joinable_thread", unavailable),
        ("interrupt_main", unavailable),
        ("exit", unavailable),
        ("exit_thread", unavailable),
        ("_shutdown", unavailable),
        #[cfg(target_os = "linux")]
        ("_make_thread_handle", bootstrap::make_thread_handle),
        #[cfg(not(target_os = "linux"))]
        ("_make_thread_handle", unavailable),
        ("daemon_threads_allowed", unavailable),
        #[cfg(target_os = "linux")]
        ("_is_main_interpreter", bootstrap::is_main_interpreter),
        #[cfg(not(target_os = "linux"))]
        ("_is_main_interpreter", unavailable),
        #[cfg(target_os = "linux")]
        ("stack_size", bootstrap::stack_size),
        ("__getattr__", pending),
    ] {
        let function = heap.builtin_function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: name.into(),
                module: "_thread".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    Ok(Value::None)
}
pub(crate) fn thread_definition() -> crate::modules::RegisteredModule {
    crate::modules::RegisteredModule::Native {
        spec: ModuleSpec {
            name: "_thread".into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize_thread,
        provenance: ModuleProvenance::default(),
    }
}
fn allocate(heap: &mut Heap, _env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    Ok(Value::Object(heap.thread_lock(false)?))
}
fn ident(_heap: &mut Heap, _env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    Ok(Value::Int(native_thread_ident().into()))
}
fn native_id(
    _heap: &mut Heap,
    _env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    Ok(Value::Int(native_thread_id()?.into()))
}
fn unavailable(
    _heap: &mut Heap,
    _env: Option<ObjectHandle>,
    _call: BoundCall,
) -> RuntimeResult<Value> {
    Err(RuntimeError::Unsupported(
        "native Python thread spawning, thread handles, shutdown and interpreter hooks are not implemented; Heap values remain owner-thread confined",
    ))
}
fn pending(heap: &mut Heap, _env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let Some(Value::Unicode(name)) = call.varargs.first() else {
        return Err(RuntimeError::TypeError(
            "module __getattr__ name must be str".into(),
        ));
    };
    // The original threading module has real fallbacks for absent set_name
    // and exception hooks. Report their absence through ordinary attribute lookup.
    let unavailable = name.as_ref() == "_count" || (!cfg!(target_os = "linux") && matches!(
        name.as_ref(),
        "_ThreadHandle" | "_local" | "stack_size" | "_excepthook" | "_ExceptHookArgs" | "set_name"
    ));
    if unavailable {
        return Err(RuntimeError::Unsupported(
            "this _thread API has no native implementation",
        ));
    }
    let error = heap.builtin_exception(
        BuiltinType::AttributeError,
        vec![Value::from(format!(
            "module '_thread' has no attribute '{name}'"
        ))],
        None,
    )?;
    Err(heap.raise(error)?)
}
