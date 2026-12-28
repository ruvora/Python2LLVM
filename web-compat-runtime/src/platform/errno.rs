//! Native error names and their reverse lookup follow the host ABI.
use super::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::ERRORS;

#[cfg(target_os = "linux")]
macro_rules! linux_errors {
    ($($name:ident),* $(,)?) => {
        const ERRORS: &[(&str, std::ffi::c_int)] = &[$((stringify!($name), libc::$name)),*];
    };
}

// Follow CPython's insertion order. The final alias supplies errorcode's name.
#[cfg(target_os = "linux")]
linux_errors!(
    ENODEV, ENOCSI, EHOSTUNREACH, ENOMSG, EUCLEAN, EL2NSYNC, EL2HLT, ENODATA, ENOTBLK, ENOSYS,
    EPIPE, EINVAL, EOVERFLOW, EADV, EINTR, EUSERS, ENOTEMPTY, ENOBUFS, EPROTO, EREMOTE,
    ENAVAIL, ECHILD, ELOOP, EXDEV, E2BIG, ESRCH, EMSGSIZE, EAFNOSUPPORT, EBADR, EHOSTDOWN,
    EPFNOSUPPORT, ENOPROTOOPT, EBUSY, EWOULDBLOCK, EBADFD, EDOTDOT, EISCONN, ENOANO, ESHUTDOWN,
    ECHRNG, ELIBBAD, ENONET, EBADE, EBADF, EMULTIHOP, EIO, EUNATCH, EPROTOTYPE, ENOSPC,
    ENOEXEC, EALREADY, ENETDOWN, ENOTNAM, EACCES, ELNRNG, EILSEQ, ENOTDIR, ENOTUNIQ, EPERM,
    EDOM, EXFULL, ECONNREFUSED, EISDIR, EPROTONOSUPPORT, EROFS, EADDRNOTAVAIL, EIDRM, ECOMM,
    ESRMNT, EREMOTEIO, EL3RST, EBADMSG, ENFILE, ELIBMAX, ESPIPE, ENOLINK, ENETRESET, ETIMEDOUT,
    ENOENT, EEXIST, EDQUOT, ENOSTR, EBADSLT, EBADRQC, ELIBACC, EFAULT, EFBIG, EDEADLK,
    ENOTCONN, EDESTADDRREQ, ELIBSCN, ENOLCK, EISNAM, ECONNABORTED, ENETUNREACH, ESTALE, ENOSR,
    ENOMEM, ENOTSOCK, ESTRPIPE, EMLINK, ERANGE, ELIBEXEC, EL3HLT, ECONNRESET, EADDRINUSE,
    EOPNOTSUPP, EREMCHG, EAGAIN, ENAMETOOLONG, ENOTTY, ERESTART, ESOCKTNOSUPPORT, ETIME,
    EBFONT, EDEADLOCK, ETOOMANYREFS, EMFILE, ETXTBSY, EINPROGRESS, ENXIO, ENOPKG, ENOMEDIUM,
    EMEDIUMTYPE, ECANCELED, ENOKEY, EHWPOISON, EKEYEXPIRED, EKEYREVOKED, EKEYREJECTED,
    EOWNERDEAD, ENOTRECOVERABLE, ERFKILL, ENOTSUP,
);

#[cfg(not(any(windows, target_os = "linux")))]
const ERRORS: &[(&str, std::ffi::c_int)] = &[];

pub fn initialize_errno(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment.ok_or(RuntimeError::Unsupported(
        "native errno initializer requires its module",
    ))?;
    let errorcode = heap.dict()?;
    heap.set_attr(module, "errorcode", Value::Object(errorcode))?;
    for &(name, number) in ERRORS {
        let number = Value::from(i64::from(number));
        heap.set_attr(module, name, number.clone())?;
        heap.dict_set(errorcode, number, Value::from(name))?;
    }
    Ok(Value::None)
}

pub(super) fn message(heap: &Heap, value: &Value) -> RuntimeResult<Value> {
    let number = crate::os_errors::os_index(heap, value, false)?;
    let number = std::ffi::c_int::try_from(number)
        .map_err(|_| RuntimeError::OverflowError("Python int too large to convert to C int".into()))?;
    // Copy the CRT's result before another call can change its buffer.
    let pointer = unsafe { libc::strerror(number) };
    if pointer.is_null() {
        return Err(RuntimeError::ValueError("strerror() argument out of range".into()));
    }
    let message = unsafe { std::ffi::CStr::from_ptr(pointer) }.to_string_lossy().into_owned();
    Ok(Value::from(message))
}
