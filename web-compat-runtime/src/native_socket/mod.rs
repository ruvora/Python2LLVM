//! Linux `_socket` primitives for stock socket.py import and direct native pairs.
//! Raw descriptor adoption and uncoordinated concurrent raw closes are out of scope.
#![cfg(target_os = "linux")]

use crate::{
    Argument, BoundCall, BuiltinType, CallArgs, FunctionMetadata, Heap, ModuleSpec, NativeCode,
    NativeFunction, ObjectHandle, Parameter, ParameterKind, RuntimeError, RuntimeResult, Signature,
    TypeMetadata, Value, heap::{NativeInstancePayload, slots::NativeSlotLayout},
    modules::RegisteredModule, os_errors::os_index, platform::fds, truthy,
};
use std::{
    cell::{Cell, RefCell},
    ffi::c_int,
    io,
    os::fd::RawFd,
    rc::Rc,
};

#[path = "engine.rs"]
mod engine;

use engine::{Socket, SocketInfo};

const MODULE: &str = "_socket";
const SOCKET_CLASS: &str = "_socket.socket";

#[derive(Debug)]
pub(crate) struct SocketObject {
    socket: RefCell<Option<Socket>>,
    cookie: u64,
    info: SocketInfo,
    blocking: Cell<bool>,
}

impl SocketObject {
    fn opened(socket: Socket) -> io::Result<Self> {
        let cookie = socket.cookie()?;
        let info = socket.info();
        let blocking = socket.is_blocking()?;
        Ok(Self { socket: RefCell::new(Some(socket)), cookie, info, blocking: Cell::new(blocking) })
    }

    fn check_socket(&self, socket: &Socket) -> io::Result<()> {
        match socket.cookie() {
            Ok(cookie) if cookie == self.cookie => Ok(()),
            Ok(_) => Err(io::Error::from_raw_os_error(libc::EBADF)),
            Err(error) if error.raw_os_error() == Some(libc::ENOTSOCK) => {
                Err(io::Error::from_raw_os_error(libc::EBADF))
            }
            Err(error) => Err(error),
        }
    }

    fn transfer(&self, detach: bool) -> io::Result<RawFd> {
        let mut state = self.socket.try_borrow_mut()
            .map_err(|_| io::Error::other("native socket is already borrowed"))?;
        let Some(mut socket) = state.take() else {
            return Ok(-1);
        };
        if let Err(error) = self.check_socket(&socket) {
            // A caller can use raw os.close on a borrowed fileno. If Linux
            // reused the number, disarm this owner without closing the new fd.
            socket.detach();
            return Err(error);
        }
        if detach {
            return Ok(socket.detach());
        }
        let fd = socket.fileno();
        socket.close()?;
        Ok(fd)
    }

    fn file_number(&self) -> RuntimeResult<RawFd> {
        let socket = self.socket.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
        Ok(socket.as_ref().map_or(-1, Socket::fileno))
    }

    fn operate<T>(&self, heap: &Heap, operation: impl FnOnce(&Socket) -> io::Result<T>) -> RuntimeResult<T> {
        let state = self.socket.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
        match state.as_ref() {
            Some(socket) => socket_result(heap, self.check_socket(socket).and_then(|()| operation(socket))),
            None => fds::errno_failure(heap, libc::EBADF, None),
        }
    }
}

impl Drop for SocketObject {
    fn drop(&mut self) {
        let _ = self.transfer(false);
    }
}

fn socket_result<T>(heap: &Heap, result: io::Result<T>) -> RuntimeResult<T> {
    match result {
        Ok(value) => Ok(value),
        Err(error) => match error.raw_os_error() {
            Some(errno) => fds::errno_failure(heap, errno, None),
            None => Err(RuntimeError::RuntimeError(error.to_string())),
        },
    }
}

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

fn argument<'a>(call: &'a BoundCall, name: &str) -> &'a Value {
    call.get(name).expect("bound socket argument")
}

fn c_integer(heap: &Heap, value: &Value) -> RuntimeResult<c_int> {
    c_int::try_from(os_index(heap, value, false)?).map_err(|_| {
        RuntimeError::OverflowError("Python int too large to convert to C int".into())
    })
}

fn bind(call: BoundCall, parameters: Vec<Parameter>) -> RuntimeResult<BoundCall> {
    let arguments = CallArgs {
        arguments: call.varargs.into_iter().map(Argument::Positional)
            .chain(call.varkw.into_iter().map(|(name, value)| Argument::Keyword(name, value)))
            .collect(),
    };
    Ok(Signature { parameters, ..Default::default() }.bind(&arguments)?)
}

fn receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(env)?.object()
        .ok_or_else(|| RuntimeError::TypeError("expected a socket receiver".into()))
}

fn socket(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<Rc<SocketObject>> {
    if let Some(NativeInstancePayload::Socket(socket)) = heap.native_instance_payload(receiver(heap, env)?)? {
        return Ok(socket);
    }
    fds::errno_failure(heap, libc::EBADF, None)
}

fn socket_arguments(family: c_int, socket_type: c_int, protocol: c_int) -> Vec<Parameter> {
    let kind = ParameterKind::PositionalOrKeyword;
    vec![
        Parameter::defaulted("family", kind, Value::from(i64::from(family))),
        Parameter::defaulted("type", kind, Value::from(i64::from(socket_type))),
        Parameter::defaulted("proto", kind, Value::from(i64::from(protocol))),
    ]
}

fn socket_init(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let instance = receiver(heap, env)?;
    let mut parameters = socket_arguments(-1, -1, -1);
    parameters.push(Parameter::defaulted("fileno", ParameterKind::PositionalOrKeyword, Value::None));
    let call = bind(call, parameters)?;
    let family = c_integer(heap, argument(&call, "family"))?;
    let socket_type = c_integer(heap, argument(&call, "type"))?;
    let protocol = c_integer(heap, argument(&call, "proto"))?;
    if *argument(&call, "fileno") != Value::None {
        let fd = c_integer(heap, argument(&call, "fileno"))?;
        if fd < 0 {
            return fds::errno_failure(heap, libc::EBADF, None);
        }
        return Err(RuntimeError::Unsupported("socket construction from a raw file descriptor"));
    }
    let family = if family == -1 { libc::AF_INET } else { family };
    let socket_type = if socket_type == -1 { libc::SOCK_STREAM } else { socket_type };
    let protocol = if protocol == -1 { 0 } else { protocol };
    let socket = Socket::new(family, socket_type, protocol).and_then(SocketObject::opened);
    let socket = Rc::new(socket_result(heap, socket)?);
    heap.set_native_instance_payload(instance, NativeInstancePayload::Socket(socket))?;
    Ok(Value::None)
}

fn socketpair(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let family = c_integer(heap, argument(&call, "family"))?;
    let socket_type = c_integer(heap, argument(&call, "type"))?;
    let protocol = c_integer(heap, argument(&call, "proto"))?;
    let [first, second] = socket_result(heap, Socket::pair(family, socket_type, protocol))?;
    let first = Rc::new(socket_result(heap, SocketObject::opened(first))?);
    let second = Rc::new(socket_result(heap, SocketObject::opened(second))?);
    let class = heap.cached_native_class(SOCKET_CLASS)?
        .expect("native socket class is initialized");
    let result = (|| {
        let first = heap.allocate_instance_payload(class, Some(NativeInstancePayload::Socket(first.clone())))?;
        let first = heap.root(Value::Object(first))?;
        let second = heap.allocate_instance_payload(class, Some(NativeInstancePayload::Socket(second.clone())))?;
        Ok(Value::Object(heap.tuple(vec![first.get()?, Value::Object(second)])?))
    })();
    if result.is_err() {
        let _ = first.transfer(false);
        let _ = second.transfer(false);
    }
    result
}

fn no_arguments(call: BoundCall) -> RuntimeResult<()> {
    bind(call, vec![]).map(|_| ())
}

fn fileno(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(call)?;
    Ok(Value::from(i64::from(socket(heap, env)?.file_number()?)))
}

fn close(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(call)?;
    socket_result(heap, socket(heap, env)?.transfer(false))?;
    Ok(Value::None)
}

fn detach(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(call)?;
    let fd = socket_result(heap, socket(heap, env)?.transfer(true))?;
    Ok(Value::from(i64::from(fd)))
}

fn close_fd(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let fd = c_integer(heap, argument(&call, "fd"))?;
    fds::fd_close(fd).or_else(|error| fds::errno_failure(heap, error, None))?;
    Ok(Value::None)
}

fn set_blocking(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let call = bind(call, vec![Parameter::required("flag", ParameterKind::PositionalOnly)])?;
    let blocking = truthy(heap, argument(&call, "flag"))?;
    let socket = socket(heap, env)?;
    socket.operate(heap, |socket| socket.set_blocking(blocking))?;
    socket.blocking.set(blocking);
    Ok(Value::None)
}

fn get_blocking(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(call)?;
    Ok(Value::Bool(socket(heap, env)?.blocking.get()))
}

fn get_timeout(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(call)?;
    Ok(if socket(heap, env)?.blocking.get() { Value::None } else { Value::Float(0.0) })
}

fn buffer_parameters(name: &str) -> Vec<Parameter> {
    vec![
        Parameter::required(name, ParameterKind::PositionalOnly),
        Parameter::defaulted("flags", ParameterKind::PositionalOnly, Value::from(0i64)),
    ]
}

fn send(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let call = bind(call, buffer_parameters("data"))?;
    let data = fds::readable_bytes(heap, argument(&call, "data"))?;
    let flags = c_integer(heap, argument(&call, "flags"))?;
    let sent = socket(heap, env)?.operate(heap, |socket| socket.send(&data, flags))?;
    Ok(Value::Int(sent.into()))
}

fn recv(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let call = bind(call, buffer_parameters("buffersize"))?;
    let size = os_index(heap, argument(&call, "buffersize"), false)?;
    let flags = c_integer(heap, argument(&call, "flags"))?;
    let size = usize::try_from(size)
        .map_err(|_| RuntimeError::ValueError("negative buffersize in recv".into()))?;
    if size == 0 {
        return Ok(Value::from(Vec::<u8>::new()));
    }
    socket(heap, env)?.operate(heap, |socket| socket.recv(size, flags)).map(Value::from)
}

fn family(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(i64::from(socket(heap, env)?.info.family)))
}

fn socket_type(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(i64::from(socket(heap, env)?.info.socket_type)))
}

fn protocol(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(i64::from(socket(heap, env)?.info.protocol)))
}

fn install_type(heap: &Heap, module: ObjectHandle) -> RuntimeResult<()> {
    let class = if let Some(class) = heap.cached_native_class(SOCKET_CLASS)? {
        class
    } else {
        let class = heap.type_object(TypeMetadata {
            name: "socket".into(),
            module: MODULE.into(),
            bases: vec![heap.builtin_type(BuiltinType::Object)?],
        })?;
        let _class = heap.root(Value::Object(class))?;
        heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type)?))?;
        heap.store_type_slot_layout(class, NativeSlotLayout {
            dictionary: false, weakrefs: false, entries: Vec::new(), solid_base: Some(class),
        })?;
        let init = heap.slot_wrapper_descriptor(class, "__init__", None, socket_init)?;
        heap.set_attr(class, "__init__", Value::Object(init))?;
        for (name, code) in [
            ("close", close as NativeCode), ("detach", detach), ("fileno", fileno),
            ("setblocking", set_blocking), ("getblocking", get_blocking),
            ("gettimeout", get_timeout), ("send", send), ("recv", recv),
        ] {
            let method = heap.method_descriptor(class, name, None, code)?;
            heap.set_attr(class, name, Value::Object(method))?;
        }
        for (name, code) in [("family", family as NativeCode), ("type", socket_type), ("proto", protocol)] {
            let property = heap.getset_descriptor(class, name, None, Some(code), None)?;
            heap.set_attr(class, name, Value::Object(property))?;
        }
        heap.cache_native_class(SOCKET_CLASS, class)?;
        class
    };
    heap.set_attr(module, "socket", Value::Object(class))
}

fn initialize(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = env.expect("native socket initializer");
    install_type(heap, module)?;
    heap.set_attr(module, "error", Value::Object(heap.builtin_type(BuiltinType::OSError)?))?;
    heap.set_attr(module, "timeout", Value::Object(heap.builtin_type(BuiltinType::TimeoutError)?))?;
    heap.set_attr(module, "has_ipv6", Value::Bool(engine::has_ipv6()))?;
    for &(name, value) in engine::CONSTANTS {
        heap.set_attr(module, name, Value::from(i64::from(value)))?;
    }
    for (name, code, parameters) in [
        ("socketpair", socketpair as NativeCode, socket_arguments(libc::AF_UNIX, libc::SOCK_STREAM, 0)),
        ("close", close_fd, vec![Parameter::required("fd", ParameterKind::PositionalOnly)]),
    ] {
        let function = heap.builtin_function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: name.into(), qualname: name.into(), module: MODULE.into(),
                signature: Signature { parameters, ..Default::default() },
                ..Default::default()
            },
        })?;
        heap.bind_builtin_receiver(function, Value::Object(module))?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    Ok(Value::None)
}
