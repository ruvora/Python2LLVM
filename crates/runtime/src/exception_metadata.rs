//! Builtin exception initialization. Attribute values stay typed and lazy.
use super::{ErrorKind, ErrorPayload, ExceptionArgument, PyError, PyResult};
use crate::{PyDisplay, PyGraph, PyTransfer};

pub(super) fn from_io_error(error: std::io::Error) -> PyError {
    let Some(raw) = error.raw_os_error() else {
        return PyError::new(ErrorKind::IOError, error.to_string());
    };
    let message = error.to_string();
    let suffix = format!(" (os error {raw})");
    let message = message.strip_suffix(&suffix).unwrap_or(&message).to_owned();
    #[cfg(windows)]
    let args = vec![
        ExceptionArgument::send(0_i64),
        ExceptionArgument::send(message),
        ExceptionArgument::send(()),
        ExceptionArgument::send(i64::from(raw)),
    ];
    #[cfg(not(windows))]
    let args = vec![
        ExceptionArgument::send(i64::from(raw)),
        ExceptionArgument::send(message),
    ];
    match construct_exception(ErrorKind::IOError, args, Vec::new()) {
        Ok(error) => {
            // Native I/O errors expose errno/message as args; WinError remains
            // separately available even when no filename was supplied.
            error.state().arguments.truncate(2);
            error
        }
        Err(error) => error,
    }
}

impl ErrorKind {
    pub fn is_os_error(self) -> bool {
        matches!(
            self,
            Self::IOError
                | Self::BlockingIOError
                | Self::ChildProcessError
                | Self::ConnectionError
                | Self::BrokenPipeError
                | Self::ConnectionAbortedError
                | Self::ConnectionRefusedError
                | Self::ConnectionResetError
                | Self::FileExistsError
                | Self::FileNotFoundError
                | Self::InterruptedError
                | Self::IsADirectoryError
                | Self::NotADirectoryError
                | Self::PermissionError
                | Self::ProcessLookupError
                | Self::TimeoutError
        )
    }
}

fn integer(value: &ErrorPayload) -> Option<i64> {
    if value.is::<i64>() {
        value.get::<i64>().ok()
    } else if value.is::<bool>() {
        value.get::<bool>().ok().map(i64::from)
    } else {
        None
    }
}

fn os_subclass(code: i64) -> ErrorKind {
    use ErrorKind::*;
    match code {
        1 | 13 => PermissionError,
        2 => FileNotFoundError,
        3 => ProcessLookupError,
        4 => InterruptedError,
        10 => ChildProcessError,
        #[cfg(any(windows, target_os = "linux"))]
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
        10060 | 138 => TimeoutError,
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
        #[cfg(target_os = "macos")]
        35 | 36 | 37 => BlockingIOError,
        #[cfg(target_os = "macos")]
        53 => ConnectionAbortedError,
        #[cfg(target_os = "macos")]
        54 => ConnectionResetError,
        #[cfg(target_os = "macos")]
        58 => BrokenPipeError,
        #[cfg(target_os = "macos")]
        60 => TimeoutError,
        #[cfg(target_os = "macos")]
        61 => ConnectionRefusedError,
        _ => IOError,
    }
}

#[cfg(windows)]
fn windows_errno(code: i64) -> PyResult<i64> {
    let raw = i32::try_from(code).map_err(|_| {
        PyError::new(
            ErrorKind::OverflowError,
            "Windows error code does not fit a signed 32-bit integer",
        )
    })? as u32;
    let raw = if raw & 0xffff0000 == 0x80070000 {
        raw & 0xffff
    } else {
        raw
    };
    if (10000..12000).contains(&raw) {
        return Ok(match raw {
            10004 | 10009 | 10013 | 10014 | 10022 | 10024 => i64::from(raw - 10000),
            _ => i64::from(raw),
        });
    }
    Ok(match raw {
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
    })
}

struct Plan {
    kind: ErrorKind,
    arguments: Vec<ErrorPayload>,
    attributes: Vec<(String, ErrorPayload)>,
}
fn plan(
    kind: ErrorKind,
    positional: Vec<ExceptionArgument>,
    keywords: Vec<(String, ExceptionArgument)>,
    select: bool,
    exact_blocking: bool,
) -> PyResult<Plan> {
    let mut arguments = positional
        .into_iter()
        .map(|value| value.0)
        .collect::<Vec<_>>();
    let allowed: &[&str] = match kind {
        ErrorKind::AttributeError => &["name", "obj"],
        ErrorKind::ImportError => &["name", "path", "name_from"],
        ErrorKind::NameError | ErrorKind::UnboundLocalError => &["name"],
        _ => &[],
    };
    let mut attributes = Vec::new();
    if matches!(
        kind,
        ErrorKind::UnicodeDecodeError | ErrorKind::UnicodeEncodeError
    ) {
        if arguments.len() != 5 {
            return Err(PyError::new(
                ErrorKind::TypeError,
                format!(
                    "function takes exactly 5 arguments ({} given)",
                    arguments.len()
                ),
            ));
        }
        if !arguments[0].is::<String>() || !arguments[4].is::<String>() {
            return Err(PyError::new(
                ErrorKind::TypeError,
                "encoding and reason must be str",
            ));
        }
        if kind == ErrorKind::UnicodeDecodeError && !arguments[1].is::<crate::Bytes>()
            || kind == ErrorKind::UnicodeEncodeError && !arguments[1].is::<String>()
        {
            return Err(PyError::new(
                ErrorKind::TypeError,
                "codec exception object has an incompatible type",
            ));
        }
        let start = integer(&arguments[2])
            .ok_or_else(|| PyError::new(ErrorKind::TypeError, "start must be an integer"))?;
        let end = integer(&arguments[3])
            .ok_or_else(|| PyError::new(ErrorKind::TypeError, "end must be an integer"))?;
        for (name, value) in ["encoding", "object", "start", "end", "reason"]
            .into_iter()
            .zip(arguments.iter().cloned())
        {
            attributes.push((name.to_owned(), value));
        }
        attributes[2].1 = ErrorPayload::send(start);
        attributes[3].1 = ErrorPayload::send(end);
    }
    for (name, value) in keywords {
        if !allowed.contains(&name.as_str()) {
            return Err(PyError::new(
                ErrorKind::TypeError,
                format!("{}() does not accept keyword argument {name:?}", kind),
            ));
        }
        if attributes
            .iter()
            .any(|(previous, _): &(String, ErrorPayload)| previous == &name)
        {
            return Err(PyError::new(
                ErrorKind::TypeError,
                format!(
                    "{}() got multiple values for keyword argument {name:?}",
                    kind
                ),
            ));
        }
        attributes.push((name, value.0));
    }
    if kind == ErrorKind::ImportError && arguments.len() == 1 {
        attributes.push(("msg".into(), arguments[0].clone()));
    }
    let mut actual = kind;
    if kind.is_os_error() && (2..=5).contains(&arguments.len()) {
        #[cfg(windows)]
        if let Some(code) = arguments.get(3).and_then(integer) {
            arguments[0] = ErrorPayload::send(windows_errno(code)?);
        }
        if select && kind == ErrorKind::IOError {
            if let Some(code) = integer(&arguments[0]) {
                actual = os_subclass(code);
            }
        }
        attributes.push(("errno".into(), arguments[0].clone()));
        attributes.push(("strerror".into(), arguments[1].clone()));
        #[cfg(windows)]
        if let Some(winerror) = arguments.get(3) {
            attributes.push(("winerror".into(), winerror.clone()));
        }
        if let Some(filename) = arguments.get(2).filter(|value| !value.is_none()) {
            let blocking = exact_blocking || (select && actual == ErrorKind::BlockingIOError);
            if blocking && integer(filename).is_some() {
                let written = integer(filename).unwrap();
                attributes.push(("characters_written".into(), ErrorPayload::send(written)));
            } else if blocking && filename.is::<f64>() {
                return Err(PyError::new(
                    ErrorKind::TypeError,
                    "a float cannot be interpreted as an integer",
                ));
            } else {
                attributes.push(("filename".into(), filename.clone()));
                if let Some(filename2) = arguments.get(4).filter(|value| !value.is_none()) {
                    attributes.push(("filename2".into(), filename2.clone()));
                }
                arguments.truncate(2);
            }
        }
    }
    Ok(Plan {
        kind: actual,
        arguments,
        attributes,
    })
}

pub fn construct_exception(
    kind: ErrorKind,
    positional: Vec<ExceptionArgument>,
    keywords: Vec<(String, ExceptionArgument)>,
) -> PyResult<PyError> {
    construct(kind, positional, keywords, true)
}

pub fn attribute_context_send<
    T,
    O: Clone + PyDisplay + PyGraph + PyTransfer + Send + Sync + 'static,
>(
    result: PyResult<T>,
    object: &O,
    name: &str,
) -> PyResult<T> {
    match result {
        Ok(value) => Ok(value),
        Err(error) => {
            if error.needs_attribute_context() {
                error.attach_attribute_context(name, ErrorPayload::send(object.clone()))?;
            }
            Err(error)
        }
    }
}
pub fn attribute_context_local<T, O: Clone + PyDisplay + PyGraph + 'static>(
    result: PyResult<T>,
    object: &O,
    name: &str,
) -> PyResult<T> {
    match result {
        Ok(value) => Ok(value),
        Err(error) => {
            if error.needs_attribute_context() {
                error.attach_attribute_context(name, ErrorPayload::local(object.clone()))?;
            }
            Err(error)
        }
    }
}
pub fn construct_subclass_exception(
    kind: ErrorKind,
    positional: Vec<ExceptionArgument>,
    keywords: Vec<(String, ExceptionArgument)>,
) -> PyResult<PyError> {
    construct(kind, positional, keywords, false)
}

pub fn allocate_subclass_exception(
    kind: ErrorKind,
    positional: Vec<ExceptionArgument>,
    custom_init: bool,
) -> PyResult<PyError> {
    if !custom_init {
        return construct_subclass_exception(kind, positional, Vec::new());
    }
    // OSError's allocator defers all initialization to an overridden __init__.
    // Other layouts retain BaseException.__new__'s original positional args.
    let error = PyError::with_arguments(
        kind,
        if kind.is_os_error() {
            Vec::new()
        } else {
            positional
        },
    );
    if kind == ErrorKind::StopIteration {
        error.state().value = None;
    }
    error.state().os_init_deferred = kind.is_os_error();
    Ok(error)
}
fn construct(
    kind: ErrorKind,
    positional: Vec<ExceptionArgument>,
    keywords: Vec<(String, ExceptionArgument)>,
    select: bool,
) -> PyResult<PyError> {
    let prepared = plan(kind, positional, keywords, select, false)?;
    let error = PyError::with_arguments(
        prepared.kind,
        prepared
            .arguments
            .into_iter()
            .map(ExceptionArgument)
            .collect(),
    );
    error.state().attributes = prepared.attributes;
    Ok(error)
}

impl PyError {
    fn needs_attribute_context(&self) -> bool {
        if self.kind != ErrorKind::AttributeError {
            return false;
        }
        !self
            .state()
            .attributes
            .iter()
            .any(|(name, _)| name == "name" || name == "obj")
    }
    fn attach_attribute_context(&self, name: &str, object: ErrorPayload) -> PyResult<()> {
        let incoming = vec![
            ("name".to_owned(), ErrorPayload::send(name.to_owned())),
            ("obj".to_owned(), object),
        ];
        let replacement = incoming.clone();
        let previous = self.mutate(&incoming, |state| {
            if state
                .attributes
                .iter()
                .any(|(name, _)| name == "name" || name == "obj")
            {
                Some(replacement)
            } else {
                state.attributes.extend(replacement);
                None
            }
        })?;
        drop(previous);
        Ok(())
    }
    pub fn initialize_exception(
        &self,
        positional: Vec<ExceptionArgument>,
        keywords: Vec<(String, ExceptionArgument)>,
    ) -> PyResult<()> {
        self.initialize_builtin(self.kind, positional, keywords)
    }
    pub fn initialize_builtin(
        &self,
        base: ErrorKind,
        positional: Vec<ExceptionArgument>,
        keywords: Vec<(String, ExceptionArgument)>,
    ) -> PyResult<()> {
        self.ensure_current()?;
        if !self.matches(&base.to_string()) {
            return Err(PyError::new(
                ErrorKind::TypeError,
                format!("{}.__init__ requires a compatible exception instance", base),
            ));
        }
        if base.is_os_error() && !self.state().os_init_deferred {
            return Ok(());
        }
        let prepared = plan(
            base,
            positional,
            keywords,
            false,
            self.custom_class.is_none() && self.kind == ErrorKind::BlockingIOError,
        )?;
        let incoming = (prepared.arguments, prepared.attributes);
        let replacement = incoming.clone();
        let previous = self.mutate(&incoming, |state| {
            state.argument_identity = std::sync::Arc::new(());
            let value = if base == ErrorKind::StopIteration {
                replacement.0.first().cloned()
            } else {
                state.value.clone()
            };
            let args = std::mem::replace(&mut state.arguments, replacement.0);
            let replaces = |name: &str| match base {
                ErrorKind::ImportError => matches!(name, "name" | "path" | "name_from" | "msg"),
                ErrorKind::AttributeError => matches!(name, "name" | "obj"),
                ErrorKind::NameError | ErrorKind::UnboundLocalError => name == "name",
                kind if kind.is_os_error() => {
                    matches!(name, "errno" | "strerror" | "winerror")
                        || replacement.1.iter().any(|(key, _)| key == name)
                }
                _ => false,
            };
            let mut attributes = Vec::new();
            let old_attributes = std::mem::take(&mut state.attributes);
            for (name, value) in old_attributes {
                if replaces(&name) {
                    attributes.push((name, value));
                } else {
                    state.attributes.push((name, value));
                }
            }
            state.attributes.extend(replacement.1);
            let old_value = std::mem::replace(&mut state.value, value);
            (args, attributes, old_value)
        })?;
        drop(previous);
        Ok(())
    }
    fn attribute_known(&self, name: &str) -> bool {
        match self.kind {
            ErrorKind::UnicodeDecodeError | ErrorKind::UnicodeEncodeError => {
                matches!(name, "encoding" | "object" | "start" | "end" | "reason")
            }
            ErrorKind::AttributeError => matches!(name, "name" | "obj"),
            ErrorKind::ImportError => matches!(name, "name" | "path" | "name_from" | "msg"),
            ErrorKind::NameError | ErrorKind::UnboundLocalError => name == "name",
            kind if kind.is_os_error() => {
                matches!(
                    name,
                    "errno" | "strerror" | "filename" | "filename2" | "characters_written"
                ) || cfg!(windows) && name == "winerror"
            }
            _ => false,
        }
    }
    fn attribute_payload(&self, name: &str) -> Option<ErrorPayload> {
        self.state()
            .attributes
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    }
    pub fn attribute_is<T: 'static>(&self, name: &str) -> bool {
        if !self.attribute_known(name) {
            return false;
        }
        match self.attribute_payload(name) {
            Some(value) => {
                (name != "characters_written" || integer(&value) != Some(-1)) && value.is::<T>()
            }
            None => name != "characters_written" && (&() as &dyn std::any::Any).is::<T>(),
        }
    }
    pub fn attribute_as<T: Clone + 'static>(&self, name: &str) -> PyResult<T> {
        self.ensure_current()?;
        if !self.attribute_known(name) {
            return Err(PyError::new(
                ErrorKind::AttributeError,
                format!("{} has no attribute {name:?}", self.type_name()),
            ));
        }
        if let Some(value) = self.attribute_payload(name) {
            if name == "characters_written" && integer(&value) == Some(-1) {
                return Err(PyError::new(
                    ErrorKind::AttributeError,
                    "characters_written",
                ));
            }
            return value.get::<T>();
        }
        if name == "characters_written" {
            return Err(PyError::new(
                ErrorKind::AttributeError,
                "characters_written",
            ));
        }
        (&() as &dyn std::any::Any)
            .downcast_ref::<T>()
            .cloned()
            .ok_or_else(|| PyError::new(ErrorKind::TypeError, "exception attribute is None"))
    }
    pub fn attribute_is_none(&self, name: &str) -> bool {
        self.attribute_known(name)
            && name != "characters_written"
            && self
                .attribute_payload(name)
                .is_none_or(|value| value.is_none())
    }
    fn set_attribute_payload(&self, name: &str, value: ErrorPayload) -> PyResult<()> {
        if !self.attribute_known(name) {
            return Err(PyError::new(
                ErrorKind::AttributeError,
                format!("{} has no attribute {name:?}", self.type_name()),
            ));
        }
        let value = if name == "characters_written" {
            ErrorPayload::send(integer(&value).ok_or_else(|| {
                PyError::new(
                    ErrorKind::TypeError,
                    "characters_written must be an integer",
                )
            })?)
        } else {
            value
        };
        let replacement = value.clone();
        let previous = self.mutate(&value, |state| {
            if let Some((_, slot)) = state.attributes.iter_mut().find(|(key, _)| key == name) {
                Some(std::mem::replace(slot, replacement))
            } else {
                state.attributes.push((name.into(), replacement));
                None
            }
        })?;
        drop(previous);
        Ok(())
    }
    pub fn set_send_attribute<
        T: Clone + PyDisplay + PyGraph + PyTransfer + Send + Sync + 'static,
    >(
        &self,
        name: &str,
        value: T,
    ) -> PyResult<()> {
        self.set_attribute_payload(name, ErrorPayload::send(value))
    }
    pub fn set_local_attribute<T: Clone + PyDisplay + PyGraph + 'static>(
        &self,
        name: &str,
        value: T,
    ) -> PyResult<()> {
        self.set_attribute_payload(name, ErrorPayload::local(value))
    }
    pub(super) fn metadata_message(&self) -> Option<PyResult<String>> {
        let attributes = self.state().attributes.clone();
        let get = |name: &str| {
            attributes
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value)
        };
        if self.kind == ErrorKind::ImportError {
            return get("msg")
                .filter(|value| value.is::<String>())
                .map(ErrorPayload::str_value);
        }
        if !self.kind.is_os_error() {
            return None;
        }
        let errno = get("errno");
        let strerror = get("strerror");
        let filename = get("filename");
        let filename2 = get("filename2");
        let winerror = if cfg!(windows) { get("winerror") } else { None };
        if filename.is_none() && strerror.is_none() {
            return None;
        }
        if filename.is_none() && errno.is_none() && winerror.is_none() {
            return None;
        }
        Some((|| {
            let str_or_none = |value: Option<&ErrorPayload>| {
                value.map_or_else(|| Ok("None".into()), ErrorPayload::str_value)
            };
            let (label, code) = if winerror.is_some() {
                ("WinError", winerror)
            } else {
                ("Errno", errno)
            };
            let mut text = format!(
                "[{label} {}] {}",
                str_or_none(code)?,
                str_or_none(strerror)?
            );
            if let Some(filename) = filename {
                text.push_str(&format!(": {}", filename.repr_value()?));
                if let Some(filename2) = filename2 {
                    text.push_str(&format!(" -> {}", filename2.repr_value()?));
                }
            }
            Ok(text)
        })())
    }
}
