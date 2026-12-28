use std::any::Any;
use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher;
use std::rc::Rc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, ThreadId};

use crate::{
    Callable, ErrorKind, Frame, Global, GraphId, PyDisplay, PyEq, PyError, PyGraph, PyIdentity,
    PyKey, PyResult, PyTransfer, PyTruth, ThreadCallable,
};

type ProtocolFactory<A, R> = Callable<(), ThreadCallable<A, R>>;

pub fn method_receiver_identity<T: PyIdentity>(value: &T) -> PyResult<usize> {
    value.object_identity().ok_or_else(|| {
        PyError::new(
            ErrorKind::TypeError,
            "bound method receiver has no object identity",
        )
    })
}

struct LocalCallbacks<T> {
    repr: Option<Callable<(Object<T>,), String>>,
    str_: Option<Callable<(Object<T>,), String>>,
    truth: Option<Callable<(Object<T>,), bool>>,
    eq: Option<Callable<(Object<T>, Object<T>), bool>>,
    erased_eq: Option<Callable<(Object<T>, ObjectValue), bool>>,
    repr_factory: Option<ProtocolFactory<(Object<T>,), String>>,
    str_factory: Option<ProtocolFactory<(Object<T>,), String>>,
    truth_factory: Option<ProtocolFactory<(Object<T>,), bool>>,
    eq_factory: Option<ProtocolFactory<(Object<T>, Object<T>), bool>>,
    erased_eq_factory: Option<ProtocolFactory<(Object<T>, ObjectValue), bool>>,
}

impl<T> Clone for LocalCallbacks<T> {
    fn clone(&self) -> Self {
        Self {
            repr: self.repr.clone(),
            str_: self.str_.clone(),
            truth: self.truth.clone(),
            eq: self.eq.clone(),
            erased_eq: self.erased_eq.clone(),
            repr_factory: self.repr_factory.clone(),
            str_factory: self.str_factory.clone(),
            truth_factory: self.truth_factory.clone(),
            eq_factory: self.eq_factory.clone(),
            erased_eq_factory: self.erased_eq_factory.clone(),
        }
    }
}
impl<T> PyDisplay for LocalCallbacks<T> {
    fn py_repr(&self) -> PyResult<String> {
        Ok("<local object callbacks>".to_owned())
    }
}
impl<T> PyGraph for LocalCallbacks<T> {
    fn reaches(&self, _: GraphId) -> PyResult<bool> {
        Ok(false)
    }
}
impl<T> Default for LocalCallbacks<T> {
    fn default() -> Self {
        Self {
            repr: None,
            str_: None,
            truth: None,
            eq: None,
            erased_eq: None,
            repr_factory: None,
            str_factory: None,
            truth_factory: None,
            eq_factory: None,
            erased_eq_factory: None,
        }
    }
}

struct ThreadCallbacks<T> {
    repr: Option<ThreadCallable<(Object<T>,), String>>,
    str_: Option<ThreadCallable<(Object<T>,), String>>,
    truth: Option<ThreadCallable<(Object<T>,), bool>>,
    eq: Option<ThreadCallable<(Object<T>, Object<T>), bool>>,
    erased_eq: Option<ThreadCallable<(Object<T>, ObjectValue), bool>>,
    data: Option<fn(&T) -> PyResult<()>>,
    graph: Option<fn(&T, GraphId) -> PyResult<bool>>,
}
impl<T> Clone for ThreadCallbacks<T> {
    fn clone(&self) -> Self {
        Self {
            repr: self.repr.clone(),
            str_: self.str_.clone(),
            truth: self.truth.clone(),
            eq: self.eq.clone(),
            erased_eq: self.erased_eq.clone(),
            data: self.data,
            graph: self.graph,
        }
    }
}
impl<T> Default for ThreadCallbacks<T> {
    fn default() -> Self {
        Self {
            repr: None,
            str_: None,
            truth: None,
            eq: None,
            erased_eq: None,
            data: None,
            graph: None,
        }
    }
}

struct ObjectInner<T> {
    class_name: String,
    data: T,
    origin: ThreadId,
    local: Mutex<crate::payload::ErrorPayload>,
    threads: Mutex<ThreadCallbacks<T>>,
    required: AtomicU8,
    class: Option<ClassToken>,
}

pub struct Object<T> {
    inner: Arc<ObjectInner<T>>,
}
impl<T> Clone for Object<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<T: 'static> Object<T> {
    pub fn new(class_name: &str, data: T) -> Self {
        Self::create(class_name, data, None)
    }
    pub fn new_with_class(class: ClassToken, data: T) -> Self {
        let name = class.name().to_owned();
        Self::create(&name, data, Some(class))
    }
    fn create(class_name: &str, data: T, class: Option<ClassToken>) -> Self {
        Self {
            inner: Arc::new(ObjectInner {
                class_name: class_name.to_owned(),
                data,
                origin: thread::current().id(),
                local: Mutex::new(crate::payload::ErrorPayload::local(LocalCallbacks::<T>::default())),
                threads: Mutex::new(ThreadCallbacks::default()),
                required: AtomicU8::new(0),
                class,
            }),
        }
    }
    pub fn data(&self) -> &T {
        &self.inner.data
    }
    pub fn ensure_current(&self) -> PyResult<()> {
        if let Some(class) = &self.inner.class {
            class.ensure_current()?;
        }
        Ok(())
    }
    pub fn checked(self) -> PyResult<Self> {
        self.ensure_current()?;
        Ok(self)
    }
    pub fn class_name(&self) -> &str {
        &self.inner.class_name
    }
    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
    fn local_callbacks(&self) -> PyResult<LocalCallbacks<T>> {
        let value = self
            .inner
            .local
            .lock()
            .map_err(|_| PyError::runtime("object callbacks were poisoned"))?
            .clone();
        value.get::<LocalCallbacks<T>>()
    }
    fn thread_callbacks(&self) -> PyResult<ThreadCallbacks<T>> {
        Ok(self
            .inner
            .threads
            .lock()
            .map_err(|_| PyError::runtime("object callbacks were poisoned"))?
            .clone())
    }
    fn update_local(&self, change: impl Fn(&mut LocalCallbacks<T>)) -> PyResult<()> {
        loop {
            let previous = self
                .inner
                .local
                .lock()
                .map_err(|_| PyError::runtime("object callbacks were poisoned"))?
                .clone();
            let mut callbacks = previous.get::<LocalCallbacks<T>>()?;
            change(&mut callbacks);
            let replacement = crate::payload::ErrorPayload::local(callbacks);
            let mut slot = self
                .inner
                .local
                .lock()
                .map_err(|_| PyError::runtime("object callbacks were poisoned"))?;
            if slot.token_identity() == previous.token_identity() {
                let old = std::mem::replace(&mut *slot, replacement);
                drop(slot);
                drop(old);
                return Ok(());
            }
            drop(slot);
            drop(replacement);
        }
    }
    fn update_thread(&self, change: impl FnOnce(&mut ThreadCallbacks<T>)) -> PyResult<()> {
        let mut slot = self
            .inner
            .threads
            .lock()
            .map_err(|_| PyError::runtime("object callbacks were poisoned"))?;
        let mut replacement = slot.clone();
        change(&mut replacement);
        let old = std::mem::replace(&mut *slot, replacement);
        drop(slot);
        drop(old);
        Ok(())
    }
    pub fn set_transfer(&self, check: fn(&T) -> PyResult<()>) -> PyResult<()> {
        self.update_thread(|callbacks| callbacks.data = Some(check))
    }
    pub fn set_graph(&self, trace: fn(&T, GraphId) -> PyResult<bool>) -> PyResult<()> {
        self.update_thread(|callbacks| callbacks.graph = Some(trace))
    }
    pub fn set_repr(&self, value: Callable<(Self,), String>) -> PyResult<()> {
        self.update_local(|c| c.repr = Some(value.clone()))?;
        self.inner.required.fetch_or(1, Ordering::Release);
        Ok(())
    }
    pub fn set_str(&self, value: Callable<(Self,), String>) -> PyResult<()> {
        self.update_local(|c| c.str_ = Some(value.clone()))?;
        self.inner.required.fetch_or(2, Ordering::Release);
        Ok(())
    }
    pub fn set_truth(&self, value: Callable<(Self,), bool>) -> PyResult<()> {
        self.update_local(|c| c.truth = Some(value.clone()))?;
        self.inner.required.fetch_or(4, Ordering::Release);
        Ok(())
    }
    pub fn set_eq(&self, value: Callable<(Self, Self), bool>) -> PyResult<()> {
        self.update_local(|c| c.eq = Some(value.clone()))?;
        self.inner.required.fetch_or(8, Ordering::Release);
        Ok(())
    }
    pub fn set_erased_eq(&self, value: Callable<(Self, ObjectValue), bool>) -> PyResult<()> {
        self.update_local(|c| c.erased_eq = Some(value.clone()))?;
        self.inner.required.fetch_or(16, Ordering::Release);
        Ok(())
    }
    pub fn set_thread_repr_factory(&self, value: ProtocolFactory<(Self,), String>) -> PyResult<()> {
        self.update_local(|c| c.repr_factory = Some(value.clone()))
    }
    pub fn set_thread_str_factory(&self, value: ProtocolFactory<(Self,), String>) -> PyResult<()> {
        self.update_local(|c| c.str_factory = Some(value.clone()))
    }
    pub fn set_thread_truth_factory(&self, value: ProtocolFactory<(Self,), bool>) -> PyResult<()> {
        self.update_local(|c| c.truth_factory = Some(value.clone()))
    }
    pub fn set_thread_eq_factory(
        &self,
        value: ProtocolFactory<(Self, Self), bool>,
    ) -> PyResult<()> {
        self.update_local(|c| c.eq_factory = Some(value.clone()))
    }
    pub fn set_thread_erased_eq_factory(
        &self,
        value: ProtocolFactory<(Self, ObjectValue), bool>,
    ) -> PyResult<()> {
        self.update_local(|c| c.erased_eq_factory = Some(value.clone()))
    }
    fn callback_unavailable(&self) -> PyError {
        PyError::new(
            ErrorKind::TypeError,
            format!(
                "class {} has a callback that cannot run on this thread",
                self.class_name()
            ),
        )
    }
    fn erased_equal(&self, other: ObjectValue) -> PyResult<bool> {
        self.ensure_current()?;
        if thread::current().id() == self.inner.origin {
            if let Some(callback) = self.local_callbacks()?.erased_eq {
                return callback.call((self.clone(), other));
            }
        } else if let Some(callback) = self.thread_callbacks()?.erased_eq {
            return callback.invoke_local((self.clone(), other));
        } else if self.inner.required.load(Ordering::Acquire) & 16 != 0 {
            return Err(self.callback_unavailable());
        }
        if let Some(other) = other.object.downcast_ref::<Self>() {
            self.py_eq(other)
        } else {
            Ok(false)
        }
    }
}

impl<T: 'static> PyTransfer for Object<T> {
    fn ensure_transferable(&self) -> PyResult<()> {
        self.ensure_current()?;
        crate::transfer::visit(Arc::as_ptr(&self.inner) as usize, || {
            let callbacks = self.thread_callbacks()?;
            callbacks.data.ok_or_else(|| self.callback_unavailable())?(&self.inner.data)?;
            let required = self.inner.required.load(Ordering::Acquire);
            let missing = (required & 1 != 0 && callbacks.repr.is_none())
                || (required & 2 != 0 && callbacks.str_.is_none())
                || (required & 4 != 0 && callbacks.truth.is_none())
                || (required & 8 != 0 && callbacks.eq.is_none())
                || (required & 16 != 0 && callbacks.erased_eq.is_none());
            if !missing {
                return Ok(());
            }
            let local = self.local_callbacks()?;
            let mut adapters = callbacks;
            if required & 1 != 0 && adapters.repr.is_none() {
                adapters.repr = Some(
                    local
                        .repr_factory
                        .ok_or_else(|| self.callback_unavailable())?
                        .call(())?,
                )
            }
            if required & 2 != 0 && adapters.str_.is_none() {
                adapters.str_ = Some(
                    local
                        .str_factory
                        .ok_or_else(|| self.callback_unavailable())?
                        .call(())?,
                )
            }
            if required & 4 != 0 && adapters.truth.is_none() {
                adapters.truth = Some(
                    local
                        .truth_factory
                        .ok_or_else(|| self.callback_unavailable())?
                        .call(())?,
                )
            }
            if required & 8 != 0 && adapters.eq.is_none() {
                adapters.eq = Some(
                    local
                        .eq_factory
                        .ok_or_else(|| self.callback_unavailable())?
                        .call(())?,
                )
            }
            if required & 16 != 0 && adapters.erased_eq.is_none() {
                adapters.erased_eq = Some(
                    local
                        .erased_eq_factory
                        .ok_or_else(|| self.callback_unavailable())?
                        .call(())?,
                )
            }
            self.update_thread(|slot| *slot = adapters)
        })
    }
}
impl<T: 'static> PyGraph for Object<T> {
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        crate::graph::visit(GraphId(Arc::as_ptr(&self.inner) as usize), target, || {
            let trace = self
                .inner
                .threads
                .lock()
                .map_err(|_| PyError::runtime("object callbacks were poisoned"))?
                .graph;
            match trace {
                Some(trace) => trace(&self.inner.data, target),
                None => Ok(false),
            }
        })
    }
}

#[derive(Clone)]
pub struct ObjectValue {
    object: Rc<dyn Any>,
    identity: usize,
    compare: Callable<(ObjectValue,), bool>,
    transfer: Callable<(), ()>,
    graph: Callable<(GraphId,), bool>,
}
impl ObjectValue {
    pub fn new<T: 'static>(object: Object<T>) -> Self {
        let identity = Arc::as_ptr(&object.inner) as usize;
        let receiver = object.clone();
        let checked = object.clone();
        let traced = object.clone();
        Self {
            object: Rc::new(object),
            identity,
            compare: Callable::new(move |(other,)| receiver.erased_equal(other)),
            transfer: Callable::new(move |()| checked.ensure_transferable()),
            graph: Callable::new(move |(target,)| traced.reaches(target)),
        }
    }
    pub fn is_type<T: 'static>(&self) -> bool {
        self.object.is::<Object<T>>()
    }
    pub fn as_object<T: 'static>(&self) -> PyResult<Object<T>> {
        self.object
            .downcast_ref::<Object<T>>()
            .cloned()
            .ok_or_else(|| {
                PyError::new(ErrorKind::TypeError, "object has a different native class")
            })?
            .checked()
    }
    pub fn equal(&self, other: &Self) -> PyResult<bool> {
        self.compare.call((other.clone(),))
    }
    pub fn is(&self, other: &Self) -> bool {
        self.identity == other.identity
    }
}
impl PyTransfer for ObjectValue {
    fn ensure_transferable(&self) -> PyResult<()> {
        self.transfer.call(())
    }
}
impl PyGraph for ObjectValue {
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        self.graph.call((target,))
    }
}

impl<T: 'static> PyDisplay for Object<T> {
    fn py_repr(&self) -> PyResult<String> {
        self.ensure_current()?;
        if thread::current().id() == self.inner.origin {
            if let Some(callback) = self.local_callbacks()?.repr {
                return callback.call((self.clone(),));
            }
        } else if let Some(callback) = self.thread_callbacks()?.repr {
            return callback.invoke_local((self.clone(),));
        } else if self.inner.required.load(Ordering::Acquire) & 1 != 0 {
            return Err(self.callback_unavailable());
        }
        Ok(format!(
            "<{} object at 0x{:x}>",
            self.class_name(),
            Arc::as_ptr(&self.inner) as usize
        ))
    }
    fn py_str(&self) -> PyResult<String> {
        self.ensure_current()?;
        if thread::current().id() == self.inner.origin {
            if let Some(callback) = self.local_callbacks()?.str_ {
                return callback.call((self.clone(),));
            }
        } else if let Some(callback) = self.thread_callbacks()?.str_ {
            return callback.invoke_local((self.clone(),));
        } else if self.inner.required.load(Ordering::Acquire) & 2 != 0 {
            return Err(self.callback_unavailable());
        }
        self.py_repr()
    }
}
impl<T: 'static> PyTruth for Object<T> {
    fn truthy(&self) -> PyResult<bool> {
        self.ensure_current()?;
        if thread::current().id() == self.inner.origin {
            if let Some(callback) = self.local_callbacks()?.truth {
                return callback.call((self.clone(),));
            }
        } else if let Some(callback) = self.thread_callbacks()?.truth {
            return callback.invoke_local((self.clone(),));
        } else if self.inner.required.load(Ordering::Acquire) & 4 != 0 {
            return Err(self.callback_unavailable());
        }
        Ok(true)
    }
}
impl<T: 'static> PyIdentity for Object<T> {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        self.ensure_current()?;
        other.ensure_current()?;
        Ok(self.is(other))
    }
    fn object_identity(&self) -> Option<usize> {
        Some(Arc::as_ptr(&self.inner) as usize)
    }
}
impl<T: 'static> PyEq for Object<T> {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        self.ensure_current()?;
        other.ensure_current()?;
        if self.inner.required.load(Ordering::Acquire) & 16 != 0 {
            return self.erased_equal(ObjectValue::new(other.clone()));
        }
        if thread::current().id() == self.inner.origin {
            if let Some(callback) = self.local_callbacks()?.eq {
                return callback.call((self.clone(), other.clone()));
            }
        } else if let Some(callback) = self.thread_callbacks()?.eq {
            return callback.invoke_local((self.clone(), other.clone()));
        } else if self.inner.required.load(Ordering::Acquire) & 8 != 0 {
            return Err(self.callback_unavailable());
        }
        Ok(self.is(other))
    }
    fn object_value(&self) -> Option<ObjectValue> {
        Some(ObjectValue::new(self.clone()))
    }

    fn equality_identity(&self) -> Option<usize> {
        // A stale object must fall through to py_eq so its epoch error is preserved.
        self.ensure_current().ok()?;
        self.object_identity()
    }
}
