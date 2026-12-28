//! Linux readiness through select(2) and poll(2), with Python-owned result values.
#![cfg(target_os = "linux")]

use crate::{
    BoundCall, BuiltinType, CallArgs, FunctionMetadata, Heap, ModuleSpec, NativeCode, NativeFunction,
    ObjectHandle, Parameter, ParameterKind, RootGuard, RuntimeError, RuntimeResult, Signature,
    TypeMetadata, Value, get_iterator, heap::slots::NativeSlotLayout, iterator_next,
    modules::RegisteredModule, native_operator_index, platform::fds::errno_failure,
};
use num_traits::ToPrimitive;
use std::{
    ffi::{c_int, c_short},
    io::Error,
    ptr,
    time::{Duration, Instant},
};

const MODULE: &str = "select";
const POLL_STATE_SLOT: usize = 0;
const DEFAULT_EVENTS: c_short = libc::POLLIN | libc::POLLPRI | libc::POLLOUT;
const NANOS_PER_SECOND: i64 = 1_000_000_000;
const NANOS_PER_MILLISECOND: i64 = 1_000_000;

pub(crate) fn definition() -> RegisteredModule {
    RegisteredModule::Native {
        spec: ModuleSpec {
            name: MODULE.into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize,
        provenance: Default::default(),
    }
}

fn required(name: &str) -> Parameter {
    Parameter::required(name, ParameterKind::PositionalOnly)
}

fn optional(name: &str, value: Value) -> Parameter {
    Parameter::defaulted(name, ParameterKind::PositionalOnly, value)
}

fn signature(parameters: Vec<Parameter>) -> Signature {
    Signature {
        parameters,
        ..Default::default()
    }
}

fn argument<'a>(call: &'a BoundCall, name: &str) -> &'a Value {
    call.get(name).expect("bound select argument")
}

fn bind_method(call: BoundCall, parameters: Vec<Parameter>) -> RuntimeResult<BoundCall> {
    let mut args = CallArgs::default();
    for value in call.varargs {
        args.positional(value);
    }
    for (name, value) in call.varkw {
        args.keyword(name, value);
    }
    Ok(signature(parameters).bind(&args)?)
}

fn os_error<T>(heap: &Heap, error: Error) -> RuntimeResult<T> {
    errno_failure(heap, error.raw_os_error().unwrap_or(libc::EIO), None)
}

fn descriptor(heap: &mut Heap, value: &Value) -> RuntimeResult<c_int> {
    let integer = if let Some(integer) = heap.native_integer(value)? {
        integer
    } else {
        let method = match heap.get_attribute(value.clone(), "fileno") {
            Ok(method) => method,
            Err(error) if heap.error_matches(&error, BuiltinType::AttributeError)? => {
                return Err(RuntimeError::TypeError(
                    "argument must be an int, or have a fileno() method.".into(),
                ));
            }
            Err(error) => return Err(error),
        };
        let result = heap.call_value(method.get()?, CallArgs::default())?;
        heap.native_integer(&result.get()?)?
            .ok_or_else(|| RuntimeError::TypeError("fileno() returned a non-integer".into()))?
    };
    let fd = integer.to_i32().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C int".into())
    })?;
    if fd < 0 {
        return Err(RuntimeError::ValueError(format!(
            "file descriptor cannot be a negative integer ({fd})"
        )));
    }
    Ok(fd)
}

fn timeout_ns(heap: &Heap, value: &Value, scale: i64, expected: &str) -> RuntimeResult<Option<i64>> {
    let overflow = || RuntimeError::OverflowError("timestamp out of range for C PyTime_t".into());
    match value {
        Value::None => Ok(None),
        Value::Float(number) => {
            if number.is_nan() {
                return Err(RuntimeError::ValueError("Invalid value NaN (not a number)".into()));
            }
            let scaled = number * scale as f64;
            let rounded = if scaled < 0.0 { scaled.floor() } else { scaled.ceil() };
            if rounded < i64::MIN as f64 || rounded >= i64::MAX as f64 {
                return Err(overflow());
            }
            Ok(Some(rounded as i64))
        }
        value => {
            let indexed = match native_operator_index(heap, value) {
                Ok(indexed) => indexed,
                Err(error) if heap.error_matches(&error, BuiltinType::TypeError)? => {
                    return Err(RuntimeError::TypeError(expected.into()));
                }
                Err(error) => return Err(error),
            };
            let Value::Int(integer) = indexed else { unreachable!("index result is an integer") };
            integer.to_i64().and_then(|value| value.checked_mul(scale)).map(Some).ok_or_else(overflow)
        }
    }
}

type Descriptors = Vec<(c_int, RootGuard)>;

fn descriptors(heap: &mut Heap, value: &Value) -> RuntimeResult<Descriptors> {
    let iterator = match get_iterator(heap, value.clone()) {
        Ok(iterator) => iterator,
        Err(error) if heap.error_matches(&error, BuiltinType::TypeError)? => {
            return Err(RuntimeError::TypeError("arguments 1-3 must be sequences".into()));
        }
        Err(error) => return Err(error),
    };
    let mut objects = Vec::new();
    while let Some(item) = iterator_next(heap, &iterator.get()?)? {
        objects.push(item);
    }
    let mut result = Vec::new();
    for object in objects {
        let fd = descriptor(heap, &object.get()?)?;
        if fd as usize >= libc::FD_SETSIZE as usize {
            return Err(RuntimeError::ValueError("filedescriptor out of range in select()".into()));
        }
        if result.len() >= libc::FD_SETSIZE as usize {
            return Err(RuntimeError::ValueError("too many file descriptors in select()".into()));
        }
        result.push((fd, object));
    }
    Ok(result)
}

fn fd_set(items: &Descriptors) -> libc::fd_set {
    // Linux fd_set is an array of integer bit masks, for which zero is valid.
    let mut set = unsafe { std::mem::zeroed::<libc::fd_set>() };
    for (fd, _) in items {
        // The descriptor conversion checked 0 <= fd < FD_SETSIZE.
        unsafe { libc::FD_SET(*fd, &mut set) };
    }
    set
}

fn timeval(timeout: Duration) -> RuntimeResult<libc::timeval> {
    let micros = timeout.as_nanos().div_ceil(1_000);
    Ok(libc::timeval {
        tv_sec: (micros / 1_000_000).try_into().map_err(|_| {
            RuntimeError::OverflowError("timestamp out of range for C timeval".into())
        })?,
        tv_usec: (micros % 1_000_000) as libc::suseconds_t,
    })
}

fn wait_select(
    heap: &Heap,
    entries: &[Descriptors; 3],
    timeout: Option<Duration>,
) -> RuntimeResult<Option<[libc::fd_set; 3]>> {
    let nfds = entries.iter().flatten().map(|(fd, _)| fd + 1).max().unwrap_or(0);
    let start = Instant::now();
    let mut remaining = timeout;
    loop {
        let mut sets = entries.each_ref().map(fd_set);
        let [read, write, exceptional] = &mut sets;
        let mut interval = remaining.map(timeval).transpose()?;
        let time = interval.as_mut().map_or_else(ptr::null_mut, ptr::from_mut);
        // select mutates the fd sets and may mutate timeval. Retries use
        // fresh sets and the remaining original interval.
        let count = unsafe { libc::select(nfds, read, write, exceptional, time) };
        if count >= 0 {
            return Ok((count > 0).then_some(sets));
        }
        let error = Error::last_os_error();
        if error.raw_os_error() != Some(libc::EINTR) {
            return os_error(heap, error);
        }
        if let Some(limit) = timeout {
            let Some(duration) = limit.checked_sub(start.elapsed()) else { return Ok(None) };
            remaining = Some(duration);
        }
    }
}

fn select(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let timeout = timeout_ns(
        heap, argument(&call, "timeout"), NANOS_PER_SECOND, "timeout must be a float or None",
    )?;
    if timeout.is_some_and(|nanos| nanos < 0) {
        return Err(RuntimeError::ValueError("timeout must be non-negative".into()));
    }
    let entries = [
        descriptors(heap, argument(&call, "rlist"))?,
        descriptors(heap, argument(&call, "wlist"))?,
        descriptors(heap, argument(&call, "xlist"))?,
    ];
    let ready = wait_select(heap, &entries, timeout.map(|nanos| Duration::from_nanos(nanos as u64)))?;
    let mut lists = Vec::with_capacity(entries.len());
    for (index, entries) in entries.into_iter().enumerate() {
        let mut values = Vec::new();
        if let Some(sets) = &ready {
            for (fd, object) in &entries {
                // The same range check used to populate the set applies here.
                if unsafe { libc::FD_ISSET(*fd, &sets[index]) } {
                    values.push(object.get()?);
                }
            }
        }
        lists.push(heap.root(Value::Object(heap.list(values)?))?);
    }
    Ok(Value::Object(heap.tuple(lists.iter().map(RootGuard::get).collect::<RuntimeResult<_>>()?)?))
}

fn poll_state(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    let instance = heap.native_method_receiver(env)?.object().ok_or_else(|| {
        RuntimeError::TypeError("expected a select.poll object".into())
    })?;
    heap.instance_slot_value(instance, POLL_STATE_SLOT)?
        .and_then(|value| value.object())
        .ok_or_else(|| RuntimeError::TypeError("uninitialized select.poll object".into()))
}

fn poll_factory(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let class = env.expect("select.poll factory class");
    let poll = heap.root(Value::Object(heap.instance(class)?))?;
    let state = heap.root(Value::Object(heap.dict()?))?;
    heap.store_instance_slot_value(poll.get()?.object().unwrap(), POLL_STATE_SLOT, Some(state.get()?))?;
    poll.get()
}

fn reject_poll_constructor(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Err(RuntimeError::TypeError("cannot create 'select.poll' instances".into()))
}

fn reject_poll_subclass(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Err(RuntimeError::TypeError("type 'select.poll' is not an acceptable base type".into()))
}

fn poll_set(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall, existing: bool) -> RuntimeResult<Value> {
    let eventmask = if existing { required("eventmask") } else {
        optional("eventmask", Value::from(i64::from(DEFAULT_EVENTS)))
    };
    let call = bind_method(call, vec![required("fd"), eventmask])?;
    let fd = Value::from(i64::from(descriptor(heap, argument(&call, "fd"))?));
    let Value::Int(events) = native_operator_index(heap, argument(&call, "eventmask"))? else {
        unreachable!("index result is an integer")
    };
    let events = events.to_u16().ok_or_else(|| {
        RuntimeError::OverflowError("select.poll event mask is outside unsigned short range".into())
    })?;
    let state = poll_state(heap, env)?;
    if existing && heap.dict_get(state, &fd)?.is_none() {
        return errno_failure(heap, libc::ENOENT, None);
    }
    heap.dict_set(state, fd, Value::from(i64::from(events)))?;
    Ok(Value::None)
}

fn poll_register(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    poll_set(heap, env, call, false)
}

fn poll_modify(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    poll_set(heap, env, call, true)
}

fn poll_unregister(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let call = bind_method(call, vec![required("fd")])?;
    let fd = Value::from(i64::from(descriptor(heap, argument(&call, "fd"))?));
    let state = poll_state(heap, env)?;
    if heap.dict_remove(state, &fd)?.is_none() {
        let error = heap.builtin_exception(BuiltinType::KeyError, vec![fd], None)?;
        return Err(heap.raise(error)?);
    }
    Ok(Value::None)
}

fn wait_poll(heap: &Heap, pollfds: &mut [libc::pollfd], timeout: Option<i64>) -> RuntimeResult<()> {
    let mut millis = if let Some(nanos) = timeout {
        // Both signs round away from zero. poll then treats every negative
        // in-range timeout as an indefinite wait.
        let rounded = nanos.unsigned_abs().div_ceil(NANOS_PER_MILLISECOND as u64) as i64;
        let rounded = if nanos < 0 { -rounded } else { rounded };
        c_int::try_from(rounded)
            .map_err(|_| RuntimeError::OverflowError("timeout is too large".into()))?
            .max(-1)
    } else {
        -1
    };
    let count = libc::nfds_t::try_from(pollfds.len())
        .map_err(|_| RuntimeError::OverflowError("too many poll descriptors".into()))?;
    let start = Instant::now();
    loop {
        let fds = if pollfds.is_empty() { ptr::null_mut() } else { pollfds.as_mut_ptr() };
        // poll has write access to exactly count entries. The kernel ignores
        // fds entirely for a zero count.
        if unsafe { libc::poll(fds, count, millis) } >= 0 {
            return Ok(());
        }
        let error = Error::last_os_error();
        if error.raw_os_error() != Some(libc::EINTR) {
            return os_error(heap, error);
        }
        for fd in &mut *pollfds {
            fd.revents = 0;
        }
        if let Some(nanos) = timeout.filter(|nanos| *nanos >= 0) {
            let Some(remaining) = Duration::from_nanos(nanos as u64).checked_sub(start.elapsed()) else {
                return Ok(());
            };
            millis = remaining.as_nanos().div_ceil(NANOS_PER_MILLISECOND as u128) as c_int;
        }
    }
}

fn poll_wait(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let call = bind_method(call, vec![optional("timeout", Value::None)])?;
    let timeout = timeout_ns(
        heap, argument(&call, "timeout"), NANOS_PER_MILLISECOND, "timeout must be an integer or None",
    )?;
    let state = poll_state(heap, env)?;
    let mut descriptors = Vec::new();
    for (fd, events) in heap.dict_items(state)? {
        let (Value::Int(fd), Value::Int(events)) = (fd, events) else { unreachable!("invalid poll state") };
        descriptors.push(libc::pollfd {
            fd: fd.to_i32().expect("registered descriptor is a C int"),
            events: events.to_u16().expect("registered mask is an unsigned short") as c_short,
            revents: 0,
        });
    }
    wait_poll(heap, &mut descriptors, timeout)?;
    let mut ready = Vec::new();
    for fd in descriptors.into_iter().filter(|fd| fd.revents != 0) {
        let pair = heap.tuple(vec![
            Value::from(i64::from(fd.fd)),
            Value::from(i64::from(fd.revents as u16)),
        ])?;
        ready.push(heap.root(Value::Object(pair))?);
    }
    Ok(Value::Object(heap.list(ready.iter().map(RootGuard::get).collect::<RuntimeResult<_>>()?)?))
}

fn builtin(
    heap: &Heap, module: ObjectHandle, name: &str, code: NativeCode, environment: Option<ObjectHandle>,
    signature: Signature,
) -> RuntimeResult<ObjectHandle> {
    let function = heap.builtin_function(NativeFunction {
        code,
        environment,
        metadata: FunctionMetadata {
            name: name.into(),
            qualname: name.into(),
            module: MODULE.into(),
            signature,
            ..Default::default()
        },
    })?;
    heap.bind_builtin_receiver(function, Value::Object(module))?;
    Ok(function)
}

fn initialize(heap: &mut Heap, module: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = module.expect("native select initializer");
    let select_fn = builtin(heap, module, "select", select, None, signature(vec![
        required("rlist"), required("wlist"), required("xlist"), optional("timeout", Value::None),
    ]))?;
    heap.set_attr(module, "select", Value::Object(select_fn))?;
    heap.set_attr(module, "error", Value::Object(heap.builtin_type(BuiltinType::OSError)?))?;
    heap.set_attr(module, "PIPE_BUF", Value::from(libc::PIPE_BUF as i64))?;
    for (name, flag) in [
        ("POLLIN", libc::POLLIN), ("POLLPRI", libc::POLLPRI), ("POLLOUT", libc::POLLOUT),
        ("POLLERR", libc::POLLERR), ("POLLHUP", libc::POLLHUP), ("POLLNVAL", libc::POLLNVAL),
        ("POLLRDNORM", libc::POLLRDNORM), ("POLLRDBAND", libc::POLLRDBAND),
        ("POLLWRNORM", libc::POLLWRNORM), ("POLLWRBAND", libc::POLLWRBAND),
        ("POLLRDHUP", libc::POLLRDHUP),
    ] {
        heap.set_attr(module, name, Value::from(i64::from(flag)))?;
    }

    let class = heap.type_object(TypeMetadata {
        name: "poll".into(),
        module: MODULE.into(),
        bases: vec![heap.builtin_type(BuiltinType::Object)?],
    })?;
    let _class = heap.root(Value::Object(class))?;
    heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type)?))?;
    // Private GC-traced state with neither an instance dictionary nor a
    // Python-visible descriptor for the slot.
    heap.store_type_slot_layout(class, NativeSlotLayout {
        dictionary: false,
        weakrefs: false,
        entries: vec![(class, "registered_descriptors".into())],
        solid_base: Some(class),
    })?;
    for (name, code) in [
        ("register", poll_register as NativeCode), ("modify", poll_modify),
        ("unregister", poll_unregister), ("poll", poll_wait),
    ] {
        let method = heap.method_descriptor(class, name, None, code)?;
        heap.set_attr(class, name, Value::Object(method))?;
    }
    let new = builtin(heap, module, "__new__", reject_poll_constructor, None, Signature {
        varargs: Some("args".into()), varkw: Some("kwargs".into()), ..Default::default()
    })?;
    heap.set_attr(class, "__new__", Value::Object(new))?;
    let init_subclass = heap.class_method_descriptor(class, "__init_subclass__", None, reject_poll_subclass)?;
    heap.set_attr(class, "__init_subclass__", Value::Object(init_subclass))?;
    let poll = builtin(heap, module, "poll", poll_factory, Some(class), Signature::default())?;
    heap.set_attr(module, "poll", Value::Object(poll))?;
    Ok(Value::None)
}
