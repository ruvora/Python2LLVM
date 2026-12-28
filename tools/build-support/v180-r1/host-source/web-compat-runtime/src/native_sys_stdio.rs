//! Linux standard streams over borrowed process descriptors.
use crate::*;
use std::io;

pub(crate) fn install(heap: &mut Heap, module: ObjectHandle) -> RuntimeResult<()> {
    for (fd, public, saved, mode, errors) in [
        (libc::STDIN_FILENO, "stdin", "__stdin__", "r", "strict"),
        (libc::STDOUT_FILENO, "stdout", "__stdout__", "w", "strict"),
        (
            libc::STDERR_FILENO,
            "stderr",
            "__stderr__",
            "w",
            "backslashreplace",
        ),
    ] {
        let stream = open_standard_stream(heap, fd, mode, errors)?;
        let _stream = heap.root(stream.clone())?;
        heap.set_attr(module, public, stream.clone())?;
        heap.set_attr(module, saved, stream)?;
    }

    let hook = heap.builtin_function(NativeFunction {
        code: excepthook,
        environment: Some(module),
        metadata: FunctionMetadata {
            name: "excepthook".into(),
            qualname: "excepthook".into(),
            module: "sys".into(),
            signature: Signature {
                parameters: ["exctype", "value", "traceback"]
                    .into_iter()
                    .map(|name| Parameter::required(name, ParameterKind::PositionalOnly))
                    .collect(),
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    let _hook = heap.root(Value::Object(hook))?;
    heap.bind_builtin_receiver(hook, Value::Object(module))?;
    heap.set_attr(module, "excepthook", Value::Object(hook))?;
    heap.set_attr(module, "__excepthook__", Value::Object(hook))
}

fn descriptor_available(heap: &Heap, fd: libc::c_int) -> RuntimeResult<bool> {
    loop {
        // F_GETFD probes the inherited descriptor without modifying its flags.
        if unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0 {
            return Ok(true);
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::EBADF) => return Ok(false),
            Some(libc::EINTR) => continue,
            _ => return Err(heap.raise(heap.os_error_from_io(error, None, None)?)?),
        }
    }
}

fn open_standard_stream(
    heap: &mut Heap,
    fd: libc::c_int,
    mode: &str,
    errors: &str,
) -> RuntimeResult<Value> {
    if !descriptor_available(heap, fd)? {
        return Ok(Value::None);
    }
    let line_buffering = fd == libc::STDERR_FILENO || unsafe { libc::isatty(fd) } != 0;
    let buffering = if line_buffering { 1 } else { -1 };
    // The native open entry point initializes its cached _io types directly.
    // It avoids importing source or assuming sys startup has finished.
    crate::native_io::builtin_open(
        heap,
        None,
        BoundCall {
            varargs: vec![Value::from(i64::from(fd)), Value::from(mode)],
            varkw: vec![
                ("buffering".into(), Value::from(buffering)),
                ("encoding".into(), Value::from("utf-8")),
                ("errors".into(), Value::from(errors)),
                ("newline".into(), Value::from("\n")),
                ("closefd".into(), Value::Bool(false)),
            ],
            ..Default::default()
        },
    )
}

fn excepthook(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment.expect("native sys.excepthook module");
    let stream = heap.get_attribute(Value::Object(module), "stderr")?;
    let exception = call.get("value").expect("bound sys.excepthook value").clone();
    let traceback = call.get("traceback").expect("bound sys.excepthook traceback").clone();
    write_exception(heap, stream.get()?, exception, traceback, "")?;
    Ok(Value::None)
}

pub(crate) fn flush(heap: &mut Heap) -> RuntimeResult<()> {
    let Some(modules) = heap.module_cache_handle()? else { return Ok(()) };
    let Some(Value::Object(sys)) = heap.dict_get(modules, &Value::from("sys"))? else {
        return Ok(());
    };
    let _sys = heap.root(Value::Object(sys))?;
    let mut result = Ok(());
    for name in ["stdout", "stderr"] {
        let Some(stream) = heap.get_attr(sys, name)? else { continue };
        if stream != Value::None {
            let flushed = flush_stream(heap, stream);
            result = result.and(flushed);
        }
    }
    result
}

pub(crate) fn write_exception(
    heap: &mut Heap,
    stream: Value,
    exception: Value,
    traceback: Value,
    prefix: &str,
) -> RuntimeResult<()> {
    if stream == Value::None {
        return Ok(());
    }
    let _stream = heap.root(stream.clone())?;
    let _exception = heap.root(exception.clone())?;
    let _traceback = heap.root(traceback.clone())?;
    let exception = exception
        .object()
        .filter(|&handle| heap.kind(handle) == Ok(ObjectKind::Exception))
        .ok_or_else(|| RuntimeError::TypeError("expected a BaseException instance".into()))?;
    if let Some(traceback) = traceback.object() {
        if heap.is_traceback(traceback)? && heap.exception_info(exception)?.traceback.is_none() {
            heap.set_exception_traceback(exception, Some(traceback))?;
        }
    }

    let rendered = heap.format_exception(&RuntimeError::Raised(exception))?;
    let text = if prefix.is_empty() {
        rendered
    } else {
        format!("{prefix}{rendered}")
    };
    let write = heap.get_attribute(stream.clone(), "write")?;
    let mut call = CallArgs::default();
    call.positional(Value::from(text));
    heap.call_value(write.get()?, call)?;
    flush_stream(heap, stream)
}

pub(crate) fn flush_stream(heap: &mut Heap, stream: Value) -> RuntimeResult<()> {
    match heap.get_attribute(stream, "flush") {
        Ok(flush) => {
            heap.call_value(flush.get()?, CallArgs::default())?;
        }
        Err(error) if heap.import_attribute_missing(&error)? => {}
        Err(error) => return Err(error),
    }
    Ok(())
}
