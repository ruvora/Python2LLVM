use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::{ErrorKind, GraphId, OwnedList, PyError, PyGraph, PyResult, PyTransfer};

#[derive(Debug)]
struct ListStorage<T> {
    values: Vec<T>,
    validator: Option<fn(&T) -> PyResult<()>>,
    graph: Option<fn(&T, GraphId) -> PyResult<bool>>,
    graph_ready: bool,
}
impl<T> Deref for ListStorage<T> {
    type Target = Vec<T>;
    fn deref(&self) -> &Self::Target {
        &self.values
    }
}
impl<T> DerefMut for ListStorage<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.values
    }
}

#[derive(Debug)]
pub struct List<T> {
    values: Arc<Mutex<ListStorage<T>>>,
}

impl<T> Clone for List<T> {
    fn clone(&self) -> Self {
        Self {
            values: Arc::clone(&self.values),
        }
    }
}

impl<T> Default for List<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> List<T> {
    pub fn new() -> Self {
        Self::from_vec(Vec::new())
    }

    pub fn from_vec(values: Vec<T>) -> Self {
        Self {
            values: Arc::new(Mutex::new(ListStorage {
                values,
                validator: None,
                graph: None,
                graph_ready: false,
            })),
        }
    }

    fn lock(&self) -> PyResult<MutexGuard<'_, ListStorage<T>>> {
        self.values
            .lock()
            .map_err(|_| PyError::runtime("list storage was poisoned by an internal failure"))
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

    pub fn append(&self, value: T) -> PyResult<()> {
        let mut scalar = self.lock()?;
        if scalar.graph_ready && scalar.graph.is_none() {
            if let Some(validate) = scalar.validator {
                drop(scalar);
                validate(&value)?;
                scalar = self.lock()?;
            }
            scalar.push(value);
            return Ok(());
        }
        drop(scalar);
        let graph = self.mutation_for(&[&value])?;
        self.check_edges(&[&value])?;
        self.lock()?.push(value);
        drop(graph);
        Ok(())
    }

    pub fn set(&self, index: i64, value: T) -> PyResult<()> {
        let mut scalar = self.lock()?;
        if scalar.graph_ready && scalar.graph.is_none() {
            if let Some(validate) = scalar.validator {
                drop(scalar);
                validate(&value)?;
                scalar = self.lock()?;
            }
            let index = normalize_index(index, scalar.len())?;
            let previous = std::mem::replace(&mut scalar[index], value);
            drop(scalar);
            drop(previous);
            return Ok(());
        }
        drop(scalar);
        let graph = self.mutation_for(&[&value])?;
        let index = normalize_index(index, self.lock()?.len())?;
        self.check_edges(&[&value])?;
        let mut values = self.lock()?;
        let previous = std::mem::replace(&mut values[index], value);
        drop(values);
        drop(graph);
        drop(previous);
        Ok(())
    }

    pub fn pop(&self, index: Option<i64>) -> PyResult<T> {
        let mut scalar = self.lock()?;
        if scalar.graph_ready && scalar.graph.is_none() {
            let index = normalize_index(index.unwrap_or(-1), scalar.len())?;
            return Ok(scalar.remove(index));
        }
        drop(scalar);
        let _graph = crate::graph::mutation_guard()?;
        let mut values = self.lock()?;
        let index = normalize_index(index.unwrap_or(-1), values.len())?;
        Ok(values.remove(index))
    }

    pub fn insert(&self, index: i64, value: T) -> PyResult<()> {
        let mut scalar = self.lock()?;
        if scalar.graph_ready && scalar.graph.is_none() {
            if let Some(validate) = scalar.validator {
                drop(scalar);
                validate(&value)?;
                scalar = self.lock()?;
            }
            let length = scalar.len() as i128;
            let index = if index < 0 {
                (length + index as i128).clamp(0, length)
            } else {
                (index as i128).min(length)
            };
            scalar.insert(index as usize, value);
            return Ok(());
        }
        drop(scalar);
        let _graph = self.mutation_for(&[&value])?;
        self.check_edges(&[&value])?;
        let mut values = self.lock()?;
        let length = values.len() as i128;
        let index = if index < 0 {
            (length + index as i128).clamp(0, length)
        } else {
            (index as i128).min(length)
        };
        values.insert(index as usize, value);
        Ok(())
    }

    pub fn delete(&self, index: i64) -> PyResult<()> {
        self.pop(Some(index))?;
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

    pub fn reverse(&self) -> PyResult<()> {
        let mut scalar = self.lock()?;
        if scalar.graph_ready && scalar.graph.is_none() {
            scalar.reverse();
            return Ok(());
        }
        drop(scalar);
        let _graph = crate::graph::mutation_guard()?;
        self.lock()?.reverse();
        Ok(())
    }

    fn mutation_for(&self, values: &[&T]) -> PyResult<crate::graph::MutationGuard> {
        crate::graph::checked_mutation(
            || {
                let validator = self.lock()?.validator;
                if let Some(validate) = validator {
                    for value in values {
                        validate(value)?;
                    }
                    Ok(true)
                } else {
                    Ok(false)
                }
            },
            || Ok(self.lock()?.validator.is_some()),
        )
    }
    fn check_edges(&self, values: &[&T]) -> PyResult<()> {
        let trace = self.lock()?.graph;
        if let Some(trace) = trace {
            for value in values {
                crate::graph::reject_cycle(trace(
                    value,
                    GraphId(Arc::as_ptr(&self.values) as usize),
                )?)?;
            }
        }
        Ok(())
    }
}

impl<T: Clone> List<T> {
    /// Compiler-selected iteration after all possible writers have joined.
    ///
    /// The lowering proves that the loop body cannot access this list, invoke
    /// callbacks, or suspend. Ordinary Python iteration must keep using `iter`
    /// so that mutation and concurrent access retain their existing semantics.
    #[inline]
    pub fn locked_iter(&self) -> PyResult<LockedListIter<'_, T>> {
        Ok(LockedListIter {
            values: self.lock()?,
            index: 0,
        })
    }

    pub fn get(&self, index: i64) -> PyResult<T> {
        let values = self.lock()?;
        let index = normalize_index(index, values.len())?;
        Ok(values[index].clone())
    }

    pub fn snapshot(&self) -> PyResult<Vec<T>> {
        Ok(self.lock()?.values.clone())
    }

    pub fn copy(&self) -> PyResult<Self> {
        Ok(Self::from_vec(self.snapshot()?))
    }

    pub fn extend(&self, other: &Self) -> PyResult<()> {
        // Taking the snapshot before locking the receiver handles a.extend(a).
        let added = other.snapshot()?;
        let mut scalar = self.lock()?;
        if scalar.graph_ready && scalar.graph.is_none() {
            if let Some(validate) = scalar.validator {
                drop(scalar);
                for value in &added {
                    validate(value)?;
                }
                scalar = self.lock()?;
            }
            scalar.extend(added);
            return Ok(());
        }
        drop(scalar);
        let incoming = added.iter().collect::<Vec<_>>();
        let graph = self.mutation_for(&incoming)?;
        self.check_edges(&incoming)?;
        self.lock()?.extend(added);
        drop(graph);
        Ok(())
    }

    pub fn concat(&self, other: &Self) -> PyResult<Self> {
        let mut values = self.snapshot()?;
        values.extend(other.snapshot()?);
        Ok(Self::from_vec(values))
    }

    pub fn repeat(&self, count: i64) -> PyResult<Self> {
        let values = self.lock()?;
        Ok(Self::from_vec(Self::repeated_values(&values, count)?))
    }

    pub fn repeat_in_place(&self, count: i64) -> PyResult<()> {
        let mut scalar = self.lock()?;
        if scalar.graph_ready && scalar.graph.is_none() {
            let repeated = Self::repeated_values(&scalar, count)?;
            let previous = std::mem::replace(&mut scalar.values, repeated);
            drop(scalar);
            drop(previous);
            return Ok(());
        }
        drop(scalar);
        let graph = crate::graph::mutation_guard()?;
        let mut values = self.lock()?;
        let repeated = Self::repeated_values(&values, count)?;
        let previous = std::mem::replace(&mut values.values, repeated);
        drop(values);
        drop(graph);
        drop(previous);
        Ok(())
    }

    fn repeated_values(source: &[T], count: i64) -> PyResult<Vec<T>> {
        if count <= 0 || source.is_empty() {
            return Ok(Vec::new());
        }
        let count = usize::try_from(count).map_err(|_| PyError::overflow())?;
        let capacity = source
            .len()
            .checked_mul(count)
            .ok_or_else(PyError::overflow)?;
        let mut result = Vec::new();
        result
            .try_reserve(capacity)
            .map_err(|error| PyError::runtime(format!("cannot allocate repeated list: {error}")))?;
        for _ in 0..count {
            result.extend_from_slice(source);
        }
        Ok(result)
    }

    pub fn slice(
        &self,
        start: Option<i64>,
        stop: Option<i64>,
        step: Option<i64>,
    ) -> PyResult<Self> {
        let values = self.lock()?;
        let indices = slice_indices(values.len(), start, stop, step)?;
        Ok(Self::from_vec(
            indices.map(|index| values[index].clone()).collect(),
        ))
    }

    pub fn iter(&self) -> ListIter<T> {
        ListIter {
            list: self.clone(),
            index: 0,
            finished: false,
        }
    }
}

impl<T: Clone + PyTransfer> PyTransfer for List<T> {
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
                storage.values.clone()
            };
            for value in values {
                value.ensure_transferable()?;
            }
            Ok(())
        })
    }
}

impl<T: Clone + PyGraph> List<T> {
    /// Compiler-only append phase for a proven closed, finite integer writer.
    /// The backing Vec is moved, never copied, while its storage remains locked.
    /// The guard restores it before unlocking on normal return or Python error.
    /// Unproven runtime metadata keeps the ordinary shared-list operations.
    pub fn append_batch(&self) -> PyResult<ListAppendBatch<'_, T>> {
        let mut guard = self.lock()?;
        if !T::MAY_REACH {
            // The same scalar initialization as graph_check, under this guard.
            guard.graph = None;
            guard.graph_ready = true;
        }
        if !T::MAY_REACH && guard.graph_ready && guard.graph.is_none() && guard.validator.is_none()
        {
            let values = OwnedList::from_vec(std::mem::take(&mut guard.values));
            Ok(ListAppendBatch {
                state: AppendBatchState::Locked {
                    guard,
                    values: Some(values),
                },
            })
        } else {
            drop(guard);
            Ok(ListAppendBatch {
                state: AppendBatchState::Shared(self),
            })
        }
    }

    pub fn graph_checked(&self) -> PyResult<Self> {
        self.graph_check()?;
        Ok(self.clone())
    }
}

/// A private representation adapter for compiler-proven append-only workers.
/// Source list identity is not observable inside such workers. This is not a
/// general-purpose lock-coarsening API for arbitrary Python calls or iterators.
pub struct ListAppendBatch<'a, T> {
    state: AppendBatchState<'a, T>,
}
enum AppendBatchState<'a, T> {
    Locked {
        guard: MutexGuard<'a, ListStorage<T>>,
        values: Option<OwnedList<T>>,
    },
    Shared(&'a List<T>),
}
impl<T: Clone> crate::ListBorrowSource<T> for ListAppendBatch<'_, T> {
    fn borrow_list(&self) -> crate::ListBorrow<'_, T> {
        match &self.state {
            AppendBatchState::Locked { values, .. } => crate::ListBorrow::Owned(
                values
                    .as_ref()
                    .expect("append batch values are present until drop"),
            ),
            AppendBatchState::Shared(list) => crate::ListBorrow::Shared((*list).clone()),
        }
    }
}
impl<T> Drop for ListAppendBatch<'_, T> {
    fn drop(&mut self) {
        if let AppendBatchState::Locked { guard, values } = &mut self.state {
            if let Some(values) = values.take() {
                guard.values = values.into_vec();
            }
        }
    }
}
impl<T: Clone + PyGraph> PyGraph for List<T> {
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        crate::graph::visit(GraphId(Arc::as_ptr(&self.values) as usize), target, || {
            self.lock()?.values.reaches(target)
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
        {
            let mut storage = self.lock()?;
            storage.graph = Some(T::reaches);
            for value in &storage.values {
                crate::graph::reject_cycle(
                    value.reaches(GraphId(Arc::as_ptr(&self.values) as usize))?,
                )?;
            }
            storage.graph_ready = true;
        }
        Ok(())
    }
}

impl<T: crate::PyEq + Clone> List<T> {
    pub fn contains(&self, needle: &T) -> PyResult<bool> {
        for value in self.iter() {
            if crate::container_equal(&value?, needle)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn count(&self, needle: &T) -> PyResult<i64> {
        let mut count = 0_i64;
        for value in self.iter() {
            if crate::container_equal(&value?, needle)? {
                count = count.checked_add(1).ok_or_else(PyError::overflow)?;
            }
        }
        Ok(count)
    }

    pub fn index(&self, needle: &T) -> PyResult<i64> {
        for (index, value) in self.iter().enumerate() {
            if crate::container_equal(&value?, needle)? {
                return i64::try_from(index).map_err(|_| PyError::overflow());
            }
        }
        Err(PyError::new(ErrorKind::ValueError, "value is not in list"))
    }

    pub fn remove(&self, needle: &T) -> PyResult<()> {
        let index = self.index(needle)?;
        self.delete(index)
    }
}

pub struct ListIter<T> {
    list: List<T>,
    index: usize,
    finished: bool,
}

/// A borrowed read phase whose guard is dropped on exhaustion, break, return,
/// or error by the generated for-loop scope. It never copies the backing Vec.
pub struct LockedListIter<'a, T> {
    values: MutexGuard<'a, ListStorage<T>>,
    index: usize,
}

impl<T: Clone> Iterator for LockedListIter<'_, T> {
    type Item = PyResult<T>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let value = self.values.get(self.index)?.clone();
        self.index += 1;
        Some(Ok(value))
    }
}

impl<T: Clone> Iterator for ListIter<T> {
    type Item = PyResult<T>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        let values = match self.list.lock() {
            Ok(values) => values,
            Err(error) => {
                self.finished = true;
                return Some(Err(error));
            }
        };
        let value = values.get(self.index).cloned();
        if value.is_some() {
            self.index += 1;
        } else {
            self.finished = true;
        }
        value.map(Ok)
    }
}

#[inline(always)]
pub fn normalize_index(index: i64, length: usize) -> PyResult<usize> {
    let length = length as i128;
    let index = if index < 0 {
        length + index as i128
    } else {
        index as i128
    };
    if index < 0 || index >= length {
        return Err(index_out_of_range());
    }
    Ok(index as usize)
}

#[cold]
#[inline(never)]
fn index_out_of_range() -> PyError {
    PyError::new(ErrorKind::IndexError, "index out of range")
}

pub struct SliceIndices {
    current: i128,
    stop: i128,
    step: i128,
}

impl Iterator for SliceIndices {
    type Item = usize;

    fn size_hint(&self) -> (usize, Option<usize>) {
        let distance = if self.step > 0 {
            self.stop - self.current
        } else {
            self.current - self.stop
        };
        let length = if distance <= 0 {
            0
        } else {
            ((distance - 1) / self.step.abs() + 1) as usize
        };
        (length, Some(length))
    }

    fn count(self) -> usize {
        self.size_hint().0
    }

    fn next(&mut self) -> Option<Self::Item> {
        if (self.step > 0 && self.current >= self.stop)
            || (self.step < 0 && self.current <= self.stop)
        {
            return None;
        }
        let index = self.current as usize;
        self.current += self.step;
        Some(index)
    }
}

impl ExactSizeIterator for SliceIndices {}

pub fn slice_indices(
    length: usize,
    start: Option<i64>,
    stop: Option<i64>,
    step: Option<i64>,
) -> PyResult<SliceIndices> {
    let step = step.unwrap_or(1) as i128;
    if step == 0 {
        return Err(PyError::new(
            ErrorKind::ValueError,
            "slice step cannot be zero",
        ));
    }
    let length = length as i128;
    let lower = if step < 0 { -1 } else { 0 };
    let upper = if step < 0 { length - 1 } else { length };
    let bound = |index: i64| {
        let index = index as i128;
        let adjusted = if index < 0 { index + length } else { index };
        adjusted.clamp(lower, upper)
    };
    let current = start
        .map(bound)
        .unwrap_or(if step < 0 { upper } else { lower });
    let stop = stop
        .map(bound)
        .unwrap_or(if step < 0 { lower } else { upper });
    Ok(SliceIndices {
        current,
        stop,
        step,
    })
}

pub fn slice_positions(
    length: usize,
    start: Option<i64>,
    stop: Option<i64>,
    step: Option<i64>,
) -> PyResult<Vec<usize>> {
    Ok(slice_indices(length, start, stop, step)?.collect())
}
