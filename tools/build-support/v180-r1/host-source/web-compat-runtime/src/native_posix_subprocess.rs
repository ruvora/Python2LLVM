//! Linux process primitives for the original subprocess.py. Child-side setup
//! uses only async-signal-safe operations and never calls the managed heap.
#![cfg(target_os = "linux")]

use crate::{
    BoundCall, FunctionMetadata, Heap, ModuleSpec, NativeFunction, ObjectHandle, RuntimeError,
    RuntimeResult, Signature, Value, get_iterator, iterator_next, modules::RegisteredModule,
    native_operator_index, os_fspath, platform::fds::errno_failure, truthy,
};
use num_traits::ToPrimitive;
use std::{
    ffi::{CString, OsStr, c_char, c_int, c_uint},
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{ffi::OsStrExt, process::CommandExt},
    },
    process::Command,
};

const CLOSE_RANGE_CLOEXEC: c_uint = 1 << 2;
const MODULE: &str = "_posixsubprocess";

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

fn initialize(heap: &mut Heap, module: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = module.expect("native _posixsubprocess initializer");
    let name = "fork_exec";
    let function = heap.builtin_function(NativeFunction {
        code: fork_exec,
        environment: None,
        metadata: FunctionMetadata {
            name: name.into(),
            qualname: name.into(),
            module: MODULE.into(),
            signature: Signature {
                varargs: Some("args".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    heap.bind_builtin_receiver(function, Value::Object(module))?;
    heap.set_attr(module, name, Value::Object(function))?;
    Ok(Value::None)
}

fn positional<'a, const N: usize>(call: &'a BoundCall, name: &str) -> RuntimeResult<&'a [Value; N]> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes no keyword arguments"
        )));
    }
    call.varargs.as_slice().try_into().map_err(|_| {
        RuntimeError::TypeError(format!("{name}() requires {N} positional arguments"))
    })
}

fn integer(heap: &Heap, value: &Value) -> RuntimeResult<c_int> {
    let Value::Int(value) = native_operator_index(heap, value)? else {
        unreachable!("index protocol returned a non-integer");
    };
    value.to_i32().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C int".into())
    })
}

fn descriptor(heap: &Heap, value: &Value) -> RuntimeResult<c_int> {
    let fd = integer(heap, value)?;
    if fd < -1 {
        return Err(RuntimeError::ValueError(
            "invalid subprocess descriptor".into(),
        ));
    }
    Ok(fd)
}

fn items<T>(
    heap: &Heap,
    value: &Value,
    mut convert: impl FnMut(&Heap, &Value) -> RuntimeResult<T>,
) -> RuntimeResult<Vec<T>> {
    let iterator = get_iterator(heap, value.clone())?;
    let mut values = Vec::new();
    while let Some(item) = iterator_next(heap, &iterator.get()?)? {
        values.push(convert(heap, &item.get()?)?);
    }
    Ok(values)
}

fn path_string(heap: &Heap, value: &Value) -> RuntimeResult<CString> {
    let name = match heap.native_unicode(value)? {
        Some(text) => Value::Unicode(text),
        None => os_fspath(heap, value.clone())?.get()?,
    };
    let result = match &name {
        Value::Unicode(text) => CString::new(text.as_bytes()),
        Value::Bytes(bytes) => CString::new(bytes.as_ref()),
        _ => unreachable!("filesystem conversion returned a non-path"),
    };
    result.map_err(|_| RuntimeError::ValueError("embedded null byte".into()))
}

struct CStringVector {
    // Each CString owns its byte allocation for the lifetime of the pointers.
    _owned: Vec<CString>,
    pointers: Vec<*const c_char>,
}

// Safety: The pointers reference only the byte allocations owned by the
// vector, whose contents and addresses remain fixed for its entire lifetime.
unsafe impl Send for CStringVector {}
unsafe impl Sync for CStringVector {}

impl CStringVector {
    fn new(owned: Vec<CString>) -> Self {
        let pointers = owned
            .iter()
            .map(|entry| entry.as_ptr())
            .chain(std::iter::once(std::ptr::null()))
            .collect();
        Self { _owned: owned, pointers }
    }

    fn as_ptr(&self) -> *const *const c_char {
        self.pointers.as_ptr()
    }
}

fn errno() -> c_int {
    // Linux libc exposes the calling thread's errno slot.
    unsafe { *libc::__errno_location() }
}

fn fd_flags(fd: c_int, operation: c_int) -> Result<c_int, c_int> {
    loop {
        let flags = unsafe { libc::fcntl(fd, operation) };
        if flags >= 0 {
            return Ok(flags);
        }
        let error = errno();
        if error != libc::EINTR {
            return Err(error);
        }
    }
}

fn pipe_stat(heap: &Heap, fd: c_int, access: c_int) -> RuntimeResult<libc::stat> {
    let flags = fd_flags(fd, libc::F_GETFL).or_else(|error| errno_failure(heap, error, None))?;
    let mut status = MaybeUninit::<libc::stat>::uninit();
    loop {
        if unsafe { libc::fstat(fd, status.as_mut_ptr()) } == 0 {
            break;
        }
        let error = errno();
        if error != libc::EINTR {
            return errno_failure(heap, error, None);
        }
    }
    // fstat initialized the entire native result on success.
    let status = unsafe { status.assume_init() };
    if status.st_mode & libc::S_IFMT != libc::S_IFIFO || flags & libc::O_ACCMODE != access {
        return Err(RuntimeError::ValueError(
            "invalid subprocess error pipe end".into(),
        ));
    }
    Ok(status)
}

fn duplicate(heap: &Heap, fd: c_int) -> RuntimeResult<Option<OwnedFd>> {
    if fd == -1 {
        return Ok(None);
    }
    loop {
        let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
        if copy >= 0 {
            // The new descriptor belongs to us; the caller's original does not.
            return Ok(Some(unsafe { OwnedFd::from_raw_fd(copy) }));
        }
        let error = errno();
        if error != libc::EINTR {
            return errno_failure(heap, error, None);
        }
    }
}

struct Exec {
    argv: CStringVector,
    executable: Vec<CString>,
    environment: Option<CStringVector>,
    cwd: Option<CString>,
    redirections: [Option<OwnedFd>; 3],
    close_in_child: Vec<c_int>,
    keep: Vec<c_int>,
    close_fds: bool,
    error_fd: c_int,
}

fn fail_child(fd: c_int, error: c_int, stage: &[u8]) -> ! {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut number = error as u32;
    let mut digits = [0; 8];
    let mut start = digits.len();
    loop {
        start -= 1;
        digits[start] = HEX[(number & 15) as usize];
        number >>= 4;
        if number == 0 {
            break;
        }
    }
    // All records are well below PIPE_BUF. No formatter or allocator is
    // called after fork, and a failed pipe write cannot reenter the runtime.
    let mut record = [0; 32];
    record[..8].copy_from_slice(b"OSError:");
    let separator = 8 + digits.len() - start;
    record[8..separator].copy_from_slice(&digits[start..]);
    record[separator] = b':';
    let end = separator + 1 + stage.len();
    record[separator + 1..end].copy_from_slice(stage);
    let mut written = 0;
    while written < end {
        let remaining = &record[written..end];
        let count = unsafe { libc::write(fd, remaining.as_ptr().cast(), remaining.len()) };
        if count > 0 {
            written += count as usize;
        } else if count == 0 || errno() != libc::EINTR {
            break;
        }
    }
    unsafe { libc::_exit(255) }
}

impl Exec {
    fn set_cloexec(&self, fd: c_int, enabled: bool) {
        let flags = match fd_flags(fd, libc::F_GETFD) {
            Ok(flags) => flags,
            Err(error) => fail_child(self.error_fd, error, b"noexec"),
        };
        let flags = if enabled {
            flags | libc::FD_CLOEXEC
        } else {
            flags & !libc::FD_CLOEXEC
        };
        if unsafe { libc::fcntl(fd, libc::F_SETFD, flags) } < 0 {
            fail_child(self.error_fd, errno(), b"noexec");
        }
    }

    fn run(&self) -> ! {
        self.set_cloexec(self.error_fd, true);
        // Close the parent's pipe ends before duplicating stdio: one of
        // those ends can occupy a previously closed standard descriptor.
        for fd in &self.close_in_child {
            if unsafe { libc::close(*fd) } != 0 {
                fail_child(self.error_fd, errno(), b"noexec");
            }
        }
        for (target, source) in self.redirections.iter().enumerate() {
            if let Some(source) = source
                && unsafe { libc::dup2(source.as_raw_fd(), target as c_int) } < 0
            {
                fail_child(self.error_fd, errno(), b"noexec");
            }
        }
        if let Some(cwd) = &self.cwd
            && unsafe { libc::chdir(cwd.as_ptr()) } != 0
        {
            fail_child(self.error_fd, errno(), b"noexec:chdir");
        }
        for signal in [libc::SIGPIPE, libc::SIGXFSZ] {
            if unsafe { libc::signal(signal, libc::SIG_DFL) } == libc::SIG_ERR {
                fail_child(self.error_fd, errno(), b"noexec");
            }
        }
        if self.close_fds {
            // CLOEXEC avoids closing std's own exec-reporting pipe early.
            // Fail closed if the kernel cannot mark the range.
            let status = unsafe {
                libc::syscall(
                    libc::SYS_close_range,
                    3 as c_uint,
                    c_uint::MAX,
                    CLOSE_RANGE_CLOEXEC,
                )
            };
            if status < 0 {
                fail_child(self.error_fd, errno(), b"noexec");
            }
        }
        for fd in &self.keep {
            if *fd != self.error_fd {
                self.set_cloexec(*fd, false);
            }
        }
        let mut first_error = None;
        let mut last_error = libc::ENOENT;
        for executable in &self.executable {
            unsafe {
                if let Some(environment) = &self.environment {
                    libc::execve(executable.as_ptr(), self.argv.as_ptr(), environment.as_ptr());
                } else {
                    libc::execv(executable.as_ptr(), self.argv.as_ptr());
                }
            }
            last_error = errno();
            if !matches!(last_error, libc::ENOENT | libc::ENOTDIR) && first_error.is_none() {
                first_error = Some(last_error);
            }
        }
        fail_child(self.error_fd, first_error.unwrap_or(last_error), b"");
    }
}

/// The positional ABI used by CPython 3.14 Lib/subprocess.py.
pub(crate) fn fork_exec(
    heap: &mut Heap,
    _module: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let [
        argv, executable, close_fds, keep, cwd, environment, p2cread, p2cwrite, c2pread,
        c2pwrite, errread, errwrite, errpipe_read, errpipe_write, restore_signals,
        start_new_session, process_group, gid, groups, uid, umask, preexec,
    ] = positional::<22>(&call, "fork_exec")?;
    if *preexec != Value::None {
        return Err(RuntimeError::Unsupported(
            "subprocess preexec_fn callbacks after fork",
        ));
    }
    if truthy(heap, start_new_session)?
        || integer(heap, process_group)? != -1
        || *gid != Value::None
        || *groups != Value::None
        || *uid != Value::None
        || integer(heap, umask)? != -1
    {
        return Err(RuntimeError::Unsupported(
            "subprocess session, process group, credential and umask changes",
        ));
    }
    if !truthy(heap, restore_signals)? {
        return Err(RuntimeError::Unsupported("subprocess restore_signals=False"));
    }
    let close_fds = truthy(heap, close_fds)?;
    let error_fd = descriptor(heap, errpipe_write)?;
    let error_read = descriptor(heap, errpipe_read)?;
    let keep = items(heap, keep, integer)?;
    let child_ends = [p2cwrite, c2pread, errread];
    let mut close_in_child = Vec::with_capacity(4);
    for value in child_ends {
        let fd = descriptor(heap, value)?;
        if fd >= 0 {
            close_in_child.push(fd);
        }
    }
    close_in_child.push(error_read);
    close_in_child.sort_unstable();
    close_in_child.dedup();
    let redirections = [
        descriptor(heap, p2cread)?,
        descriptor(heap, c2pwrite)?,
        descriptor(heap, errwrite)?,
    ];
    if error_fd <= 2
        || error_read < 0
        || close_in_child.contains(&error_fd)
        || redirections.contains(&error_fd)
        || redirections.iter().any(|fd| close_in_child.contains(fd))
        || !keep.contains(&error_fd)
        || keep.iter().any(|fd| *fd < 0 || close_in_child.contains(fd))
        || keep.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(RuntimeError::ValueError(
            "invalid subprocess pipe/keep descriptors".into(),
        ));
    }
    let paths = items(heap, executable, path_string)?;
    let values = items(heap, argv, path_string)?;
    if paths.is_empty() || values.is_empty() {
        return Err(RuntimeError::ValueError(
            "subprocess requires executable and argv".into(),
        ));
    }
    let environment = (*environment != Value::None)
        .then(|| items(heap, environment, path_string).map(CStringVector::new))
        .transpose()?;
    let cwd = (*cwd != Value::None).then(|| path_string(heap, cwd)).transpose()?;
    // Keep std's private reporting socket above the descriptors the child may
    // overwrite. Filling closed parent descriptors would change its state.
    for fd in 0..=2 {
        match fd_flags(fd, libc::F_GETFD) {
            Ok(_) => {}
            Err(libc::EBADF) => {
                return Err(RuntimeError::Unsupported(
                    "subprocess with closed standard descriptors",
                ));
            }
            Err(error) => return errno_failure(heap, error, None),
        }
    }
    let pipe_read = pipe_stat(heap, error_read, libc::O_RDONLY)?;
    let pipe_write = pipe_stat(heap, error_fd, libc::O_WRONLY)?;
    if pipe_read.st_dev != pipe_write.st_dev || pipe_read.st_ino != pipe_write.st_ino {
        return Err(RuntimeError::ValueError(
            "subprocess error pipe ends do not match".into(),
        ));
    }
    for fd in keep.iter().chain(&close_in_child) {
        if let Err(error) = fd_flags(*fd, libc::F_GETFD) {
            return errno_failure(heap, error, None);
        }
    }
    let sources = [
        duplicate(heap, redirections[0])?,
        duplicate(heap, redirections[1])?,
        duplicate(heap, redirections[2])?,
    ];
    let mut command = Command::new(OsStr::from_bytes(paths[0].as_bytes()));
    let plan = Exec {
        argv: CStringVector::new(values),
        executable: paths,
        environment,
        cwd,
        redirections: sources,
        close_in_child,
        keep,
        close_fds,
        error_fd,
    };
    // The hook does not return: its real exec/_exit completes std's
    // exec-reporting pipe. Python then handles its own distinct errpipe.
    // All allocation, descriptor duplication and Value conversion occurred
    // in the parent; the child neither touches a Heap nor unwinds.
    unsafe {
        command.pre_exec(move || -> std::io::Result<()> { plan.run() });
    }
    match command.spawn() {
        Ok(child) => Ok(Value::Int(child.id().into())),
        Err(error) => {
            if let Some(errno) = error.raw_os_error() {
                errno_failure(heap, errno, None)
            } else {
                Err(RuntimeError::RuntimeError(error.to_string()))
            }
        }
    }
}
