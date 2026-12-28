//! Actual per-type collection flags used by structural patterns. These are
//! independent of user attributes and ordinary duck-typing protocols.
use super::*;
use num_traits::ToPrimitive;

pub(crate) const SEQUENCE_PATTERN_FLAG: u8 = 1 << 5;
pub(crate) const MAPPING_PATTERN_FLAG: u8 = 1 << 6;
pub(crate) const COLLECTION_PATTERN_FLAGS: u8 = SEQUENCE_PATTERN_FLAG | MAPPING_PATTERN_FLAG;

impl Heap {
    pub(crate) fn type_pattern_flags(&self, class: ObjectHandle) -> RuntimeResult<u8> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(class)?;
        let Object::Type { pattern_flags, .. } = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected type".into()));
        };
        if let Some(flags) = pattern_flags {
            return Ok(*flags);
        }
        drop(state);
        Ok(match self.cached_builtin_kind(class)? {
            Some(BuiltinType::List | BuiltinType::Tuple | BuiltinType::StatResult | BuiltinType::SysFlags | BuiltinType::TimeStruct | BuiltinType::Range) => {
                SEQUENCE_PATTERN_FLAG
            }
            Some(BuiltinType::Dict | BuiltinType::MappingProxy) => MAPPING_PATTERN_FLAG,
            _ => 0,
        })
    }

    pub(crate) fn inherited_pattern_flags(
        &self,
        mro: &[ObjectHandle],
    ) -> RuntimeResult<Option<u8>> {
        for class in mro {
            let flags = self.type_pattern_flags(*class)?;
            if flags != 0 {
                return Ok(Some(flags));
            }
        }
        Ok(None)
    }

    fn set_pattern_flags(&self, class: ObjectHandle, flags: u8) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(class)?;
        let Object::Type { pattern_flags, .. } = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected type".into()));
        };
        *pattern_flags = Some(flags & COLLECTION_PATTERN_FLAGS);
        Ok(())
    }

    /// CPython consumes only the class's own raw key, even for non-int values.
    /// Failure follows abstract-method and registry initialization, as in _abc.
    pub(crate) fn initialize_abc_pattern_flags(&self, class: ObjectHandle) -> RuntimeResult<()> {
        let dictionary = self.type_dictionary(class)?;
        let Some(value) = self.dict_remove(dictionary, &Value::from("__abc_tpflags__"))? else {
            return Ok(());
        };
        let Value::Int(integer) = value else {
            return Ok(());
        };
        let integer = integer
            .to_i64()
            .filter(|value| {
                *value >= std::os::raw::c_long::MIN as i64
                    && *value <= std::os::raw::c_long::MAX as i64
            })
            .ok_or_else(|| {
                RuntimeError::OverflowError("Python int too large to convert to C long".into())
            })?;
        let flags = integer as u8 & COLLECTION_PATTERN_FLAGS;
        if flags == COLLECTION_PATTERN_FLAGS {
            return Err(RuntimeError::TypeError(
                "__abc_tpflags__ cannot be both Py_TPFLAGS_SEQUENCE and Py_TPFLAGS_MAPPING".into(),
            ));
        }
        self.set_pattern_flags(class, self.type_pattern_flags(class)? | flags)
    }

    /// Virtual registration changes existing descendants as well as future
    /// inheritance. Immutable builtin types and an already-equal branch stop
    /// recursion; a registration must not silently change builtin layouts.
    pub(crate) fn propagate_abc_pattern_flags(
        &self,
        class: ObjectHandle,
        subject: ObjectHandle,
    ) -> RuntimeResult<()> {
        let flags = self.type_pattern_flags(class)?;
        if flags == 0 {
            return Ok(());
        }
        let mut pending = vec![subject];
        let mut visited = HashSet::new();
        while let Some(class) = pending.pop() {
            if !visited.insert(class)
                || self.cached_builtin_kind(class)?.is_some()
                || self.type_pattern_flags(class)? == flags
            {
                continue;
            }
            self.set_pattern_flags(class, flags)?;
            pending.extend(self.type_direct_subclasses(class)?);
        }
        Ok(())
    }
}
