//! Raw binary files own a CRT/POSIX descriptor independently of Python source.
use crate::platform::fds;
use crate::*;
use num_traits::ToPrimitive;
use std::{cell::Cell, ffi::c_int, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Access {
    Read,
    Write,
    Append,
    Create,
}

#[derive(Clone, Copy, Debug)]
struct Mode {
    access: Access,
    update: bool,
}

impl Mode {
    fn parse(text: &str) -> RuntimeResult<Self> {
        let mut access = None;
        let mut update = false;
        let mut binary = false;
        let incompatible = || {
            RuntimeError::ValueError(
                "Must have exactly one of create/read/write/append mode and at most one plus"
                    .into(),
            )
        };
        for byte in text.bytes() {
            let kind = match byte {
                b'r' => Access::Read,
                b'w' => Access::Write,
                b'a' => Access::Append,
                b'x' => Access::Create,
                b'+' if !update => {
                    update = true;
                    continue;
                }
                b'+' => return Err(incompatible()),
                b'b' if !binary => {
                    binary = true;
                    continue;
                }
                _ => return Err(RuntimeError::ValueError(format!("invalid mode: {text}"))),
            };
            if access.replace(kind).is_some() {
                return Err(incompatible());
            }
        }
        Ok(Self {
            access: access.ok_or_else(incompatible)?,
            update,
        })
    }

    fn read(self) -> bool {
        self.update || self.access == Access::Read
    }

    fn write(self) -> bool {
        self.update || self.access != Access::Read
    }

    fn flags(self) -> c_int {
        let mut flags = match self.access {
            Access::Read => 0,
            Access::Write => libc::O_CREAT | libc::O_TRUNC,
            Access::Append => libc::O_CREAT | libc::O_APPEND,
            Access::Create => libc::O_CREAT | libc::O_EXCL,
        };
        flags |= if self.update {
            libc::O_RDWR
        } else if self.write() {
            libc::O_WRONLY
        } else {
            libc::O_RDONLY
        };
        #[cfg(windows)]
        {
            flags |= libc::O_BINARY | libc::O_NOINHERIT;
        }
        #[cfg(target_os = "linux")]
        {
            flags |= libc::O_CLOEXEC;
        }
        flags
    }

    fn name(self) -> &'static str {
        match (self.access, self.update) {
            (Access::Create, false) => "xb",
            (Access::Create, true) => "xb+",
            (Access::Append, false) => "ab",
            (Access::Append, true) => "ab+",
            (_, true) => "rb+",
            (Access::Write, false) => "wb",
            (Access::Read, false) => "rb",
        }
    }
}

#[derive(Debug)]
pub(crate) struct FileIo {
    descriptor: Cell<Option<c_int>>,
    owns_descriptor: Cell<bool>,
    closefd: bool,
    mode: Mode,
}

impl FileIo {
    fn descriptor(&self) -> RuntimeResult<c_int> {
        self.descriptor.get().ok_or_else(closed)
    }

    fn close(&self) -> Result<(), c_int> {
        if let Some(fd) = self.descriptor.take()
            && self.owns_descriptor.get()
        {
            return fds::fd_close(fd);
        }
        Ok(())
    }
}

impl Drop for FileIo {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

fn closed() -> RuntimeError {
    RuntimeError::ValueError("I/O operation on closed file".into())
}

fn receiver(heap: &Heap, environment: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(environment)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected FileIO receiver".into()))
}

fn payload(heap: &Heap, instance: ObjectHandle) -> RuntimeResult<Option<Rc<FileIo>>> {
    Ok(match heap.native_instance_payload(instance)? {
        Some(NativeInstancePayload::FileIo(file)) => Some(file),
        _ => None,
    })
}

fn file(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<Rc<FileIo>> {
    payload(heap, receiver(heap, env)?)?.ok_or_else(closed)
}

fn bind(call: BoundCall, parameters: Vec<Parameter>) -> RuntimeResult<BoundCall> {
    let arguments = call
        .varargs
        .into_iter()
        .map(Argument::Positional)
        .chain(
            call.varkw
                .into_iter()
                .map(|(name, value)| Argument::Keyword(name, value)),
        )
        .collect();
    Ok(Signature {
        parameters,
        ..Default::default()
    }
    .bind(&CallArgs { arguments })?)
}

fn fd_number(heap: &Heap, value: &Value) -> RuntimeResult<c_int> {
    let Value::Int(number) = native_operator_index(heap, value)? else {
        unreachable!("index protocol returns an integer");
    };
    number.to_i32().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C int".into())
    })
}

fn initialize(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let instance = receiver(heap, env)?;
    if let Some(previous) = payload(heap, instance)? {
        previous
            .close()
            .or_else(|errno| fds::errno_failure(heap, errno, None))?;
    }
    use ParameterKind::PositionalOrKeyword;
    let arguments = bind(
        call,
        vec![
            Parameter::required("file", PositionalOrKeyword),
            Parameter::defaulted("mode", PositionalOrKeyword, Value::from("r")),
            Parameter::defaulted("closefd", PositionalOrKeyword, Value::Bool(true)),
            Parameter::defaulted("opener", PositionalOrKeyword, Value::None),
        ],
    )?;
    let mode = heap
        .native_unicode(arguments.get("mode").unwrap())?
        .ok_or_else(|| RuntimeError::TypeError("FileIO mode must be str".into()))?;
    let mode = Mode::parse(&mode)?;
    let name = arguments.get("file").unwrap();
    let closefd = truthy(heap, arguments.get("closefd").unwrap())?;
    let is_descriptor = heap.native_integer(name)?.is_some()
        || heap
            .special_class(name)?
            .map(|class| heap.lookup_type_attr(class, "__index__"))
            .transpose()?
            .flatten()
            .is_some();
    let fd = if is_descriptor {
        let number = fd_number(heap, name)?;
        if number < 0 {
            return Err(RuntimeError::ValueError("negative file descriptor".into()));
        }
        number
    } else {
        if !closefd {
            return Err(RuntimeError::ValueError(
                "Cannot use closefd=False with file name".into(),
            ));
        }
        let opener = arguments.get("opener").unwrap();
        if *opener == Value::None {
            let path = match heap.native_unicode(name)? {
                Some(text) => Value::Unicode(text),
                None => name.clone(),
            };
            let call = BoundCall {
                parameters: vec![
                    ("path".into(), path),
                    ("flags".into(), Value::from(i64::from(mode.flags()))),
                    ("mode".into(), Value::from(0o666)),
                    ("dir_fd".into(), Value::None),
                ],
                ..Default::default()
            };
            let descriptor = fds::open(heap, None, call)?;
            fd_number(heap, &descriptor)?
        } else {
            let mut call = CallArgs::default();
            call.positional(name.clone());
            call.positional(Value::from(i64::from(mode.flags())));
            let returned = heap.call_value(opener.clone(), call)?.get()?;
            if heap.native_integer(&returned)?.is_none() {
                return Err(RuntimeError::TypeError(
                    "expected integer from opener".into(),
                ));
            }
            let fd = fd_number(heap, &returned)?;
            if fd < 0 {
                return Err(RuntimeError::ValueError(format!("opener returned {fd}")));
            }
            fd
        }
    };
    let state = Rc::new(FileIo {
        descriptor: Cell::new(Some(fd)),
        owns_descriptor: Cell::new(!is_descriptor),
        closefd,
        mode,
    });
    let stat = fds::stat_descriptor(heap, &Value::from(i64::from(fd)))?;
    let stat_mode = heap.stat_attribute(stat, "st_mode")?.get()?;
    let stat_mode = fd_number(heap, &stat_mode)?;
    if stat_mode & libc::S_IFMT as c_int == libc::S_IFDIR as c_int {
        return fds::errno_failure(heap, libc::EISDIR, Some(name.clone()));
    }
    #[cfg(windows)]
    fds::fd_set_binary(fd).or_else(|errno| fds::errno_failure(heap, errno, None))?;
    if mode.access == Access::Append
        && let Err(errno) = fds::fd_seek(fd, 0, libc::SEEK_END)
        && errno != libc::ESPIPE
    {
        return fds::errno_failure(heap, errno, None);
    }
    heap.set_attr(instance, "name", name.clone())?;
    heap.set_native_instance_payload(instance, NativeInstancePayload::FileIo(state.clone()))?;
    state.owns_descriptor.set(closefd);
    Ok(Value::None)
}

fn check_access(heap: &Heap, file: &FileIo, reading: bool) -> RuntimeResult<c_int> {
    let fd = file.descriptor()?;
    if if reading {
        file.mode.read()
    } else {
        file.mode.write()
    } {
        return Ok(fd);
    }
    let direction = if reading { "reading" } else { "writing" };
    Err(crate::native_io::unsupported(
        heap,
        &format!("File not open for {direction}"),
    )?)
}

fn would_block(errno: c_int) -> bool {
    errno == libc::EAGAIN || errno == libc::EWOULDBLOCK
}

fn read_all(heap: &Heap, fd: c_int) -> RuntimeResult<Value> {
    let mut result = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        match fds::fd_read(fd, &mut buffer) {
            Ok(0) => return Ok(Value::from(result)),
            Ok(count) => {
                result.try_reserve(count).map_err(|_| {
                    RuntimeError::Unsupported("file read buffer exceeds native memory")
                })?;
                result.extend_from_slice(&buffer[..count]);
            }
            Err(errno) if would_block(errno) => {
                return Ok(if result.is_empty() {
                    Value::None
                } else {
                    Value::from(result)
                });
            }
            Err(errno) => return fds::errno_failure(heap, errno, None),
        }
    }
}

fn read(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let arguments = bind(
        call,
        vec![Parameter::defaulted(
            "size",
            ParameterKind::PositionalOnly,
            Value::None,
        )],
    )?;
    let file = file(heap, env)?;
    let fd = check_access(heap, &file, true)?;
    let size = arguments.get("size").unwrap();
    let size = if *size == Value::None {
        -1
    } else {
        crate::os_errors::os_index(heap, size, false)?
    };
    if size < 0 {
        return read_all(heap, fd);
    }
    #[cfg(windows)]
    let size = size.min(c_int::MAX as isize);
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size as usize)
        .map_err(|_| RuntimeError::Unsupported("file read buffer exceeds native memory"))?;
    bytes.resize(size as usize, 0);
    match fds::fd_read(fd, &mut bytes) {
        Ok(count) => {
            bytes.truncate(count);
            Ok(Value::from(bytes))
        }
        Err(errno) if would_block(errno) => Ok(Value::None),
        Err(errno) => fds::errno_failure(heap, errno, None),
    }
}

fn readall(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let fd = check_access(heap, file(heap, env)?.as_ref(), true)?;
    read_all(heap, fd)
}

fn readinto(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let arguments = bind(
        call,
        vec![Parameter::required("buffer", ParameterKind::PositionalOnly)],
    )?;
    let fd = check_access(heap, file(heap, env)?.as_ref(), true)?;
    let value = arguments.get("buffer").unwrap();
    let result = match value
        .object()
        .map(|handle| heap.kind(handle).map(|kind| (kind, handle)))
        .transpose()?
    {
        Some((ObjectKind::ByteArray, handle)) => {
            heap.mutate_bytearray(handle, false, |buffer| Ok(fds::fd_read(fd, buffer)))?
        }
        Some((ObjectKind::MemoryView, handle)) => heap
            .memory_view(handle)?
            .with_writable_bytes(heap, |buffer| fds::fd_read(fd, buffer))?,
        _ => {
            let name = heap.type_metadata(heap.type_of(value)?)?.name;
            return Err(RuntimeError::TypeError(format!(
                "readinto() argument must be read-write bytes-like object, not {name}"
            )));
        }
    };
    match result {
        Ok(count) => Ok(Value::Int(count.into())),
        Err(errno) if would_block(errno) => Ok(Value::None),
        Err(errno) => fds::errno_failure(heap, errno, None),
    }
}

fn write(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let arguments = bind(
        call,
        vec![Parameter::required("data", ParameterKind::PositionalOnly)],
    )?;
    let fd = check_access(heap, file(heap, env)?.as_ref(), false)?;
    let bytes = fds::readable_bytes(heap, arguments.get("data").unwrap())?;
    match fds::fd_write(fd, &bytes) {
        Ok(count) => Ok(Value::Int(count.into())),
        Err(errno) if would_block(errno) => Ok(Value::None),
        Err(errno) => fds::errno_failure(heap, errno, None),
    }
}

fn seek(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let arguments = bind(
        call,
        vec![
            Parameter::required("pos", ParameterKind::PositionalOnly),
            Parameter::defaulted("whence", ParameterKind::PositionalOnly, Value::from(0)),
        ],
    )?;
    let fd = file(heap, env)?.descriptor()?;
    let Value::Int(position) = native_operator_index(heap, arguments.get("pos").unwrap())? else {
        unreachable!("index protocol returns an integer");
    };
    let position = position.to_i64().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C long long".into())
    })?;
    let whence = fd_number(heap, arguments.get("whence").unwrap())?;
    let position = fds::fd_seek(fd, position, whence)
        .or_else(|errno| fds::errno_failure(heap, errno, None))?;
    Ok(Value::from(position))
}

fn tell(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let fd = file(heap, env)?.descriptor()?;
    let position = fds::fd_seek(fd, 0, libc::SEEK_CUR)
        .or_else(|errno| fds::errno_failure(heap, errno, None))?;
    Ok(Value::from(position))
}

fn close(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    if let Some(file) = payload(heap, receiver(heap, env)?)? {
        file.close()
            .or_else(|errno| fds::errno_failure(heap, errno, None))?;
    }
    Ok(Value::None)
}

fn fileno(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    Ok(Value::from(i64::from(file(heap, env)?.descriptor()?)))
}

fn readable(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let file = file(heap, env)?;
    file.descriptor()?;
    Ok(Value::Bool(file.mode.read()))
}

fn writable(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let file = file(heap, env)?;
    file.descriptor()?;
    Ok(Value::Bool(file.mode.write()))
}

fn seekable(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let fd = file(heap, env)?.descriptor()?;
    Ok(Value::Bool(fds::fd_seek(fd, 0, libc::SEEK_CUR).is_ok()))
}

fn isatty(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let fd = file(heap, env)?.descriptor()?;
    // isatty only probes the descriptor and retains no pointer.
    Ok(Value::Bool(unsafe { libc::isatty(fd) } != 0))
}

fn get_mode(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(file(heap, env)?.mode.name()))
}

fn get_closefd(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Bool(file(heap, env)?.closefd))
}

fn get_closed(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Bool(
        payload(heap, receiver(heap, env)?)?.is_none_or(|file| file.descriptor.get().is_none()),
    ))
}

pub(crate) fn install_fileio(
    heap: &Heap,
    module: ObjectHandle,
    raw_base: ObjectHandle,
) -> RuntimeResult<ObjectHandle> {
    let class = heap.type_object(TypeMetadata {
        name: "FileIO".into(),
        module: "_io".into(),
        bases: vec![raw_base],
    })?;
    heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type)?))?;
    for (name, code) in [
        ("__init__", initialize as NativeCode),
        ("read", read),
        ("readall", readall),
        ("readinto", readinto),
        ("write", write),
        ("seek", seek),
        ("tell", tell),
        ("close", close),
        ("fileno", fileno),
        ("readable", readable),
        ("writable", writable),
        ("seekable", seekable),
        ("isatty", isatty),
    ] {
        let descriptor = if name == "__init__" {
            heap.slot_wrapper_descriptor(class, name, None, code)?
        } else {
            heap.method_descriptor(class, name, None, code)?
        };
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    for (name, getter) in [
        ("mode", get_mode as NativeCode),
        ("closefd", get_closefd),
        ("closed", get_closed),
    ] {
        let descriptor = heap.getset_descriptor(class, name, None, Some(getter), None)?;
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    heap.set_attr(module, "FileIO", Value::Object(class))?;
    Ok(class)
}
