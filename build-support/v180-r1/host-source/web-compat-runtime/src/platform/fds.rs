//! Native file descriptors, with the same ownership boundary as os.open/os.close.
use super::*;
#[cfg(windows)]
use crate::{NativeOsError, os_error_kind};
use num_traits::ToPrimitive;
#[cfg(windows)]
use std::ffi::CStr;
use std::ffi::c_int;

#[cfg(windows)]
type InvalidParameterHandler =
    Option<unsafe extern "C" fn(*const u16, *const u16, *const u16, u32, usize)>;

#[cfg(windows)]
unsafe extern "C" {
    fn _get_errno(value: *mut c_int) -> c_int;
}

#[cfg(windows)]
type SetInvalidParameterHandler =
    unsafe extern "C" fn(InvalidParameterHandler) -> InvalidParameterHandler;

#[cfg(windows)]
fn crt_parameter_handler() -> Option<SetInvalidParameterHandler> {
    use std::ffi::{c_char, c_void};
    use std::sync::OnceLock;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleA(name: *const c_char) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    static HANDLER: OnceLock<Option<SetInvalidParameterHandler>> = OnceLock::new();
    *HANDLER.get_or_init(|| {
        // The legacy MSVCRT used by Windows GNU returns errno for invalid
        // descriptors without this hook. UCRT exposes a per-thread handler.
        let library = if cfg!(target_env = "msvc") {
            c"ucrtbase.dll"
        } else {
            c"msvcrt.dll"
        };
        let module = unsafe { GetModuleHandleA(library.as_ptr()) };
        if module.is_null() {
            return None;
        }
        let address = unsafe {
            GetProcAddress(
                module,
                c"_set_thread_local_invalid_parameter_handler".as_ptr(),
            )
        };
        if address.is_null() {
            return None;
        }
        // The symbol is only interpreted as its exact CRT signature.
        Some(unsafe { std::mem::transmute::<*mut c_void, SetInvalidParameterHandler>(address) })
    })
}

#[cfg(windows)]
unsafe extern "C" fn defer_invalid_parameter(
    _: *const u16,
    _: *const u16,
    _: *const u16,
    _: u32,
    _: usize,
) {
}

#[cfg(windows)]
fn descriptor_call<T>(call: impl FnOnce() -> T) -> (T, i32) {
    struct RestoreHandler(SetInvalidParameterHandler, InvalidParameterHandler);
    impl Drop for RestoreHandler {
        fn drop(&mut self) {
            // Only the current CRT thread is changed, and the saved handler is
            // restored before any Python callbacks can run.
            unsafe { (self.0)(self.1) };
        }
    }
    let _restore = crt_parameter_handler()
        .map(|set| RestoreHandler(set, unsafe { set(Some(defer_invalid_parameter)) }));
    let value = call();
    let mut errno = 0;
    unsafe { _get_errno(&mut errno) };
    (value, errno)
}

#[cfg(target_os = "linux")]
fn descriptor_call<T>(call: impl FnOnce() -> T) -> (T, i32) {
    let value = call();
    (
        value,
        std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO),
    )
}

pub(crate) fn errno_failure<T>(heap: &Heap, errno: i32, filename: Option<Value>) -> RuntimeResult<T> {
    #[cfg(target_os = "linux")]
    let error = heap.os_error_from_io(std::io::Error::from_raw_os_error(errno), filename, None)?;
    #[cfg(windows)]
    let error = {
        // Windows system errors and CRT errno have different number tables.
        // Copy strerror's thread-local string before another CRT call.
        let text = unsafe {
            let pointer = libc::strerror(errno);
            if pointer.is_null() {
                "Unknown error".into()
            } else {
                CStr::from_ptr(pointer).to_string_lossy().into_owned()
            }
        };
        let code = Value::from(i64::from(errno));
        let text = Value::from(text);
        let error = heap.typed_exception(
            heap.builtin_type(os_error_kind(errno))?,
            vec![code.clone(), text.clone()],
            None,
        )?;
        heap.store_os_error(
            error,
            NativeOsError {
                errno: Some(code),
                strerror: Some(text),
                filename,
                ..Default::default()
            },
        )?;
        error
    };
    Err(heap.raise(error)?)
}

fn to_int(heap: &Heap, value: &Value) -> RuntimeResult<c_int> {
    let number = crate::os_errors::os_index(heap, value, false)?;
    c_int::try_from(number)
        .map_err(|_| RuntimeError::OverflowError("Python int too large to convert to C int".into()))
}

pub(crate) fn open(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let path = os_fspath(heap, call.get("path").unwrap().clone())?;
    let filename = path.get()?;
    let path = path_from_value(heap, &filename, "open")?;
    let flags = to_int(heap, call.get("flags").unwrap())?;
    let mode = to_int(heap, call.get("mode").unwrap())?;
    let dir = call.get("dir_fd").unwrap();
    #[cfg(target_os = "linux")]
    let (fd, errno) = {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let dir = if *dir == Value::None {
            libc::AT_FDCWD
        } else {
            to_int(heap, dir)?
        };
        let path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| RuntimeError::ValueError("embedded null byte".into()))?;
        loop {
            // path is a NUL-terminated buffer owned by this frame; openat
            // consumes the mode as Linux mode_t for creation flags.
            let result = descriptor_call(|| unsafe {
                libc::openat(
                    dir,
                    path.as_ptr(),
                    flags | libc::O_CLOEXEC,
                    mode as libc::mode_t,
                )
            });
            if result.0 >= 0 || result.1 != libc::EINTR {
                break result;
            }
        }
    };
    #[cfg(windows)]
    let (fd, errno) = {
        use std::os::windows::ffi::OsStrExt;
        if *dir != Value::None {
            let error = heap.builtin_exception(
                BuiltinType::NotImplementedError,
                vec![Value::from("dir_fd unavailable on this platform")],
                None,
            )?;
            return Err(heap.raise(error)?);
        }
        let mut path: Vec<u16> = path.as_os_str().encode_wide().collect();
        if path.contains(&0) {
            return Err(RuntimeError::ValueError("embedded null character".into()));
        }
        path.push(0);
        let encoding = if flags & (libc::O_BINARY | libc::O_TEXT) == 0 {
            libc::O_TEXT
        } else {
            0
        };
        // This wide buffer remains valid until the CRT opens the file.
        descriptor_call(|| unsafe {
            libc::wopen(path.as_ptr(), flags | libc::O_NOINHERIT | encoding, mode)
        })
    };
    if fd < 0 {
        return errno_failure(heap, errno, Some(filename));
    }
    Ok(Value::from(i64::from(fd)))
}

fn close(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let fd = to_int(heap, call.get("fd").unwrap())?;
    fd_close(fd).or_else(|errno| errno_failure(heap, errno, None))?;
    Ok(Value::None)
}

pub(crate) fn fd_close(fd: c_int) -> Result<(), i32> {
    // close can consume the descriptor even if interrupted, so never retry.
    let (result, errno) = descriptor_call(|| unsafe { libc::close(fd) });
    if result < 0 {
        return Err(errno);
    }
    Ok(())
}

fn read(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let fd = to_int(heap, call.get("fd").unwrap())?;
    let len = crate::os_errors::os_index(heap, call.get("length").unwrap(), false)?;
    if len < 0 {
        return errno_failure(heap, libc::EINVAL, None);
    }
    #[cfg(windows)]
    let len = len.min(c_int::MAX as isize);
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len as usize)
        .map_err(|_| RuntimeError::Unsupported("descriptor read buffer exceeds native memory"))?;
    bytes.resize(len as usize, 0);
    let count = fd_read(fd, &mut bytes).or_else(|errno| errno_failure(heap, errno, None))?;
    bytes.truncate(count);
    Ok(Value::from(bytes))
}

pub(crate) fn fd_read(fd: c_int, bytes: &mut [u8]) -> Result<usize, i32> {
    let length = bytes.len();
    #[cfg(windows)]
    let length = length.min(c_int::MAX as usize);
    loop {
        // The writable slice is valid for the entire syscall.
        let (count, errno) =
            descriptor_call(|| unsafe { libc::read(fd, bytes.as_mut_ptr().cast(), length as _) });
        if count >= 0 {
            return Ok(count as usize);
        }
        if errno != libc::EINTR {
            return Err(errno);
        }
    }
}

fn write(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let fd = to_int(heap, call.get("fd").unwrap())?;
    let bytes = readable_bytes(heap, call.get("data").unwrap())?;
    let count = fd_write(fd, &bytes).or_else(|errno| errno_failure(heap, errno, None))?;
    Ok(Value::Int(count.into()))
}

pub(crate) fn readable_bytes<'a>(
    heap: &Heap,
    value: &'a Value,
) -> RuntimeResult<std::borrow::Cow<'a, [u8]>> {
    crate::bytearrays::buffer_bytes(heap, value)
}

pub(crate) fn fd_write(fd: c_int, bytes: &[u8]) -> Result<usize, i32> {
    let length = bytes.len();
    #[cfg(windows)]
    let length = length.min(c_int::MAX as usize);
    loop {
        // The input slice remains valid for the entire syscall.
        let (count, errno) =
            descriptor_call(|| unsafe { libc::write(fd, bytes.as_ptr().cast(), length as _) });
        if count >= 0 {
            return Ok(count as usize);
        }
        if errno != libc::EINTR {
            return Err(errno);
        }
    }
}

fn seek(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let fd = to_int(heap, call.get("fd").unwrap())?;
    let Value::Int(offset) = crate::native_operator_index(heap, call.get("position").unwrap())?
    else {
        unreachable!()
    };
    let offset = offset.to_i64().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C long long".into())
    })?;
    let how = to_int(heap, call.get("how").unwrap())?;
    let result = fd_seek(fd, offset, how).or_else(|errno| errno_failure(heap, errno, None))?;
    Ok(Value::Int(result.into()))
}

pub(crate) fn fd_seek(fd: c_int, offset: i64, how: c_int) -> Result<i64, i32> {
    #[cfg(target_os = "linux")]
    let (result, errno) = descriptor_call(|| unsafe { libc::lseek(fd, offset, how) });
    #[cfg(windows)]
    let (result, errno) = descriptor_call(|| unsafe { libc::lseek64(fd, offset, how) });
    if result < 0 {
        return Err(errno);
    }
    Ok(result)
}

#[cfg(windows)]
pub(crate) fn fd_set_binary(fd: c_int) -> Result<(), i32> {
    unsafe extern "C" {
        fn _setmode(fd: c_int, mode: c_int) -> c_int;
    }
    let (result, errno) = descriptor_call(|| unsafe { _setmode(fd, libc::O_BINARY) });
    if result < 0 { Err(errno) } else { Ok(()) }
}

pub(crate) fn stat_descriptor(heap: &Heap, value: &Value) -> RuntimeResult<ObjectHandle> {
    let fd = to_int(heap, value)?;
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::FromRawFd;
        let (duplicated, errno) =
            descriptor_call(|| unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) });
        if duplicated < 0 {
            return errno_failure(heap, errno, None);
        }
        // Only the new descriptor is transferred, never the caller's original.
        let file = unsafe { std::fs::File::from_raw_fd(duplicated) };
        let metadata = match file.metadata() {
            Ok(metadata) => metadata,
            Err(error) => return failure(heap, error, None),
        };
        return heap.stat_result(metadata_fields(&metadata, Path::new(""))?);
    }
    #[cfg(windows)]
    {
        use std::{ffi::c_void, os::windows::io::FromRawHandle, ptr::null_mut};
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut c_void;
            fn DuplicateHandle(
                source_process: *mut c_void,
                source: *mut c_void,
                target_process: *mut c_void,
                target: *mut *mut c_void,
                access: u32,
                inherit: i32,
                options: u32,
            ) -> i32;
        }
        let (handle, errno) = descriptor_call(|| unsafe { libc::get_osfhandle(fd) });
        if handle == -1 {
            return errno_failure(heap, errno, None);
        }
        if handle == -2 {
            return errno_failure(heap, libc::EBADF, None);
        }
        let mut duplicate = null_mut();
        // DUPLICATE_SAME_ACCESS with no inheritance creates an owned handle.
        let success = unsafe {
            let process = GetCurrentProcess();
            DuplicateHandle(
                process,
                handle as *mut c_void,
                process,
                &mut duplicate,
                0,
                0,
                2,
            )
        };
        if success == 0 {
            return failure(heap, std::io::Error::last_os_error(), None);
        }
        let file = unsafe { std::fs::File::from_raw_handle(duplicate) };
        let (metadata, identity) = match windows_handle_metadata(&file) {
            Ok(result) => result,
            Err(error) => return failure(heap, error, None),
        };
        heap.stat_result(metadata_fields(&metadata, Path::new(""), identity)?)
    }
}

fn fstat(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Object(stat_descriptor(
        heap,
        call.get("fd").unwrap(),
    )?))
}

#[cfg(target_os = "linux")]
fn readlink(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    use std::{ffi::{CString, OsString}, os::unix::ffi::{OsStrExt, OsStringExt}};

    let path = os_fspath(heap, call.get("path").expect("bound path").clone())?;
    let filename = path.get()?;
    let path = path_from_value(heap, &filename, "readlink")?;
    let path = CString::new(path.as_os_str().as_bytes()).expect("validated path has no NUL");
    let dir = call.get("dir_fd").expect("bound directory descriptor");
    let dir = if *dir == Value::None { libc::AT_FDCWD } else { to_int(heap, dir)? };
    let mut buffer = vec![0u8; 256];
    loop {
        // Both buffers remain valid throughout the call. readlinkat returns
        // raw bytes without a terminating NUL and may fill the whole buffer.
        let (length, errno) = descriptor_call(|| unsafe {
            libc::readlinkat(dir, path.as_ptr(), buffer.as_mut_ptr().cast(), buffer.len())
        });
        if length < 0 {
            if errno == libc::EINTR { continue; }
            return errno_failure(heap, errno, Some(filename));
        }
        let length = length as usize;
        if length < buffer.len() {
            buffer.truncate(length);
            return os_string(OsString::from_vec(buffer), matches!(filename, Value::Bytes(_)));
        }
        let next = buffer.len().checked_mul(2);
        let Some(next) = next.filter(|&next| buffer.try_reserve_exact(next - buffer.len()).is_ok()) else {
            let error = heap.builtin_exception(BuiltinType::MemoryError, vec![], None)?;
            return Err(heap.raise(error)?);
        };
        buffer.resize(next, 0);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod readlink_tests {
    use super::*;
    use crate::{Argument, CallArgs};
    use std::{os::{fd::AsRawFd, unix::{ffi::OsStringExt, fs::symlink}}, time::{SystemTime, UNIX_EPOCH}};

    struct Links(std::path::PathBuf);

    impl Drop for Links {
        fn drop(&mut self) {
            for name in ["text", "bytes"] { let _ = std::fs::remove_file(self.0.join(name)); }
            let _ = std::fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn readlink_uses_real_directory_descriptors_and_returns_unmodified_target_bytes() {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("pyrustc-readlink-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let paths = Links(root);
        symlink("../missing", paths.0.join("text")).unwrap();
        let mut raw = b"a/".repeat(140);
        raw.push(0xff);
        symlink(std::ffi::OsString::from_vec(raw.clone()), paths.0.join("bytes")).unwrap();
        let directory = std::fs::File::open(&paths.0).unwrap();

        let mut heap = Heap::new();
        let module = heap.import_module("posix").unwrap();
        let function = heap.get_attribute(module.get().unwrap(), "readlink").unwrap();
        let function = function.get().unwrap();
        let absolute = Value::from(paths.0.join("text").into_os_string().into_string().unwrap());
        let args = CallArgs { arguments: vec![Argument::Positional(absolute)] };
        assert_eq!(heap.call_value(function.clone(), args).unwrap().get().unwrap(), Value::from("../missing"));

        let args = |path| CallArgs { arguments: vec![
            Argument::Positional(path), Argument::Keyword("dir_fd".into(), Value::from(i64::from(directory.as_raw_fd()))),
        ] };
        assert_eq!(heap.call_value(function.clone(), args(Value::from(b"bytes".to_vec()))).unwrap().get().unwrap(), Value::from(raw));
        let missing = heap.call_value(function, args(Value::from("absent"))).err().unwrap();
        assert!(heap.error_matches(&missing, BuiltinType::FileNotFoundError).unwrap());
        let RuntimeError::Raised(missing) = missing else { panic!("expected actual OS exception") };
        assert_eq!(heap.get_attribute(Value::Object(missing), "filename").unwrap().get().unwrap(), Value::from("absent"));
    }
}

pub(super) fn install(
    heap: &Heap,
    module: ObjectHandle,
    exports: &mut Vec<Value>,
) -> RuntimeResult<()> {
    let pos = |name| Parameter::required(name, ParameterKind::PositionalOnly);
    let open_parameters = vec![
        Parameter::required("path", ParameterKind::PositionalOrKeyword),
        Parameter::required("flags", ParameterKind::PositionalOrKeyword),
        Parameter::defaulted(
            "mode",
            ParameterKind::PositionalOrKeyword,
            Value::from(0o777),
        ),
        Parameter::defaulted("dir_fd", ParameterKind::KeywordOnly, Value::None),
    ];
    for (name, code, parameters) in [
        ("open", open as NativeCode, open_parameters),
        ("read", read, vec![pos("fd"), pos("length")]),
        ("write", write, vec![pos("fd"), pos("data")]),
        ("close", close, vec![pos("fd")]),
        ("lseek", seek, vec![pos("fd"), pos("position"), pos("how")]),
        ("fstat", fstat, vec![pos("fd")]),
        #[cfg(target_os = "linux")]
        ("readlink", readlink, vec![
            Parameter::required("path", ParameterKind::PositionalOrKeyword),
            Parameter::defaulted("dir_fd", ParameterKind::KeywordOnly, Value::None),
        ]),
    ] {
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
        if name == "readlink" {
            heap.bind_builtin_receiver(f, Value::Object(module))?;
            heap.store_native_method_text_signature(f, Some("($module, /, path, *, dir_fd=None)".into()))?;
            heap.store_native_method_doc(f, Some("Return the path to which a symbolic link points.".into()))?;
        }
        heap.set_attr(module, name, Value::Object(f))?;
        exports.push(Value::from(name));
    }
    let constants = [
        ("O_RDONLY", libc::O_RDONLY),
        ("O_WRONLY", libc::O_WRONLY),
        ("O_RDWR", libc::O_RDWR),
        ("O_APPEND", libc::O_APPEND),
        ("O_CREAT", libc::O_CREAT),
        ("O_TRUNC", libc::O_TRUNC),
        ("O_EXCL", libc::O_EXCL),
        #[cfg(target_os = "linux")]
        ("O_CLOEXEC", libc::O_CLOEXEC),
        #[cfg(target_os = "linux")]
        ("O_DIRECTORY", libc::O_DIRECTORY),
        #[cfg(target_os = "linux")]
        ("O_NOFOLLOW", libc::O_NOFOLLOW),
        #[cfg(target_os = "linux")]
        ("O_NONBLOCK", libc::O_NONBLOCK),
        #[cfg(windows)]
        ("O_BINARY", libc::O_BINARY),
        #[cfg(windows)]
        ("O_TEXT", libc::O_TEXT),
        #[cfg(windows)]
        ("O_NOINHERIT", libc::O_NOINHERIT),
    ];
    for (name, flags) in constants {
        heap.set_attr(module, name, Value::from(i64::from(flags)))?;
        exports.push(Value::from(name));
    }
    let features = if cfg!(target_os = "linux") {
        vec![
            Value::from("HAVE_OPENAT"),
            Value::from("HAVE_READLINKAT"),
            Value::from("HAVE_UNLINKAT"),
        ]
    } else {
        Vec::new()
    };
    heap.set_attr(
        module,
        "_have_functions",
        Value::Object(heap.list(features)?),
    )
}
