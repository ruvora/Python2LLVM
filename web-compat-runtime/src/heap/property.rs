use super::*;
impl Heap {
    pub(crate) fn exception_store_attribute_context(
        &self,
        handle: ObjectHandle,
        name: &str,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        if let Some(value) = &value {
            state.validate_value(value)?;
        }
        let index = state.validate_handle(handle)?;
        let Object::Exception { info, .. } = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected exception".into()));
        };
        match name {
            "name" => info.attribute_name = value,
            "obj" => info.attribute_obj = value,
            _ => {
                return Err(RuntimeError::ValueError(
                    "unknown AttributeError slot".into(),
                ));
            }
        }
        Ok(())
    }
    pub(crate) fn builtin_class_identity(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<Option<BuiltinType>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_handle(handle)?;
        Ok(state
            .builtin_types
            .iter()
            .find_map(|(kind, value)| (*value == handle).then_some(*kind)))
    }
    pub(crate) fn allocate_property(
        &self,
        info: crate::PropertyInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate_property_of(self.builtin_type(BuiltinType::Property)?,info,None)
    }
    pub fn property_info(&self, handle: ObjectHandle) -> RuntimeResult<crate::PropertyInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let result = match state.slots[index].object.as_ref().unwrap() {
            Object::Property(info) => info.info.clone(),
            _ => return Err(RuntimeError::TypeError("expected native property".into())),
        };
        drop(state);
        self.pin_values(&[
            result.fget.clone(),
            result.fset.clone(),
            result.fdel.clone(),
            result.doc.clone(),
        ])?;
        if let Some(name) = &result.name {
            self.pin_values(std::slice::from_ref(name))?;
        }
        Ok(result)
    }
    pub(crate) fn property_store_doc(
        &self,
        handle: ObjectHandle,
        value: Value,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_value(&value)?;
        let index = state.validate_handle(handle)?;
        let Object::Property(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected property".into()));
        };
        info.info.doc = value;
        Ok(())
    }
    pub(crate) fn property_store_name(
        &self,
        handle: ObjectHandle,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        if let Some(value) = &value {
            state.validate_value(value)?;
        }
        let index = state.validate_handle(handle)?;
        let Object::Property(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected property".into()));
        };
        info.info.name = value;
        Ok(())
    }
    /// Remove a raw native storage entry. Python descriptor deletion belongs to
    /// delete_attribute; this host helper intentionally matches set_attr.
    pub fn remove_attr(&self, handle: ObjectHandle, name: &str) -> RuntimeResult<Option<Value>> {
        if self.kind(handle)?==ObjectKind::UnicodeSubclass {let state=self.state.try_borrow().map_err(|_|RuntimeError::BorrowConflict)?;let index=state.validate_handle(handle)?;if let Object::UnicodeSubclass(info)=state.slots[index].object.as_ref().unwrap(){if info.dictionary.is_none(){return Ok(None);}}}
        if self.kind(handle)?==ObjectKind::IntSubclass && self.integer_subclass_info(handle)?.dictionary.is_none(){return Ok(None);}
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        if let Some(dictionary) = state.slots[index]
            .object
            .as_ref()
            .unwrap()
            .attribute_dictionary()
        {
            drop(state);
            return self.dict_remove(dictionary, &Value::from(name));
        }
        let attributes = match state.slots[index].object.as_mut().unwrap() {
            Object::Instance { attributes, .. }
            | Object::Type { attributes, .. }
            | Object::Module { attributes, .. } => attributes,
            Object::Exception { info, .. } => &mut info.attributes,
            _ => {
                return Err(RuntimeError::Unsupported(
                    "raw attribute removal for this native layout is not implemented",
                ));
            }
        };
        let removed = attributes
            .iter()
            .position(|(key, _)| key == name)
            .map(|index| attributes.remove(index).1);
        drop(state);
        if let Some(value) = &removed {
            self.pin_values(std::slice::from_ref(value))?;
        }
        Ok(removed)
    }
}
