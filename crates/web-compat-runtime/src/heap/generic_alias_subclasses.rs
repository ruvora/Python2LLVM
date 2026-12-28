use super::*;

#[derive(Clone, Debug)]
pub(crate) struct NativeGenericAliasStorage {
    pub(crate) info: crate::NativeGenericAliasInfo,
    pub(crate) native_class: Option<ObjectHandle>,
    pub(crate) dictionary: Option<ObjectHandle>,
    pub(crate) slot_values: Vec<Option<Value>>,
}
impl NativeGenericAliasStorage {
    pub(crate) fn edges(&self) -> Vec<Value> {
        self.info
            .edges()
            .into_iter()
            .chain(self.native_class.map(Value::Object))
            .chain(self.dictionary.map(Value::Object))
            .chain(self.slot_values.iter().flatten().cloned())
            .collect()
    }
}
impl Heap {
    pub(crate) fn allocate_native_generic_alias(
        &self,
        info: crate::NativeGenericAliasInfo,
        class: Option<ObjectHandle>,
    ) -> RuntimeResult<ObjectHandle> {
        let _roots = info
            .edges()
            .into_iter()
            .chain(class.map(Value::Object))
            .map(|value| self.root(value))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let (dictionary, slots) = if let Some(class) = class {
            let layout = self.type_slot_layout(class)?;
            (
                layout.dictionary.then(|| self.dict()).transpose()?,
                layout.entries.len(),
            )
        } else {
            (None, 0)
        };
        self.allocate(Object::GenericAlias(NativeGenericAliasStorage {
            info,
            native_class: class,
            dictionary,
            slot_values: vec![None; slots],
        }))
    }
    pub(crate) fn generic_alias_native_class(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::GenericAlias(storage) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected GenericAlias".into()));
        };
        let class = storage.native_class;
        drop(state);
        self.pin_values(&class.map(Value::Object).into_iter().collect::<Vec<_>>())?;
        Ok(class)
    }
    pub(crate) fn generic_alias_dictionary(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::GenericAlias(storage) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected GenericAlias".into()));
        };
        let dictionary = storage.dictionary;
        drop(state);
        self.pin_values(
            &dictionary
                .map(Value::Object)
                .into_iter()
                .collect::<Vec<_>>(),
        )?;
        Ok(dictionary)
    }
    pub(crate) fn replace_generic_alias_dictionary(
        &self,
        handle: ObjectHandle,
        dictionary: ObjectHandle,
    ) -> RuntimeResult<()> {
        if self.kind(dictionary)? != ObjectKind::Dict {
            return Err(RuntimeError::TypeError(
                "__dict__ must be set to a dictionary".into(),
            ));
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_handle(dictionary)?;
        let index = state.validate_handle(handle)?;
        let Object::GenericAlias(storage) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected GenericAlias".into()));
        };
        if storage.dictionary.is_none() {
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: "__dict__".into(),
            });
        }
        storage.dictionary = Some(dictionary);
        Ok(())
    }
}
