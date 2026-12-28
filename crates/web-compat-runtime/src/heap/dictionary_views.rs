use super::*;
use crate::DictionaryViewKind;

impl Dictionary {
    fn position_at_cursor(&self, cursor: usize, reverse: bool) -> Option<usize> {
        let first = *self.serials.first()?;
        let limit = self.serials.len();
        // Consecutive insertion serials map straight to positions. With
        // deletion gaps, use the same ordered search as live dict views.
        let position = cursor.saturating_sub(first).min(limit);
        let previous_matches = position == 0 || self.serials[position - 1] < cursor;
        let next_matches = position == limit || self.serials[position] >= cursor;
        let position = if previous_matches && next_matches {
            position
        } else {
            self.serials.partition_point(|serial| *serial < cursor)
        };
        if reverse { position.checked_sub(1) } else { (position < limit).then_some(position) }
    }
}

impl Heap {
    /// popitem reuses the removed tail's physical entry position. Ordinary
    /// dict_remove deliberately keeps its existing non-reusing cursor contract.
    pub(crate) fn dictionary_popitem(
        &self,
        dictionary: ObjectHandle,
    ) -> RuntimeResult<Option<(Value, Value)>> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(dictionary)?;
        let Object::Dict(dictionary) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected dict".into()));
        };
        let Some(position) = dictionary.entries.len().checked_sub(1) else {
            return Ok(None);
        };
        dictionary.next_serial = dictionary.serials[position];
        let pair = dictionary.remove_dictionary_entry(position);
        drop(state);
        self.pin_values(&[pair.0.clone(), pair.1.clone()])?;
        Ok(Some(pair))
    }
    /// Allocate an actual view; the dictionary remains the single storage owner.
    pub fn dictionary_view(
        &self,
        dictionary: ObjectHandle,
        kind: DictionaryViewKind,
    ) -> RuntimeResult<ObjectHandle> {
        if self.kind(dictionary)? != ObjectKind::Dict {
            return Err(RuntimeError::TypeError("expected dict".into()));
        }
        self.allocate(match kind {
            DictionaryViewKind::Keys => Object::DictKeys(dictionary),
            DictionaryViewKind::Values => Object::DictValues(dictionary),
            DictionaryViewKind::Items => Object::DictItems(dictionary),
        })
    }
    pub fn dictionary_view_info(
        &self,
        view: ObjectHandle,
    ) -> RuntimeResult<(ObjectHandle, DictionaryViewKind)> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(view)?;
        match state.slots[index].object.as_ref().unwrap() {
            Object::DictKeys(dictionary) => Ok((*dictionary, DictionaryViewKind::Keys)),
            Object::DictValues(dictionary) => Ok((*dictionary, DictionaryViewKind::Values)),
            Object::DictItems(dictionary) => Ok((*dictionary, DictionaryViewKind::Items)),
            _ => Err(RuntimeError::TypeError("expected dictionary view".into())),
        }
    }
    pub(crate) fn dictionary_view_metadata(
        &self,
        dictionary: ObjectHandle,
    ) -> RuntimeResult<(usize, usize)> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(dictionary)?;
        let Object::Dict(dictionary) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected dict".into()));
        };
        Ok((dictionary.entries.len(), dictionary.next_serial))
    }
    pub(crate) fn dictionary_view_cursor(
        &self,
        dictionary: ObjectHandle,
        cursor: usize,
        reverse: bool,
    ) -> RuntimeResult<(usize, Option<(usize, Value, Value)>)> {
        self.read_dictionary_cursor(dictionary, cursor, reverse, |serial, key, value| {
            (serial, key.clone(), value.clone())
        }, 2)
    }

    pub(crate) fn dictionary_key_cursor(
        &self,
        dictionary: ObjectHandle,
        cursor: usize,
    ) -> RuntimeResult<(usize, Option<(usize, Value)>)> {
        self.read_dictionary_cursor(dictionary, cursor, false, |serial, key, _| {
            (serial, key.clone())
        }, 1)
    }

    fn read_dictionary_cursor<T>(
        &self,
        dictionary: ObjectHandle,
        cursor: usize,
        reverse: bool,
        read: impl FnOnce(usize, &Value, &Value) -> T,
        copies: u64,
    ) -> RuntimeResult<(usize, Option<T>)> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(dictionary)?;
        let Object::Dict(dictionary) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected dict".into()));
        };
        Ok((
            dictionary.entries.len(),
            dictionary.position_at_cursor(cursor, reverse).map(|position| {
                let (key, value) = &dictionary.entries[position];
                state.record_request_profile(|profile| profile.container_selected_values += copies);
                read(dictionary.serials[position], key, value)
            }),
        ))
    }
    pub(crate) fn dictionary_view_iterator_step(
        &self,
        iterator: ObjectHandle,
        serial: Option<usize>,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(iterator)?;
        let Object::Iterator(iterator) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected dictionary iterator".into(),
            ));
        };
        let crate::iterators::IteratorKind::DictView {
            remaining,
            failed,
            reverse,
            ..
        } = &mut iterator.kind
        else {
            return Err(RuntimeError::TypeError(
                "expected dictionary view iterator".into(),
            ));
        };
        if let Some(serial) = serial {
            iterator.index = if *reverse {
                serial
            } else {
                serial
                    .checked_add(1)
                    .ok_or_else(|| RuntimeError::OverflowError("iterator index overflow".into()))?
            };
            *remaining = remaining.saturating_sub(1);
        } else {
            *failed = true;
        }
        Ok(())
    }
}
