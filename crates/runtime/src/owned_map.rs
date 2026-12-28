//! Non-escaping scalar maps selected by the compiler. Interior borrows are
//! short: no iterator retains a RefCell borrow while executing source code.
use crate::key::Key;
use crate::{
    ErrorKind, GraphId, PyDisplay, PyError, PyGraph, PyIterable, PyKey, PyResult, PyTruth,
};
use indexmap::{IndexMap, IndexSet};
use std::cell::RefCell;
use std::hash::{BuildHasher, Hasher, RandomState};

/// The public generic paths retain the keyed hasher used by shared containers.
pub type OwnedDict<K, V> = OwnedMap<K, V, RandomState>;
pub type OwnedSet<T> = OwnedSetStorage<T, RandomState>;

/// Selected only for a checked, non-escaping `dict[int, V]` or `set[int]`.
/// Other key types, numeric unions and extension keys keep their existing hash
/// stream and keyed hasher. Every key operation has been checked as i64 before
/// this storage is called; explicit int(bool) conversions use that same path.
pub type OwnedIntDict<V> = OwnedMap<i64, V, IntegerBuildHasher>;
pub type OwnedIntSet = OwnedSetStorage<i64, IntegerBuildHasher>;

#[doc(hidden)]
#[derive(Clone, Copy, Default)]
pub struct IntegerBuildHasher;

impl BuildHasher for IntegerBuildHasher {
    type Hasher = IntegerHasher;

    #[inline]
    fn build_hasher(&self) -> Self::Hasher {
        IntegerHasher(0x9e37_79b9_7f4a_7c15)
    }
}

#[doc(hidden)]
pub struct IntegerHasher(u64);

impl Hasher for IntegerHasher {
    #[inline]
    fn finish(&self) -> u64 {
        // An invertible 64-bit avalanche keeps both the bucket and fingerprint
        // bits distributed for negative, dense and widely spaced integer keys.
        // Wrapping is intentional hash arithmetic, independent of Python's
        // checked integer arithmetic and public PyKey::key_hash contract.
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_u8(*byte);
        }
    }

    #[inline]
    fn write_u8(&mut self, value: u8) {
        self.0 = self.0.rotate_left(5) ^ u64::from(value);
    }

    #[inline]
    fn write_i64(&mut self, value: i64) {
        self.0 = self.0.rotate_left(5) ^ value as u64;
    }
}

pub struct OwnedMap<K, V, H> {
    entries: RefCell<IndexMap<Key<K>, V, H>>,
    version: std::cell::Cell<u64>,
}
impl<K: PyKey, V: Clone, H: BuildHasher + Default> OwnedMap<K, V, H> {
    #[inline]
    pub fn new() -> Self {
        Self {
            entries: RefCell::new(IndexMap::with_hasher(H::default())),
            version: std::cell::Cell::new(0),
        }
    }
    pub fn from_pairs(entries: Vec<(K, V)>) -> PyResult<Self> {
        let map = Self::new();
        for (key, value) in entries {
            map.set(key, value)?;
        }
        Ok(map)
    }
    #[inline]
    pub fn len(&self) -> PyResult<i64> {
        Ok(self.entries.borrow().len() as i64)
    }
    #[inline]
    pub fn is_empty(&self) -> PyResult<bool> {
        Ok(self.entries.borrow().is_empty())
    }
    #[inline]
    pub fn contains(&self, key: &K) -> PyResult<bool> {
        key.validate_key()?;
        Ok(self.entries.borrow().contains_key(&Key(key.clone())))
    }
    #[inline]
    pub fn lookup(&self, key: &K) -> PyResult<Option<V>> {
        key.validate_key()?;
        Ok(self.entries.borrow().get(&Key(key.clone())).cloned())
    }
    #[inline]
    pub fn get(&self, key: &K) -> PyResult<V> {
        self.lookup(key)?
            .ok_or_else(|| PyError::new(ErrorKind::KeyError, "key not found"))
    }
    #[inline]
    pub fn set(&self, key: K, value: V) -> PyResult<()> {
        key.validate_key()?;
        let previous = self.entries.borrow_mut().insert(Key(key), value);
        if previous.is_none() {
            self.version.set(self.version.get().wrapping_add(1));
        }
        drop(previous);
        Ok(())
    }
    pub fn pop(&self, key: &K) -> PyResult<V> {
        key.validate_key()?;
        let removed = self
            .entries
            .borrow_mut()
            .shift_remove_entry(&Key(key.clone()));
        if let Some((_, value)) = removed {
            self.version.set(self.version.get().wrapping_add(1));
            Ok(value)
        } else {
            Err(PyError::new(ErrorKind::KeyError, "key not found"))
        }
    }
    pub fn delete(&self, key: &K) -> PyResult<()> {
        drop(self.pop(key)?);
        Ok(())
    }
    pub fn clear(&self) -> PyResult<()> {
        let previous = std::mem::take(&mut *self.entries.borrow_mut());
        if !previous.is_empty() {
            self.version.set(self.version.get().wrapping_add(1));
        }
        drop(previous);
        Ok(())
    }
    #[inline]
    pub fn iter(&self) -> PyResult<OwnedDictIter<'_, K, V, H>> {
        Ok(OwnedDictIter {
            owner: self,
            version: self.version.get(),
            index: 0,
            finished: false,
        })
    }
    #[inline]
    pub fn items_iter(&self) -> PyResult<OwnedDictItemsIter<'_, K, V, H>> {
        Ok(OwnedDictItemsIter {
            owner: self,
            version: self.version.get(),
            index: 0,
            finished: false,
        })
    }
    #[inline]
    pub fn values_iter(&self) -> PyResult<OwnedDictValuesIter<'_, K, V, H>> {
        Ok(OwnedDictValuesIter(self.items_iter()?))
    }
}
pub struct OwnedDictIter<'a, K, V, H = RandomState> {
    owner: &'a OwnedMap<K, V, H>,
    version: u64,
    index: usize,
    finished: bool,
}
pub struct OwnedDictItemsIter<'a, K, V, H = RandomState> {
    owner: &'a OwnedMap<K, V, H>,
    version: u64,
    index: usize,
    finished: bool,
}
pub struct OwnedDictValuesIter<'a, K, V, H = RandomState>(OwnedDictItemsIter<'a, K, V, H>);
impl<K: PyKey, V: Clone, H> Iterator for OwnedDictIter<'_, K, V, H> {
    type Item = PyResult<K>;
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        if self.owner.version.get() != self.version {
            self.finished = true;
            return Some(Err(PyError::runtime("dictionary changed during iteration")));
        }
        let value = self
            .owner
            .entries
            .borrow()
            .get_index(self.index)
            .map(|(key, _)| key.0.clone());
        if value.is_some() {
            self.index += 1;
        } else {
            self.finished = true;
        }
        value.map(Ok)
    }
}
impl<K: PyKey, V: Clone, H> Iterator for OwnedDictItemsIter<'_, K, V, H> {
    type Item = PyResult<(K, V)>;
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        if self.owner.version.get() != self.version {
            self.finished = true;
            return Some(Err(PyError::runtime("dictionary changed during iteration")));
        }
        let value = self
            .owner
            .entries
            .borrow()
            .get_index(self.index)
            .map(|(key, value)| (key.0.clone(), value.clone()));
        if value.is_some() {
            self.index += 1;
        } else {
            self.finished = true;
        }
        value.map(Ok)
    }
}
impl<K: PyKey, V: Clone, H> Iterator for OwnedDictValuesIter<'_, K, V, H> {
    type Item = PyResult<V>;
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|pair| pair.map(|(_, value)| value))
    }
}
impl<'a, K: PyKey + 'a, V: Clone + 'a, H: BuildHasher + Default + 'a> PyIterable
    for &'a OwnedMap<K, V, H>
{
    type Item = K;
    type Iter = OwnedDictIter<'a, K, V, H>;
    fn py_iter(&self) -> PyResult<Self::Iter> {
        (*self).iter()
    }
}
impl<K: PyKey, V: Clone, H> PyTruth for OwnedMap<K, V, H> {
    fn truthy(&self) -> PyResult<bool> {
        Ok(!self.entries.borrow().is_empty())
    }
}
impl<K: PyKey + PyDisplay, V: Clone + PyDisplay, H> PyDisplay for OwnedMap<K, V, H> {
    fn py_repr(&self) -> PyResult<String> {
        let snapshot = self
            .entries
            .borrow()
            .iter()
            .map(|(k, v)| (k.0.clone(), v.clone()))
            .collect::<Vec<_>>();
        let mut pairs = Vec::new();
        for (key, value) in snapshot {
            pairs.push(format!("{}: {}", key.py_repr()?, value.py_repr()?));
        }
        Ok(format!("{{{}}}", pairs.join(", ")))
    }
}
impl<K: PyKey + PyGraph, V: Clone + PyGraph, H> PyGraph for OwnedMap<K, V, H> {
    const MAY_REACH: bool = K::MAY_REACH || V::MAY_REACH;
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        let snapshot = self
            .entries
            .borrow()
            .iter()
            .map(|(k, v)| (k.0.clone(), v.clone()))
            .collect::<Vec<_>>();
        for (key, value) in snapshot {
            if key.reaches(target)? || value.reaches(target)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

pub struct OwnedSetStorage<T, H> {
    values: RefCell<IndexSet<Key<T>, H>>,
}
impl<T: PyKey, H: BuildHasher + Default> OwnedSetStorage<T, H> {
    #[inline]
    pub fn new() -> Self {
        Self {
            values: RefCell::new(IndexSet::with_hasher(H::default())),
        }
    }
    pub fn from_vec(values: Vec<T>) -> PyResult<Self> {
        let set = Self::new();
        for value in values {
            set.add(value)?;
        }
        Ok(set)
    }
    #[inline]
    pub fn len(&self) -> PyResult<i64> {
        Ok(self.values.borrow().len() as i64)
    }
    #[inline]
    pub fn contains(&self, value: &T) -> PyResult<bool> {
        value.validate_key()?;
        Ok(self.values.borrow().contains(&Key(value.clone())))
    }
    #[inline]
    pub fn add(&self, value: T) -> PyResult<()> {
        value.validate_key()?;
        self.values.borrow_mut().insert(Key(value));
        Ok(())
    }
    pub fn clear(&self) -> PyResult<()> {
        let old = std::mem::take(&mut *self.values.borrow_mut());
        drop(old);
        Ok(())
    }
    pub fn discard(&self, value: &T) -> PyResult<()> {
        value.validate_key()?;
        let old = {
            let mut values = self.values.borrow_mut();
            values
                .get_index_of(&Key(value.clone()))
                .and_then(|index| values.shift_remove_index(index))
        };
        drop(old);
        Ok(())
    }
    pub fn remove(&self, value: &T) -> PyResult<()> {
        value.validate_key()?;
        let old = {
            let mut values = self.values.borrow_mut();
            values
                .get_index_of(&Key(value.clone()))
                .and_then(|index| values.shift_remove_index(index))
        };
        if old.is_some() {
            drop(old);
            Ok(())
        } else {
            Err(PyError::new(ErrorKind::KeyError, "value not found in set"))
        }
    }
    #[inline]
    pub fn iter(&self) -> PyResult<OwnedSetIter<'_, T, H>> {
        Ok(OwnedSetIter {
            owner: self,
            length: self.values.borrow().len(),
            index: 0,
            finished: false,
        })
    }
}
pub struct OwnedSetIter<'a, T, H = RandomState> {
    owner: &'a OwnedSetStorage<T, H>,
    length: usize,
    index: usize,
    finished: bool,
}
impl<T: PyKey, H> Iterator for OwnedSetIter<'_, T, H> {
    type Item = PyResult<T>;
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        let values = self.owner.values.borrow();
        if values.len() != self.length {
            self.finished = true;
            return Some(Err(PyError::runtime("set changed size during iteration")));
        }
        let value = values.get_index(self.index).map(|key| key.0.clone());
        if value.is_some() {
            self.index += 1;
        } else {
            self.finished = true;
        }
        value.map(Ok)
    }
}
impl<'a, T: PyKey + 'a, H: BuildHasher + Default + 'a> PyIterable for &'a OwnedSetStorage<T, H> {
    type Item = T;
    type Iter = OwnedSetIter<'a, T, H>;
    fn py_iter(&self) -> PyResult<Self::Iter> {
        (*self).iter()
    }
}
impl<T: PyKey, H> PyTruth for OwnedSetStorage<T, H> {
    fn truthy(&self) -> PyResult<bool> {
        Ok(!self.values.borrow().is_empty())
    }
}
impl<T: PyKey + PyDisplay, H> PyDisplay for OwnedSetStorage<T, H> {
    fn py_repr(&self) -> PyResult<String> {
        let values = self
            .values
            .borrow()
            .iter()
            .map(|key| key.0.clone())
            .collect::<Vec<_>>();
        if values.is_empty() {
            return Ok("set()".into());
        }
        let strings = values
            .iter()
            .map(PyDisplay::py_repr)
            .collect::<PyResult<Vec<_>>>()?;
        Ok(format!("{{{}}}", strings.join(", ")))
    }
}
impl<T: PyKey + PyGraph, H> PyGraph for OwnedSetStorage<T, H> {
    const MAY_REACH: bool = T::MAY_REACH;
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        let values = self
            .values
            .borrow()
            .iter()
            .map(|key| key.0.clone())
            .collect::<Vec<_>>();
        for value in values {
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
    fn dictionary_iterators_observe_values_and_reject_structure_changes() {
        let d = OwnedDict::from_pairs(vec![(1_i64, 10_i64), (2, 20)]).unwrap();
        let mut it = d.items_iter().unwrap();
        d.set(1, 11).unwrap();
        assert_eq!(it.next().unwrap().unwrap(), (1, 11));
        d.delete(&2).unwrap();
        d.set(2, 22).unwrap();
        assert_eq!(
            it.next().unwrap().unwrap_err().kind,
            ErrorKind::RuntimeError
        );
        assert_eq!(d.py_repr().unwrap(), "{1: 11, 2: 22}");
    }
    #[test]
    fn set_iteration_has_short_borrows_and_preserves_size_checks() {
        let s = OwnedSet::from_vec(vec![1_i64, 2]).unwrap();
        let mut it = s.iter().unwrap();
        assert_eq!(it.next().unwrap().unwrap(), 1);
        s.add(3).unwrap();
        assert_eq!(
            it.next().unwrap().unwrap_err().kind,
            ErrorKind::RuntimeError
        );
        s.discard(&3).unwrap();
        s.remove(&2).unwrap();
        assert!(s.contains(&1).unwrap());
    }

    #[test]
    fn integer_tables_preserve_extreme_keys_order_and_mutation_checks() {
        let keys = [
            i64::MIN,
            i64::MIN + 1,
            -(1_i64 << 40),
            -1,
            0,
            1,
            1_i64 << 40,
            i64::MAX - 1,
            i64::MAX,
        ];
        let data = OwnedIntDict::new();
        let selected = OwnedIntSet::new();
        for (index, key) in keys.iter().copied().enumerate() {
            data.set(key, index as i64).unwrap();
            selected.add(key).unwrap();
        }
        assert_eq!(
            data.iter().unwrap().collect::<PyResult<Vec<_>>>().unwrap(),
            keys
        );
        assert_eq!(
            selected
                .iter()
                .unwrap()
                .collect::<PyResult<Vec<_>>>()
                .unwrap(),
            keys
        );
        for (index, key) in keys.iter().enumerate() {
            assert_eq!(data.get(key).unwrap(), index as i64);
            assert!(selected.contains(key).unwrap());
        }
        data.set(0, 31).unwrap();
        assert_eq!(data.get(&0).unwrap(), 31);
        assert_eq!(data.len().unwrap(), keys.len() as i64);
        let mut iteration = data.items_iter().unwrap();
        data.set(i64::MIN, 41).unwrap();
        assert_eq!(iteration.next().unwrap().unwrap(), (i64::MIN, 41));
        data.delete(&i64::MIN).unwrap();
        data.set(i64::MIN, 43).unwrap();
        assert_eq!(
            iteration.next().unwrap().unwrap_err().kind,
            ErrorKind::RuntimeError
        );
        assert_eq!(data.iter().unwrap().last().unwrap().unwrap(), i64::MIN);
        selected.remove(&i64::MIN).unwrap();
        selected.add(i64::MIN).unwrap();
        assert_eq!(selected.iter().unwrap().last().unwrap().unwrap(), i64::MIN);
        assert_eq!(selected.remove(&7).unwrap_err().kind, ErrorKind::KeyError);
        let mut iteration = selected.iter().unwrap();
        selected.add(7).unwrap();
        assert_eq!(
            iteration.next().unwrap().unwrap_err().kind,
            ErrorKind::RuntimeError
        );
        data.clear().unwrap();
        selected.clear().unwrap();
        assert_eq!(data.len().unwrap(), 0);
        assert_eq!(selected.len().unwrap(), 0);
    }

    #[test]
    fn table_hash_collisions_keep_distinct_integer_keys_and_insertion_order() {
        #[derive(Default)]
        struct CollisionHasher;
        impl Hasher for CollisionHasher {
            fn finish(&self) -> u64 {
                0
            }
            fn write(&mut self, _: &[u8]) {}
        }
        type CollisionBuilder = std::hash::BuildHasherDefault<CollisionHasher>;
        let data = OwnedMap::<i64, i64, CollisionBuilder>::new();
        let selected = OwnedSetStorage::<i64, CollisionBuilder>::new();
        for index in -48_i64..48 {
            let key = index * (1_i64 << 40);
            data.set(key, index).unwrap();
            selected.add(key).unwrap();
        }
        for index in -48_i64..48 {
            let key = index * (1_i64 << 40);
            assert_eq!(data.get(&key).unwrap(), index);
            assert!(selected.contains(&key).unwrap());
        }
        data.delete(&0).unwrap();
        data.set(0, 99).unwrap();
        selected.discard(&0).unwrap();
        assert_eq!(data.iter().unwrap().last().unwrap().unwrap(), 0);
        assert_eq!(data.get(&0).unwrap(), 99);
        assert!(!selected.contains(&0).unwrap());
        assert_eq!(selected.len().unwrap(), 95);
    }

    #[test]
    fn generic_private_maps_keep_legacy_keys_and_mixed_numeric_equality() {
        #[derive(Clone)]
        struct LegacyKey(i64);
        impl PyKey for LegacyKey {
            fn key_eq(&self, other: &Self) -> bool {
                self.0.rem_euclid(10) == other.0.rem_euclid(10)
            }
            fn key_hash(&self) -> u64 {
                self.0.rem_euclid(10).key_hash()
            }
        }
        let legacy = OwnedDict::<LegacyKey, i64>::new();
        legacy.set(LegacyKey(-1), 5).unwrap();
        assert_eq!(legacy.get(&LegacyKey(9)).unwrap(), 5);
        legacy.set(LegacyKey(19), 7).unwrap();
        assert_eq!(legacy.len().unwrap(), 1);
        assert_eq!(legacy.get(&LegacyKey(-1)).unwrap(), 7);
        let numbers = OwnedDict::<crate::Union2<i64, f64>, i64>::new();
        numbers.set(crate::Union2::A(1), 11).unwrap();
        numbers.set(crate::Union2::B(1.0), 13).unwrap();
        assert_eq!(numbers.len().unwrap(), 1);
        assert_eq!(numbers.get(&crate::Union2::A(1)).unwrap(), 13);
        let flags = OwnedSet::<bool>::from_vec(vec![true, false, true]).unwrap();
        assert_eq!(flags.len().unwrap(), 2);
        assert!(flags.contains(&true).unwrap());
    }
}
