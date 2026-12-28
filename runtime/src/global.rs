use std::ops::Deref;
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, Ordering},
};

use crate::{GraphId, PyError, PyGraph, PyResult, PyTransfer};

#[derive(Debug)]
struct Slot<T> {
    value: Option<T>,
    validator: Option<fn(&T) -> PyResult<()>>,
    graph: Option<fn(&T, GraphId) -> PyResult<bool>>,
    graph_ready: bool,
}

/// Storage keeps the definition fast path beside the shared slot. All value
/// mutations invalidate or publish the cache while holding `slot`'s lock.
#[derive(Debug)]
struct Storage<T> {
    slot: Mutex<Slot<T>>,
    defined: AtomicBool,
}
impl<T> Storage<T> {
    fn new(slot: Slot<T>) -> Self {
        Self {
            slot: Mutex::new(slot),
            defined: AtomicBool::new(false),
        }
    }
}
impl<T> Deref for Storage<T> {
    type Target = Mutex<Slot<T>>;
    fn deref(&self) -> &Self::Target {
        &self.slot
    }
}

#[derive(Debug)]
pub struct Global<T> {
    value: GlobalStorage<T>,
}

#[derive(Debug)]
enum GlobalStorage<T> {
    Strong(Arc<Storage<T>>),
    Weak(Weak<Storage<T>>),
}

#[derive(Debug)]
pub struct WeakGlobal<T> {
    value: Weak<Storage<T>>,
}

impl<T> Clone for WeakGlobal<T> {
    fn clone(&self) -> Self {
        Self {
            value: Weak::clone(&self.value),
        }
    }
}

impl<T> WeakGlobal<T> {
    pub fn upgrade(&self) -> PyResult<Global<T>> {
        self.value
            .upgrade()
            .map(|value| Global {
                value: GlobalStorage::Strong(value),
            })
            .ok_or_else(|| {
                PyError::runtime("the captured global environment is no longer available")
            })
    }
}

impl<T> Clone for Global<T> {
    fn clone(&self) -> Self {
        Self {
            value: match &self.value {
                GlobalStorage::Strong(value) => GlobalStorage::Strong(Arc::clone(value)),
                GlobalStorage::Weak(value) => GlobalStorage::Weak(Weak::clone(value)),
            },
        }
    }
}

impl<T> Default for Global<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Global<T> {
    pub fn new() -> Self {
        Self {
            value: GlobalStorage::Strong(Arc::new(Storage::new(Slot {
                value: None,
                validator: None,
                graph: None,
                graph_ready: false,
            }))),
        }
    }

    pub fn from_value(value: T) -> Self {
        Self {
            value: GlobalStorage::Strong(Arc::new(Storage::new(Slot {
                value: Some(value),
                validator: None,
                graph: None,
                graph_ready: false,
            }))),
        }
    }

    pub fn downgrade(&self) -> WeakGlobal<T> {
        WeakGlobal {
            value: match &self.value {
                GlobalStorage::Strong(value) => Arc::downgrade(value),
                GlobalStorage::Weak(value) => Weak::clone(value),
            },
        }
    }

    pub fn weak_view(&self) -> Self {
        Self {
            value: GlobalStorage::Weak(self.downgrade().value),
        }
    }

    fn storage(&self) -> PyResult<Arc<Storage<T>>> {
        match &self.value {
            GlobalStorage::Strong(value) => Ok(Arc::clone(value)),
            GlobalStorage::Weak(value) => value.upgrade().ok_or_else(|| {
                PyError::runtime("the captured global environment is no longer available")
            }),
        }
    }

    pub fn set(&self, value: T) -> PyResult<()> {
        let storage = self.storage()?;
        let mut scalar = storage
            .lock()
            .map_err(|_| PyError::runtime("global slot was poisoned"))?;
        if scalar.graph_ready && scalar.graph.is_none() {
            if let Some(validate) = scalar.validator {
                drop(scalar);
                validate(&value)?;
                scalar = storage
                    .lock()
                    .map_err(|_| PyError::runtime("global slot was poisoned"))?;
            }
            storage.defined.store(false, Ordering::Release);
            let previous = scalar.value.replace(value);
            drop(scalar);
            drop(previous);
            return Ok(());
        }
        drop(scalar);
        let graph = crate::graph::checked_mutation(
            || {
                let validator = storage
                    .lock()
                    .map_err(|_| PyError::runtime("global slot was poisoned"))?
                    .validator;
                if let Some(validate) = validator {
                    validate(&value)?;
                    Ok(true)
                } else {
                    Ok(false)
                }
            },
            || {
                Ok(storage
                    .lock()
                    .map_err(|_| PyError::runtime("global slot was poisoned"))?
                    .validator
                    .is_some())
            },
        )?;
        let trace = storage
            .lock()
            .map_err(|_| PyError::runtime("global slot was poisoned"))?
            .graph;
        if let Some(trace) = trace {
            crate::graph::reject_cycle(trace(&value, GraphId(Arc::as_ptr(&storage) as usize))?)?;
        }
        let mut slot = storage
            .lock()
            .map_err(|_| PyError::runtime("global slot was poisoned by an internal failure"))?;
        storage.defined.store(false, Ordering::Release);
        let previous = slot.value.replace(value);
        drop(slot);
        drop(graph);
        drop(previous);
        Ok(())
    }

    /// Replace a compiler-owned temporary snapshot. Unlike a user mutation,
    /// this may describe a reference that exists only on the current poll stack.
    /// CaptureGraph checks the snapshot before an await or yield can suspend.
    /// Keep validation and replacement serialized, and drop old values unlocked.
    #[doc(hidden)]
    pub fn replace_snapshot(&self, value: T) -> PyResult<()> {
        let storage = self.storage()?;
        let graph = crate::graph::checked_mutation(
            || {
                let validator = storage
                    .lock()
                    .map_err(|_| PyError::runtime("global slot was poisoned"))?
                    .validator;
                if let Some(validate) = validator {
                    validate(&value)?;
                    Ok(true)
                } else {
                    Ok(false)
                }
            },
            || {
                Ok(storage
                    .lock()
                    .map_err(|_| PyError::runtime("global slot was poisoned"))?
                    .validator
                    .is_some())
            },
        )?;
        let mut slot = storage
            .lock()
            .map_err(|_| PyError::runtime("global slot was poisoned by an internal failure"))?;
        storage.defined.store(false, Ordering::Release);
        let previous = slot.value.replace(value);
        drop(slot);
        drop(graph);
        drop(previous);
        Ok(())
    }

    pub fn clear(&self) -> PyResult<()> {
        let storage = self.storage()?;
        let scalar = {
            let slot = storage
                .lock()
                .map_err(|_| PyError::runtime("global slot was poisoned"))?;
            slot.graph_ready && slot.graph.is_none()
        };
        let graph = if scalar {
            None
        } else {
            Some(crate::graph::mutation_guard()?)
        };
        let mut slot = storage
            .lock()
            .map_err(|_| PyError::runtime("global slot was poisoned by an internal failure"))?;
        storage.defined.store(false, Ordering::Release);
        let previous = slot.value.take();
        drop(slot);
        drop(graph);
        drop(previous);
        Ok(())
    }
}

impl Global<bool> {
    /// Publish a language function definition. The stored bool remains the
    /// source of truth for ordinary bool Globals and the false-cache fallback.
    pub fn set_definition(&self, value: bool) -> PyResult<()> {
        let storage = self.storage()?;
        let mut slot = storage
            .lock()
            .map_err(|_| PyError::runtime("global slot was poisoned"))?;
        slot.value = Some(value);
        storage.defined.store(value, Ordering::Release);
        Ok(())
    }

    #[inline(always)]
    pub fn definition_is_set(&self) -> PyResult<bool> {
        // Keep the common stable strong-slot read small enough to inline into
        // named calls. Ordinary bool slots and weak captures retain the full
        // lookup/upgrade behavior in the out-of-line path.
        if let GlobalStorage::Strong(storage) = &self.value {
            if storage.defined.load(Ordering::Acquire) {
                return Ok(true);
            }
        }
        self.definition_is_set_slow()
    }

    #[inline(never)]
    fn definition_is_set_slow(&self) -> PyResult<bool> {
        match &self.value {
            GlobalStorage::Strong(storage) => {
                if storage.defined.load(Ordering::Acquire) {
                    return Ok(true);
                }
                Ok(self.lookup()?.unwrap_or(false))
            }
            GlobalStorage::Weak(storage) => {
                let storage = storage.upgrade().ok_or_else(|| {
                    PyError::runtime("the captured global environment is no longer available")
                })?;
                if storage.defined.load(Ordering::Acquire) {
                    return Ok(true);
                }
                let result = storage
                    .lock()
                    .map_err(|_| {
                        PyError::runtime("global slot was poisoned by an internal failure")
                    })?
                    .value
                    .unwrap_or(false);
                Ok(result)
            }
        }
    }
}

impl<T: Clone> Global<T> {
    pub fn lookup(&self) -> PyResult<Option<T>> {
        self.storage()?
            .lock()
            .map(|slot| slot.value.clone())
            .map_err(|_| PyError::runtime("global slot was poisoned by an internal failure"))
    }

    pub fn get(&self) -> PyResult<T> {
        let storage = self.storage()?;
        let slot = storage
            .lock()
            .map_err(|_| PyError::runtime("global slot was poisoned by an internal failure"))?;
        slot.value
            .clone()
            .ok_or_else(|| PyError::runtime("global value was accessed before initialization"))
    }
}

impl<T: Clone + PyTransfer> Global<T> {
    pub fn share_checked(&self) -> PyResult<Self> {
        let storage = self.storage()?;
        crate::transfer::visit(Arc::as_ptr(&storage) as usize, || {
            let value = {
                let _graph = crate::graph::mutation_guard()?;
                let mut slot = storage.lock().map_err(|_| {
                    PyError::runtime("global slot was poisoned by an internal failure")
                })?;
                slot.validator = if T::ALWAYS_TRANSFERABLE {
                    None
                } else {
                    Some(T::ensure_transferable)
                };
                slot.value.clone()
            };
            if let Some(value) = value {
                value.ensure_transferable()?;
            }
            Ok(())
        })?;
        Ok(Self {
            value: GlobalStorage::Strong(storage),
        })
    }
}

impl<T: Clone + PyGraph> Global<T> {
    pub fn graph_new() -> Self {
        Self {
            value: GlobalStorage::Strong(Arc::new(Storage::new(Slot {
                value: None,
                validator: None,
                graph: if T::MAY_REACH { Some(T::reaches) } else { None },
                graph_ready: true,
            }))),
        }
    }
    pub fn graph_from_value(value: T) -> PyResult<Self> {
        let result = Self::graph_new();
        result.set(value)?;
        Ok(result)
    }
    pub fn graph_checked(&self) -> PyResult<Self> {
        self.graph_check()?;
        Ok(self.clone())
    }
}

impl<T: Clone + PyGraph> PyGraph for Global<T> {
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        let GlobalStorage::Strong(storage) = &self.value else {
            return Ok(false);
        };
        crate::graph::visit(GraphId(Arc::as_ptr(storage) as usize), target, || {
            let slot = storage
                .lock()
                .map_err(|_| PyError::runtime("global slot was poisoned"))?;
            match &slot.value {
                Some(value) => value.reaches(target),
                None => Ok(false),
            }
        })
    }
    fn graph_check(&self) -> PyResult<()> {
        let GlobalStorage::Strong(storage) = &self.value else {
            return Ok(());
        };
        if !T::MAY_REACH {
            let mut slot = storage
                .lock()
                .map_err(|_| PyError::runtime("global slot was poisoned"))?;
            slot.graph = None;
            slot.graph_ready = true;
            return Ok(());
        }
        if storage
            .lock()
            .map_err(|_| PyError::runtime("global slot was poisoned"))?
            .graph_ready
        {
            return Ok(());
        }
        let graph = crate::graph::mutation_guard()?;
        {
            let mut slot = storage
                .lock()
                .map_err(|_| PyError::runtime("global slot was poisoned"))?;
            slot.graph = Some(T::reaches);
            if let Some(value) = &slot.value {
                crate::graph::reject_cycle(value.reaches(GraphId(Arc::as_ptr(storage) as usize))?)?;
            }
            slot.graph_ready = true;
        }
        drop(graph);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weak_views_share_values_without_retaining_the_owner() {
        let view = {
            let owner = Global::from_value(1_i64);
            let view = owner.weak_view();
            view.set(2).unwrap();
            assert_eq!(owner.get().unwrap(), 2);
            view
        };
        assert!(view.get().is_err());
    }

    #[test]
    fn weak_view_lookup_clear_and_downgrade_use_the_same_slot() {
        let owner = Global::from_value(3_i64);
        let view = owner.weak_view();
        assert_eq!(view.lookup().unwrap(), Some(3));
        view.clear().unwrap();
        assert_eq!(owner.lookup().unwrap(), None);
        view.downgrade().upgrade().unwrap().set(4).unwrap();
        assert_eq!(owner.get().unwrap(), 4);
    }
    #[test]
    fn definition_cache_preserves_plain_bool_slot_semantics_and_invalidates_on_writes() {
        let flag = Global::graph_new();
        assert!(!flag.definition_is_set().unwrap());
        flag.set_definition(true).unwrap();
        assert_eq!(flag.lookup().unwrap(), Some(true));
        assert!(flag.clone().definition_is_set().unwrap());
        assert!(flag.weak_view().definition_is_set().unwrap());
        flag.set(false).unwrap();
        assert!(!flag.definition_is_set().unwrap());
        flag.set_definition(true).unwrap();
        flag.clear().unwrap();
        assert_eq!(flag.lookup().unwrap(), None);
        assert!(!flag.definition_is_set().unwrap());
        flag.set_definition(false).unwrap();
        assert_eq!(flag.lookup().unwrap(), Some(false));
        assert!(!flag.definition_is_set().unwrap());
        assert!(Global::from_value(true).definition_is_set().unwrap());
        assert!(!Global::from_value(false).definition_is_set().unwrap());
        flag.set(true).unwrap();
        assert!(!flag.storage().unwrap().defined.load(Ordering::Relaxed));
        assert!(flag.definition_is_set().unwrap());
    }

    #[test]
    fn defined_strong_and_weak_views_read_without_locking_the_slot() {
        let flag = Global::from_value(false);
        flag.set_definition(true).unwrap();
        let strong = flag.clone();
        let weak = flag.weak_view();
        let storage = flag.storage().unwrap();
        let lock = storage.lock().unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            sent.send((strong.definition_is_set(), weak.definition_is_set()))
                .unwrap()
        });
        let outcome = received.recv_timeout(std::time::Duration::from_secs(1));
        drop(lock);
        reader.join().unwrap();
        let (strong, weak) =
            outcome.expect("the true-cache path must not acquire the held slot lock");
        assert!(strong.unwrap());
        assert!(weak.unwrap());
        let weak = flag.weak_view();
        drop(storage);
        drop(flag);
        assert!(weak.definition_is_set().is_err());
    }

    #[test]
    fn definition_publication_and_clear_remain_shared_between_threads() {
        let flag = Global::graph_new();
        let shared = flag.share_checked().unwrap();
        let (commands, receive) = std::sync::mpsc::channel();
        let (acknowledge, acknowledged) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            for expected in receive {
                assert_eq!(shared.definition_is_set().unwrap(), expected);
                acknowledge.send(()).unwrap();
            }
        });
        for _ in 0..32 {
            flag.set_definition(true).unwrap();
            commands.send(true).unwrap();
            acknowledged.recv().unwrap();
            flag.clear().unwrap();
            commands.send(false).unwrap();
            acknowledged.recv().unwrap();
        }
        drop(commands);
        reader.join().unwrap();
    }
}
