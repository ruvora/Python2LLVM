use std::cmp::Ordering;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::{
    PyCompare, PyDisplay, PyEq, PyError, PyIdentity, PyKey, PyResult, PyTruth, normalize_index,
    slice_positions,
};

/// An immutable tuple whose arity is known at runtime. Element storage stays
/// native and typed; heterogeneous tuples use the compiler's finite union.
#[derive(Clone, Debug)]
pub struct PyTuple<T> {
    values: Arc<Vec<T>>,
    identity: Arc<()>,
}

impl<T> PyTuple<T> {
    pub fn from_vec(values: Vec<T>) -> Self {
        Self {
            values: Arc::new(values),
            identity: Arc::new(()),
        }
    }
    pub(crate) fn from_vec_identity(values: Vec<T>, identity: Arc<()>) -> Self {
        Self {
            values: Arc::new(values),
            identity,
        }
    }
    pub(crate) fn identity_token(&self) -> Arc<()> {
        self.identity.clone()
    }
    pub fn len(&self) -> PyResult<i64> {
        Ok(self.values.len() as i64)
    }
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.identity, &other.identity)
    }
    pub fn values(&self) -> &[T] {
        &self.values
    }
    pub fn map_values<U>(
        &self,
        mut convert: impl FnMut(&T) -> PyResult<U>,
    ) -> PyResult<PyTuple<U>> {
        let values = self
            .values
            .iter()
            .map(&mut convert)
            .collect::<PyResult<Vec<_>>>()?;
        Ok(PyTuple {
            values: Arc::new(values),
            identity: self.identity.clone(),
        })
    }
}
impl<T: Clone> PyTuple<T> {
    pub fn get(&self, index: i64) -> PyResult<T> {
        Ok(self.values[normalize_index(index, self.values.len())?].clone())
    }
    pub fn iter(&self) -> TupleIter<T> {
        TupleIter {
            values: self.clone(),
            index: 0,
        }
    }
    pub fn slice(
        &self,
        lower: Option<i64>,
        upper: Option<i64>,
        step: Option<i64>,
    ) -> PyResult<Self> {
        Ok(Self::from_vec(
            slice_positions(self.values.len(), lower, upper, step)?
                .into_iter()
                .map(|index| self.values[index].clone())
                .collect(),
        ))
    }
    pub fn concat(&self, other: &Self) -> Self {
        Self::from_vec(
            self.values
                .iter()
                .chain(other.values.iter())
                .cloned()
                .collect(),
        )
    }
    pub fn repeat(&self, count: i64) -> PyResult<Self> {
        let count = usize::try_from(count.max(0)).map_err(|_| PyError::overflow())?;
        let length = self
            .values
            .len()
            .checked_mul(count)
            .ok_or_else(PyError::overflow)?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(length)
            .map_err(|_| PyError::overflow())?;
        for _ in 0..count {
            output.extend(self.values.iter().cloned());
        }
        Ok(Self::from_vec(output))
    }
}
impl<T: PyEq> PyTuple<T> {
    pub fn contains(&self, needle: &T) -> PyResult<bool> {
        for value in self.values.iter() {
            if crate::container_equal(value, needle)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
pub struct TupleIter<T> {
    values: PyTuple<T>,
    index: usize,
}
impl<T: Clone> crate::PyIterable for PyTuple<T> {
    type Item = T;
    type Iter = TupleIter<T>;
    fn py_iter(&self) -> PyResult<Self::Iter> {
        Ok(self.iter())
    }
}
impl<T: Clone> Iterator for TupleIter<T> {
    type Item = PyResult<T>;
    fn next(&mut self) -> Option<Self::Item> {
        let value = self.values.values.get(self.index)?.clone();
        self.index += 1;
        Some(Ok(value))
    }
}
impl<T: PyDisplay> PyDisplay for PyTuple<T> {
    fn py_repr(&self) -> PyResult<String> {
        let mut text = self
            .values
            .iter()
            .map(PyDisplay::py_repr)
            .collect::<PyResult<Vec<_>>>()?
            .join(", ");
        if self.values.len() == 1 {
            text.push(',');
        }
        Ok(format!("({text})"))
    }
}
impl<T> PyTruth for PyTuple<T> {
    fn truthy(&self) -> PyResult<bool> {
        Ok(!self.values.is_empty())
    }
}
impl<T: PyEq> PyEq for PyTuple<T> {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        if self.is(other) {
            return Ok(true);
        }
        if self.values.len() != other.values.len() {
            return Ok(false);
        }
        for (left, right) in self.values.iter().zip(other.values.iter()) {
            if !crate::container_equal(left, right)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
impl<T: PyCompare> PyCompare for PyTuple<T> {
    fn py_cmp(&self, other: &Self) -> PyResult<Option<Ordering>> {
        for (left, right) in self.values.iter().zip(other.values.iter()) {
            if crate::container_equal(left, right)? {
                continue;
            }
            return left.py_cmp(right);
        }
        Ok(Some(self.values.len().cmp(&other.values.len())))
    }
}
impl<T> PyIdentity for PyTuple<T> {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        Ok(self.is(other))
    }
    fn object_identity(&self) -> Option<usize> {
        Some(Arc::as_ptr(&self.identity) as usize)
    }
}
impl<T: PyKey> PyKey for PyTuple<T> {
    const CANONICAL_HASH: bool = true;
    fn key_eq(&self, other: &Self) -> bool {
        self.is(other)
            || self.values.len() == other.values.len()
                && self
                    .values
                    .iter()
                    .zip(other.values.iter())
                    .all(|(left, right)| left.key_eq(right))
    }
    fn key_hash(&self) -> u64 {
        let mut state = std::collections::hash_map::DefaultHasher::new();
        state.write_u8(4);
        for value in self.values.iter() {
            value.key_hash().hash(&mut state);
        }
        state.finish()
    }
    #[inline]
    fn hash_into<H: Hasher>(&self, state: &mut H) {
        state.write_u8(4);
        state.write_usize(self.values.len());
        for value in self.values.iter() {
            value.hash_into(state);
        }
    }
    fn validate_key(&self) -> PyResult<()> {
        for value in self.values.iter() {
            value.validate_key()?;
        }
        Ok(())
    }
}
impl<T: crate::PyTransfer> crate::PyTransfer for PyTuple<T> {
    const ALWAYS_TRANSFERABLE: bool = T::ALWAYS_TRANSFERABLE;
    fn ensure_transferable(&self) -> PyResult<()> {
        for value in self.values.iter() {
            value.ensure_transferable()?;
        }
        Ok(())
    }
}
impl<T: crate::PyGraph> crate::PyGraph for PyTuple<T> {
    const MAY_REACH: bool = T::MAY_REACH;
    fn reaches(&self, target: crate::GraphId) -> PyResult<bool> {
        for value in self.values.iter() {
            if value.reaches(target)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dynamic_slices_are_immutable_and_preserve_nested_aliases() {
        let shared = crate::List::from_vec(vec![1_i64]);
        let tuple = PyTuple::from_vec(vec![shared.clone(), crate::List::from_vec(vec![2])]);
        let reversed = tuple.slice(None, None, Some(-1)).unwrap();
        shared.append(3).unwrap();
        assert_eq!(reversed.py_repr().unwrap(), "([2], [1, 3])");
        assert!(!reversed.is(&tuple));
        assert_eq!(tuple.slice(Some(8), None, None).unwrap().len().unwrap(), 0);
        assert!(tuple.slice(None, None, Some(0)).is_err());
    }
}
