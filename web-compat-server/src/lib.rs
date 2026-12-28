//! Owner-thread native Python ASGI/WSGI adapters over the HTTP/1 transport.
//! Heap objects never cross the transport thread; only owned bytes and channels
//! do. Each source step explicitly enters its request's native Context; no
//! guard crosses an I/O await. Native ASGI tasks keep their own context on the
//! same owner thread.
use pyrustc_web_compat_runtime::{Heap, RuntimeError, RuntimeResult, Value};
mod asgi;
mod asgi_tasks;
mod anyio_backend;
#[cfg(pyrustc_reference_leaf)]
#[path = "../../web-runtime/src/reference_leaf.rs"]
mod reference_leaf;
mod server;
mod session;
mod wsgi;
pub mod wsgi_io;
pub use server::{Interface, serve, serve_asgi_with_native_plan, serve_asgi_with_transport_plan};
pub const ABI_FINGERPRINT: &str = env!("PYRUSTC_COMPAT_SERVER_ABI");
#[used]
pub static ABI_MARKER: &str = concat!(
    "pyrustc-compat-server-abi/",
    env!("PYRUSTC_COMPAT_SERVER_ABI"),
    "/target/",
    env!("PYRUSTC_COMPAT_SERVER_TARGET"),
    "/end"
);

#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub max_requests: usize,
    pub max_body_bytes: usize,
    pub max_response_bytes: usize,
    pub shutdown_timeout: std::time::Duration,
    pub lifespan: bool,
}
impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: 8000,
            max_requests: 0,
            max_body_bytes: 8 * 1024 * 1024,
            max_response_bytes: 16 * 1024 * 1024,
            shutdown_timeout: std::time::Duration::from_secs(5),
            lifespan: true,
        }
    }
}
fn protocol_error(message: impl Into<String>) -> RuntimeError {
    RuntimeError::RuntimeError(message.into())
}
fn io_error(heap: &Heap, error: std::io::Error) -> RuntimeResult<RuntimeError> {
    let exception = heap.os_error_from_io(error, None, None)?;
    heap.raise(exception)
}
fn unicode(value: &Value, name: &str) -> RuntimeResult<String> {
    match value {
        Value::Unicode(text) => Ok(text.to_string()),
        _ => Err(RuntimeError::TypeError(format!("{name} must be str"))),
    }
}
fn bytes(value: &Value, name: &str) -> RuntimeResult<Vec<u8>> {
    match value {
        Value::Bytes(body) => Ok(body.to_vec()),
        _ => Err(RuntimeError::TypeError(format!("{name} must be bytes"))),
    }
}
fn integer(value: &Value, name: &str) -> RuntimeResult<i64> {
    match value {
        Value::Int(value) => value
            .to_string()
            .parse()
            .map_err(|_| RuntimeError::OverflowError(format!("{name} is out of range"))),
        Value::Bool(value) => Ok(i64::from(*value)),
        _ => Err(RuntimeError::TypeError(format!("{name} must be int"))),
    }
}
fn py_error(error: pyrustc_runtime::PyError) -> RuntimeError {
    let message = error.message().unwrap_or_else(|_| error.to_string());
    match error.kind {
        pyrustc_runtime::ErrorKind::ValueError => RuntimeError::ValueError(message),
        pyrustc_runtime::ErrorKind::TypeError => RuntimeError::TypeError(message),
        _ => protocol_error(message),
    }
}
fn transport_error(heap: &Heap, error: pyrustc_web_runtime::TransportError) -> RuntimeError {
    match error {
        pyrustc_web_runtime::TransportError::Protocol(message) => protocol_error(message),
        other => {
            let kind = match other {
                pyrustc_web_runtime::TransportError::Timeout => std::io::ErrorKind::TimedOut,
                _ => std::io::ErrorKind::BrokenPipe,
            };
            heap.native_host_scope(|heap| {
                io_error(heap, std::io::Error::new(kind, other.to_string()))
            })
            .unwrap_or_else(|error| error)
        }
    }
}

/// Installs a real native adapter module. This is a server boundary, not an
/// asyncio implementation or a replacement for any Python web framework.
pub fn initialize_module(
    heap: &mut Heap,
    environment: Option<pyrustc_web_compat_runtime::ObjectHandle>,
    _: pyrustc_web_compat_runtime::BoundCall,
) -> RuntimeResult<Value> {
    use pyrustc_web_compat_runtime::*;
    let module =
        environment.ok_or_else(|| protocol_error("pyrustc_web initializer has no module"))?;
    heap.set_attr(module, "__builtins__", Value::Object(heap.builtins()?))?;
    wsgi_io::initialize(heap, module)?;
    for (name, code, asgi) in [
        ("serve_asgi", native_asgi as NativeCode, true),
        ("serve_fastapi_reference", native_fastapi_reference as NativeCode, true),
        ("serve_wsgi", native_wsgi as NativeCode, false),
    ] {
        let mut parameters = vec![Parameter::required(
            "application",
            ParameterKind::PositionalOnly,
        )];
        for (name, value) in [
            ("host", Value::from("127.0.0.1")),
            ("port", Value::from(8000)),
            ("max_requests", Value::from(0)),
            ("max_body_bytes", Value::from(8 * 1024 * 1024)),
            ("max_response_bytes", Value::from(16 * 1024 * 1024)),
            ("shutdown_timeout_ms", Value::from(5000)),
        ] {
            parameters.push(Parameter::defaulted(
                name,
                ParameterKind::KeywordOnly,
                value,
            ));
        }
        if asgi {
            parameters.push(Parameter::defaulted(
                "lifespan",
                ParameterKind::KeywordOnly,
                Value::Bool(true),
            ));
        }
        let function = heap.builtin_function(NativeFunction {
            code,
            environment: Some(module),
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: format!("pyrustc_web.{name}"),
                module: "pyrustc_web".into(),
                signature: Signature {
                    parameters,
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    Ok(Value::None)
}
fn configured(
    args: &pyrustc_web_compat_runtime::BoundCall,
    asgi: bool,
) -> RuntimeResult<ServerConfig> {
    let get = |name: &str| {
        args.get(name)
            .ok_or_else(|| protocol_error(format!("missing server option {name}")))
    };
    let nonnegative = |name: &str| -> RuntimeResult<usize> {
        usize::try_from(integer(get(name)?, name)?)
            .map_err(|_| RuntimeError::ValueError(format!("{name} must be nonnegative")))
    };
    let port = u16::try_from(integer(get("port")?, "port")?)
        .map_err(|_| RuntimeError::ValueError("port must be between 0 and 65535".into()))?;
    let lifespan = if asgi {
        match get("lifespan")? {
            Value::Bool(value) => *value,
            _ => return Err(RuntimeError::TypeError("lifespan must be bool".into())),
        }
    } else {
        false
    };
    Ok(ServerConfig {
        host: unicode(get("host")?, "host")?,
        port,
        max_requests: nonnegative("max_requests")?,
        max_body_bytes: nonnegative("max_body_bytes")?,
        max_response_bytes: nonnegative("max_response_bytes")?,
        shutdown_timeout: std::time::Duration::from_millis(
            u64::try_from(nonnegative("shutdown_timeout_ms")?)
                .map_err(|_| RuntimeError::ValueError("shutdown timeout is too large".into()))?,
        ),
        lifespan,
    })
}
fn native_asgi(
    heap: &mut Heap,
    env: Option<pyrustc_web_compat_runtime::ObjectHandle>,
    args: pyrustc_web_compat_runtime::BoundCall,
) -> RuntimeResult<Value> {
    native_serve(heap, env, args, Interface::Asgi)
}
fn native_wsgi(
    heap: &mut Heap,
    env: Option<pyrustc_web_compat_runtime::ObjectHandle>,
    args: pyrustc_web_compat_runtime::BoundCall,
) -> RuntimeResult<Value> {
    native_serve(heap, env, args, Interface::Wsgi)
}
fn native_fastapi_reference(
    heap: &mut Heap,
    env: Option<pyrustc_web_compat_runtime::ObjectHandle>,
    args: pyrustc_web_compat_runtime::BoundCall,
) -> RuntimeResult<Value> {
    install_bytearray_decode(heap)?;
    #[cfg(pyrustc_reference_leaf)]
    if let Some(app) = args.get("application").and_then(Value::object) {
        let installed = heap.get_attr(app, "__pyrustc_request_proof__")?;
        if matches!(installed, Some(Value::Unicode(ref proof)) if proof.to_string() == reference_leaf::PROOF) {
            let config = configured(&args, true)?;
            return Ok(Value::from(server::serve_fastapi_with_transport_plan(
                heap,
                env.ok_or_else(|| protocol_error("server has no module"))?,
                Value::Object(app),
                config,
                reference_leaf::ReferencePlan::new(),
            )?));
        }
    }
    native_serve(heap, env, args, Interface::FastApiReference)
}

fn install_bytearray_decode(heap: &Heap) -> RuntimeResult<()> {
    use pyrustc_web_compat_runtime::BuiltinType;
    let bytearray = heap.builtin_type(BuiltinType::ByteArray)?;
    if heap.lookup_type_attr(bytearray, "decode")?.is_none() {
        let method = heap.method_descriptor(
            bytearray,
            "decode",
            Some("Decode the bytearray using the codec registered for encoding."),
            decode_bytearray,
        )?;
        heap.set_attr(bytearray, "decode", Value::Object(method))?;
    }
    Ok(())
}

fn decode_bytearray(
    heap: &mut Heap,
    env: Option<pyrustc_web_compat_runtime::ObjectHandle>,
    bound: pyrustc_web_compat_runtime::BoundCall,
) -> RuntimeResult<Value> {
    use pyrustc_web_compat_runtime::{BuiltinType, CallArgs};
    let receiver = heap.native_method_receiver(env)?;
    let bytes_type = heap.builtin_type(BuiltinType::Bytes)?;
    let mut constructor = CallArgs::default();
    constructor.positional(receiver);
    let snapshot = heap.call(bytes_type, constructor)?;
    let decode = heap.get_attribute(snapshot.get()?, "decode")?;
    let mut arguments = CallArgs::default();
    for value in bound.varargs {
        arguments.positional(value);
    }
    for (name, value) in bound.varkw {
        arguments.keyword(name, value);
    }
    heap.call(decode.get()?.object().ok_or_else(|| protocol_error("bytes.decode is not callable"))?, arguments)?
        .get()
}
fn native_serve(
    heap: &mut Heap,
    env: Option<pyrustc_web_compat_runtime::ObjectHandle>,
    args: pyrustc_web_compat_runtime::BoundCall,
    interface: Interface,
) -> RuntimeResult<Value> {
    let config = configured(&args, interface.is_asgi())?;
    let app = args
        .get("application")
        .ok_or_else(|| protocol_error("server requires an application"))?
        .clone();
    Ok(Value::from(serve(
        heap,
        env.ok_or_else(|| protocol_error("server has no module"))?,
        app,
        config,
        interface,
    )?))
}
