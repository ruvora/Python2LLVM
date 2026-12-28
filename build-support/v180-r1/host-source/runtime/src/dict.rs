use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex, MutexGuard};

use indexmap::{IndexMap, IndexSet};

use crate::key::Key;
use crate::{ErrorKind, GraphId, PyError, PyGraph, PyKey, PyResult, PyTransfer};

#[derive(Debug)]
struct DictStorage<K, V> {
    entries: IndexMap<Key<K>, V>,
    version: u64,
    validator: Option<(fn(&K) -> PyResult<()>, fn(&V) -> PyResult<()>)>,
    graph: Option<(
        fn(&K, GraphId) -> PyResult<bool>,
        fn(&V, GraphId) -> PyResult<bool>,
    )>,
    graph_ready: bool,
}

#[derive(Debug)]
pub struct Dict<K, V> {
    storage: Arc<Mutex<DictStorage<K, V>>>,
}

impl<K, V> Clone for Dict<K, V> {
    fn clone(&self) -> Self {
        Self {
            storage: Arc::clone(&self.storage),
        }
    }
}

impl<K: PyKey, V> Default for Dict<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: PyKey, V> Dict<K, V> {
    pub fn new() -> Self {
        Self {
            storage: Arc::new(Mutex::new(DictStorage {
                entries: IndexMap::new(),
                version: 0,
                validator: None,
                graph: None,
                graph_ready: false,
            })),
        }
    }

    pub fn from_pairs(entries: Vec<(K, V)>) -> PyResult<Self> {
        let dictionary = Self::new();
        for (key, value) in entries {
            dictionary.set(key, value)?;
        }
        Ok(dictionary)
    }

    fn lock(&self) -> PyResult<MutexGuard<'_, DictStorage<K, V>>> {
        self.storage
            .lock()
            .map_err(|_| PyError::runtime("dictionary storage was poisoned by an internal failure"))
    }

    pub fn len(&self) -> PyResult<i64> {
        i64::try_from(self.lock()?.entries.len()).map_err(|_| PyError::overflow())
    }

    pub fn is_empty(&self) -> PyResult<bool> {
        Ok(self.lock()?.entries.is_empty())
    }

    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.storage, &other.storage)
    }

    pub fn contains(&self, key: &K) -> PyResult<bool> {
        key.validate_key()?;
        Ok(self.lock()?.entries.contains_key(&Key(key.clone())))
    }

    pub fn set(&self, key: K, value: V) -> PyResult<()> {
        key.validate_key()?;
        let mut scalar = self.lock()?;
        if scalar.graph_ready && scalar.graph.is_none() {
            if let Some((check_key, check_value)) = scalar.validator {
                drop(scalar);
                check_key(&key)?;
                check_value(&value)?;
                scalar = self.lock()?;
            }
            let previous = scalar.entries.insert(Key(key), value);
            if previous.is_none() {
                scalar.version = scalar.version.wrapping_add(1);
            }
            drop(scalar);
            drop(previous);
            return Ok(());
        }
        drop(scalar);
        let graph = crate::graph::checked_mutation(
            || {
                let validator = self.lock()?.validator;
                if let Some((check_key, check_value)) = validator {
                    check_key(&key)?;
                    check_value(&value)?;
                    Ok(true)
                } else {
                    Ok(false)
                }
            },
            || Ok(self.lock()?.validator.is_some()),
        )?;
        let trace = self.lock()?.graph;
        if let Some((trace_key, trace_value)) = trace {
            let target = GraphId(Arc::as_ptr(&self.storage) as usize);
            crate::graph::reject_cycle(trace_key(&key, target)? || trace_value(&value, target)?)?;
        }
        let mut storage = self.lock()?;
        let previous = storage.entries.insert(Key(key), value);
        if previous.is_none() {
            storage.version = storage.version.wrapping_add(1);
        }
        drop(storage);
        drop(graph);
        drop(previous);
        Ok(())
    }

    pub fn delete(&self, key: &K) -> PyResult<()> {
        key.validate_key()?;
        let mut scalar = self.lock()?;
        if scalar.graph_ready && scalar.graph.is_none() {
            let previous = scalar
                .entries
                .shift_remove_entry(&Key(key.clone()))
                .ok_or_else(|| PyError::new(ErrorKind::KeyError, "key not found"))?;
            scalar.version = scalar.version.wrapping_add(1);
            drop(scalar);
            drop(previous);
            return Ok(());
        }
        drop(scalar);
        let graph = crate::graph::mutation_guard()?;
        let mut storage = self.lock()?;
        let previous = storage
            .entries
            .shift_remove_entry(&Key(key.clone()))
            .ok_or_else(|| PyError::new(ErrorKind::KeyError, "key not found"))?;
        storage.version = storage.version.wrapping_add(1);
        drop(storage);
        drop(graph);
        drop(previous);
        Ok(())
    }

    pub fn clear(&self) -> PyResult<()> {
        let mut scalar = self.lock()?;
        if scalar.graph_ready && scalar.graph.is_none() {
            let previous = std::mem::take(&mut scalar.entries);
            if !previous.is_empty() {
                scalar.version = scalar.version.wrapping_add(1);
            }
            drop(scalar);
            drop(previous);
            return Ok(());
        }
        drop(scalar);
        let graph = crate::graph::mutation_guard()?;
        let mut storage = self.lock()?;
        let previous = std::mem::take(&mut storage.entries);
        if !previous.is_empty() {
            storage.version = storage.version.wrapping_add(1);
        }
        drop(storage);
        drop(graph);
        drop(previous);
        Ok(())
    }
}

impl<K: PyKey + PyTransfer, V: Clone + PyTransfer> PyTransfer for Dict<K, V> {
    const ALWAYS_TRANSFERABLE: bool = K::ALWAYS_TRANSFERABLE && V::ALWAYS_TRANSFERABLE;
    fn ensure_transferable(&self) -> PyResult<()> {
        if Self::ALWAYS_TRANSFERABLE {
            return Ok(());
        }
        crate::transfer::visit(Arc::as_ptr(&self.storage) as usize, || {
            let entries = {
                let _graph = crate::graph::mutation_guard()?;
                let mut storage = self.lock()?;
                storage.validator = if K::ALWAYS_TRANSFERABLE && V::ALWAYS_TRANSFERABLE {
                    None
                } else {
                    Some((K::ensure_transferable, V::ensure_transferable))
                };
                storage
                    .entries
                    .iter()
                    .map(|(key, value)| (key.0.clone(), value.clone()))
                    .collect::<Vec<_>>()
            };
            for (key, value) in entries {
                key.ensure_transferable()?;
                value.ensure_transferable()?;
            }
            Ok(())
        })
    }
}

impl<K: PyKey, V: Clone> Dict<K, V> {
    pub fn get(&self, key: &K) -> PyResult<V> {
        key.validate_key()?;
        self.lock()?
            .entries
            .get(&Key(key.clone()))
            .cloned()
            .ok_or_else(|| PyError::new(ErrorKind::KeyError, "key not found"))
    }

    pub fn get_or(&self, key: &K, default: V) -> PyResult<V> {
        Ok(self.lookup(key)?.unwrap_or(default))
    }

    pub fn lookup(&self, key: &K) -> PyResult<Option<V>> {
        key.validate_key()?;
        Ok(self.lock()?.entries.get(&Key(key.clone())).cloned())
    }

    pub fn snapshot(&self) -> PyResult<Vec<(K, V)>> {
        Ok(self
            .lock()?
            .entries
            .iter()
            .map(|(key, value)| (key.0.clone(), value.clone()))
            .collect())
    }

    pub fn copy(&self) -> PyResult<Self> {
        Self::from_pairs(self.snapshot()?)
    }

    pub fn update(&self, other: &Self) -> PyResult<()> {
        for (key, value) in other.snapshot()? {
            self.set(key, value)?;
        }
        Ok(())
    }

    pub fn pop(&self, key: &K) -> PyResult<V> {
        key.validate_key()?;
        let mut scalar = self.lock()?;
        if scalar.graph_ready && scalar.graph.is_none() {
            let (removed_key, value) = scalar
                .entries
                .shift_remove_entry(&Key(key.clone()))
                .ok_or_else(|| PyError::new(ErrorKind::KeyError, "key not found"))?;
            scalar.version = scalar.version.wrapping_add(1);
            drop(scalar);
            drop(removed_key);
            return Ok(value);
        }
        drop(scalar);
        let graph = crate::graph::mutation_guard()?;
        let mut storage = self.lock()?;
        let (removed_key, value) = storage
            .entries
            .shift_remove_entry(&Key(key.clone()))
            .ok_or_else(|| PyError::new(ErrorKind::KeyError, "key not found"))?;
        storage.version = storage.version.wrapping_add(1);
        drop(storage);
        drop(graph);
        drop(removed_key);
        Ok(value)
    }

    pub fn keys(&self) -> PyResult<Vec<K>> {
        Ok(self
            .lock()?
            .entries
            .keys()
            .map(|key| key.0.clone())
            .collect())
    }

    pub fn values(&self) -> PyResult<Vec<V>> {
        Ok(self.lock()?.entries.values().cloned().collect())
    }

    pub fn iter(&self) -> PyResult<DictIter<K, V>> {
        let version = self.lock()?.version;
        Ok(DictIter {
            dictionary: self.clone(),
            version,
            index: 0,
            finished: false,
        })
    }
}

pub struct DictIter<K, V> {
    dictionary: Dict<K, V>,
    version: u64,
    index: usize,
    finished: bool,
}

impl<K: PyKey + PyGraph, V: Clone + PyGraph> Dict<K, V> {
    /// Construct a fresh, graph-free literal before publishing its shared
    /// storage. The compiler calls this for exact scalar key and value types.
    #[doc(hidden)]
    pub fn from_scalar_literal<const N: usize>(pairs: [(K, V); N]) -> PyResult<Self> {
        if K::MAY_REACH || V::MAY_REACH {
            return Self::from_pairs(Vec::from(pairs))?.graph_checked();
        }
        let mut entries = IndexMap::with_capacity(N);
        for (key, value) in pairs {
            key.validate_key()?;
            entries.insert(Key(key), value);
        }
        Ok(Self {
            storage: Arc::new(Mutex::new(DictStorage {
                version: entries.len() as u64,
                entries,
                validator: None,
                graph: None,
                graph_ready: true,
            })),
        })
    }

    pub fn graph_checked(&self) -> PyResult<Self> {
        self.graph_check()?;
        Ok(self.clone())
    }
}
impl<K: PyKey + PyGraph, V: Clone + PyGraph> PyGraph for Dict<K, V> {
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        crate::graph::visit(GraphId(Arc::as_ptr(&self.storage) as usize), target, || {
            let storage = self.lock()?;
            for (key, value) in &storage.entries {
                if key.0.reaches(target)? || value.reaches(target)? {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }
    fn graph_check(&self) -> PyResult<()> {
        if !K::MAY_REACH && !V::MAY_REACH {
            let mut storage = self.lock()?;
            storage.graph = None;
            storage.graph_ready = true;
            return Ok(());
        }
        if self.lock()?.graph_ready {
            return Ok(());
        }
        let _graph = crate::graph::mutation_guard()?;
        let mut storage = self.lock()?;
        storage.graph = Some((K::reaches, V::reaches));
        let target = GraphId(Arc::as_ptr(&self.storage) as usize);
        for (key, value) in &storage.entries {
            crate::graph::reject_cycle(key.0.reaches(target)? || value.reaches(target)?)?;
        }
        storage.graph_ready = true;
        Ok(())
    }
}

impl<K: PyKey, V> Iterator for DictIter<K, V> {
    type Item = PyResult<K>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        let storage = match self.dictionary.lock() {
            Ok(storage) => storage,
            Err(error) => {
                self.finished = true;
                return Some(Err(error));
            }
        };
        if storage.version != self.version {
            self.finished = true;
            return Some(Err(PyError::runtime("dictionary changed during iteration")));
        }
        match storage.entries.get_index(self.index) {
            Some((key, _)) => {
                self.index += 1;
                Some(Ok(key.0.clone()))
            }
            None => {
                self.finished = true;
                None
            }
        }
    }
}

#[derive(Debug)]
struct SetStorage<T> {
    values: IndexSet<Key<T>>,
    validator: Option<fn(&T) -> PyResult<()>>,
    graph: Option<fn(&T, GraphId) -> PyResult<bool>>,
    graph_ready: bool,
}
impl<T> Deref for SetStorage<T> {
    type Target = IndexSet<Key<T>>;
    fn deref(&self) -> &Self::Target {
        &self.values
    }
}
impl<T> DerefMut for SetStorage<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.values
    }
}

#[derive(Debug)]
pub struct Set<T> {
    values: Arc<Mutex<SetStorage<T>>>,
}

impl<T> Clone for Set<T> {
    fn clone(&self) -> Self {
        Self {
            values: Arc::clone(&self.values),
        }
    }
}

impl<T: PyKey> Default for Set<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: PyKey> Set<T> {
    pub fn new() -> Self {
        Self {
            values: Arc::new(Mutex::new(SetStorage {
                values: IndexSet::new(),
                validator: None,
                graph: None,
                graph_ready: false,
            })),
        }
    }

    pub fn from_vec(values: Vec<T>) -> PyResult<Self> {
        let set = Self::new();
        for value in values {
            set.add(value)?;
        }
        Ok(set)
    }

    fn lock(&self) -> PyResult<MutexGuard<'_, SetStorage<T>>> {
        self.values
            .lock()
            .map_err(|_| PyError::runtime("set storage was poisoned by an internal failure"))
    }

    pub fn len(&self) -> PyResult<i64> {
        i64::try_from(self.lock()?.len()).map_err(|_| PyError::overflow())
    }

    pub fn is_empty(&self) -> PyResult<bool> {
        Ok(self.lock()?.is_empty())
    }

    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.values, &other.values)
    }

    pub fn add(&self, value: T) -> PyResult<()> {
        value.validate_key()?;
        let mut scalar = self.lock()?;
        if scalar.graph_ready && scalar.graph.is_none() {
            if let Some(validate) = scalar.validator {
                drop(scalar);
                validate(&value)?;
                scalar = self.lock()?;
            }
            scalar.insert(Key(value));
            return Ok(());
        }
        drop(scalar);
        let _graph = crate::graph::checked_mutation(
            || {
                let validator = self.lock()?.validator;
                if let Some(validate) = validator {
                    validate(&value)?;
                    Ok(true)
                } else {
                    Ok(false)
                }
            },
            || Ok(self.lock()?.validator.is_some()),
        )?;
        let trace = self.lock()?.graph;
        if let Some(trace) = trace {
            crate::graph::reject_cycle(trace(
                &value,
                GraphId(Arc::as_ptr(&self.values) as usize),
            )?)?;
        }
        self.lock()?.insert(Key(value));
        Ok(())
    }

    pub fn contains(&self, value: &T) -> PyResult<bool> {
        value.validate_key()?;
        Ok(self.lock()?.contains(&Key(value.clone())))
    }

    pub fn discard(&self, value: &T) -> PyResult<()> {
        value.validate_key()?;
        let mut scalar = self.lock()?;
        if scalar.graph_ready && scalar.graph.is_none() {
            let removed = scalar
                .get_index_of(&Key(value.clone()))
                .and_then(|index| scalar.shift_remove_index(index));
            drop(scalar);
            drop(removed);
            return Ok(());
        }
        drop(scalar);
        let graph = crate::graph::mutation_guard()?;
        let removed = {
            let mut storage = self.lock()?;
            storage
                .get_index_of(&Key(value.clone()))
                .and_then(|index| storage.shift_remove_index(index))
        };
        drop(graph);
        drop(removed);
        Ok(())
    }

    pub fn remove(&self, value: &T) -> PyResult<()> {
        value.validate_key()?;
        let mut scalar = self.lock()?;
        if scalar.graph_ready && scalar.graph.is_none() {
            let removed = scalar
                .get_index_of(&Key(value.clone()))
                .and_then(|index| scalar.shift_remove_index(index));
            drop(scalar);
            if removed.is_none() {
                return Err(PyError::new(ErrorKind::KeyError, "value not found in set"));
            }
            drop(removed);
            return Ok(());
        }
        drop(scalar);
        let graph = crate::graph::mutation_guard()?;
        let removed = {
            let mut storage = self.lock()?;
            storage
                .get_index_of(&Key(value.clone()))
                .and_then(|index| storage.shift_remove_index(index))
        };
        drop(graph);
        if removed.is_none() {
            return Err(PyError::new(ErrorKind::KeyError, "value not found in set"));
        }
        Ok(())
    }

    pub fn clear(&self) -> PyResult<()> {
        let mut scalar = self.lock()?;
        if scalar.graph_ready && scalar.graph.is_none() {
            let previous = std::mem::take(&mut scalar.values);
            drop(scalar);
            drop(previous);
            return Ok(());
        }
        drop(scalar);
        let graph = crate::graph::mutation_guard()?;
        let previous = std::mem::take(&mut self.lock()?.values);
        drop(graph);
        drop(previous);
        Ok(())
    }
}

impl<T: PyKey + PyTransfer> PyTransfer for Set<T> {
    const ALWAYS_TRANSFERABLE: bool = T::ALWAYS_TRANSFERABLE;
    fn ensure_transferable(&self) -> PyResult<()> {
        if Self::ALWAYS_TRANSFERABLE {
            return Ok(());
        }
        crate::transfer::visit(Arc::as_ptr(&self.values) as usize, || {
            let values = {
                let _graph = crate::graph::mutation_guard()?;
                let mut storage = self.lock()?;
                storage.validator = if T::ALWAYS_TRANSFERABLE {
                    None
                } else {
                    Some(T::ensure_transferable)
                };
                storage
                    .values
                    .iter()
                    .map(|key| key.0.clone())
                    .collect::<Vec<_>>()
            };
            for value in values {
                value.ensure_transferable()?;
            }
            Ok(())
        })
    }
}

impl<T: PyKey> Set<T> {
    pub fn snapshot(&self) -> PyResult<Vec<T>> {
        Ok(self.lock()?.iter().map(|key| key.0.clone()).collect())
    }

    pub fn copy(&self) -> PyResult<Self> {
        Self::from_vec(self.snapshot()?)
    }

    pub fn iter(&self) -> PyResult<SetIter<T>> {
        let expected_length = self.lock()?.len();
        Ok(SetIter {
            set: self.clone(),
            expected_length,
            index: 0,
            finished: false,
        })
    }

    pub fn union(&self, other: &Self) -> PyResult<Self> {
        let mut values = self.snapshot()?;
        values.extend(other.snapshot()?);
        Self::from_vec(values)
    }

    pub fn intersection(&self, other: &Self) -> PyResult<Self> {
        let mut values = Vec::new();
        for value in self.snapshot()? {
            if other.contains(&value)? {
                values.push(value);
            }
        }
        Self::from_vec(values)
    }

    pub fn difference(&self, other: &Self) -> PyResult<Self> {
        let mut values = Vec::new();
        for value in self.snapshot()? {
            if !other.contains(&value)? {
                values.push(value);
            }
        }
        Self::from_vec(values)
    }

    pub fn symmetric_difference(&self, other: &Self) -> PyResult<Self> {
        self.difference(other)?.union(&other.difference(self)?)
    }

    pub fn is_subset(&self, other: &Self) -> PyResult<bool> {
        for value in self.snapshot()? {
            if !other.contains(&value)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn is_superset(&self, other: &Self) -> PyResult<bool> {
        other.is_subset(self)
    }
}

pub struct SetIter<T> {
    set: Set<T>,
    expected_length: usize,
    index: usize,
    finished: bool,
}

impl<T: PyKey + PyGraph> Set<T> {
    pub fn graph_checked(&self) -> PyResult<Self> {
        self.graph_check()?;
        Ok(self.clone())
    }
}
impl<T: PyKey + PyGraph> PyGraph for Set<T> {
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        crate::graph::visit(GraphId(Arc::as_ptr(&self.values) as usize), target, || {
            let storage = self.lock()?;
            for value in &storage.values {
                if value.0.reaches(target)? {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }
    fn graph_check(&self) -> PyResult<()> {
        if !T::MAY_REACH {
            let mut storage = self.lock()?;
            storage.graph = None;
            storage.graph_ready = true;
            return Ok(());
        }
        if self.lock()?.graph_ready {
            return Ok(());
        }
        let _graph = crate::graph::mutation_guard()?;
        let mut storage = self.lock()?;
        storage.graph = Some(T::reaches);
        let target = GraphId(Arc::as_ptr(&self.values) as usize);
        for value in &storage.values {
            crate::graph::reject_cycle(value.0.reaches(target)?)?;
        }
        storage.graph_ready = true;
        Ok(())
    }
}

impl<T: PyKey> Iterator for SetIter<T> {
    type Item = PyResult<T>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        let values = match self.set.lock() {
            Ok(values) => values,
            Err(error) => {
                self.finished = true;
                return Some(Err(error));
            }
        };
        if values.len() != self.expected_length {
            self.finished = true;
            return Some(Err(PyError::runtime("set changed size during iteration")));
        }
        let value = values.get_index(self.index).map(|key| key.0.clone());
        if value.is_none() {
            self.finished = true;
        } else {
            self.index += 1;
        }
        value.map(Ok)
    }
}
