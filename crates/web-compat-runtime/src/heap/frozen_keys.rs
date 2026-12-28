//! Frozenset keys retain their native, unordered insertion keys and hash.
use super::*;

impl Heap {
    pub(crate) fn frozen_dictionary_key(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<CanonicalDictionaryKey> {
        let _owner = self.root(Value::Object(handle))?;
        if let Some(class) = self.set_native_class(handle)? {
            let base = self.builtin_type(BuiltinType::FrozenSet)?;
            let hash = self.lookup_type_attr(class, "__hash__")?;
            if hash == Some(Value::None) {
                return Err(RuntimeError::TypeError(format!(
                    "unhashable type: '{}'",
                    self.type_metadata(class)?.name
                )));
            }
            if hash != self.lookup_type_attr(base, "__hash__")?
                || self.lookup_type_attr(class, "__eq__")?
                    != self.lookup_type_attr(base, "__eq__")?
            {
                return Err(RuntimeError::Unsupported(
                    "frozenset subclass keys with custom hash or equality",
                ));
            }
        }
        let items = {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            let index = state.validate_handle(handle)?;
            let Some(Object::FrozenSet(frozen)) = &state.slots[index].object else {
                return Err(RuntimeError::TypeError("expected frozenset".into()));
            };
            let index = state.validate_handle(frozen.elements)?;
            let Some(Object::Dict(elements)) = &state.slots[index].object else {
                unreachable!("frozenset backing dictionary");
            };
            if elements.python_hash_keys != 0 {
                return Err(RuntimeError::Unsupported(
                    "frozenset keys requiring Python element equality",
                ));
            }
            elements.canonical_keys.clone()
        };
        let hash = crate::native_hash::frozen_insertion_hash(self, handle)?;
        Ok(CanonicalDictionaryKey::FrozenSet {
            identity: handle,
            items,
            hash,
        })
    }
}
