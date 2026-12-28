//! Linux child process and pipe primitives used by the original subprocess.
use super::*;
use std::os::fd::{FromRawFd, IntoRawFd, OwnedFd};

fn integer(heap: &Heap, value: &Value) -> RuntimeResult<libc::c_int> {
    let value = crate::os_errors::os_index(heap, value, false)?;
    libc::c_int::try_from(value)
        .map_err(|_| RuntimeError::OverflowError("Python int too large to convert to C int".into()))
}

fn waitpid(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let pid = integer(heap, call.get("pid").unwrap())?;
    let flags = integer(heap, call.get("options").unwrap())?;
    let mut status = 0;
    loop {
        // waitpid initializes the status of a returned child. For WNOHANG
        // with no ready child, Python exposes the initial zero status.
        let child = unsafe { libc::waitpid(pid, &mut status, flags) };
        if child >= 0 {
            let result = heap.tuple(vec![Value::from(i64::from(child)), Value::from(i64::from(status))])?;
            return Ok(Value::Object(result));
        }
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::EINTR) {
            return failure(heap, error, None);
        }
    }
}

fn exitcode(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let status = integer(heap, call.get("status").unwrap())?;
    let code = if libc::WIFEXITED(status) {
        libc::WEXITSTATUS(status)
    } else if libc::WIFSIGNALED(status) {
        -libc::WTERMSIG(status)
    } else if libc::WIFSTOPPED(status) {
        return Err(RuntimeError::ValueError(format!(
            "process stopped by delivery of signal {}", libc::WSTOPSIG(status),
        )));
    } else {
        return Err(RuntimeError::ValueError(format!("invalid wait status: {status}")));
    };
    Ok(Value::from(i64::from(code)))
}

fn stopped(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Bool(libc::WIFSTOPPED(integer(heap, call.get("status").unwrap())?)))
}

fn stop_signal(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(i64::from(libc::WSTOPSIG(integer(heap, call.get("status").unwrap())?))))
}

fn pipe(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let mut fds = [0; 2];
    // The array has exactly the two descriptor slots pipe2 writes.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } < 0 {
        return failure(heap, std::io::Error::last_os_error(), None);
    }
    // Until the tuple exists, Rust owns both descriptors on the error path.
    let [read, write] = fds.map(|fd| unsafe { OwnedFd::from_raw_fd(fd) });
    let result = heap.tuple(fds.map(|fd| Value::from(i64::from(fd))).into())?;
    let _ = read.into_raw_fd();
    let _ = write.into_raw_fd();
    Ok(Value::Object(result))
}

fn dup(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let fd = integer(heap, call.get("fd").unwrap())?;
    let copied = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
    if copied < 0 {
        return failure(heap, std::io::Error::last_os_error(), None);
    }
    Ok(Value::from(i64::from(copied)))
}

pub(super) fn install(heap: &Heap, module: ObjectHandle, exports: &mut Vec<Value>) -> RuntimeResult<()> {
    let positional = |name| Parameter::required(name, ParameterKind::PositionalOnly);
    for (name, code, parameters) in [
        ("waitpid", waitpid as NativeCode, vec![positional("pid"), positional("options")]),
        ("waitstatus_to_exitcode", exitcode, vec![positional("status")]),
        ("WIFSTOPPED", stopped, vec![positional("status")]),
        ("WSTOPSIG", stop_signal, vec![positional("status")]),
        ("pipe", pipe, vec![]),
        ("dup", dup, vec![positional("fd")]),
    ] {
        let function = heap.builtin_function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: name.into(),
                module: native_os_backend().into(),
                signature: Signature { parameters, ..Default::default() },
                ..Default::default()
            },
        })?;
        heap.set_attr(module, name, Value::Object(function))?;
        exports.push(Value::from(name));
    }
    heap.set_attr(module, "WNOHANG", Value::from(i64::from(libc::WNOHANG)))?;
    exports.push(Value::from("WNOHANG"));
    Ok(())
}
