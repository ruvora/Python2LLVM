//! Native OSError payloads and constructors. Errno values follow the actual
//! target; Windows Win32 errors are translated separately from POSIX errno.
//! Behavioral reference: CPython v3.14.8 Objects/exceptions.c and PC/errmap.h.
use crate::{
    BoundCall, BuiltinType, FunctionMetadata, Heap, NativeCode, NativeFunction, ObjectHandle,
    ObjectKind, RuntimeError, RuntimeResult, Signature, Value,
};
use num_traits::ToPrimitive;

#[derive(Clone, Debug, Default)]
pub struct NativeOsError {
    pub errno: Option<Value>,
    pub strerror: Option<Value>,
    pub filename: Option<Value>,
    pub filename2: Option<Value>,
    pub winerror: Option<Value>,
    pub characters_written: Option<isize>,
}
impl NativeOsError {
    pub(crate) fn edges(&self) -> Vec<Value> {
        self.errno
            .iter()
            .chain(self.strerror.iter())
            .chain(self.filename.iter())
            .chain(self.filename2.iter())
            .chain(self.winerror.iter())
            .cloned()
            .collect()
    }
}
/// Linux/POSIX and Win32 socket errno codes deliberately remain separate.
pub fn os_error_kind(errno: i32) -> BuiltinType {
    use BuiltinType::*;
    match errno {
        1 | 13 => PermissionError,
        2 => FileNotFoundError,
        3 => ProcessLookupError,
        4 => InterruptedError,
        10 => ChildProcessError,
        11 => BlockingIOError,
        17 => FileExistsError,
        20 => NotADirectoryError,
        21 => IsADirectoryError,
        32 => BrokenPipeError,
        #[cfg(windows)]
        10035 | 10036 | 10037 => BlockingIOError,
        #[cfg(windows)]
        10053 => ConnectionAbortedError,
        #[cfg(windows)]
        10054 => ConnectionResetError,
        #[cfg(windows)]
        10058 => BrokenPipeError,
        #[cfg(windows)]
        10060 => TimeoutError,
        #[cfg(windows)]
        10061 => ConnectionRefusedError,
        #[cfg(target_os = "linux")]
        103 => ConnectionAbortedError,
        #[cfg(target_os = "linux")]
        104 => ConnectionResetError,
        #[cfg(target_os = "linux")]
        108 => BrokenPipeError,
        #[cfg(target_os = "linux")]
        110 => TimeoutError,
        #[cfg(target_os = "linux")]
        111 => ConnectionRefusedError,
        #[cfg(target_os = "linux")]
        114 | 115 => BlockingIOError,
        _ => OSError,
    }
}
/// Win32 HRESULTs and socket errors do not use Linux errno values.
pub fn winerror_to_errno(mut code: i32) -> i32 {
    if (code as u32) & 0xffff0000 == 0x80070000 {
        code &= 0xffff;
    }
    if (10000..12000).contains(&code) {
        return match code {
            10004 | 10009 | 10013 | 10014 | 10022 | 10024 => code - 10000,
            _ => code,
        };
    }
    match code {
        2 | 3 | 15 | 18 | 53 | 67 | 161 | 206 => 2,
        10 => 7,
        11 | 188..=202 => 8,
        6 | 114 | 130 => 9,
        128 | 129 => 10,
        89 | 164 | 215 => 11,
        7 | 8 | 9 | 1816 => 12,
        5 | 16 | 19..=36 | 65 | 82 | 83 | 108 | 132 | 158 | 167 => 13,
        80 | 183 => 17,
        17 => 18,
        267 => 20,
        4 => 24,
        112 => 28,
        109 | 232 => 32,
        145 => 41,
        1113 => 42,
        258 => 138,
        _ => 22,
    }
}
fn integer(heap: &Heap, value: &Value) -> RuntimeResult<Option<num_bigint::BigInt>> {
    heap.native_integer(value)
}
pub(crate) fn os_index(
    heap: &Heap,
    value: &Value,
    overflow_value_error: bool,
) -> RuntimeResult<isize> {
    let _value = heap.root(value.clone())?;
    let n = if let Some(n) = integer(heap, value)? {
        n
    } else if let Some(result) = crate::invoke_special(heap, value, "__index__", &[])? {
        let result = result.get()?;
        if let Some(integer) = integer(heap, &result)? {
            integer
        } else {
            return Err(RuntimeError::TypeError(format!(
                "__index__ returned non-int (type {})",
                heap.type_metadata(heap.type_of(&result)?)?.name
            )));
        }
    } else {
        return Err(RuntimeError::TypeError(format!(
            "'{}' object cannot be interpreted as an integer",
            heap.type_metadata(heap.type_of(value)?)?.name
        )));
    };
    n.to_isize().ok_or_else(|| {
        if overflow_value_error {
            RuntimeError::ValueError("cannot fit 'int' into an index-sized integer".into())
        } else {
            RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into())
        }
    })
}
fn parse(
    heap: &Heap,
    class: ObjectHandle,
    mut args: Vec<Value>,
    previous: Option<NativeOsError>,
) -> RuntimeResult<(Vec<Value>, NativeOsError)> {
    let mut info = previous.unwrap_or_default();
    let structured = (2..=5).contains(&args.len());
    info.errno = if structured {
        Some(args[0].clone())
    } else {
        None
    };
    info.strerror = if structured {
        Some(args[1].clone())
    } else {
        None
    };
    info.winerror = if cfg!(windows) && structured {
        args.get(3).cloned()
    } else {
        None
    };
    if cfg!(windows) {
        if let Some(win) = &info.winerror {
            if let Some(n) = integer(heap, win)? {
                let code = n.to_i32().ok_or_else(|| {
                    RuntimeError::OverflowError("Python int too large to convert to C long".into())
                })?;
                args[0] = Value::from(winerror_to_errno(code) as i64);
                info.errno = Some(args[0].clone());
            }
        }
    }
    if structured {
        if let Some(filename) = args.get(2).filter(|v| **v != Value::None) {
            let mut numeric =
                integer(heap, filename)?.is_some() || matches!(filename, Value::Float(_));
            if !numeric {
                if let Some(class) = heap.special_class(filename)? {
                    numeric = ["__int__", "__float__", "__index__"]
                        .iter()
                        .any(|name| heap.lookup_type_attr(class, name).ok().flatten().is_some());
                }
            }
            if heap.cached_builtin_type(BuiltinType::BlockingIOError)? == Some(class) && numeric {
                info.characters_written = Some(os_index(heap, filename, true)?);
            } else {
                info.filename = Some(filename.clone());
                if let Some(filename2) = args.get(4).filter(|v| **v != Value::None) {
                    info.filename2 = Some(filename2.clone());
                }
                args.truncate(2);
            }
        }
    }
    Ok((args, info))
}
impl Heap {
    pub fn create_os_error(
        &self,
        mut class: ObjectHandle,
        args: Vec<Value>,
        cause: Option<ObjectHandle>,
        select: bool,
    ) -> RuntimeResult<ObjectHandle> {
        let mut roots = vec![self.root(Value::Object(class))?];
        for v in &args {
            roots.push(self.root(v.clone())?);
        }
        // Selection is exact-OSError only; an explicit subclass keeps its type.
        if select
            && self.cached_builtin_type(BuiltinType::OSError)? == Some(class)
            && (2..=5).contains(&args.len())
        {
            let errno = if cfg!(windows) {
                if let Some(v) = args.get(3) {
                    integer(self, v)?
                        .and_then(|v| v.to_i32())
                        .map(winerror_to_errno)
                        .or(integer(self, &args[0])?.and_then(|v| v.to_i32()))
                } else {
                    integer(self, &args[0])?.and_then(|v| v.to_i32())
                }
            } else {
                integer(self, &args[0])?.and_then(|v| v.to_i32())
            };
            if let Some(errno) = errno {
                class = self.builtin_type(os_error_kind(errno))?;
            }
        }
        let (args, info) = parse(self, class, args, None)?;
        let exception = self.typed_exception(class, args, cause)?;
        self.store_os_error(exception, info)?;
        Ok(exception)
    }
    fn os_error_uses_init(&self, class: ObjectHandle) -> RuntimeResult<bool> {
        let base = self.builtin_type(BuiltinType::OSError)?;
        Ok(
            self.lookup_type_attr(class, "__init__")? != self.get_attr(base, "__init__")?
                && self.lookup_type_attr(class, "__new__")? == self.get_attr(base, "__new__")?,
        )
    }
    pub(crate) fn install_os_error_bootstrap(&self, class: ObjectHandle) -> RuntimeResult<()> {
        for (name, code, builtin) in [
            ("__new__", os_new as NativeCode, true),
            ("__init__", os_init, false),
            ("__str__", os_str, false),
        ] {
            let native = NativeFunction {
                code,
                environment: None,
                metadata: FunctionMetadata {
                    name: name.into(),
                    qualname: format!("OSError.{name}"),
                    module: "builtins".into(),
                    signature: Signature {
                        varargs: Some("args".into()),
                        varkw: Some("kwargs".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            };
            let f = if builtin {
                self.builtin_function(native)?
            } else {
                self.function(native)?
            };
            self.set_attr(class, name, Value::Object(f))?;
        }
        Ok(())
    }
    /// Preserve path identities and actual target errno without touching Python.
    pub fn os_error_from_io(
        &self,
        error: std::io::Error,
        filename: Option<Value>,
        filename2: Option<Value>,
    ) -> RuntimeResult<ObjectHandle> {
        let (raw, win) = if cfg!(windows) {
            let raw = error.raw_os_error();
            (
                raw.map(winerror_to_errno)
                    .unwrap_or_else(|| errno_from_kind(error.kind())),
                raw,
            )
        } else {
            (
                error
                    .raw_os_error()
                    .unwrap_or_else(|| errno_from_kind(error.kind())),
                None,
            )
        };
        let text = if win.is_some() {
            let text = error.to_string();
            text.rsplit_once(" (os error ")
                .map(|(s, _)| s)
                .unwrap_or(&text)
                .to_owned()
        } else {
            let text = error.to_string();
            text.rsplit_once(" (os error ")
                .map(|(s, _)| s)
                .unwrap_or(&text)
                .to_owned()
        };
        let text = if win.is_some() {
            text.trim_end_matches(['\r', '\n', ' ', '.']).to_owned()
        } else {
            text
        };
        let class = self.builtin_type(os_error_kind(raw))?;
        let e = self.typed_exception(
            class,
            vec![Value::from(raw as i64), Value::from(text.as_str())],
            None,
        )?;
        self.store_os_error(
            e,
            NativeOsError {
                errno: Some(Value::from(raw as i64)),
                strerror: Some(Value::from(text.as_str())),
                filename,
                filename2,
                winerror: win.map(|v| Value::from(v as i64)),
                characters_written: None,
            },
        )?;
        Ok(e)
    }
    pub(crate) fn os_error_attribute(
        &self,
        e: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<Option<Value>> {
        let Some(info) = self.exception_info(e)?.os_error else {
            return Ok(None);
        };
        Ok(Some(match name {
            "errno" => info.errno.unwrap_or(Value::None),
            "strerror" => info.strerror.unwrap_or(Value::None),
            "filename" => info.filename.unwrap_or(Value::None),
            "filename2" => info.filename2.unwrap_or(Value::None),
            "winerror" if cfg!(windows) => info.winerror.unwrap_or(Value::None),
            "characters_written" => match info.characters_written.filter(|v| *v != -1) {
                Some(v) => Value::from(v as i64),
                None => {
                    let error = self.builtin_exception(
                        BuiltinType::AttributeError,
                        vec![Value::from(name)],
                        None,
                    )?;
                    return Err(self.raise(error)?);
                }
            },
            _ => return Ok(None),
        }))
    }
    pub(crate) fn set_os_error_attribute(
        &self,
        e: ObjectHandle,
        name: &str,
        value: Option<Value>,
    ) -> RuntimeResult<bool> {
        let Some(mut info) = self.exception_info(e)?.os_error else {
            return Ok(false);
        };
        match name {
            "errno" => info.errno = value,
            "strerror" => info.strerror = value,
            "filename" => info.filename = value,
            "filename2" => info.filename2 = value,
            "winerror" if cfg!(windows) => info.winerror = value,
            "characters_written" => {
                if let Some(value) = value {
                    info.characters_written = Some(os_index(self, &value, true)?);
                } else {
                    if info.characters_written.is_none_or(|v| v == -1) {
                        let error = self.builtin_exception(
                            BuiltinType::AttributeError,
                            vec![Value::from(name)],
                            None,
                        )?;
                        return Err(self.raise(error)?);
                    }
                    info.characters_written = None;
                }
            }
            _ => return Ok(false),
        }
        self.store_os_error(e, info)?;
        Ok(true)
    }
    pub fn os_error_string(&self, e: ObjectHandle) -> RuntimeResult<String> {
        let info = self.exception_info(e)?;
        let data = info
            .os_error
            .ok_or(RuntimeError::TypeError("expected OSError".into()))?;
        let _roots = data
            .edges()
            .into_iter()
            .map(|v| self.root(v))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let code = if cfg!(windows) && data.winerror.is_some() {
            data.winerror.as_ref()
        } else {
            data.errno.as_ref()
        };
        if data.filename.is_some() || (code.is_some() && data.strerror.is_some()) {
            let mut output = format!(
                "[{} {}] {}",
                if cfg!(windows) && data.winerror.is_some() {
                    "WinError"
                } else {
                    "Errno"
                },
                crate::string_value(self, code.unwrap_or(&Value::None))?,
                crate::string_value(self, data.strerror.as_ref().unwrap_or(&Value::None))?
            );
            if let Some(file) = data.filename {
                output.push_str(": ");
                output.push_str(&crate::representation_value(self, &file)?);
                if let Some(file2) = data.filename2 {
                    output.push_str(" -> ");
                    output.push_str(&crate::representation_value(self, &file2)?);
                }
            }
            return Ok(output);
        }
        match info.arguments.len() {
            0 => Ok(String::new()),
            1 => crate::string_value(self, &info.arguments[0]),
            _ => {
                let tuple = self.tuple(info.arguments)?;
                crate::representation_value(self, &Value::Object(tuple))
            }
        }
    }
}
fn receiver(heap: &Heap, args: &BoundCall, name: &str) -> RuntimeResult<ObjectHandle> {
    match args.varargs.first().and_then(Value::object) {
        Some(e)
            if heap.kind(e)? == ObjectKind::Exception
                && heap.exception_info(e)?.os_error.is_some() =>
        {
            Ok(e)
        }
        _ => Err(RuntimeError::TypeError(format!(
            "descriptor '{name}' requires a 'OSError' object"
        ))),
    }
}
fn os_new(heap: &mut Heap, _: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    let class = args
        .varargs
        .first()
        .and_then(Value::object)
        .filter(|c| heap.kind(*c) == Ok(ObjectKind::Type))
        .ok_or_else(|| {
            RuntimeError::TypeError("OSError.__new__(X): X is not a type object".into())
        })?;
    if !heap.is_subclass(class, heap.builtin_type(BuiltinType::OSError)?)? {
        return Err(RuntimeError::TypeError(format!(
            "OSError.__new__({}): {} is not a subtype of OSError",
            heap.type_qualname(class)?,
            heap.type_qualname(class)?
        )));
    }
    let e = if heap.os_error_uses_init(class)? {
        let e = heap.typed_exception(class, vec![], None)?;
        heap.store_os_error(e, NativeOsError::default())?;
        e
    } else {
        if !args.varkw.is_empty() {
            return Err(RuntimeError::TypeError(format!(
                "{}() takes no keyword arguments",
                heap.type_metadata(class)?.name
            )));
        }
        heap.create_os_error(
            class,
            args.varargs.into_iter().skip(1).collect(),
            None,
            true,
        )?
    };
    Ok(Value::Object(e))
}
fn os_init(heap: &mut Heap, _: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    let e = receiver(heap, &args, "__init__")?;
    let class = heap.exception_info(e)?.class.unwrap();
    if heap.os_error_uses_init(class)? {
        if !args.varkw.is_empty() {
            return Err(RuntimeError::TypeError(format!(
                "{}() takes no keyword arguments",
                heap.type_metadata(class)?.name
            )));
        }
        let (args, info) = parse(
            heap,
            class,
            args.varargs.into_iter().skip(1).collect(),
            heap.exception_info(e)?.os_error,
        )?;
        heap.set_exception_arguments(e, args)?;
        heap.store_os_error(e, info)?;
    }
    Ok(Value::None)
}
fn os_str(heap: &mut Heap, _: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    let e = receiver(heap, &args, "__str__")?;
    if args.varargs.len() != 1 || !args.varkw.is_empty() {
        return Err(RuntimeError::TypeError("expected 0 arguments".into()));
    }
    Ok(Value::from(heap.os_error_string(e)?))
}
fn errno_from_kind(kind: std::io::ErrorKind) -> i32 {
    use std::io::ErrorKind::*;
    match kind {
        NotFound => 2,
        PermissionDenied => 13,
        AlreadyExists => 17,
        Interrupted => 4,
        WouldBlock => 11,
        BrokenPipe => 32,
        NotADirectory => 20,
        IsADirectory => 21,
        ConnectionAborted => {
            if cfg!(windows) {
                10053
            } else {
                103
            }
        }
        ConnectionRefused => {
            if cfg!(windows) {
                10061
            } else {
                111
            }
        }
        ConnectionReset => {
            if cfg!(windows) {
                10054
            } else {
                104
            }
        }
        TimedOut => {
            if cfg!(windows) {
                10060
            } else {
                110
            }
        }
        _ => 22,
    }
}
