//! Retained set insertion keys and callback-safe lookups over the backing dictionary.
use super::*;
use crate::native_hash::{FrozenHashLane, frozen_hash_lane};

fn set_key_hash(heap: &Heap, key: &CanonicalDictionaryKey) -> RuntimeResult<Option<i64>> {
    let lane = match key {
        CanonicalDictionaryKey::Value(value) => FrozenHashLane::Value(value.clone()),
        CanonicalDictionaryKey::Complex { real, imag, .. } => FrozenHashLane::Complex {
            real: *real,
            imag: *imag,
        },
        CanonicalDictionaryKey::Tuple { hash, .. }
        | CanonicalDictionaryKey::PythonHash { hash, .. }
        | CanonicalDictionaryKey::WeakReference { hash, .. }
        | CanonicalDictionaryKey::FrozenSet { hash, .. } => FrozenHashLane::Retained(*hash),
    };
    frozen_hash_lane(heap, lane).map(Some)
}

impl Heap {
    pub(crate) fn set_prepared_index(
        &self,
        owner: ObjectHandle,
        dictionary: ObjectHandle,
        value: &Value,
        key: &CanonicalDictionaryKey,
    ) -> RuntimeResult<Option<usize>> {
        {
            let state = self.state.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
            let index = state.validate_handle(dictionary)?;
            let Some(Object::Dict(entries)) = &state.slots[index].object else {
                unreachable!("set backing dictionary");
            };
            if entries.python_hash_keys == 0 && !key.is_python_hash() {
                return Ok(entries.dictionary_key_position(key));
            }
        }
        let _roots = [self.root(Value::Object(owner))?, self.root(value.clone())?];
        self.find_python_key_with_hash(dictionary, value, key, set_key_hash)
    }

    pub(crate) fn set_store_prepared(
        &self,
        owner: ObjectHandle,
        dictionary: ObjectHandle,
        value: Value,
        key: CanonicalDictionaryKey,
    ) -> RuntimeResult<()> {
        if self.set_prepared_index(owner, dictionary, &value, &key)?.is_some() {
            return Ok(());
        }
        self.set_append_prepared(dictionary, value, key)
    }

    pub(crate) fn set_append_prepared(
        &self,
        dictionary: ObjectHandle,
        value: Value,
        key: CanonicalDictionaryKey,
    ) -> RuntimeResult<()> {
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(dictionary)?;
        let Some(Object::Dict(entries)) = &mut state.slots[index].object else {
            unreachable!("set backing dictionary");
        };
        entries.insert_key(value, key, Value::None)
    }

    pub(crate) fn set_remove_prepared(
        &self,
        owner: ObjectHandle,
        dictionary: ObjectHandle,
        value: &Value,
        key: &CanonicalDictionaryKey,
    ) -> RuntimeResult<bool> {
        match self.set_prepared_index(owner, dictionary, value, key)? {
            Some(index) => Ok(self.set_remove_entry(dictionary, index)?.is_some()),
            None => Ok(false),
        }
    }

    /// Remove a present entry without consulting its present-day hash slot.
    pub(crate) fn set_remove_entry(
        &self,
        dictionary: ObjectHandle,
        entry: usize,
    ) -> RuntimeResult<Option<Value>> {
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(dictionary)?;
        let Some(Object::Dict(entries)) = &mut state.slots[index].object else {
            unreachable!("set backing dictionary");
        };
        if entry >= entries.entries.len() {
            return Ok(None);
        }
        let (value, _) = entries.remove_dictionary_entry(entry);
        drop(state);
        self.pin_set_value(&value)?;
        Ok(Some(value))
    }

    pub(crate) fn set_clear_entries(&self, dictionary: ObjectHandle) -> RuntimeResult<()> {
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(dictionary)?;
        let Some(Object::Dict(entries)) = &mut state.slots[index].object else {
            unreachable!("set backing dictionary");
        };
        entries.entries.clear();
        entries.canonical_keys.clear();
        entries.serials.clear();
        entries.python_hash_keys = 0;
        entries.primitive_index = None;
        Ok(())
    }

    pub(crate) fn set_retained_entries(
        &self,
        dictionary: ObjectHandle,
    ) -> RuntimeResult<Vec<(Value, CanonicalDictionaryKey)>> {
        let state = self.state.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(dictionary)?;
        let Some(Object::Dict(entries)) = &state.slots[index].object else {
            unreachable!("set backing dictionary");
        };
        Ok(entries.entries.iter().zip(&entries.canonical_keys)
            .map(|((value, _), key)| (value.clone(), key.clone())).collect())
    }

    /// Fill an empty table without rehashing or comparing any stored members.
    pub(crate) fn set_copy_entries_if_empty(
        &self,
        source: ObjectHandle,
        destination: ObjectHandle,
    ) -> RuntimeResult<bool> {
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        let source = state.validate_handle(source)?;
        let destination = state.validate_handle(destination)?;
        let Some(Object::Dict(target)) = &state.slots[destination].object else {
            unreachable!("set backing dictionary");
        };
        if !target.entries.is_empty() {
            return Ok(false);
        }
        let start = target.next_serial;
        let Some(Object::Dict(source)) = &state.slots[source].object else {
            unreachable!("set backing dictionary");
        };
        let end = start.checked_add(source.entries.len()).ok_or_else(|| {
            RuntimeError::OverflowError("set insertion identity overflow".into())
        })?;
        let (entries, keys, python_keys) = (
            source.entries.clone(), source.canonical_keys.clone(), source.python_hash_keys,
        );
        let Some(Object::Dict(target)) = &mut state.slots[destination].object else {
            unreachable!("set backing dictionary");
        };
        target.entries = entries;
        target.canonical_keys = keys;
        target.python_hash_keys = python_keys;
        target.serials.extend(start..end);
        target.next_serial = end;
        target.rebuild_primitive_index();
        Ok(true)
    }
}
