//! A nonescaping helper ABI. Shared lists retain their existing owner; a private
//! list is borrowed without allocating or creating a new identity.
use crate::owned_list::OwnedListIter;
use crate::{
    GraphId, List, ListIter, OwnedList, PyDisplay, PyGraph, PyIdentity, PyResult, PyTruth,
};

pub enum ListBorrow<'a, T: Clone> {
    Owned(&'a OwnedList<T>),
    Shared(List<T>),
}
impl<T: Clone> Clone for ListBorrow<'_, T> {
    fn clone(&self) -> Self {
        match self {
            Self::Owned(value) => Self::Owned(value),
            Self::Shared(value) => Self::Shared(value.clone()),
        }
    }
}
pub trait ListBorrowSource<T: Clone> {
    fn borrow_list(&self) -> ListBorrow<'_, T>;
}
pub fn borrow_list<T: Clone, S: ListBorrowSource<T> + ?Sized>(source: &S) -> ListBorrow<'_, T> {
    source.borrow_list()
}
impl<T: Clone> ListBorrowSource<T> for OwnedList<T> {
    fn borrow_list(&self) -> ListBorrow<'_, T> {
        ListBorrow::Owned(self)
    }
}
impl<T: Clone> ListBorrowSource<T> for List<T> {
    fn borrow_list(&self) -> ListBorrow<'_, T> {
        ListBorrow::Shared(self.clone())
    }
}
impl<T: Clone> ListBorrowSource<T> for ListBorrow<'_, T> {
    fn borrow_list(&self) -> ListBorrow<'_, T> {
        self.clone()
    }
}
impl<T: Clone, S: ListBorrowSource<T> + ?Sized> ListBorrowSource<T> for &S {
    fn borrow_list(&self) -> ListBorrow<'_, T> {
        (**self).borrow_list()
    }
}
impl<T: Clone> ListBorrow<'_, T> {
    pub fn len(&self) -> PyResult<i64> {
        match self {
            Self::Owned(value) => value.len(),
            Self::Shared(value) => value.len(),
        }
    }
    pub fn get(&self, index: i64) -> PyResult<T> {
        match self {
            Self::Owned(value) => value.get(index),
            Self::Shared(value) => value.get(index),
        }
    }
    #[inline]
    pub fn get_nonnegative(&self, index: usize) -> PyResult<T> {
        match self {
            Self::Owned(value) => value.get_nonnegative(index),
            Self::Shared(value) => value.get(
                i64::try_from(index).map_err(|_| crate::owned_list::nonnegative_index_error())?,
            ),
        }
    }
    pub fn set(&self, index: i64, value: T) -> PyResult<()> {
        match self {
            Self::Owned(list) => list.set(index, value),
            Self::Shared(list) => list.set(index, value),
        }
    }
    #[inline]
    pub fn set_nonnegative(&self, index: usize, value: T) -> PyResult<()> {
        match self {
            Self::Owned(list) => list.set_nonnegative(index, value),
            Self::Shared(list) => list.set(
                i64::try_from(index).map_err(|_| crate::owned_list::nonnegative_index_error())?,
                value,
            ),
        }
    }
    pub fn append(&self, value: T) -> PyResult<()> {
        match self {
            Self::Owned(list) => list.append(value),
            Self::Shared(list) => list.append(value),
        }
    }
    pub fn clear(&self) -> PyResult<()> {
        match self {
            Self::Owned(list) => list.clear(),
            Self::Shared(list) => list.clear(),
        }
    }
    pub fn pop(&self, index: Option<i64>) -> PyResult<T> {
        match self {
            Self::Owned(list) => list.pop(index),
            Self::Shared(list) => list.pop(index),
        }
    }
    pub fn slice(
        &self,
        start: Option<i64>,
        stop: Option<i64>,
        step: Option<i64>,
    ) -> PyResult<List<T>> {
        match self {
            Self::Owned(list) => list.slice(start, stop, step),
            Self::Shared(list) => list.slice(start, stop, step),
        }
    }
    pub fn iter(&self) -> ListBorrowIter<'_, T> {
        match self {
            Self::Owned(list) => ListBorrowIter::Owned(list.iter()),
            Self::Shared(list) => ListBorrowIter::Shared(list.iter()),
        }
    }
    pub fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Owned(a), Self::Owned(b)) => std::ptr::eq(*a, *b),
            (Self::Shared(a), Self::Shared(b)) => a.is(b),
            _ => false,
        }
    }
}
pub enum ListBorrowIter<'a, T: Clone> {
    Owned(OwnedListIter<'a, T>),
    Shared(ListIter<T>),
}
impl<'a, T: Clone + 'a> crate::PyIterable for &'a ListBorrow<'_, T> {
    type Item = T;
    type Iter = ListBorrowIter<'a, T>;
    fn py_iter(&self) -> PyResult<Self::Iter> {
        Ok((*self).iter())
    }
}
impl<T: Clone> Iterator for ListBorrowIter<'_, T> {
    type Item = PyResult<T>;
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Owned(iter) => iter.next(),
            Self::Shared(iter) => iter.next(),
        }
    }
}
impl<T: Clone + PyDisplay> PyDisplay for ListBorrow<'_, T> {
    fn py_repr(&self) -> PyResult<String> {
        match self {
            Self::Owned(value) => value.py_repr(),
            Self::Shared(value) => value.py_repr(),
        }
    }
}
impl<T: Clone> PyTruth for ListBorrow<'_, T> {
    fn truthy(&self) -> PyResult<bool> {
        Ok(self.len()? != 0)
    }
}
impl<T: Clone> PyIdentity for ListBorrow<'_, T> {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        Ok(self.is(other))
    }
}
impl<T: Clone + PyGraph> PyGraph for ListBorrow<'_, T> {
    const MAY_REACH: bool = T::MAY_REACH;
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        match self {
            Self::Owned(value) => value.reaches(target),
            Self::Shared(value) => value.reaches(target),
        }
    }
    fn graph_check(&self) -> PyResult<()> {
        match self {
            Self::Owned(value) => value.graph_check(),
            Self::Shared(value) => value.graph_check(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn append_both(first: ListBorrow<'_, i64>, second: ListBorrow<'_, i64>) -> PyResult<()> {
        assert!(first.is(&second));
        first.append(2)?;
        second.set(0, 3)?;
        Ok(())
    }
    #[test]
    fn borrowed_helpers_preserve_aliases_and_release_borrows_between_iteration_steps() {
        let owned = OwnedList::from_vec(vec![1_i64]);
        append_both(borrow_list(&owned), borrow_list(&owned)).unwrap();
        let view = borrow_list(&owned);
        let mut iter = view.iter();
        assert_eq!(iter.next().unwrap().unwrap(), 3);
        view.append(4).unwrap();
        assert_eq!(iter.collect::<PyResult<Vec<_>>>().unwrap(), vec![2, 4]);
        let shared = List::from_vec(vec![1_i64]);
        append_both(borrow_list(&shared), borrow_list(&shared)).unwrap();
        assert_eq!(shared.snapshot().unwrap(), vec![3, 2]);
    }
}
