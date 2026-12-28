//! Explicit native standard-library adapters. No source/bytecode interpreter.
//!
//! `version_info` describes the requested Python comparison baseline, while
//! `implementation` identifies the actual pyrustc runtime. Version tuples are
//! plain native tuples for now; namedtuple attributes, complete loader/finder
//! protocols, bytecode inspection and sizeof remain unimplemented.
//!
//! Sys fields: modules is the actual traced import dictionary; platform,
//! byteorder, maxsize, executable, argv/orig_argv and initial executable-directory
//! path come from this native process/target. configure_sys_argv_path permits
//! explicit CLI/embedder configuration; path currently does not drive a Python
//! filesystem finder. version_info/hexversion describe only the 3.14.8 comparison
//! baseline. implementation.name is pyrustc, implementation.version is this
//! runtime crate's Cargo version, cache_tag is None because no Python bytecode
//! cache exists, and _multiarch is the actual Rust target. implementation is a
//! NativeImplementation instance, not a claim of complete SimpleNamespace or
//! version_info namedtuple compatibility. __spec__/__loader__ are actual native
//! metadata objects. _getframe, exception and exc_info expose real source frames
//! and active exceptions; getsizeof deliberately raises Unsupported. Dynamic eval,
//! Python C API versions and unimplemented importlib exports remain
//! pending; this adapter does not manufacture successful values for them.
use crate::{
    BoundCall, BuiltinType, FunctionMetadata, Heap, ModuleSpec, NativeCode, NativeFunction,
    ObjectHandle, Parameter, ParameterKind, RootGuard, RuntimeError, RuntimeResult, Signature,
    TypeMetadata, Value,
};
use num_traits::ToPrimitive;

pub const PYTHON_COMPARISON_VERSION: (i64, i64, i64) = (3, 14, 8);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SysRuntimeConfig {
    pub argv: Vec<String>,
    pub path: Vec<String>,
}
impl SysRuntimeConfig {
    /// Values come from this native process, never the build-time CPython host.
    /// Non-UTF-8 OS strings require a future surrogate-escape representation.
    pub fn from_process() -> RuntimeResult<Self> {
        let argv = std::env::args_os()
            .map(|argument| {
                argument.into_string().map_err(|_| {
                    RuntimeError::Unsupported(
                        "non-UTF-8 sys.argv requires surrogate-escape support",
                    )
                })
            })
            .collect::<RuntimeResult<Vec<_>>>()?;
        let executable = std::env::current_exe().map_err(|error| {
            RuntimeError::RuntimeError(format!("cannot determine native executable: {error}"))
        })?;
        let path = executable
            .parent()
            .map(|path| {
                path.to_str()
                    .map(str::to_owned)
                    .ok_or(RuntimeError::Unsupported(
                        "non-UTF-8 sys.path requires surrogate-escape support",
                    ))
            })
            .transpose()?
            .into_iter()
            .collect();
        Ok(Self { argv, path })
    }
}

pub fn native_platform() -> &'static str {
    if cfg!(target_os = "windows") {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        std::env::consts::OS
    }
}
pub fn native_byteorder() -> &'static str {
    if cfg!(target_endian = "little") {
        "little"
    } else {
        "big"
    }
}

impl Heap {
    pub fn ensure_sys_module(&mut self) -> RuntimeResult<RootGuard> {
        self.import_module("sys")
    }
    pub fn ensure_importlib_module(&mut self) -> RuntimeResult<RootGuard> {
        self.import_module("importlib")
    }

    /// Configure explicit embedder/CLI values without importing ambient Python
    /// paths. The finite native registry currently does not search sys.path for
    /// source files; this mutable list is truthful configuration metadata.
    pub fn configure_sys_argv_path(
        &mut self,
        argv: Vec<String>,
        path: Vec<String>,
    ) -> RuntimeResult<()> {
        let module = self.ensure_sys_module()?;
        let handle = module
            .get()?
            .object()
            .ok_or_else(|| RuntimeError::TypeError("sys cache entry is not a module".into()))?;
        if self.kind(handle)? != crate::ObjectKind::Module {
            return Err(RuntimeError::TypeError(
                "sys cache entry is not a module".into(),
            ));
        }
        let argv = self.list(argv.into_iter().map(Value::from).collect())?;
        self.set_attr(handle, "argv", Value::Object(argv))?;
        let path = self.list(path.into_iter().map(Value::from).collect())?;
        self.set_attr(handle, "path", Value::Object(path))
    }

    /// The importlib function uses the engine directly, independently of a
    /// caller's captured/mutated builtin __import__ hook, as CPython 3.14 does.
    pub fn importlib_import_module(
        &mut self,
        name: Value,
        package: Value,
    ) -> RuntimeResult<RootGuard> {
        let Value::Unicode(name) = name else {
            if name.object().is_some() {
                return Err(RuntimeError::Unsupported(
                    "custom importlib name.startswith/slicing protocol is not implemented",
                ));
            }
            let class = self.type_of(&name)?;
            let type_name = self.type_metadata(class)?.name;
            let error = self.builtin_exception(
                BuiltinType::AttributeError,
                vec![Value::from(format!(
                    "'{type_name}' object has no attribute 'startswith'"
                ))],
                None,
            )?;
            return Err(self.raise(error)?);
        };
        let level = name.bytes().take_while(|byte| *byte == b'.').count();
        if level == 0 {
            return self.import_module(&name);
        }
        if !crate::truthy(self, &package)? {
            return Err(RuntimeError::TypeError(format!(
                "the 'package' argument is required to perform a relative import for {}",
                crate::ops::unicode_repr(&name)
            )));
        }
        let Value::Unicode(package) = package else {
            return Err(RuntimeError::TypeError(
                "__package__ not set to a string".into(),
            ));
        };
        let level = i32::try_from(level).map_err(|_| {
            RuntimeError::OverflowError("relative import level is too large".into())
        })?;
        let absolute =
            crate::import_hooks::resolved_name(&name[level as usize..], &package, level)?;
        self.import_module(&absolute)
    }
}

fn version_tuple(heap: &Heap, version: (i64, i64, i64)) -> RuntimeResult<ObjectHandle> {
    heap.tuple(vec![
        Value::from(version.0),
        Value::from(version.1),
        Value::from(version.2),
        Value::from("final"),
        Value::from(0i64),
    ])
}
fn runtime_version() -> (i64, i64, i64) {
    let mut parts = env!("CARGO_PKG_VERSION").split('.').map(|part| {
        part.split('-')
            .next()
            .unwrap()
            .parse::<i64>()
            .expect("Cargo runtime version component")
    });
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}
fn install_function(
    heap: &Heap,
    module: ObjectHandle,
    name: &str,
    code: NativeCode,
    signature: Signature,
    builtin: bool,
) -> RuntimeResult<()> {
    let function = NativeFunction {
        code,
        environment: Some(module),
        metadata: FunctionMetadata {
            name: name.into(),
            qualname: name.into(),
            module: heap.module_name(module)?,
            signature,
            ..Default::default()
        },
    };
    let function = if builtin {
        heap.builtin_function(function)?
    } else {
        heap.function_with_globals(function, module, None)?
    };
    if builtin {heap.bind_builtin_receiver(function,Value::Object(module))?;}
    heap.set_attr(module, name, Value::Object(function))
}

pub fn initialize_sys(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment
        .ok_or_else(|| RuntimeError::TypeError("sys initializer requires a module".into()))?;
    let config = SysRuntimeConfig::from_process()?;
    let modules = heap.modules_dict()?;
    heap.set_attr(module, "modules", Value::Object(modules))?;
    heap.set_attr(module, "platform", Value::from(native_platform()))?;
    heap.set_attr(module, "byteorder", Value::from(native_byteorder()))?;
    heap.set_attr(module, "maxsize", Value::from(isize::MAX as i64))?;
    crate::native_sys_hash_info::install(heap, module)?;
    crate::native_sys_float_info::install(heap, module)?;
    heap.set_attr(module, "hexversion", Value::from(0x030e08f0i64))?;
    heap.set_attr(
        module,
        "version",
        Value::from(format!(
            "3.14.8 (pyrustc {}; native AOT comparison baseline) [Rust]",
            env!("CARGO_PKG_VERSION")
        )),
    )?;
    let version = version_tuple(heap, PYTHON_COMPARISON_VERSION)?;
    heap.set_attr(module, "version_info", Value::Object(version))?;
    let flags = heap.native_sys_flags()?;
    let _flags = heap.root(Value::Object(flags))?;
    heap.set_attr(module, "flags", Value::Object(flags))?;
    let warning_options = heap.list(Vec::new())?;
    heap.set_attr(module, "warnoptions", Value::Object(warning_options))?;
    let argv = heap.list(config.argv.into_iter().map(Value::from).collect())?;
    heap.set_attr(module, "argv", Value::Object(argv))?;
    let original = heap.list(heap.list_items(argv)?)?;
    heap.set_attr(module, "orig_argv", Value::Object(original))?;
    let path = heap.list(config.path.into_iter().map(Value::from).collect())?;
    heap.set_attr(module, "path", Value::Object(path))?;
    crate::native_sys_meta_path::install(heap, module)?;
    crate::native_sys_path::install(heap, module)?;
    let executable = std::env::current_exe()
        .map_err(|error| {
            RuntimeError::RuntimeError(format!("cannot determine native executable: {error}"))
        })?
        .into_os_string()
        .into_string()
        .map_err(|_| {
            RuntimeError::Unsupported("non-UTF-8 executable path requires surrogate-escape support")
        })?;
    #[cfg(target_os = "linux")]
    crate::native_sysconfig::install_sys_path_metadata(heap, module, &executable)?;
    heap.set_attr(module, "executable", Value::from(executable))?;

    let object = heap.builtin_type(BuiltinType::Object)?;
    let class = heap.type_object(TypeMetadata {
        name: "NativeImplementation".into(),
        module: "pyrustc".into(),
        bases: vec![object],
    })?;
    let implementation = heap.instance(class)?;
    heap.set_attr(implementation, "name", Value::from("pyrustc"))?;
    heap.set_attr(implementation, "cache_tag", Value::None)?;
    heap.set_attr(
        implementation,
        "_multiarch",
        Value::from(env!("PYRUSTC_COMPAT_TARGET")),
    )?;
    let version = version_tuple(heap, runtime_version())?;
    heap.set_attr(implementation, "version", Value::Object(version))?;
    let (major, minor, micro) = runtime_version();
    heap.set_attr(
        implementation,
        "hexversion",
        Value::from((major << 24) | (minor << 16) | (micro << 8) | 0xf0),
    )?;
    heap.set_attr(module, "implementation", Value::Object(implementation))?;
    let mut names = vec![
        Value::from("builtins"),
        Value::from("sys"),
        Value::from("_typing"),
        Value::from("_abc"),
        Value::from("atexit"),
        Value::from("_string"),
        Value::from("_contextvars"),
        Value::from("itertools"),
        Value::from("_operator"),
        Value::from("time"),
        Value::from("_thread"),
        Value::from("_sre"),
        Value::from("_codecs"),
        Value::from("_ast"),
        Value::from("_imp"),
        Value::from("_warnings"),
        Value::from("marshal"),
        Value::from("_opcode"),
        Value::from("_weakref"),
        Value::from("_collections"),
        Value::from("errno"),
        Value::from(crate::native_os_backend()),
    ];
    if cfg!(target_os = "linux") {
        names.push(Value::from("_signal"));
    }
    #[cfg(target_os = "linux")]
    names.push(Value::from(crate::native_sysconfig::DATA_MODULE));
    let names = heap.tuple(names)?;
    heap.set_attr(module, "builtin_module_names", Value::Object(names))?;
    for (name, code, signature) in [
        ("getfilesystemencoding", filesystem_encoding as NativeCode, Signature::default()),
        ("getfilesystemencodeerrors", filesystem_encoding_errors as NativeCode, Signature::default()),
        ("_get_cpu_count_config", crate::platform::get_cpu_count_config as NativeCode, Signature::default()),
        ("intern",native_intern as NativeCode,Signature{varargs:Some("args".into()),varkw:Some("kwargs".into()),..Default::default()}),
        (
            "_getframe",
            native_getframe as NativeCode,
            Signature {
                parameters: vec![Parameter::defaulted(
                    "depth",
                    ParameterKind::PositionalOnly,
                    Value::from(0i64),
                )],
                ..Default::default()
            },
        ),
        ("exception", native_exception, Signature::default()),
        ("exc_info", native_exc_info, Signature::default()),
        ("getrecursionlimit", native_getrecursionlimit, Signature::default()),
        (
            "_clear_type_descriptors",
            native_clear_type_descriptors,
            Signature {
                parameters: vec![Parameter::required("type", ParameterKind::PositionalOnly)],
                ..Default::default()
            },
        ),
        (
            "setrecursionlimit",
            native_setrecursionlimit,
            Signature {
                parameters: vec![Parameter::required("limit", ParameterKind::PositionalOnly)],
                ..Default::default()
            },
        ),
        (
            "getsizeof",
            pending_sizeof,
            Signature {
                varargs: Some("arguments".into()),
                ..Default::default()
            },
        ),
    ] {
        install_function(heap, module, name, code, signature, true)?;
    }
    #[cfg(target_os = "linux")]
    crate::native_sys_stdio::install(heap, module)?;
    Ok(Value::None)
}

impl Heap {
    #[doc(hidden)]
    pub fn finish_process_output(&mut self, result: RuntimeResult<()>) -> RuntimeResult<()> {
        #[cfg(target_os = "linux")]
        {
            let _exception = match &result {
                Err(RuntimeError::Raised(handle)) => Some(self.root(Value::Object(*handle))?),
                _ => None,
            };
            let flush = crate::native_sys_stdio::flush(self);
            return result.and(flush);
        }
        #[cfg(not(target_os = "linux"))]
        result
    }

    #[doc(hidden)]
    pub fn finish_executable(&mut self, result: RuntimeResult<()>) -> std::process::ExitCode {
        use std::io::Write;
        use std::process::ExitCode;

        let status = match self.finish_process_output(result) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                if let Some(code) = self.system_exit_code(&error) {
                    if code == Value::None {
                        ExitCode::SUCCESS
                    } else if let Ok(Some(integer)) = self.native_integer(&code) {
                        ExitCode::from(integer.to_i64().unwrap_or(-1) as u8)
                    } else {
                        if let Ok(message) = crate::formatting::string_value(self, &code) {
                            let _ = writeln!(std::io::stderr(), "{message}");
                        }
                        ExitCode::FAILURE
                    }
                } else {
                    let _ = std::io::stderr().write_all(self.render_error(&error).as_bytes());
                    ExitCode::FAILURE
                }
            }
        };
        let cleanup = self.run_atexit();
        if let Err(error) = self.finish_process_output(cleanup) {
            let _ = std::io::stderr().write_all(self.render_error(&error).as_bytes());
            return ExitCode::FAILURE;
        }
        status
    }

    fn system_exit_code(&self, error: &RuntimeError) -> Option<Value> {
        let RuntimeError::Raised(handle) = error else {
            return None;
        };
        let class = self.exception_info(*handle).ok()?.class?;
        let system_exit = self.cached_builtin_type(BuiltinType::SystemExit).ok()??;
        if !self.is_subclass(class, system_exit).ok()? {
            return None;
        }
        Some(self.get_attr(*handle, "code").ok()?.unwrap_or(Value::None))
    }
}

fn filesystem_encoding(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from("utf-8"))
}

fn native_clear_type_descriptors(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let value = call.get("type").expect("bound type");
    let Some(class) = value.object().filter(|class| heap.kind(*class) == Ok(crate::ObjectKind::Type)) else {
        let name = heap.type_metadata(heap.type_of(value)?)?.name;
        return Err(RuntimeError::TypeError(format!(
            "_clear_type_descriptors() argument must be type, not {name}"
        )));
    };
    if heap.cached_builtin_kind(class)?.is_some_and(|kind| kind != BuiltinType::Generic)
        || heap.immutable_sys_tuple_info(class)?.is_some()
    {
        return Err(RuntimeError::TypeError("argument is immutable".into()));
    }
    heap.clear_type_descriptors(class)?;
    Ok(Value::None)
}

fn native_getrecursionlimit(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(i64::from(heap.recursion_limit()?)))
}

fn native_setrecursionlimit(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let Value::Int(limit) = crate::native_operator_index(heap, call.get("limit").expect("bound limit"))? else {
        unreachable!("native operator index returns int");
    };
    let limit = limit.to_i32().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C int".into())
    })?;
    heap.set_recursion_limit(limit)?;
    Ok(Value::None)
}

fn filesystem_encoding_errors(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    // The native string representation stores Unicode scalar values. Raw Unix
    // paths can still be passed as bytes without a lossy text conversion.
    Ok(Value::from("strict"))
}

fn native_intern(heap:&mut Heap,_:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{
    if !call.varkw.is_empty(){return Err(RuntimeError::TypeError("sys.intern() takes no keyword arguments".into()));}
    if call.varargs.len()!=1{return Err(RuntimeError::TypeError(format!("sys.intern() takes exactly one argument ({} given)",call.varargs.len())));}
    heap.intern_unicode(call.varargs[0].clone())
}
pub fn initialize_importlib(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment
        .ok_or_else(|| RuntimeError::TypeError("importlib initializer requires a module".into()))?;
    let builtins = heap.builtins()?;
    heap.set_attr(module, "__builtins__", Value::Object(builtins))?;
    install_function(
        heap,
        module,
        "import_module",
        native_import_module,
        Signature {
            parameters: vec![
                Parameter::required("name", ParameterKind::PositionalOrKeyword),
                Parameter::defaulted("package", ParameterKind::PositionalOrKeyword, Value::None),
            ],
            ..Default::default()
        },
        false,
    )?;
    Ok(Value::None)
}

fn native_import_module(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    heap.importlib_import_module(
        call.get("name").expect("bound name").clone(),
        call.get("package").expect("bound package").clone(),
    )?
    .get()
}
fn native_getframe(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let depth = call
        .get("depth")
        .cloned()
        .unwrap_or_else(|| Value::from(0i64));
    let integer = match &depth {
        Value::Int(value) => value.clone(),
        Value::Bool(value) => i64::from(*value).into(),
        _ => {
            let value = crate::invoke_special(heap, &depth, "__index__", &[])?
                .ok_or_else(|| {
                    let type_name = heap
                        .type_of(&depth)
                        .and_then(|class| heap.type_metadata(class))
                        .map(|class| class.name)
                        .unwrap_or_else(|_| depth.kind().into());
                    RuntimeError::TypeError(format!(
                        "'{type_name}' object cannot be interpreted as an integer"
                    ))
                })?
                .get()?;
            match value {
                Value::Int(value) => value,
                Value::Bool(value) => i64::from(value).into(),
                value => {
                    return Err(RuntimeError::TypeError(format!(
                        "__index__ returned non-int (type {})",
                        value.kind()
                    )));
                }
            }
        }
    };
    let depth = integer.to_i32().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C int".into())
    })?;
    heap.get_frame(depth.max(0) as usize)?.get()
}
fn native_exception(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(heap
        .active_exception()?
        .map(Value::Object)
        .unwrap_or(Value::None))
}
fn native_exc_info(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let values = if let Some(exception) = heap.active_exception()? {
        let info = heap.exception_info(exception)?;
        vec![
            Value::Object(heap.type_of(&Value::Object(exception))?),
            Value::Object(exception),
            info.traceback.map(Value::Object).unwrap_or(Value::None),
        ]
    } else {
        vec![Value::None, Value::None, Value::None]
    };
    Ok(Value::Object(heap.tuple(values)?))
}
fn pending_sizeof(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Err(RuntimeError::Unsupported(
        "sys.getsizeof requires a defined native object-size contract, which is not implemented",
    ))
}

pub(crate) fn sys_definition() -> crate::modules::RegisteredModule {
    crate::modules::RegisteredModule::Native {
        spec: ModuleSpec {
            name: "sys".into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize_sys,
        provenance: crate::ModuleProvenance::default(),
    }
}
pub(crate) fn importlib_definition() -> crate::modules::RegisteredModule {
    crate::modules::RegisteredModule::Native {
        spec: ModuleSpec {
            name: "importlib".into(),
            filename: None,
            package: "importlib".into(),
            search_paths: Some(Vec::new()),
        },
        code: initialize_importlib,
        provenance: crate::ModuleProvenance::default(),
    }
}
