use std::any::Any;
use std::fmt;
use std::sync::Arc;

use crate::{GraphId, PyDisplay, PyGraph, PyTransfer, payload::ErrorPayload};

#[path = "exception_metadata.rs"]
mod metadata;
pub use metadata::{
    allocate_subclass_exception, attribute_context_local, attribute_context_send,
    construct_exception, construct_subclass_exception,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    BaseException,
    Exception,
    ArithmeticError,
    LookupError,
    OverflowError,
    ZeroDivisionError,
    IndexError,
    KeyError,
    ValueError,
    UnicodeError,
    UnicodeDecodeError,
    UnicodeEncodeError,
    TypeError,
    RuntimeError,
    IOError,
    BlockingIOError,
    ChildProcessError,
    ConnectionError,
    BrokenPipeError,
    ConnectionAbortedError,
    ConnectionRefusedError,
    ConnectionResetError,
    FileExistsError,
    FileNotFoundError,
    InterruptedError,
    IsADirectoryError,
    NotADirectoryError,
    PermissionError,
    ProcessLookupError,
    TimeoutError,
    AssertionError,
    StopIteration,
    StopAsyncIteration,
    AttributeError,
    CancelledError,
    GeneratorExit,
    NameError,
    UnboundLocalError,
    EOFError,
    ImportError,
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if *self == Self::IOError {
            write!(formatter, "OSError")
        } else {
            write!(formatter, "{self:?}")
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub filename: String,
    pub line: usize,
    pub function: String,
}

/// A shared exception identity with a compact return-value carrier.
///
/// Arguments, user fields, traceback and chaining live behind `core`. The
/// immutable custom class descriptor is also shared so adding class metadata
/// does not inflate every successful `PyResult<T>` stack slot. Rebinding a
/// descriptor epoch is copy-on-write and does not alter aliases' descriptors.
#[derive(Clone)]
pub struct PyError {
    core: Arc<ErrorCore>,
    // Immutable class descriptors are shared; clones retain the same error
    // core while per-value epoch replacement uses copy-on-write below.
    pub(crate) custom_class: Option<Arc<CustomExceptionClass>>,
    pub kind: ErrorKind,
}

struct ErrorCore {
    state: std::sync::Mutex<ErrorState>,
    origin: std::thread::ThreadId,
    local: std::sync::Mutex<Option<ErrorPayload>>,
    threads: std::sync::Mutex<ThreadCallbacks>,
    required: std::sync::atomic::AtomicU8,
}
struct ErrorState {
    arguments: Vec<ErrorPayload>,
    argument_identity: Arc<()>,
    value: Option<ErrorPayload>,
    data: Option<ErrorPayload>,
    attributes: Vec<(String, ErrorPayload)>,
    traceback: Arc<Vec<Frame>>,
    cause: Option<PyError>,
    context: Option<PyError>,
    suppress_context: bool,
    shared: bool,
    os_init_deferred: bool,
}

#[derive(Clone, Default)]
struct LocalCallbacks {
    str_: Option<crate::Callable<(PyError,), String>>,
    repr: Option<crate::Callable<(PyError,), String>>,
    str_factory: Option<crate::Callable<(), crate::ThreadCallable<(PyError,), String>>>,
    repr_factory: Option<crate::Callable<(), crate::ThreadCallable<(PyError,), String>>>,
}
impl PyDisplay for LocalCallbacks {
    fn py_repr(&self) -> PyResult<String> {
        Ok("<exception protocols>".into())
    }
}
// Compiler-created protocol wrappers capture weak context views only.
impl PyGraph for LocalCallbacks {
    const MAY_REACH: bool = false;
    fn reaches(&self, _: GraphId) -> PyResult<bool> {
        Ok(false)
    }
}
#[derive(Clone, Default)]
struct ThreadCallbacks {
    str_: Option<crate::ThreadCallable<(PyError,), String>>,
    repr: Option<crate::ThreadCallable<(PyError,), String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CustomExceptionClass {
    pub name: String,
    pub display_name: String,
    pub mro: Vec<String>,
    pub epoch: Option<crate::ModuleEpoch>,
}

impl fmt::Debug for PyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PyError")
            .field("kind", &self.kind)
            .field("identity", &self.identity())
            .finish_non_exhaustive()
    }
}
impl PartialEq for PyError {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.core, &other.core)
    }
}
impl Eq for PyError {}
pub type PyResult<T> = Result<T, PyError>;

pub fn exception_keyword_error() -> PyResult<()> {
    Err(PyError::new(
        ErrorKind::TypeError,
        "exception constructors do not accept keyword arguments",
    ))
}

#[derive(Clone, Debug)]
pub struct ExceptionArgument(ErrorPayload);
impl ExceptionArgument {
    pub fn send<T: Clone + PyDisplay + PyTransfer + PyGraph + Send + Sync + 'static>(
        value: T,
    ) -> Self {
        Self(ErrorPayload::send(value))
    }
    pub fn local<T: Clone + PyDisplay + PyGraph + 'static>(value: T) -> Self {
        Self(ErrorPayload::local(value))
    }
}
impl PyGraph for ExceptionArgument {
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        self.0.reaches(target)
    }
    fn graph_check(&self) -> PyResult<()> {
        self.0.graph_check()
    }
}
impl PyTransfer for ExceptionArgument {
    fn ensure_transferable(&self) -> PyResult<()> {
        self.0.ensure_transferable()
    }
}

impl PyError {
    fn state(&self) -> std::sync::MutexGuard<'_, ErrorState> {
        self.core
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub(crate) fn identity(&self) -> usize {
        Arc::as_ptr(&self.core) as usize
    }
    pub fn matches(&self, selector: &str) -> bool {
        if self
            .custom_class
            .as_ref()
            .is_some_and(|class| class.mro.iter().any(|name| name == selector))
        {
            return true;
        }
        match selector {
            "BaseException" => true,
            "Exception" => !matches!(
                self.kind,
                ErrorKind::BaseException | ErrorKind::CancelledError | ErrorKind::GeneratorExit
            ),
            "ArithmeticError" => matches!(
                self.kind,
                ErrorKind::ArithmeticError
                    | ErrorKind::OverflowError
                    | ErrorKind::ZeroDivisionError
            ),
            "LookupError" => matches!(
                self.kind,
                ErrorKind::LookupError | ErrorKind::IndexError | ErrorKind::KeyError
            ),
            "ValueError" => matches!(
                self.kind,
                ErrorKind::ValueError
                    | ErrorKind::UnicodeError
                    | ErrorKind::UnicodeDecodeError
                    | ErrorKind::UnicodeEncodeError
            ),
            "UnicodeError" => matches!(
                self.kind,
                ErrorKind::UnicodeError
                    | ErrorKind::UnicodeDecodeError
                    | ErrorKind::UnicodeEncodeError
            ),
            "OSError" | "IOError" | "EnvironmentError" | "WindowsError" => self.kind.is_os_error(),
            "ConnectionError" => matches!(
                self.kind,
                ErrorKind::ConnectionError
                    | ErrorKind::BrokenPipeError
                    | ErrorKind::ConnectionAbortedError
                    | ErrorKind::ConnectionRefusedError
                    | ErrorKind::ConnectionResetError
            ),
            "NameError" => matches!(
                self.kind,
                ErrorKind::NameError | ErrorKind::UnboundLocalError
            ),
            name => self.kind.to_string() == name,
        }
    }
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        let message = message.into();
        let arguments = if message.is_empty() {
            Vec::new()
        } else {
            vec![ExceptionArgument::send(message)]
        };
        let error = Self::with_arguments(kind, arguments);
        if kind == ErrorKind::ImportError {
            let mut state = error.state();
            if let Some(message) = state.arguments.first().cloned() {
                state.attributes.push(("msg".into(), message));
            }
        }
        error
    }
    /// Construct an automatically raised name error. UnboundLocalError keeps
    /// its distinct Python contract: its automatic name attribute is None.
    pub fn new_named(kind: ErrorKind, message: impl Into<String>, name: &str) -> Self {
        let error = Self::new(kind, message);
        if matches!(
            kind,
            ErrorKind::NameError | ErrorKind::AttributeError | ErrorKind::ImportError
        ) {
            error
                .state()
                .attributes
                .push(("name".into(), ErrorPayload::send(name.to_owned())));
        }
        error
    }
    pub fn new_import(
        message: impl Into<String>,
        module: &str,
        name_from: &str,
        path: Option<&str>,
    ) -> Self {
        let error = Self::new_named(ErrorKind::ImportError, message, module);
        {
            let mut state = error.state();
            state
                .attributes
                .push(("name_from".into(), ErrorPayload::send(name_from.to_owned())));
            if let Some(path) = path {
                state
                    .attributes
                    .push(("path".into(), ErrorPayload::send(path.to_owned())));
            }
        }
        error
    }
    pub fn with_arguments(kind: ErrorKind, arguments: Vec<ExceptionArgument>) -> Self {
        let arguments = arguments
            .into_iter()
            .map(|argument| argument.0)
            .collect::<Vec<_>>();
        let value = if kind == ErrorKind::StopIteration {
            arguments.first().cloned()
        } else {
            None
        };
        Self {
            core: Arc::new(ErrorCore {
                state: std::sync::Mutex::new(ErrorState {
                    arguments,
                    argument_identity: Arc::new(()),
                    value,
                    data: None,
                    attributes: Vec::new(),
                    traceback: Arc::new(Vec::new()),
                    cause: None,
                    context: None,
                    suppress_context: false,
                    shared: false,
                    os_init_deferred: false,
                }),
                origin: std::thread::current().id(),
                local: std::sync::Mutex::new(None),
                threads: std::sync::Mutex::new(ThreadCallbacks::default()),
                required: std::sync::atomic::AtomicU8::new(0),
            }),
            custom_class: None,
            kind,
        }
    }
    pub fn with_send_value<T: Clone + PyDisplay + PyTransfer + PyGraph + Send + Sync + 'static>(
        kind: ErrorKind,
        value: T,
    ) -> Self {
        Self::with_arguments(kind, vec![ExceptionArgument::send(value)])
    }
    pub fn with_local_value<T: Clone + PyDisplay + PyGraph + 'static>(
        kind: ErrorKind,
        value: T,
    ) -> Self {
        Self::with_arguments(kind, vec![ExceptionArgument::local(value)])
    }
    pub fn with_custom_class(mut self, name: &str, display_name: &str, mro: &[&str]) -> Self {
        self.custom_class = Some(Arc::new(CustomExceptionClass {
            name: name.into(),
            display_name: display_name.into(),
            mro: mro.iter().map(|name| (*name).to_owned()).collect(),
            epoch: crate::current_module_epoch(),
        }));
        self
    }
    pub fn with_custom_epoch(mut self, epoch: Option<crate::ModuleEpoch>) -> Self {
        if let Some(class) = &mut self.custom_class {
            Arc::make_mut(class).epoch = epoch;
        }
        self
    }
    pub fn ensure_current(&self) -> PyResult<()> {
        if let Some(epoch) = self
            .custom_class
            .as_ref()
            .and_then(|class| class.epoch.as_ref())
        {
            epoch.ensure_current()?;
        }
        Ok(())
    }
    pub fn is_class(&self, name: &str) -> bool {
        self.custom_class
            .as_ref()
            .map_or_else(|| self.kind.to_string() == name, |class| class.name == name)
    }
    pub fn type_name(&self) -> String {
        self.custom_class
            .as_ref()
            .map(|class| class.display_name.clone())
            .unwrap_or_else(|| self.kind.to_string())
    }

    // Transfer validation can invoke adapter factories; run it before the graph
    // mutex. Recheck the permanent shared marker after acquiring that mutex.
    fn mutate<T: PyGraph + PyTransfer, R>(
        &self,
        incoming: &T,
        change: impl FnOnce(&mut ErrorState) -> R,
    ) -> PyResult<R> {
        self.ensure_current()?;
        incoming.graph_check()?;
        let graph = crate::graph::checked_mutation(
            || {
                let shared = self.state().shared;
                if shared {
                    incoming.ensure_transferable()?;
                }
                Ok(shared)
            },
            || Ok(self.state().shared),
        )?;
        crate::graph::reject_cycle(incoming.reaches(GraphId(self.identity()))?)?;
        let previous = {
            let mut state = self.state();
            change(&mut state)
        };
        drop(graph);
        Ok(previous)
    }
    pub fn set_arguments(&self, arguments: Vec<ExceptionArgument>) -> PyResult<()> {
        self.replace_arguments(arguments, Arc::new(()))
    }
    /// BaseException.__init__ replaces args; StopIteration.__init__ also resets
    /// its independently stored value to the new first argument (or None).
    pub fn initialize_arguments(&self, arguments: Vec<ExceptionArgument>) -> PyResult<()> {
        let incoming = arguments
            .into_iter()
            .map(|argument| argument.0)
            .collect::<Vec<_>>();
        let replacement = incoming.clone();
        let value = if self.kind == ErrorKind::StopIteration {
            incoming.first().cloned()
        } else {
            None
        };
        let previous = self.mutate(&incoming, |state| {
            state.argument_identity = Arc::new(());
            let old_args = std::mem::replace(&mut state.arguments, replacement);
            let old_value = if self.kind == ErrorKind::StopIteration {
                std::mem::replace(&mut state.value, value)
            } else {
                None
            };
            (old_args, old_value)
        })?;
        drop(previous);
        Ok(())
    }
    pub fn set_arguments_tuple<T>(
        &self,
        tuple: &crate::PyTuple<T>,
        arguments: Vec<ExceptionArgument>,
    ) -> PyResult<()> {
        self.replace_arguments(arguments, tuple.identity_token())
    }
    fn replace_arguments(
        &self,
        arguments: Vec<ExceptionArgument>,
        identity: Arc<()>,
    ) -> PyResult<()> {
        let incoming = arguments
            .into_iter()
            .map(|argument| argument.0)
            .collect::<Vec<_>>();
        let replacement = incoming.clone();
        let previous = self.mutate(&incoming, |state| {
            state.argument_identity = identity;
            std::mem::replace(&mut state.arguments, replacement)
        })?;
        drop(previous);
        Ok(())
    }
    pub fn argument_count(&self) -> i64 {
        self.state().arguments.len() as i64
    }
    pub fn argument_is<T: 'static>(&self, index: i64) -> bool {
        let value = usize::try_from(index)
            .ok()
            .and_then(|index| self.state().arguments.get(index).cloned());
        value.is_some_and(|value| value.is::<T>())
    }
    pub fn argument_as<T: Clone + 'static>(&self, index: i64) -> PyResult<T> {
        let value = usize::try_from(index)
            .ok()
            .and_then(|index| self.state().arguments.get(index).cloned());
        value
            .ok_or_else(|| {
                Self::new(
                    ErrorKind::IndexError,
                    "exception argument index out of range",
                )
            })?
            .get::<T>()
    }
    pub fn arguments_tuple<T>(&self, values: Vec<T>) -> crate::PyTuple<T> {
        crate::PyTuple::from_vec_identity(values, self.state().argument_identity.clone())
    }
    pub fn arguments_repr(&self) -> PyResult<String> {
        let arguments = self.state().arguments.clone();
        arguments
            .iter()
            .map(ErrorPayload::repr_value)
            .collect::<PyResult<Vec<_>>>()
            .map(|values| values.join(", "))
    }
    pub fn payload_str(&self) -> Option<PyResult<String>> {
        if matches!(
            self.kind,
            ErrorKind::UnicodeDecodeError | ErrorKind::UnicodeEncodeError
        ) {
            return Some(self.unicode_error_str());
        }
        let arguments = self.state().arguments.clone();
        match arguments.as_slice() {
            [] => None,
            [argument] => Some(if self.kind == ErrorKind::KeyError {
                argument.repr_value()
            } else {
                argument.str_value()
            }),
            _ => Some(
                arguments
                    .iter()
                    .map(ErrorPayload::repr_value)
                    .collect::<PyResult<Vec<_>>>()
                    .map(|values| format!("({})", values.join(", "))),
            ),
        }
    }
    pub fn payload_repr(&self) -> Option<PyResult<String>> {
        if self.argument_count() == 0 {
            None
        } else {
            Some(self.arguments_repr())
        }
    }
    pub fn payload_is<T: 'static>(&self) -> bool {
        let payload = self.state().value.clone();
        payload.map_or_else(
            || self.kind == ErrorKind::StopIteration && (&() as &dyn Any).is::<T>(),
            |value| value.is::<T>(),
        )
    }
    pub fn payload_as<T: Clone + 'static>(&self) -> PyResult<T> {
        let payload = self.state().value.clone();
        if let Some(value) = payload {
            return value.get::<T>();
        }
        if self.kind == ErrorKind::StopIteration {
            return (&() as &dyn Any)
                .downcast_ref::<T>()
                .cloned()
                .ok_or_else(|| Self::new(ErrorKind::TypeError, "exception value is None"));
        }
        Err(Self::new(
            ErrorKind::AttributeError,
            "this exception has no value attribute",
        ))
    }
    pub fn payload_is_none(&self) -> bool {
        let payload = self.state().value.clone();
        payload.map_or(self.kind == ErrorKind::StopIteration, |value| {
            value.is_none()
        })
    }
    fn set_value(&self, value: ErrorPayload) -> PyResult<()> {
        if self.kind != ErrorKind::StopIteration {
            return Err(Self::new(
                ErrorKind::AttributeError,
                "this exception has no value attribute",
            ));
        }
        let replacement = value.clone();
        let previous = self.mutate(&value, |state| state.value.replace(replacement))?;
        drop(previous);
        Ok(())
    }
    pub fn set_send_value<T: Clone + PyDisplay + PyGraph + PyTransfer + Send + Sync + 'static>(
        &self,
        value: T,
    ) -> PyResult<()> {
        self.set_value(ErrorPayload::send(value))
    }
    pub fn set_local_value<T: Clone + PyDisplay + PyGraph + 'static>(
        &self,
        value: T,
    ) -> PyResult<()> {
        self.set_value(ErrorPayload::local(value))
    }
    fn set_data(&self, data: ErrorPayload) -> PyResult<()> {
        let replacement = data.clone();
        let previous = self.mutate(&data, |state| state.data.replace(replacement))?;
        drop(previous);
        Ok(())
    }
    pub fn set_send_data<T: Clone + PyDisplay + PyGraph + PyTransfer + Send + Sync + 'static>(
        &self,
        data: T,
    ) -> PyResult<()> {
        self.set_data(ErrorPayload::send(data))
    }
    pub fn set_local_data<T: Clone + PyDisplay + PyGraph + 'static>(
        &self,
        data: T,
    ) -> PyResult<()> {
        self.set_data(ErrorPayload::local(data))
    }
    pub fn data_as<T: Clone + 'static>(&self) -> PyResult<T> {
        self.ensure_current()?;
        let data = self.state().data.clone();
        data.ok_or_else(|| {
            Self::new(
                ErrorKind::RuntimeError,
                "custom exception fields are not initialized",
            )
        })?
        .get::<T>()
    }
    pub fn message_is(&self, message: &str) -> bool {
        self.argument_count() == 1
            && self
                .argument_as::<String>(0)
                .is_ok_and(|value| value == message)
    }
    pub fn traceback(&self) -> Vec<Frame> {
        (*self.state().traceback).clone()
    }
    pub(crate) fn traceback_arc(&self) -> Arc<Vec<Frame>> {
        self.state().traceback.clone()
    }
    pub fn set_traceback(&self, traceback: Option<crate::Traceback>) -> PyResult<()> {
        let frames = traceback
            .map(|traceback| traceback.shared_frames())
            .unwrap_or_else(|| Arc::new(Vec::new()));
        let previous = std::mem::replace(&mut self.state().traceback, frames);
        drop(previous);
        Ok(())
    }
    pub fn cause(&self) -> Option<PyError> {
        self.state().cause.clone()
    }
    pub fn context(&self) -> Option<PyError> {
        self.state().context.clone()
    }
    pub fn suppress_context(&self) -> bool {
        self.state().suppress_context
    }
    pub fn set_cause(&self, cause: Option<PyError>) -> PyResult<()> {
        let replacement = cause.clone();
        let previous = self.mutate(&cause, |state| {
            state.suppress_context = true;
            std::mem::replace(&mut state.cause, replacement)
        })?;
        drop(previous);
        Ok(())
    }
    pub fn set_context(&self, context: Option<PyError>) -> PyResult<()> {
        let replacement = context.clone();
        let previous = self.mutate(&context, |state| {
            std::mem::replace(&mut state.context, replacement)
        })?;
        drop(previous);
        Ok(())
    }
    pub fn set_suppress_context(&self, suppress: bool) -> PyResult<()> {
        self.state().suppress_context = suppress;
        Ok(())
    }
    pub fn at(self, filename: &str, line: usize, function: &str) -> Self {
        Arc::make_mut(&mut self.state().traceback).push(Frame {
            filename: filename.into(),
            line,
            function: function.into(),
        });
        self
    }
    pub fn with_cause(self, cause: Option<PyError>) -> Self {
        match self.set_cause(cause) {
            Ok(()) => self,
            Err(error) => error,
        }
    }
    pub fn during(self, context: PyError) -> Self {
        if self == context {
            return self;
        }
        match self.link_active_context(&context) {
            Ok(()) => self,
            Err(error) => error,
        }
    }
    fn link_active_context(&self, context: &PyError) -> PyResult<()> {
        self.ensure_current()?;
        context.graph_check()?;
        let graph = crate::graph::checked_mutation(
            || {
                let shared = self.state().shared;
                if shared {
                    context.ensure_transferable()?;
                }
                Ok(shared)
            },
            || Ok(self.state().shared),
        )?;
        // Python replaces an older implicit context on every raise. If the
        // active exception's context chain already contains this same error,
        // remove that one link before installing the new context.
        let mut cursor = Some(context.clone());
        let mut previous: Option<PyError> = None;
        let mut cut_owner: Option<PyError> = None;
        let mut cut_value: Option<PyError> = None;
        let mut visited = std::collections::HashSet::new();
        while let Some(current) = cursor.take() {
            if current == *self {
                cut_owner = previous.take();
                if let Some(owner) = &cut_owner {
                    cut_value = owner.state().context.take();
                }
                break;
            }
            if !visited.insert(current.identity()) {
                break;
            }
            cursor = current.context();
            previous = Some(current);
        }
        let check = context
            .reaches(GraphId(self.identity()))
            .and_then(crate::graph::reject_cycle);
        if let Err(error) = check {
            // A cause, argument or user field may still point back to self.
            // Preserve the graph when that distinct strong-cycle policy fails.
            if let Some(owner) = &cut_owner {
                owner.state().context = cut_value.take();
            }
            drop(graph);
            drop(cut_value);
            drop(cut_owner);
            drop(previous);
            drop(cursor);
            return Err(error);
        }
        let old = self.state().context.replace(context.clone());
        drop(graph);
        drop(old);
        drop(cut_value);
        drop(cut_owner);
        drop(previous);
        drop(cursor);
        Ok(())
    }
    pub fn overflow() -> Self {
        Self::new(ErrorKind::OverflowError, "signed 64-bit integer overflow")
    }
    pub fn runtime(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::RuntimeError, message)
    }

    /// Preserve the five Python codec arguments and the corresponding fields.
    pub fn unicode_decode_error(
        encoding: &str,
        object: crate::Bytes,
        start: i64,
        end: i64,
        reason: &str,
    ) -> Self {
        let error = Self::with_arguments(
            ErrorKind::UnicodeDecodeError,
            vec![
                ExceptionArgument::send(encoding.to_owned()),
                ExceptionArgument::send(object),
                ExceptionArgument::send(start),
                ExceptionArgument::send(end),
                ExceptionArgument::send(reason.to_owned()),
            ],
        );
        let mut state = error.state();
        state.attributes = ["encoding", "object", "start", "end", "reason"]
            .into_iter()
            .zip(state.arguments.iter().cloned())
            .map(|(name, value)| (name.to_owned(), value))
            .collect();
        drop(state);
        error
    }

    fn unicode_error_str(&self) -> PyResult<String> {
        let encoding = self.attribute_as::<String>("encoding")?;
        let reason = self.attribute_as::<String>("reason")?;
        let start = self.attribute_as::<i64>("start")?;
        let end = self.attribute_as::<i64>("end")?;
        if self.kind == ErrorKind::UnicodeDecodeError {
            let object = self.attribute_as::<crate::Bytes>("object")?;
            if end.checked_sub(start) == Some(1)
                && let Ok(index) = usize::try_from(start)
                && let Some(byte) = object.as_slice().get(index)
            {
                return Ok(format!(
                    "'{encoding}' codec can't decode byte 0x{byte:02x} in position {start}: {reason}"
                ));
            }
            return Ok(format!(
                "'{encoding}' codec can't decode bytes in position {start}-{}: {reason}",
                end.saturating_sub(1)
            ));
        }
        if end.checked_sub(start) == Some(1)
            && let Ok(index) = usize::try_from(start)
        {
            let object = self.attribute_as::<String>("object")?;
            if let Some(character) = object.chars().nth(index) {
                let value = character as u32;
                let escaped = if value <= 0xff {
                    format!("\\x{value:02x}")
                } else if value <= 0xffff {
                    format!("\\u{value:04x}")
                } else {
                    format!("\\U{value:08x}")
                };
                return Ok(format!(
                    "'{encoding}' codec can't encode character '{escaped}' in position {start}: {reason}"
                ));
            }
        }
        Ok(format!(
            "'{encoding}' codec can't encode characters in position {start}-{}: {reason}",
            i128::from(end) - 1
        ))
    }

    fn local_callbacks(&self) -> PyResult<LocalCallbacks> {
        let value = self
            .core
            .local
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        value.map_or_else(
            || Ok(LocalCallbacks::default()),
            |value| value.get::<LocalCallbacks>(),
        )
    }
    fn update_local(&self, required: u8, change: impl Fn(&mut LocalCallbacks)) -> PyResult<()> {
        loop {
            let previous = self
                .core
                .local
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            let mut callbacks = previous.as_ref().map_or_else(
                || Ok(LocalCallbacks::default()),
                |value| value.get::<LocalCallbacks>(),
            )?;
            change(&mut callbacks);
            let replacement = ErrorPayload::local(callbacks);
            let graph = crate::graph::mutation_guard()?;
            if required != 0 && self.state().shared {
                drop(graph);
                drop(replacement);
                return Err(Self::new(
                    ErrorKind::TypeError,
                    "exception protocols cannot be replaced after thread sharing",
                ));
            }
            let mut slot = self
                .core
                .local
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // Protocol installation is compiler initialization on the origin
            // thread; no source operation mutates the protocol table later.
            if slot.as_ref().map(|value| value.token_identity())
                == previous.as_ref().map(|value| value.token_identity())
            {
                let old = slot.replace(replacement);
                self.core
                    .required
                    .fetch_or(required, std::sync::atomic::Ordering::Release);
                drop(slot);
                drop(graph);
                drop(old);
                return Ok(());
            }
            drop(slot);
            drop(graph);
            drop(replacement);
        }
    }
    pub fn set_str(&self, callback: crate::Callable<(Self,), String>) -> PyResult<()> {
        self.update_local(1, |c| c.str_ = Some(callback.clone()))
    }
    pub fn set_repr(&self, callback: crate::Callable<(Self,), String>) -> PyResult<()> {
        self.update_local(2, |c| c.repr = Some(callback.clone()))
    }
    pub fn set_thread_str_factory(
        &self,
        factory: crate::Callable<(), crate::ThreadCallable<(Self,), String>>,
    ) -> PyResult<()> {
        self.update_local(0, |c| c.str_factory = Some(factory.clone()))
    }
    pub fn set_thread_repr_factory(
        &self,
        factory: crate::Callable<(), crate::ThreadCallable<(Self,), String>>,
    ) -> PyResult<()> {
        self.update_local(0, |c| c.repr_factory = Some(factory.clone()))
    }
    fn protocol(&self, repr: bool) -> Option<PyResult<String>> {
        if let Err(error) = self.ensure_current() {
            return Some(Err(error));
        }
        let bit = if repr { 2 } else { 1 };
        if self
            .core
            .required
            .load(std::sync::atomic::Ordering::Acquire)
            & bit
            == 0
        {
            return None;
        }
        if std::thread::current().id() == self.core.origin {
            return Some(self.local_callbacks().and_then(|callbacks| {
                let callback = if repr { callbacks.repr } else { callbacks.str_ };
                callback
                    .ok_or_else(|| Self::runtime("exception protocol is not initialized"))?
                    .call((self.clone(),))
            }));
        }
        let callbacks = self
            .core
            .threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let callback = if repr { callbacks.repr } else { callbacks.str_ };
        Some(
            callback
                .ok_or_else(|| {
                    Self::new(
                        ErrorKind::TypeError,
                        "exception protocol cannot run on this thread",
                    )
                })
                .and_then(|callback| callback.invoke_local((self.clone(),))),
        )
    }
    pub fn message(&self) -> PyResult<String> {
        if let Some(result) = self.protocol(false) {
            return result;
        }
        if let Some(result) = self.metadata_message() {
            return result;
        }
        self.payload_str().unwrap_or_else(|| Ok(String::new()))
    }
    pub fn exception_repr(&self) -> PyResult<String> {
        if let Some(result) = self.protocol(true) {
            return result;
        }
        Ok(format!("{}({})", self.type_name(), self.arguments_repr()?))
    }
    fn ensure_protocols(&self) -> PyResult<()> {
        let required = self
            .core
            .required
            .load(std::sync::atomic::Ordering::Acquire);
        let mut adapters = self
            .core
            .threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if (required & 1 == 0 || adapters.str_.is_some())
            && (required & 2 == 0 || adapters.repr.is_some())
        {
            return Ok(());
        }
        let local = self.local_callbacks()?;
        let unavailable = || {
            Self::new(
                ErrorKind::TypeError,
                "exception has a protocol that cannot cross a thread boundary",
            )
        };
        if required & 1 != 0 && adapters.str_.is_none() {
            adapters.str_ = Some(local.str_factory.ok_or_else(unavailable)?.call(())?);
        }
        if required & 2 != 0 && adapters.repr.is_none() {
            adapters.repr = Some(local.repr_factory.ok_or_else(unavailable)?.call(())?);
        }
        let old = {
            let mut slot = self
                .core
                .threads
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::replace(&mut *slot, adapters)
        };
        drop(old);
        Ok(())
    }
    pub fn ensure_transferable(&self) -> PyResult<()> {
        self.ensure_current()?;
        crate::transfer::visit(self.identity(), || {
            let (arguments, value, data, attributes, cause, context) = {
                let _graph = crate::graph::mutation_guard()?;
                let mut state = self.state();
                state.shared = true;
                (
                    state.arguments.clone(),
                    state.value.clone(),
                    state.data.clone(),
                    state.attributes.clone(),
                    state.cause.clone(),
                    state.context.clone(),
                )
            };
            arguments.ensure_transferable()?;
            value.ensure_transferable()?;
            data.ensure_transferable()?;
            attributes.ensure_transferable()?;
            cause.ensure_transferable()?;
            context.ensure_transferable()?;
            self.ensure_protocols()
        })
    }
}

pub fn read_local<T: Clone>(value: &Option<T>, name: &str) -> PyResult<T> {
    value.clone().ok_or_else(|| {
        PyError::new(
            ErrorKind::UnboundLocalError,
            format!("local variable {name:?} is not initialized"),
        )
    })
}
impl fmt::Display for PyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(cause) = self.cause() {
            writeln!(
                formatter,
                "{cause}\n\nThe above exception was the direct cause of the following exception:\n"
            )?;
        } else if !self.suppress_context() {
            if let Some(context) = self.context() {
                writeln!(
                    formatter,
                    "{context}\n\nDuring handling of the above exception, another exception occurred:\n"
                )?;
            }
        }
        let traceback = self.traceback();
        if !traceback.is_empty() {
            writeln!(formatter, "Traceback (most recent call last):")?;
            for frame in traceback.iter().rev() {
                writeln!(
                    formatter,
                    "  File {:?}, line {}, in {}",
                    frame.filename, frame.line, frame.function
                )?;
            }
        }
        let message = self
            .message()
            .unwrap_or_else(|error| format!("<exception value display failed: {}>", error.kind));
        if message.is_empty() {
            write!(formatter, "{}", self.type_name())
        } else {
            write!(formatter, "{}: {}", self.type_name(), message)
        }
    }
}
impl std::error::Error for PyError {}
impl PyGraph for PyError {
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        crate::graph::visit(GraphId(self.identity()), target, || {
            let state = self.state();
            if state.arguments.reaches(target)?
                || state.value.reaches(target)?
                || state.data.reaches(target)?
                || state.attributes.reaches(target)?
                || state.cause.reaches(target)?
                || state.context.reaches(target)?
            {
                return Ok(true);
            }
            Ok(false)
        })
    }
    fn graph_check(&self) -> PyResult<()> {
        let (arguments, value, data, attributes, cause, context) = {
            let state = self.state();
            (
                state.arguments.clone(),
                state.value.clone(),
                state.data.clone(),
                state.attributes.clone(),
                state.cause.clone(),
                state.context.clone(),
            )
        };
        arguments.graph_check()?;
        value.graph_check()?;
        data.graph_check()?;
        attributes.graph_check()?;
        cause.graph_check()?;
        context.graph_check()
    }
}
impl From<std::io::Error> for PyError {
    fn from(error: std::io::Error) -> Self {
        metadata::from_io_error(error)
    }
}
