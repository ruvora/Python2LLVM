use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle, ThreadId};

use crate::{
    GraphId, PyDisplay, PyEq, PyError, PyGraph, PyIdentity, PyResult, PyTransfer, PyTruth,
};

pub struct Thread<T: Clone + Send + 'static> {
    inner: Arc<ThreadInner<T>>,
}

struct ThreadInner<T: Clone + Send + 'static> {
    worker: Mutex<Option<ThreadId>>,
    state: Mutex<ThreadState<T>>,
    completed: Condvar,
}

struct ThreadState<T> {
    handle: Option<JoinHandle<PyResult<T>>>,
    result: Option<PyResult<T>>,
    joined: bool,
}

impl<T: Clone + Send + 'static> Clone for Thread<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

pub fn spawn_thread<F, T>(function: F) -> PyResult<Thread<T>>
where
    F: FnOnce() -> PyResult<T> + Send + 'static,
    T: Clone + Send + PyTransfer + PyGraph + 'static,
{
    let inner = Arc::new(ThreadInner {
        worker: Mutex::new(None),
        state: Mutex::new(ThreadState {
            handle: None,
            result: None,
            joined: false,
        }),
        completed: Condvar::new(),
    });
    let weak = Arc::downgrade(&inner);
    let handle = thread::Builder::new()
        .spawn(move || {
            let mut result = crate::check_transfer_result(function());
            if let Some(inner) = weak.upgrade() {
                let checked = (|| -> PyResult<()> {
                    let scalar = matches!(&result, Ok(_)) && !T::MAY_REACH;
                    let _graph = if scalar {
                        None
                    } else {
                        Some(crate::graph::mutation_guard()?)
                    };
                    let target = GraphId(Arc::as_ptr(&inner) as usize);
                    let found = if scalar {
                        false
                    } else {
                        match &result {
                            Ok(value) => value.reaches(target)?,
                            Err(error) => error.reaches(target)?,
                        }
                    };
                    crate::graph::reject_cycle(found)?;
                    inner
                        .state
                        .lock()
                        .map_err(|_| PyError::runtime("thread state was poisoned"))?
                        .result = Some(result.clone());
                    Ok(())
                })();
                if let Err(error) = checked {
                    result = Err(error);
                    inner
                        .state
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .result = Some(result.clone());
                }
            }
            result
        })
        .map_err(PyError::from)?;
    let worker = handle.thread().id();
    *inner
        .worker
        .lock()
        .map_err(|_| PyError::runtime("thread state was poisoned"))? = Some(worker);
    inner
        .state
        .lock()
        .map_err(|_| PyError::runtime("thread state was poisoned"))?
        .handle = Some(handle);
    Ok(Thread { inner })
}

impl<T: Clone + Send + 'static> Thread<T> {
    pub fn join(&self) -> PyResult<T>
    where
        T: PyTransfer,
    {
        if Some(thread::current().id())
            == *self
                .inner
                .worker
                .lock()
                .map_err(|_| PyError::runtime("thread state was poisoned"))?
        {
            return Err(PyError::runtime("a thread cannot join itself"));
        }
        let mut state = self
            .inner
            .state
            .lock()
            .map_err(|_| PyError::runtime("thread state was poisoned"))?;
        loop {
            if state.joined {
                if let Some(result) = &state.result {
                    let result = result.clone();
                    drop(state);
                    return crate::check_transfer_result(result);
                }
            }
            if let Some(handle) = state.handle.take() {
                drop(state);
                let result = handle.join().unwrap_or_else(|panic| {
                    let message = panic
                        .downcast_ref::<String>()
                        .map(String::as_str)
                        .or_else(|| panic.downcast_ref::<&str>().copied())
                        .unwrap_or("native worker panicked");
                    Err(PyError::runtime(format!("worker thread failed: {message}")))
                });
                state = self
                    .inner
                    .state
                    .lock()
                    .map_err(|_| PyError::runtime("thread state was poisoned"))?;
                let previous = state.result.replace(result.clone());
                state.joined = true;
                self.inner.completed.notify_all();
                drop(state);
                drop(previous);
                return crate::check_transfer_result(result);
            }
            state = self
                .inner
                .completed
                .wait(state)
                .map_err(|_| PyError::runtime("thread state was poisoned"))?;
        }
    }
}

impl<T: Clone + Send + 'static> Drop for ThreadInner<T> {
    fn drop(&mut self) {
        let state = self
            .state
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(handle) = state.handle.take() {
            if handle.thread().id() != thread::current().id() {
                let _ = handle.join();
            }
        }
    }
}

pub struct Queue<T> {
    inner: Arc<QueueInner<T>>,
}

struct QueueInner<T> {
    state: Mutex<QueueState<T>>,
    readable: Condvar,
    writable: Condvar,
    capacity: Option<usize>,
}

struct QueueState<T> {
    items: VecDeque<T>,
    closed: bool,
}

impl<T> Clone for Queue<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<T> Default for Queue<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Queue<T> {
    pub fn new() -> Self {
        Self::create(None)
    }

    pub fn with_capacity(capacity: i64) -> PyResult<Self> {
        if capacity < 0 {
            return Err(PyError::new(
                crate::ErrorKind::ValueError,
                "queue capacity cannot be negative",
            ));
        }
        let capacity = if capacity == 0 {
            None
        } else {
            Some(usize::try_from(capacity).map_err(|_| PyError::overflow())?)
        };
        Ok(Self::create(capacity))
    }

    fn create(capacity: Option<usize>) -> Self {
        Self {
            inner: Arc::new(QueueInner {
                state: Mutex::new(QueueState {
                    items: VecDeque::new(),
                    closed: false,
                }),
                readable: Condvar::new(),
                writable: Condvar::new(),
                capacity,
            }),
        }
    }

    pub fn send(&self, value: T) -> PyResult<()>
    where
        T: PyTransfer + PyGraph,
    {
        value.ensure_transferable()?;
        if !T::MAY_REACH {
            let mut state = self
                .inner
                .state
                .lock()
                .map_err(|_| PyError::runtime("queue state was poisoned"))?;
            while !state.closed
                && self
                    .inner
                    .capacity
                    .is_some_and(|capacity| state.items.len() >= capacity)
            {
                state = self
                    .inner
                    .writable
                    .wait(state)
                    .map_err(|_| PyError::runtime("queue state was poisoned"))?;
            }
            if state.closed {
                return Err(PyError::runtime("queue is closed"));
            }
            state.items.push_back(value);
            self.inner.readable.notify_one();
            return Ok(());
        }
        loop {
            let mut state = self
                .inner
                .state
                .lock()
                .map_err(|_| PyError::runtime("queue state was poisoned"))?;
            while !state.closed
                && self
                    .inner
                    .capacity
                    .is_some_and(|capacity| state.items.len() >= capacity)
            {
                state = self
                    .inner
                    .writable
                    .wait(state)
                    .map_err(|_| PyError::runtime("queue state was poisoned"))?;
            }
            if state.closed {
                return Err(PyError::runtime("queue is closed"));
            }
            drop(state);
            let graph = crate::graph::mutation_guard()?;
            crate::graph::reject_cycle(value.reaches(GraphId(Arc::as_ptr(&self.inner) as usize))?)?;
            let mut state = self
                .inner
                .state
                .lock()
                .map_err(|_| PyError::runtime("queue state was poisoned"))?;
            if state.closed {
                return Err(PyError::runtime("queue is closed"));
            }
            if self
                .inner
                .capacity
                .is_some_and(|capacity| state.items.len() >= capacity)
            {
                drop(state);
                drop(graph);
                continue;
            }
            state.items.push_back(value);
            self.inner.readable.notify_one();
            drop(state);
            drop(graph);
            return Ok(());
        }
    }

    pub fn recv(&self) -> PyResult<T>
    where
        T: PyTransfer + PyGraph,
    {
        let mut state = self
            .inner
            .state
            .lock()
            .map_err(|_| PyError::runtime("queue state was poisoned"))?;
        if !T::MAY_REACH {
            loop {
                if let Some(value) = state.items.pop_front() {
                    self.inner.writable.notify_one();
                    drop(state);
                    value.ensure_transferable()?;
                    return Ok(value);
                }
                if state.closed {
                    return Err(PyError::runtime("queue is closed"));
                }
                state = self
                    .inner
                    .readable
                    .wait(state)
                    .map_err(|_| PyError::runtime("queue state was poisoned"))?;
            }
        }
        loop {
            if !state.items.is_empty() {
                drop(state);
                let graph = crate::graph::mutation_guard()?;
                state = self
                    .inner
                    .state
                    .lock()
                    .map_err(|_| PyError::runtime("queue state was poisoned"))?;
                if let Some(value) = state.items.pop_front() {
                    self.inner.writable.notify_one();
                    drop(state);
                    drop(graph);
                    value.ensure_transferable()?;
                    return Ok(value);
                }
                drop(graph);
            }
            if state.closed {
                return Err(PyError::runtime("queue is closed"));
            }
            state = self
                .inner
                .readable
                .wait(state)
                .map_err(|_| PyError::runtime("queue state was poisoned"))?;
        }
    }

    pub fn close(&self) -> PyResult<()> {
        let mut state = self
            .inner
            .state
            .lock()
            .map_err(|_| PyError::runtime("queue state was poisoned"))?;
        state.closed = true;
        self.inner.readable.notify_all();
        self.inner.writable.notify_all();
        Ok(())
    }
}

impl<T: PyGraph> PyGraph for Queue<T> {
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        crate::graph::visit(GraphId(Arc::as_ptr(&self.inner) as usize), target, || {
            let state = self
                .inner
                .state
                .lock()
                .map_err(|_| PyError::runtime("queue state was poisoned"))?;
            for value in &state.items {
                if value.reaches(target)? {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }
}
impl<T: Clone + Send + PyGraph + 'static> PyGraph for Thread<T> {
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        crate::graph::visit(GraphId(Arc::as_ptr(&self.inner) as usize), target, || {
            let state = self
                .inner
                .state
                .lock()
                .map_err(|_| PyError::runtime("thread state was poisoned"))?;
            match &state.result {
                Some(Ok(value)) => value.reaches(target),
                Some(Err(error)) => error.reaches(target),
                None => Ok(false),
            }
        })
    }
}

impl<T: Clone + PyTransfer> PyTransfer for Queue<T> {
    fn ensure_transferable(&self) -> PyResult<()> {
        crate::transfer::visit(Arc::as_ptr(&self.inner) as usize, || {
            let values = self
                .inner
                .state
                .lock()
                .map_err(|_| PyError::runtime("queue state was poisoned"))?
                .items
                .iter()
                .cloned()
                .collect::<Vec<_>>();
            for value in values {
                value.ensure_transferable()?;
            }
            Ok(())
        })
    }
}

impl<T: Clone + Send + PyTransfer + 'static> PyTransfer for Thread<T> {
    fn ensure_transferable(&self) -> PyResult<()> {
        crate::transfer::visit(Arc::as_ptr(&self.inner) as usize, || {
            let result = self
                .inner
                .state
                .lock()
                .map_err(|_| PyError::runtime("thread state was poisoned"))?
                .result
                .clone();
            if let Some(result) = result {
                match result {
                    Ok(value) => value.ensure_transferable()?,
                    Err(error) => error.ensure_transferable()?,
                }
            }
            Ok(())
        })
    }
}

impl<T> PyDisplay for Queue<T> {
    fn py_repr(&self) -> PyResult<String> {
        Ok("<Queue>".into())
    }
}
impl<T> PyTruth for Queue<T> {
    fn truthy(&self) -> PyResult<bool> {
        Ok(true)
    }
}
impl<T> PyEq for Queue<T> {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        Ok(Arc::ptr_eq(&self.inner, &other.inner))
    }
}
impl<T> PyIdentity for Queue<T> {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        self.py_eq(other)
    }
}
impl<T: Clone + Send + 'static> PyDisplay for Thread<T> {
    fn py_repr(&self) -> PyResult<String> {
        Ok("<Thread>".into())
    }
}
impl<T: Clone + Send + 'static> PyTruth for Thread<T> {
    fn truthy(&self) -> PyResult<bool> {
        Ok(true)
    }
}
impl<T: Clone + Send + 'static> PyEq for Thread<T> {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        Ok(Arc::ptr_eq(&self.inner, &other.inner))
    }
}
impl<T: Clone + Send + 'static> PyIdentity for Thread<T> {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        self.py_eq(other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_caches_values_and_language_errors() {
        let worker = spawn_thread(|| Ok(42_i64)).unwrap();
        assert_eq!(worker.join().unwrap(), 42);
        assert_eq!(worker.clone().join().unwrap(), 42);
        let failing =
            spawn_thread(|| -> PyResult<i64> { Err(PyError::runtime("worker error")) }).unwrap();
        assert_eq!(
            failing.join().unwrap_err().message().unwrap(),
            "worker error"
        );
        assert_eq!(
            failing.join().unwrap_err().message().unwrap(),
            "worker error"
        );
    }

    #[test]
    fn queue_preserves_values_and_drains_before_reporting_close() {
        let queue = Queue::new();
        queue.send(1).unwrap();
        queue.send(2).unwrap();
        queue.close().unwrap();
        assert_eq!(queue.recv().unwrap(), 1);
        assert_eq!(queue.recv().unwrap(), 2);
        assert!(queue.recv().is_err());
        assert!(queue.send(3).is_err());
        queue.close().unwrap();
    }

    #[test]
    fn bounded_queue_coordinates_producer_and_consumer() {
        let queue = Queue::with_capacity(1).unwrap();
        let producer_queue = queue.clone();
        let producer = spawn_thread(move || {
            for value in 0..100 {
                producer_queue.send(value)?;
            }
            producer_queue.close()?;
            Ok(())
        })
        .unwrap();
        let mut total = 0;
        while let Ok(value) = queue.recv() {
            total += value;
        }
        producer.join().unwrap();
        assert_eq!(total, 4950);
    }

    #[test]
    fn native_worker_does_not_inherit_the_parent_exception_context() {
        let _guard = crate::enter_exception(Some(PyError::runtime("parent")));
        let worker = spawn_thread(|| Ok(crate::active_exception().is_none())).unwrap();
        assert!(worker.join().unwrap());
        assert_eq!(
            crate::active_exception().unwrap().message().unwrap(),
            "parent"
        );
    }
}
