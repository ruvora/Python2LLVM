use super::*;

#[derive(Clone, Debug)]
pub(crate) struct NativeSetInfo {
    pub(crate) elements: ObjectHandle,
    pub(crate) subtype: Option<Box<SetSubtype>>,
}

#[derive(Clone, Debug)]
pub(crate) struct SetSubtype {
    pub(crate) class: ObjectHandle,
    pub(crate) dictionary: Option<ObjectHandle>,
    pub(crate) slots: Vec<Option<Value>>,
}

impl NativeSetInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        let mut result = vec![Value::Object(self.elements)];
        if let Some(subtype) = &self.subtype {
            result.push(Value::Object(subtype.class));
            result.extend(subtype.dictionary.map(Value::Object));
            result.extend(subtype.slots.iter().flatten().cloned());
        }
        result
    }
}

impl Heap {
    /// Snapshot genuine insertion keys while the owning frozenset is rooted.
    /// No user slot is evaluated while State is borrowed, and weak referents
    /// are not added to the tracing roots by this internal metadata snapshot.
    pub(crate) fn frozen_hash_lanes(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<Vec<crate::native_hash::FrozenHashLane>> {
        use crate::native_hash::FrozenHashLane;
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Some(Object::FrozenSet(info)) = &state.slots[index].object else {
            return Err(RuntimeError::TypeError("expected frozenset".into()));
        };
        let index = state.validate_handle(info.elements)?;
        let Some(Object::Dict(dictionary)) = &state.slots[index].object else {
            unreachable!("frozenset backing dictionary");
        };
        Ok(dictionary
            .canonical_keys
            .iter()
            .map(|key| match key {
                CanonicalDictionaryKey::Tuple { hash, .. }
                | CanonicalDictionaryKey::PythonHash { hash, .. }
                | CanonicalDictionaryKey::FrozenSet { hash, .. }
                | CanonicalDictionaryKey::WeakReference { hash, .. } => {
                    FrozenHashLane::Retained(*hash)
                }
                CanonicalDictionaryKey::Value(value) => FrozenHashLane::Value(value.clone()),
                CanonicalDictionaryKey::Complex { real, imag, .. } => FrozenHashLane::Complex {
                    real: *real,
                    imag: *imag,
                },
            })
            .collect())
    }
    pub(crate) fn allocate_set(&self, frozen: bool) -> RuntimeResult<ObjectHandle> {
        self.allocate_set_layout(frozen, None)
    }

    pub(crate) fn allocate_set_subtype(
        &self,
        class: ObjectHandle,
        frozen: bool,
    ) -> RuntimeResult<ObjectHandle> {
        let kind = if frozen {
            BuiltinType::FrozenSet
        } else {
            BuiltinType::Set
        };
        let base = self.builtin_type(kind)?;
        if !self.is_subclass(class, base)? {
            let name = self.type_metadata(class)?.name;
            return Err(RuntimeError::TypeError(format!(
                "{}.__new__({name}): {name} is not a subtype of {}",
                kind.name(),
                kind.name()
            )));
        }
        if class == base {
            return self.allocate_set(frozen);
        }
        let _class = self.root(Value::Object(class))?;
        let layout = self.type_slot_layout(class)?;
        let dictionary = layout.dictionary.then(|| self.dict()).transpose()?;
        let _dictionary = dictionary
            .map(|d| self.root(Value::Object(d)))
            .transpose()?;
        self.allocate_set_layout(
            frozen,
            Some(Box::new(SetSubtype {
                class,
                dictionary,
                slots: vec![None; layout.entries.len()],
            })),
        )
    }

    fn allocate_set_layout(
        &self,
        frozen: bool,
        subtype: Option<Box<SetSubtype>>,
    ) -> RuntimeResult<ObjectHandle> {
        let info = NativeSetInfo {
            elements: self.dict()?,
            subtype,
        };
        self.allocate(if frozen {
            Object::FrozenSet(info)
        } else {
            Object::Set(info)
        })
    }

    fn native_set_metadata(
        &self,
        handle: ObjectHandle,
        select: impl FnOnce(&SetSubtype) -> Option<ObjectHandle>,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let selected = match state.slots[index].object.as_ref().unwrap() {
            Object::Set(info) | Object::FrozenSet(info) => info.subtype.as_deref().and_then(select),
            _ => return Err(RuntimeError::TypeError("expected set or frozenset".into())),
        };
        drop(state);
        if let Some(selected) = selected {
            self.pin_values(&[Value::Object(selected)])?;
        }
        Ok(selected)
    }

    pub(crate) fn set_native_class(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        self.native_set_metadata(handle, |subtype| Some(subtype.class))
    }

    pub(crate) fn set_instance_dictionary(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        self.native_set_metadata(handle, |subtype| subtype.dictionary)
    }

    pub(crate) fn replace_set_instance_dictionary(
        &self,
        handle: ObjectHandle,
        dictionary: ObjectHandle,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let dict_index = state.validate_handle(dictionary)?;
        if !matches!(&state.slots[dict_index].object, Some(Object::Dict(_))) {
            return Err(RuntimeError::TypeError(
                "__dict__ must be set to a dictionary".into(),
            ));
        }
        let index = state.validate_handle(handle)?;
        let info = match state.slots[index].object.as_mut().unwrap() {
            Object::Set(info) | Object::FrozenSet(info) => info,
            _ => return Err(RuntimeError::TypeError("expected set or frozenset".into())),
        };
        let subtype = info
            .subtype
            .as_mut()
            .filter(|subtype| subtype.dictionary.is_some())
            .ok_or_else(|| RuntimeError::AttributeMissing {
                object: handle,
                name: "__dict__".into(),
            })?;
        subtype.dictionary = Some(dictionary);
        Ok(())
    }
    pub(crate) fn set_dictionary(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let dictionary = match state.slots[index].object.as_ref().unwrap() {
            Object::Set(info) | Object::FrozenSet(info) => info.elements,
            _ => return Err(RuntimeError::TypeError("expected set or frozenset".into())),
        };
        drop(state);
        self.pin_values(&[Value::Object(dictionary)])?;
        Ok(dictionary)
    }
    pub(crate) fn pin_set_value(&self, value: &Value) -> RuntimeResult<()> {
        self.pin_values(std::slice::from_ref(value))
    }
    pub(crate) fn set_iterator_step(
        &self,
        handle: ObjectHandle,
        serial: Option<usize>,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Iterator(iterator) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected set iterator".into()));
        };
        let crate::iterators::IteratorKind::Set { failed, .. } = &mut iterator.kind else {
            return Err(RuntimeError::TypeError("expected set iterator".into()));
        };
        if let Some(serial) = serial {
            iterator.index = serial
                .checked_add(1)
                .ok_or_else(|| RuntimeError::OverflowError("iterator index overflow".into()))?;
        } else {
            *failed = true;
        }
        Ok(())
    }
}
