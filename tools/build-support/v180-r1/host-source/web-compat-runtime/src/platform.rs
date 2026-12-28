//! Finite native nt/Linux-posix backend. Lib/os.py remains the original source.
//! Unicode paths are scalar UTF-8. NativeIO, stat with dir_fd, process creation,
//! environment mutation and surrogate paths remain outside this backend.
use crate::{
    BoundCall, BuiltinType, FunctionMetadata, Heap, ModuleSpec, NativeCode, NativeFunction,
    ObjectHandle, Parameter, ParameterKind, RootGuard, RuntimeError, RuntimeResult, Signature,
    Value,
};
use std::path::{Path, PathBuf};
#[cfg(any(windows, target_os = "linux"))]
pub(crate) mod fds;
mod cpu;
mod errno;
#[cfg(target_os = "linux")]
mod process;
#[cfg(any(windows, target_os = "linux"))]
mod removal;
pub(crate) use cpu::get_cpu_count_config;
pub use errno::initialize_errno;
#[derive(Clone, Debug)]
pub struct NativeStatResult {
    pub values: Vec<Value>,
    pub attributes: Vec<(String, Value)>,
}
impl NativeStatResult {
    pub(crate) fn edges(&self) -> Vec<Value> {
        self.values
            .iter()
            .cloned()
            .chain(self.attributes.iter().map(|(_, v)| v.clone()))
            .collect()
    }
}
pub fn native_os_backend() -> &'static str {
    if cfg!(windows) { "nt" } else { "posix" }
}
fn typename(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    Ok(heap.type_metadata(heap.type_of(value)?)?.name)
}
/// Class-level fspath dispatch. Exact strings/bytes keep their buffer identity.
pub fn os_fspath(heap: &Heap, value: Value) -> RuntimeResult<RootGuard> {
    filesystem_path(heap, value, None)
}
fn filesystem_path(heap: &Heap, value: Value, operation: Option<&str>) -> RuntimeResult<RootGuard> {
    let _value = heap.root(value.clone())?;
    if matches!(value, Value::Bytes(_)) || heap.native_unicode(&value)?.is_some() {
        return heap.root(value);
    }
    let type_name = typename(heap, &value)?;
    let method = if let Some(class) = heap.special_class(&value)? {
        heap.lookup_type_attr(class, "__fspath__")?
    } else {
        None
    };
    let Some(method) = method.filter(|v| *v != Value::None) else {
        let message = match operation {
            Some(operation) => format!(
                "{operation}: path should be string, bytes or os.PathLike, not {type_name}"
            ),
            None => format!("expected str, bytes or os.PathLike object, not {type_name}"),
        };
        return Err(RuntimeError::TypeError(message));
    };
    let _method = heap.root(method)?;
    let result = crate::invoke_special(heap, &value, "__fspath__", &[])?.ok_or(
        RuntimeError::Unsupported("fspath slot disappeared without a callback"),
    )?;
    let returned = result.get()?;
    if !matches!(returned, Value::Bytes(_)) && heap.native_unicode(&returned)?.is_none() {
        return Err(RuntimeError::TypeError(format!(
            "expected {type_name}.__fspath__() to return str or bytes, not {}",
            typename(heap, &returned)?
        )));
    }
    Ok(result)
}
fn path_from_value(heap: &Heap, value: &Value, operation: &str) -> RuntimeResult<PathBuf> {
    let text = heap.native_unicode(value)?.map(Value::Unicode);
    let value = text.as_ref().unwrap_or(value);
    let path = match value {
        Value::Unicode(text) => PathBuf::from(text.as_ref()),
        Value::Bytes(bytes) => {
            #[cfg(unix)]
            {
                use std::os::unix::ffi::OsStringExt;
                PathBuf::from(std::ffi::OsString::from_vec(bytes.to_vec()))
            }
            #[cfg(windows)]
            {
                PathBuf::from(std::str::from_utf8(bytes).map_err(|_| {
                    RuntimeError::Unsupported(
                        "non-UTF-8 Windows byte paths require surrogate-pass Unicode support",
                    )
                })?)
            }
            #[cfg(not(any(unix, windows)))]
            {
                return Err(RuntimeError::Unsupported(
                    "native paths on this target are not implemented",
                ));
            }
        }
        _ => return Err(RuntimeError::TypeError("path must be str or bytes".into())),
    };
    let nul = match value {
        Value::Unicode(text) => text.contains('\0'),
        Value::Bytes(bytes) => bytes.contains(&0),
        _ => false,
    };
    if nul {
        return Err(RuntimeError::ValueError(format!(
            "{operation}: embedded null character in path"
        )));
    }
    Ok(path)
}
fn os_string(value: std::ffi::OsString, bytes: bool) -> RuntimeResult<Value> {
    if bytes {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            return Ok(Value::Bytes(value.into_vec().into()));
        }
        #[cfg(not(unix))]
        {
            let text = value.into_string().map_err(|_| {
                RuntimeError::Unsupported(
                    "non-scalar Windows OS names require surrogate-pass support",
                )
            })?;
            return Ok(Value::Bytes(text.into_bytes().into()));
        }
    }
    Ok(Value::from(value.into_string().map_err(|_| {
        RuntimeError::Unsupported("non-scalar OS names require surrogate-escape support")
    })?))
}
fn failure<T>(heap: &Heap, error: std::io::Error, path: Option<Value>) -> RuntimeResult<T> {
    Err(heap.raise(heap.os_error_from_io(error, path, None)?)?)
}
pub fn os_getcwd(heap: &Heap, bytes: bool) -> RuntimeResult<Value> {
    match std::env::current_dir() {
        Ok(path) => os_string(path.into_os_string(), bytes),
        Err(error) => failure(heap, error, None),
    }
}
pub fn os_chdir(heap: &Heap, value: Value) -> RuntimeResult<()> {
    let converted = os_fspath(heap, value)?;
    let value = converted.get()?;
    match std::env::set_current_dir(path_from_value(heap, &value, "chdir")?) {
        Ok(()) => Ok(()),
        Err(error) => failure(heap, error, Some(value)),
    }
}
pub fn os_listdir(heap: &Heap, value: Value) -> RuntimeResult<ObjectHandle> {
    let converted = if value == Value::None {
        heap.root(Value::from("."))?
    } else {
        os_fspath(heap, value)?
    };
    let value = converted.get()?;
    let directory = match std::fs::read_dir(path_from_value(heap, &value, "listdir")?) {
        Ok(entries) => entries,
        Err(error) => return failure(heap, error, Some(value.clone())),
    };
    let mut values = Vec::new();
    for entry in directory {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => return failure(heap, error, Some(value.clone())),
        };
        values.push(os_string(
            entry.file_name(),
            matches!(value, Value::Bytes(_)),
        )?);
    }
    heap.list(values)
}
pub fn os_environment(heap: &Heap) -> RuntimeResult<ObjectHandle> {
    let dict = heap.dict()?;
    let _dict = heap.root(Value::Object(dict))?;
    for (key, value) in std::env::vars_os() {
        heap.dict_set(
            dict,
            os_string(key, cfg!(unix))?,
            os_string(value, cfg!(unix))?,
        )?;
    }
    Ok(dict)
}
fn number(n: i128) -> Value {
    Value::Int(n.into())
}
#[cfg(windows)]
fn metadata_fields(
    meta: &std::fs::Metadata,
    path: &Path,
    identity: (u64, u128),
) -> RuntimeResult<NativeStatResult> {
    use std::os::windows::fs::MetadataExt;
    let attrs = meta.file_attributes();
    let tag = if attrs & 0x400 == 0 {
        0
    } else if meta.file_type().is_symlink() {
        0xa000000c_u32
    } else {
        return Err(RuntimeError::Unsupported(
            "non-symlink Windows reparse tag metadata is not implemented",
        ));
    };
    let mut mode = if meta.is_dir() {
        0o040000 | 0o111
    } else if meta.file_type().is_symlink() {
        0o120000
    } else {
        0o100000
    };
    mode |= if attrs & 1 != 0 { 0o444 } else { 0o666 };
    if meta.is_file()
        && path.extension().and_then(|v| v.to_str()).is_some_and(|s| {
            ["exe", "bat", "cmd", "com"]
                .iter()
                .any(|e| s.eq_ignore_ascii_case(e))
        })
    {
        mode |= 0o111;
    }
    let ns = |ticks: u64| i128::from(ticks) * 100 - 11_644_473_600_000_000_000i128;
    let atime = ns(meta.last_access_time());
    let mtime = ns(meta.last_write_time());
    let birth = ns(meta.creation_time());
    let (dev, ino) = identity;
    let nlink = meta.number_of_links().ok_or(RuntimeError::Unsupported(
        "Windows file metadata does not supply a link count",
    ))?;
    let values = vec![
        number(mode),
        Value::Int(ino.into()),
        number(i128::from(dev)),
        number(i128::from(nlink)),
        number(0),
        number(0),
        number(if meta.is_dir() {
            0
        } else {
            i128::from(meta.len())
        }),
        number(atime.div_euclid(1_000_000_000)),
        number(mtime.div_euclid(1_000_000_000)),
        number(birth.div_euclid(1_000_000_000)),
    ];
    let mut attributes = Vec::new();
    for (name, value) in [
        ("st_atime", atime),
        ("st_mtime", mtime),
        ("st_ctime", birth),
        ("st_birthtime", birth),
    ] {
        attributes.push((
            name.into(),
            Value::Float(
                value.div_euclid(1_000_000_000) as f64
                    + value.rem_euclid(1_000_000_000) as f64 * 1e-9,
            ),
        ));
        attributes.push((format!("{name}_ns"), number(value)));
    }
    attributes.push(("st_file_attributes".into(), number(i128::from(attrs))));
    attributes.push(("st_reparse_tag".into(), number(i128::from(tag))));
    Ok(NativeStatResult { values, attributes })
}
#[cfg(target_os = "linux")]
fn metadata_fields(meta: &std::fs::Metadata, _: &Path) -> RuntimeResult<NativeStatResult> {
    use std::os::unix::fs::MetadataExt;
    let atime = i128::from(meta.atime()) * 1_000_000_000 + i128::from(meta.atime_nsec());
    let mtime = i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec());
    let ctime = i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec());
    let values = vec![
        number(meta.mode().into()),
        number(meta.ino().into()),
        number(meta.dev().into()),
        number(meta.nlink().into()),
        number(meta.uid().into()),
        number(meta.gid().into()),
        number(meta.size().into()),
        number(meta.atime().into()),
        number(meta.mtime().into()),
        number(meta.ctime().into()),
    ];
    let mut attributes = Vec::new();
    for (name, value) in [
        ("st_atime", atime),
        ("st_mtime", mtime),
        ("st_ctime", ctime),
    ] {
        attributes.push((
            name.into(),
            Value::Float(
                value.div_euclid(1_000_000_000) as f64
                    + value.rem_euclid(1_000_000_000) as f64 * 1e-9,
            ),
        ));
        attributes.push((format!("{name}_ns"), number(value)));
    }
    for (name, value) in [
        ("st_blksize", meta.blksize()),
        ("st_blocks", meta.blocks()),
        ("st_rdev", meta.rdev()),
    ] {
        attributes.push((name.into(), number(value.into())));
    }
    Ok(NativeStatResult { values, attributes })
}
#[cfg(not(any(windows, target_os = "linux")))]
fn metadata_fields(_: &std::fs::Metadata, _: &Path) -> RuntimeResult<NativeStatResult> {
    Err(RuntimeError::Unsupported(
        "stat metadata is implemented only for Windows and Linux",
    ))
}
pub fn os_stat(heap: &Heap, value: Value, follow: bool) -> RuntimeResult<ObjectHandle> {
    os_stat_named(heap, value, follow, "stat")
}
fn os_stat_named(
    heap: &Heap,
    value: Value,
    follow: bool,
    name: &str,
) -> RuntimeResult<ObjectHandle> {
    if heap.native_integer(&value)?.is_some() {
        #[cfg(any(windows, target_os = "linux"))]
        if name == "stat" {
            if !follow {
                return Err(RuntimeError::ValueError("stat: cannot use fd and follow_symlinks together".into()));
            }
            return fds::stat_descriptor(heap, &value);
        }
        return Err(RuntimeError::Unsupported(
            "native stat of a file descriptor is not implemented",
        ));
    }
    let converted = os_fspath(heap, value)?;
    let value = converted.get()?;
    let path = path_from_value(heap, &value, name)?;
    #[cfg(windows)]
    {
        let (meta, identity) = match windows_metadata(&path, follow) {
            Ok(result) => result,
            Err(error) => return failure(heap, error, Some(value)),
        };
        return heap.stat_result(metadata_fields(&meta, &path, identity)?);
    }
    #[cfg(not(windows))]
    {
        let meta = match if follow {
            std::fs::metadata(&path)
        } else {
            std::fs::symlink_metadata(&path)
        } {
            Ok(meta) => meta,
            Err(error) => return failure(heap, error, Some(value)),
        };
        heap.stat_result(metadata_fields(&meta, &path)?)
    }
}
#[cfg(windows)]
fn windows_metadata(
    path: &Path,
    follow: bool,
) -> std::io::Result<(std::fs::Metadata, (u64, u128))> {
    use std::os::windows::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .access_mode(0)
        .share_mode(1 | 2 | 4)
        .custom_flags(0x02000000 | if follow { 0 } else { 0x00200000 })
        .open(path)?;
    windows_handle_metadata(&file)
}

#[cfg(windows)]
fn windows_handle_metadata(file: &std::fs::File) -> std::io::Result<(std::fs::Metadata, (u64, u128))> {
    use std::os::windows::{fs::MetadataExt, io::AsRawHandle};
    #[repr(C)]
    struct FileIdInfo {
        volume_serial_number: u64,
        file_id: [u8; 16],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandleEx(
            handle: *mut std::ffi::c_void,
            class: i32,
            buffer: *mut std::ffi::c_void,
            size: u32,
        ) -> i32;
    }
    let meta = file.metadata()?;
    let mut id = FileIdInfo {
        volume_serial_number: 0,
        file_id: [0; 16],
    };
    // The file keeps this handle valid. FileIdInfo matches Windows FILE_ID_INFO,
    // and the writable buffer is exactly its C layout and length for this call.
    let success = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            18,
            (&mut id as *mut FileIdInfo).cast(),
            std::mem::size_of::<FileIdInfo>() as u32,
        )
    };
    let identity = if success != 0 {
        (id.volume_serial_number, u128::from_le_bytes(id.file_id))
    } else {
        let error = std::io::Error::last_os_error();
        if !matches!(error.raw_os_error(), Some(1 | 50 | 87)) {
            return Err(error);
        }
        match (meta.volume_serial_number(), meta.file_index()) {
            (Some(dev), Some(ino)) => (dev as u64, ino as u128),
            _ => return Err(error),
        }
    };
    Ok((meta, identity))
}
impl Heap {
    pub(crate) fn readonly_stat_attribute(&self, h: ObjectHandle, name: &str) -> RuntimeResult<()> {
        let info = self.stat_result_info(h)?;
        let known =
            STAT_FIELDS.contains(&name) || info.attributes.iter().any(|(key, _)| key == name);
        let e = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(if known {
                "readonly attribute".to_owned()
            } else {
                format!("'os.stat_result' object has no attribute '{name}'")
            })],
            None,
        )?;
        Err(self.raise(e)?)
    }
    pub(crate) fn stat_attribute(&self, h: ObjectHandle, name: &str) -> RuntimeResult<RootGuard> {
        let info = self.stat_result_info(h)?;
        if name == "__class__" {
            return self.root(Value::Object(self.builtin_type(BuiltinType::StatResult)?));
        }
        if let Some((_, value)) = info.attributes.iter().find(|(key, _)| key == name) {
            return self.root(value.clone());
        }
        if let Some(index) = STAT_FIELDS.iter().position(|key| *key == name) {
            return self.root(info.values[index].clone());
        }
        if ["count", "index"].contains(&name) {
            return Err(RuntimeError::Unsupported(
                "native stat_result tuple method descriptors are not implemented",
            ));
        }
        Err(RuntimeError::AttributeMissing {
            object: h,
            name: name.into(),
        })
    }
    pub fn stat_representation(&self, h: ObjectHandle) -> RuntimeResult<String> {
        let info = self.stat_result_info(h)?;
        let pairs = STAT_FIELDS
            .iter()
            .zip(info.values.iter())
            .map(|(name, value)| {
                Ok(format!(
                    "{name}={}",
                    crate::representation_value(self, value)?
                ))
            })
            .collect::<RuntimeResult<Vec<_>>>()?;
        Ok(format!("os.stat_result({})", pairs.join(", ")))
    }
}
const STAT_FIELDS: [&str; 10] = [
    "st_mode", "st_ino", "st_dev", "st_nlink", "st_uid", "st_gid", "st_size", "st_atime",
    "st_mtime", "st_ctime",
];
macro_rules! callback{($($name:ident),* $(,)?)=>{$(fn $name(heap:&mut Heap,_:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{run(heap,call,stringify!($name))})*};}
callback!(
    fspath,
    getcwd,
    getcwdb,
    chdir,
    listdir,
    stat,
    lstat,
    strerror,
    _create_environ
);
fn run(heap: &Heap, call: BoundCall, name: &str) -> RuntimeResult<Value> {
    let path = || call.get("path").cloned().unwrap_or(Value::None);
    match name {
        "fspath" => os_fspath(heap, path())?.get(),
        "getcwd" => os_getcwd(heap, false),
        "getcwdb" => os_getcwd(heap, true),
        "chdir" => {
            os_chdir(heap, path())?;
            Ok(Value::None)
        }
        "listdir" => Ok(Value::Object(os_listdir(heap, path())?)),
        "strerror" => errno::message(heap, call.get("code").unwrap()),
        "_create_environ" => Ok(Value::Object(os_environment(heap)?)),
        "stat" | "lstat" => {
            if call.get("dir_fd").is_some_and(|v| *v != Value::None) {
                return Err(RuntimeError::Unsupported(
                    "native stat dir_fd is not implemented",
                ));
            }
            let path = path();
            let converted = if name == "stat" && heap.native_integer(&path)?.is_some() {
                heap.root(path)?
            } else {
                os_fspath(heap, path)?
            };
            let follow = if name == "lstat" {
                false
            } else {
                crate::truthy(heap, call.get("follow_symlinks").unwrap())?
            };
            Ok(Value::Object(os_stat_named(
                heap,
                converted.get()?,
                follow,
                name,
            )?))
        }
        _ => unreachable!(),
    }
}

fn urandom(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    os_urandom(heap, call.get("size").expect("bound size"))
}

fn os_urandom(heap: &Heap, size: &Value) -> RuntimeResult<Value> {
    use num_traits::ToPrimitive;
    let Value::Int(integer) = crate::native_operator_index(heap, size)? else { unreachable!() };
    let size = integer.to_isize().ok_or_else(|| RuntimeError::OverflowError(
        "Python int too large to convert to C ssize_t".into()
    ))?;
    if size < 0 { return Err(RuntimeError::ValueError("negative argument not allowed".into())); }
    let size = size as usize;
    // Match the pinned ordinary CP bytes allocation's size-overflow check.
    // Its variable object header occupies four pointer-sized words plus NUL;
    // this is a length rule, not a claim about the native Rc payload layout.
    let overhead = 4 * std::mem::size_of::<isize>() + 1;
    if size > isize::MAX as usize - overhead {
        return Err(RuntimeError::OverflowError("byte string is too large".into()));
    }
    let mut bytes = Vec::new();
    if bytes.try_reserve_exact(size).is_err() {
        let exception = heap.builtin_exception(BuiltinType::MemoryError, Vec::new(), None)?;
        return Err(heap.raise(exception)?);
    }
    bytes.resize(size, 0);
    if size != 0 {
        if let Err(error) = crate::native_text_hash::fill_random(&mut bytes) {
            return failure(heap, error, None);
        }
    }
    Ok(Value::from(bytes))
}

pub fn initialize_platform(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    if !cfg!(any(windows, target_os = "linux")) {
        return Err(RuntimeError::Unsupported(
            "native platform backend is implemented only on Windows and Linux",
        ));
    }
    let module = environment.ok_or(RuntimeError::Unsupported(
        "native platform initializer requires its module",
    ))?;
    let mut exports = Vec::new();
    for (name, code) in [
        ("fspath", fspath as NativeCode),
        ("getcwd", getcwd),
        ("getcwdb", getcwdb),
        ("chdir", chdir),
        ("listdir", listdir),
        ("stat", stat),
        ("lstat", lstat),
        ("strerror", strerror),
        ("cpu_count", cpu::count),
        ("urandom", urandom),
        #[cfg(target_os = "linux")]
        ("sched_getaffinity", cpu::affinity),
        ("_create_environ", _create_environ),
    ] {
        let mut parameters = match name {
            "getcwd" | "getcwdb" | "cpu_count" | "_create_environ" => vec![],
            "sched_getaffinity" => vec![Parameter::required("pid", ParameterKind::PositionalOnly)],
            "strerror" => vec![Parameter::required("code", ParameterKind::PositionalOnly)],
            "urandom" => vec![Parameter::required("size", ParameterKind::PositionalOnly)],
            "listdir" => vec![Parameter::defaulted(
                "path",
                ParameterKind::PositionalOrKeyword,
                Value::None,
            )],
            _ => vec![Parameter::required(
                "path",
                if name == "fspath" || name == "chdir" {
                    ParameterKind::PositionalOnly
                } else {
                    ParameterKind::PositionalOrKeyword
                },
            )],
        };
        if name == "stat" || name == "lstat" {
            parameters.push(Parameter::defaulted(
                "dir_fd",
                ParameterKind::KeywordOnly,
                Value::None,
            ));
            if name == "stat" {
                parameters.push(Parameter::defaulted(
                    "follow_symlinks",
                    ParameterKind::KeywordOnly,
                    Value::Bool(true),
                ));
            }
        }
        let f = heap.builtin_function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: name.into(),
                module: native_os_backend().into(),
                signature: Signature {
                    parameters,
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        if name == "urandom" {
            heap.bind_builtin_receiver(f, Value::Object(module))?;
            heap.store_native_method_text_signature(f, Some("($module, size, /)".into()))?;
            heap.store_native_method_doc(f, Some("Return a bytes object containing random bytes suitable for cryptographic use.".into()))?;
        }
        heap.set_attr(module, name, Value::Object(f))?;
        if !name.starts_with('_') {
            exports.push(Value::from(name));
        }
    }
    heap.set_attr(module, "environ", Value::Object(os_environment(heap)?))?;
    exports.push(Value::from("environ"));
    heap.set_attr(
        module,
        "error",
        Value::Object(heap.builtin_type(BuiltinType::OSError)?),
    )?;
    exports.push(Value::from("error"));
    heap.set_attr(
        module,
        "stat_result",
        Value::Object(heap.builtin_type(BuiltinType::StatResult)?),
    )?;
    exports.push(Value::from("stat_result"));
    #[cfg(any(windows, target_os = "linux"))]
    fds::install(heap, module, &mut exports)?;
    #[cfg(any(windows, target_os = "linux"))]
    removal::install(heap, module, &mut exports)?;
    for (name, mode) in [("F_OK", 0), ("X_OK", 1), ("W_OK", 2), ("R_OK", 4)] {
        heap.set_attr(module, name, Value::from(mode))?;
        exports.push(Value::from(name));
    }
    #[cfg(target_os = "linux")]
    process::install(heap, module, &mut exports)?;
    heap.set_attr(module, "__all__", Value::Object(heap.list(exports)?))?;
    Ok(Value::None)
}
pub(crate) fn platform_definition() -> crate::modules::RegisteredModule {
    crate::modules::RegisteredModule::Native {
        spec: ModuleSpec {
            name: native_os_backend().into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize_platform,
        provenance: crate::ModuleProvenance::default(),
    }
}

#[cfg(test)]
mod urandom_tests {
    use super::*;
    use crate::{Argument, CallArgs};
    #[test]
    fn urandom_checked_sizes_and_real_output_lengths_follow_the_native_contract() {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            for (size, expected) in [(Value::from(0),0usize), (Value::from(1),1), (Value::from(16),16),
                (Value::Bool(false),0), (Value::Bool(true),1)] {
                let Value::Bytes(bytes) = os_urandom(heap, &size)? else {panic!("urandom must return bytes")};
                assert_eq!(bytes.len(), expected);
            }
            assert_eq!(os_urandom(heap,&Value::from(-1)),Err(RuntimeError::ValueError("negative argument not allowed".into())));
            assert_eq!(os_urandom(heap,&Value::Int(isize::MAX.into())),Err(RuntimeError::OverflowError("byte string is too large".into())));
            assert_eq!(os_urandom(heap,&Value::Int(num_bigint::BigInt::from(1) << 100usize)),Err(RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into())));
            assert_eq!(os_urandom(heap,&Value::Float(1.0)),Err(RuntimeError::TypeError("'float' object cannot be interpreted as an integer".into())));
            Ok(())
        }).unwrap();
    }
    fn indexed_size(heap: &mut Heap, environment: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
        let environment = environment.unwrap();
        heap.set_attr(environment,"called",Value::Bool(true))?;
        heap.collect()?;
        Ok(Value::from(4))
    }
    #[test]
    fn urandom_runs_the_real_index_callback_with_gc_roots() {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            let environment = heap.module("urandom_index_environment")?;
            heap.set_attr(environment,"called",Value::Bool(false))?;
            let class = heap.type_object(crate::TypeMetadata {name:"Count".into(),module:"fixture".into(),bases:vec![heap.builtin_type(BuiltinType::Object)?]})?;
            let function = heap.function(NativeFunction {code:indexed_size,environment:Some(environment),metadata:FunctionMetadata {
                signature:Signature {parameters:vec![Parameter::required("self",ParameterKind::PositionalOnly)],..Default::default()},..Default::default()
            }})?;
            heap.set_attr(class,"__index__",Value::Object(function))?;
            let count = heap.instance(class)?;
            let Value::Bytes(bytes) = os_urandom(heap,&Value::Object(count))? else {panic!("expected bytes")};
            assert_eq!(bytes.len(),4);
            assert_eq!(heap.get_attr(environment,"called")?,Some(Value::Bool(true)));
            Ok(())
        }).unwrap();
    }
    #[test]
    #[cfg(any(windows, target_os="linux"))]
    fn platform_exports_the_actual_urandom_builtin_to_original_os_source() {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            let module = heap.module(native_os_backend())?;
            initialize_platform(heap,Some(module),BoundCall::default())?;
            let function = heap.get_attr(module,"urandom")?.unwrap();
            assert_eq!(heap.get_attribute(function.clone(),"__self__")?.get()?,Value::Object(module));
            let exports = heap.get_attr(module,"__all__")?.unwrap().object().unwrap();
            assert!(heap.list_items(exports)?.contains(&Value::from("urandom")));
            let result = heap.call_value(function,CallArgs {arguments:vec![Argument::Positional(Value::from(0))]})?;
            assert_eq!(result.get()?,Value::from(Vec::<u8>::new()));
            Ok(())
        }).unwrap();
    }
}
