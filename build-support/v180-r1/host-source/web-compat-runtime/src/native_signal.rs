//! Linux signal dispositions used by the original standard library wrapper.
use crate::modules::RegisteredModule;
use crate::*;
use num_traits::ToPrimitive;
use std::{io, mem::MaybeUninit, ptr};

const MODULE: &str = "_signal";

pub(crate) fn definition() -> RegisteredModule {
    RegisteredModule::Native {
        spec: ModuleSpec {
            name: MODULE.into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize,
        provenance: ModuleProvenance::default(),
    }
}

fn initialize(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment.expect("native _signal module initializer");
    for (name, value) in [
        ("SIGHUP", libc::SIGHUP),
        ("SIGINT", libc::SIGINT),
        ("SIGQUIT", libc::SIGQUIT),
        ("SIGILL", libc::SIGILL),
        ("SIGTRAP", libc::SIGTRAP),
        ("SIGABRT", libc::SIGABRT),
        ("SIGIOT", libc::SIGABRT),
        ("SIGBUS", libc::SIGBUS),
        ("SIGFPE", libc::SIGFPE),
        ("SIGKILL", libc::SIGKILL),
        ("SIGUSR1", libc::SIGUSR1),
        ("SIGSEGV", libc::SIGSEGV),
        ("SIGUSR2", libc::SIGUSR2),
        ("SIGPIPE", libc::SIGPIPE),
        ("SIGALRM", libc::SIGALRM),
        ("SIGTERM", libc::SIGTERM),
        ("SIGCHLD", libc::SIGCHLD),
        ("SIGCLD", libc::SIGCHLD),
        ("SIGCONT", libc::SIGCONT),
        ("SIGSTOP", libc::SIGSTOP),
        ("SIGTSTP", libc::SIGTSTP),
        ("SIGTTIN", libc::SIGTTIN),
        ("SIGTTOU", libc::SIGTTOU),
        ("SIGURG", libc::SIGURG),
        ("SIGXCPU", libc::SIGXCPU),
        ("SIGXFSZ", libc::SIGXFSZ),
        ("SIGVTALRM", libc::SIGVTALRM),
        ("SIGPROF", libc::SIGPROF),
        ("SIGWINCH", libc::SIGWINCH),
        ("SIGIO", libc::SIGIO),
        ("SIGPOLL", libc::SIGIO),
        ("SIGPWR", libc::SIGPWR),
        ("SIGSYS", libc::SIGSYS),
        #[cfg(any(
            target_arch = "x86",
            target_arch = "x86_64",
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "riscv64",
        ))]
        ("SIGSTKFLT", libc::SIGSTKFLT),
        ("SIGRTMIN", libc::SIGRTMIN()),
        ("SIGRTMAX", libc::SIGRTMAX()),
        ("NSIG", libc::SIGRTMAX() + 1),
        ("SIG_DFL", libc::SIG_DFL as libc::c_int),
        ("SIG_IGN", libc::SIG_IGN as libc::c_int),
    ] {
        heap.set_attr(module, name, Value::from(i64::from(value)))?;
    }
    for (name, code, parameters) in [
        ("signal", signal as NativeCode, &["signalnum", "handler"][..]),
        ("getsignal", getsignal, &["signalnum"][..]),
        ("valid_signals", valid_signals, &[][..]),
    ] {
        let function = heap.builtin_function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: name.into(),
                module: MODULE.into(),
                signature: Signature {
                    parameters: parameters
                        .iter()
                        .map(|name| Parameter::required(name, ParameterKind::PositionalOnly))
                        .collect(),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        heap.bind_builtin_receiver(function, Value::Object(module))?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    heap.set_attr(
        module,
        "__doc__",
        Value::from("Linux signal dispositions and supported signal numbers."),
    )?;
    Ok(Value::None)
}

fn signal_number(heap: &mut Heap, call: &BoundCall) -> RuntimeResult<libc::c_int> {
    let value = call.get("signalnum").expect("bound signal number");
    let index = heap.native_integer(value)?;
    let index = if let Some(index) = index {
        index
    } else {
        let index = invoke_special(heap, value, "__index__", &[])?.ok_or_else(|| {
            RuntimeError::TypeError("signal number must be an integer".into())
        })?;
        heap.native_integer(&index.get()?)?.ok_or_else(|| {
            RuntimeError::TypeError("__index__ returned non-int".into())
        })?
    };
    index
        .to_i32()
        .ok_or_else(|| RuntimeError::OverflowError("signal number does not fit in C int".into()))
}

fn check_range(signal: libc::c_int) -> RuntimeResult<()> {
    if !(1..=libc::SIGRTMAX()).contains(&signal) {
        return Err(RuntimeError::ValueError("signal number out of range".into()));
    }
    Ok(())
}

fn os_error(heap: &Heap, error: io::Error) -> RuntimeResult<RuntimeError> {
    let error = heap.os_error_from_io(error, None, None)?;
    heap.raise(error)
}

fn disposition(raw: libc::sighandler_t) -> Value {
    if raw == libc::SIG_DFL || raw == libc::SIG_IGN {
        Value::from(raw as i64)
    } else {
        Value::None
    }
}

fn getsignal(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let signal = signal_number(heap, &call)?;
    check_range(signal)?;
    let mut current = MaybeUninit::<libc::sigaction>::uninit();
    // With a null action pointer, sigaction only reads the current process disposition.
    if unsafe { libc::sigaction(signal, ptr::null(), current.as_mut_ptr()) } == -1 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::EINVAL) {
            // libc may reserve signal numbers within the valid numeric range.
            return Ok(Value::None);
        }
        return Err(os_error(heap, error)?);
    }
    Ok(disposition(unsafe { current.assume_init().sa_sigaction }))
}

fn signal(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let signal = signal_number(heap, &call)?;
    // The Linux thread-group leader is the native executable's main thread.
    if unsafe { libc::syscall(libc::SYS_gettid) != libc::c_long::from(libc::getpid()) } {
        return Err(RuntimeError::ValueError(
            "signal only works in main thread of the main interpreter".into(),
        ));
    }
    check_range(signal)?;
    let handler = call.get("handler").expect("bound signal handler");
    if heap.annotation_callable(handler)? {
        return Err(RuntimeError::Unsupported(
            "callable signal handlers require deferred dispatch on the main runtime thread",
        ));
    }
    let raw = heap.native_integer(handler)?.and_then(|value| value.to_usize());
    let raw = raw
        .filter(|&value| value == libc::SIG_DFL || value == libc::SIG_IGN)
        .ok_or_else(|| RuntimeError::TypeError(
            "signal handler must be signal.SIG_IGN, signal.SIG_DFL, or a callable object".into(),
        ))?;
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = raw;
    // Match the normal Linux signal flags of CPython's installation path.
    action.sa_flags = libc::SA_ONSTACK as _;
    if unsafe { libc::sigemptyset(&mut action.sa_mask) } == -1 {
        return Err(os_error(heap, io::Error::last_os_error())?);
    }
    let mut previous = MaybeUninit::<libc::sigaction>::uninit();
    // A single call installs the disposition and returns the preceding one.
    if unsafe { libc::sigaction(signal, &action, previous.as_mut_ptr()) } == -1 {
        return Err(os_error(heap, io::Error::last_os_error())?);
    }
    Ok(disposition(unsafe { previous.assume_init().sa_sigaction }))
}

fn valid_signals(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let mut supported = MaybeUninit::<libc::sigset_t>::uninit();
    if unsafe { libc::sigfillset(supported.as_mut_ptr()) } == -1 {
        return Err(os_error(heap, io::Error::last_os_error())?);
    }
    let supported = unsafe { supported.assume_init() };
    let values = (1..=libc::SIGRTMAX())
        .filter(|&signal| unsafe { libc::sigismember(&supported, signal) } == 1)
        .map(|signal| Value::from(i64::from(signal)))
        .collect();
    Ok(Value::Object(heap.set_from_values(values)?))
}
