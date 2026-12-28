use crate::{
    ErrorKind, List, PyDisplay, PyError, PyResult, PyTruth, normalize_index, slice_positions,
};
use std::cell::RefCell;

/// Selected only after the compiler proves no handle escapes this place.
/// Storage is released with its stack frame and needs no handle refcount/lock.
pub struct OwnedList<T> {
    values: RefCell<Vec<T>>,
}
impl<T> OwnedList<T> {
    pub fn from_vec(values: Vec<T>) -> Self {
        Self {
            values: RefCell::new(values),
        }
    }
    pub(crate) fn into_vec(self) -> Vec<T> {
        self.values.into_inner()
    }
    /// Publish the uniquely owned buffer under the shared list ABI.
    pub fn into_list(self) -> List<T> {
        List::from_vec(self.into_vec())
    }
    #[inline]
    pub fn len(&self) -> PyResult<i64> {
        Ok(self.values.borrow().len() as i64)
    }
    #[inline]
    pub fn append(&self, value: T) -> PyResult<()> {
        self.values.borrow_mut().push(value);
        Ok(())
    }
    pub fn clear(&self) -> PyResult<()> {
        self.values.borrow_mut().clear();
        Ok(())
    }
    #[inline]
    pub fn set(&self, index: i64, value: T) -> PyResult<()> {
        let mut values = self.values.borrow_mut();
        let index = normalize_index(index, values.len())?;
        values[index] = value;
        Ok(())
    }
    /// Compiler-selected when the original signed index is proved nonnegative.
    /// Safe indexing retains the Python error and uses one bounds check.
    #[inline]
    pub fn set_nonnegative(&self, index: usize, value: T) -> PyResult<()> {
        let mut values = self.values.borrow_mut();
        let slot = values.get_mut(index).ok_or_else(nonnegative_index_error)?;
        *slot = value;
        Ok(())
    }
    pub fn pop(&self, index: Option<i64>) -> PyResult<T> {
        let mut values = self.values.borrow_mut();
        let index = normalize_index(index.unwrap_or(-1), values.len())?;
        Ok(values.remove(index))
    }
}
impl<T: Clone> OwnedList<T> {
    pub fn repeat(&self, count: i64) -> PyResult<Self> {
        let source = self.values.borrow();
        if count <= 0 || source.is_empty() {
            return Ok(Self::from_vec(Vec::new()));
        }
        let count = usize::try_from(count).map_err(|_| crate::PyError::overflow())?;
        let capacity = source
            .len()
            .checked_mul(count)
            .ok_or_else(crate::PyError::overflow)?;
        let mut repeated = Vec::new();
        repeated.try_reserve(capacity).map_err(|error| {
            crate::PyError::runtime(format!("cannot allocate repeated list: {error}"))
        })?;
        for _ in 0..count {
            repeated.extend_from_slice(&source);
        }
        Ok(Self::from_vec(repeated))
    }
    #[inline]
    pub fn get(&self, index: i64) -> PyResult<T> {
        let values = self.values.borrow();
        Ok(values[normalize_index(index, values.len())?].clone())
    }
    /// The compiler proves only the sign; `get` still validates the bound.
    #[inline]
    pub fn get_nonnegative(&self, index: usize) -> PyResult<T> {
        self.values
            .borrow()
            .get(index)
            .cloned()
            .ok_or_else(nonnegative_index_error)
    }
    #[inline]
    pub fn iter(&self) -> OwnedListIter<'_, T> {
        OwnedListIter {
            owner: self,
            index: 0,
        }
    }
    pub fn slice(
        &self,
        start: Option<i64>,
        stop: Option<i64>,
        step: Option<i64>,
    ) -> PyResult<List<T>> {
        let values = self.values.borrow();
        Ok(List::from_vec(
            slice_positions(values.len(), start, stop, step)?
                .into_iter()
                .map(|index| values[index].clone())
                .collect(),
        ))
    }
}

#[cold]
#[inline(never)]
pub(crate) fn nonnegative_index_error() -> PyError {
    PyError::new(ErrorKind::IndexError, "index out of range")
}
pub struct OwnedListIter<'a, T> {
    owner: &'a OwnedList<T>,
    index: usize,
}
impl<T: Clone> Iterator for OwnedListIter<'_, T> {
    type Item = PyResult<T>;
    fn next(&mut self) -> Option<Self::Item> {
        let values = self.owner.values.borrow();
        let value = values.get(self.index)?.clone();
        self.index += 1;
        Some(Ok(value))
    }
}

impl<'a, T: Clone + 'a> crate::PyIterable for &'a OwnedList<T> {
    type Item = T;
    type Iter = OwnedListIter<'a, T>;
    fn py_iter(&self) -> PyResult<Self::Iter> {
        Ok((*self).iter())
    }
}
impl<T: PyDisplay> PyDisplay for OwnedList<T> {
    fn py_repr(&self) -> PyResult<String> {
        Ok(format!(
            "[{}]",
            self.values
                .borrow()
                .iter()
                .map(PyDisplay::py_repr)
                .collect::<PyResult<Vec<_>>>()?
                .join(", ")
        ))
    }
}
impl<T> PyTruth for OwnedList<T> {
    fn truthy(&self) -> PyResult<bool> {
        Ok(!self.values.borrow().is_empty())
    }
}
impl<T: crate::PyGraph + Clone> crate::PyGraph for OwnedList<T> {
    const MAY_REACH: bool = T::MAY_REACH;
    fn reaches(&self, target: crate::GraphId) -> PyResult<bool> {
        let values = self.values.borrow().clone();
        for value in values {
            if value.reaches(target)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
impl<T: PyDisplay + ?Sized> PyDisplay for &T {
    fn py_repr(&self) -> PyResult<String> {
        (**self).py_repr()
    }
    fn py_str(&self) -> PyResult<String> {
        (**self).py_str()
    }
    fn is_none(&self) -> bool {
        (**self).is_none()
    }
}
impl<T: PyTruth + ?Sized> PyTruth for &T {
    fn truthy(&self) -> PyResult<bool> {
        (**self).truthy()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transfer_to_shared_list_keeps_the_original_allocation() {
        let values = vec![1_i64, 2, 3];
        let original = values.as_ptr();
        let list = OwnedList::from_vec(values).into_list();
        {
            let batch = list.append_batch().unwrap();
            let crate::ListBorrow::Owned(storage) = crate::borrow_list(&batch) else {
                panic!("scalar list must expose its underlying append buffer");
            };
            assert_eq!(storage.values.borrow().as_ptr(), original);
        }
        assert_eq!(list.snapshot().unwrap(), vec![1, 2, 3]);
    }

    #[test]
    fn iteration_observes_mutations_without_retaining_an_internal_borrow() {
        let values = OwnedList::from_vec(vec![1_i64]);
        let mut iterator = values.iter();
        assert_eq!(iterator.next().unwrap().unwrap(), 1);
        values.append(2).unwrap();
        assert_eq!(iterator.next().unwrap().unwrap(), 2);
        assert!(iterator.next().is_none());
        assert!(values.get(9).is_err());
        assert_eq!(values.py_repr().unwrap(), "[1, 2]");
    }
}
