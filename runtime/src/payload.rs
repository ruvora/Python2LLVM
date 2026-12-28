//! Typed exception values. Local values never leave their originating TLS table.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, ThreadId};

use crate::{ErrorKind, GraphId, PyDisplay, PyError, PyGraph, PyResult, PyTransfer};

pub(crate) trait Value {
    fn as_any(&self) -> &dyn Any;
    fn py_str(&self) -> PyResult<String>;
    fn py_repr(&self) -> PyResult<String>;
    fn is_none(&self) -> bool;
    fn ensure_transferable(&self) -> PyResult<()>;
    fn reaches(&self, target: GraphId) -> PyResult<bool>;
    fn graph_check(&self) -> PyResult<()>;
}

struct Stored<T> {
    value: T,
    validator: Option<fn(&T) -> PyResult<()>>,
}

impl<T: PyDisplay + PyGraph + 'static> Value for Stored<T> {
    fn as_any(&self) -> &dyn Any {
        &self.value
    }
    fn py_str(&self) -> PyResult<String> {
        self.value.py_str()
    }
    fn py_repr(&self) -> PyResult<String> {
        self.value.py_repr()
    }
    fn is_none(&self) -> bool {
        self.value.is_none()
    }
    fn ensure_transferable(&self) -> PyResult<()> {
        match self.validator {
            Some(validate) => validate(&self.value),
            None => Err(PyError::new(
                ErrorKind::TypeError,
                "a local exception value cannot cross a thread boundary",
            )),
        }
    }
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        self.value.reaches(target)
    }
    fn graph_check(&self) -> PyResult<()> {
        self.value.graph_check()
    }
}

type CleanupQueues = HashMap<ThreadId, Vec<u64>>;

fn cleanup_queues() -> &'static Mutex<CleanupQueues> {
    static QUEUES: OnceLock<Mutex<CleanupQueues>> = OnceLock::new();
    QUEUES.get_or_init(|| Mutex::new(HashMap::new()))
}

struct LocalValues {
    origin: ThreadId,
    values: RefCell<HashMap<u64, Rc<dyn Value>>>,
}

impl LocalValues {
    fn new() -> Self {
        let origin = thread::current().id();
        cleanup_queues()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(origin)
            .or_default();
        Self {
            origin,
            values: RefCell::new(HashMap::new()),
        }
    }

    fn drain(&self) {
        let pending = cleanup_queues()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_mut(&self.origin)
            .map(std::mem::take)
            .unwrap_or_default();
        let removed = {
            let mut values = self.values.borrow_mut();
            pending
                .into_iter()
                .filter_map(|id| values.remove(&id))
                .collect::<Vec<_>>()
        };
        // Dropping a value can reenter exception handling, so release the borrow first.
        drop(removed);
    }
}

impl Drop for LocalValues {
    fn drop(&mut self) {
        // A foreign final token drop races safely with this removal: it either
        // queues before removal, or observes that this origin has already exited.
        cleanup_queues()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.origin);
    }
}

thread_local! {
    static LOCAL_VALUES: LocalValues = LocalValues::new();
}

pub(crate) struct LocalToken {
    origin: ThreadId,
    id: u64,
}

impl Drop for LocalToken {
    fn drop(&mut self) {
        if thread::current().id() == self.origin {
            let removed = LOCAL_VALUES.try_with(|state| {
                state
                    .values
                    .try_borrow_mut()
                    .ok()
                    .map(|mut values| values.remove(&self.id))
            });
            if let Ok(Some(value)) = removed {
                drop(value);
                return;
            }
        }
        let mut queues = cleanup_queues()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(queue) = queues.get_mut(&self.origin) {
            queue.push(self.id);
        }
    }
}

#[derive(Clone)]
pub(crate) enum ErrorPayload {
    Send(Arc<dyn Value + Send + Sync>),
    Local(Arc<LocalToken>),
}

impl fmt::Debug for ErrorPayload {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Send(_) => formatter.write_str("SendPayload"),
            Self::Local(token) => formatter
                .debug_struct("LocalPayload")
                .field("origin", &token.origin)
                .field("id", &token.id)
                .finish(),
        }
    }
}

impl ErrorPayload {
    pub(crate) fn token_identity(&self) -> usize {
        match self {
            Self::Send(value) => Arc::as_ptr(value) as *const () as usize,
            Self::Local(value) => Arc::as_ptr(value) as usize,
        }
    }
    pub(crate) fn send<T: Clone + PyDisplay + PyTransfer + PyGraph + Send + Sync + 'static>(
        value: T,
    ) -> Self {
        Self::Send(Arc::new(Stored {
            value,
            validator: Some(T::ensure_transferable),
        }))
    }

    pub(crate) fn local<T: Clone + PyDisplay + PyGraph + 'static>(value: T) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        LOCAL_VALUES.with(|state| {
            state.drain();
            state.values.borrow_mut().insert(
                id,
                Rc::new(Stored {
                    value,
                    validator: None,
                }),
            );
        });
        Self::Local(Arc::new(LocalToken {
            origin: thread::current().id(),
            id,
        }))
    }

    fn with_value<R>(&self, function: impl FnOnce(&dyn Value) -> PyResult<R>) -> PyResult<R> {
        self.with_value_mode(function, true)
    }
    fn with_value_mode<R>(
        &self,
        function: impl FnOnce(&dyn Value) -> PyResult<R>,
        drain: bool,
    ) -> PyResult<R> {
        match self {
            Self::Send(value) => function(&**value),
            Self::Local(token) => {
                if thread::current().id() != token.origin {
                    return Err(PyError::new(
                        ErrorKind::TypeError,
                        "a local exception value cannot be accessed from another thread",
                    ));
                }
                let value = LOCAL_VALUES
                    .try_with(|state| {
                        if drain {
                            state.drain();
                        }
                        state.values.borrow().get(&token.id).cloned()
                    })
                    .ok()
                    .flatten()
                    .ok_or_else(|| PyError::runtime("exception value origin has exited"))?;
                function(&*value)
            }
        }
    }

    pub(crate) fn is<T: 'static>(&self) -> bool {
        self.with_value(|value| Ok(value.as_any().is::<T>()))
            .unwrap_or(false)
    }

    pub(crate) fn get<T: Clone + 'static>(&self) -> PyResult<T> {
        self.with_value(|value| {
            value.as_any().downcast_ref::<T>().cloned().ok_or_else(|| {
                PyError::new(
                    ErrorKind::TypeError,
                    "exception value does not have the requested native type",
                )
            })
        })
    }

    pub(crate) fn str_value(&self) -> PyResult<String> {
        self.with_value(|value| value.py_str())
    }
    pub(crate) fn repr_value(&self) -> PyResult<String> {
        self.with_value(|value| value.py_repr())
    }
    pub(crate) fn is_none(&self) -> bool {
        self.with_value(|value| Ok(value.is_none()))
            .unwrap_or(false)
    }
    pub(crate) fn ensure_transferable(&self) -> PyResult<()> {
        if matches!(self, Self::Local(_)) {
            return Err(PyError::new(
                ErrorKind::TypeError,
                "an exception with a local value cannot cross a thread boundary",
            ));
        }
        self.with_value(|value| value.ensure_transferable())
    }
    pub(crate) fn reaches(&self, target: GraphId) -> PyResult<bool> {
        self.with_value_mode(|value| value.reaches(target), false)
    }
    pub(crate) fn graph_check(&self) -> PyResult<()> {
        self.with_value_mode(|value| value.graph_check(), false)
    }
}

impl PyGraph for ErrorPayload {
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        ErrorPayload::reaches(self, target)
    }
    fn graph_check(&self) -> PyResult<()> {
        ErrorPayload::graph_check(self)
    }
}
impl PyTransfer for ErrorPayload {
    fn ensure_transferable(&self) -> PyResult<()> {
        ErrorPayload::ensure_transferable(self)
    }
}

/// A typed, shared field layout belonging to a custom exception instance.
pub struct ExceptionFields<T>(Arc<T>);
impl<T> Clone for ExceptionFields<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T> ExceptionFields<T> {
    pub fn new(fields: T) -> Self {
        Self(Arc::new(fields))
    }
    pub fn fields(&self) -> &T {
        &self.0
    }
}
impl<T> PyDisplay for ExceptionFields<T> {
    fn py_repr(&self) -> PyResult<String> {
        Ok("<exception fields>".to_owned())
    }
}
impl<T: PyGraph> PyGraph for ExceptionFields<T> {
    const MAY_REACH: bool = T::MAY_REACH;
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        crate::graph::visit(GraphId(Arc::as_ptr(&self.0) as usize), target, || {
            self.0.reaches(target)
        })
    }
    fn graph_check(&self) -> PyResult<()> {
        self.0.graph_check()
    }
}
impl<T: PyTransfer> PyTransfer for ExceptionFields<T> {
    fn ensure_transferable(&self) -> PyResult<()> {
        self.0.ensure_transferable()
    }
}
