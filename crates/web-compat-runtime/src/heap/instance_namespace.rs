use super::*;
pub(crate) struct AttributeAccess {
    heap: Heap,
}
impl Drop for AttributeAccess {
    fn drop(&mut self) {
        if let Ok(mut state) = self.heap.state.try_borrow_mut() {
            state.attribute_depth -= 1;
        }
    }
}
impl Heap {
    pub(crate) fn begin_attribute_access(&self) -> RuntimeResult<AttributeAccess> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        if state.attribute_depth >= 32 {
            return Err(RuntimeError::Unsupported(
                "attribute access reached the native recursion safety limit; Python recursion-limit semantics are not implemented",
            ));
        }
        state.attribute_depth += 1;
        Ok(AttributeAccess { heap: self.clone() })
    }
    pub fn instance_dictionary(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        if self.kind(handle)?==ObjectKind::UnicodeSubclass{return self.unicode_subclass_dictionary(handle);}
        if self.kind(handle)?==ObjectKind::IntSubclass{return self.integer_subclass_info(handle)?.dictionary.ok_or(RuntimeError::AttributeMissing{object:handle,name:"__dict__".into()});}
        let _owner = self.root(Value::Object(handle))?;
        if self.kind(handle)?==ObjectKind::Instance && !self.type_has_instance_dictionary(self.instance_class(handle)?)? {
            return Err(RuntimeError::AttributeMissing{object:handle,name:"__dict__".into()});
        }
        let values = {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            let index = state.validate_handle(handle)?;
            let object = state.slots[index].object.as_ref().unwrap();
            if let Some(dictionary) = object.attribute_dictionary() {
                return Ok(dictionary);
            }
            match object {
                Object::Instance { attributes, .. } => attributes.clone(),
                Object::Exception { info, .. } => info.attributes.clone(),
                _ => {
                    return Err(RuntimeError::TypeError(
                        "expected native instance or exception".into(),
                    ));
                }
            }
        };
        if self.kind(handle)? == ObjectKind::Instance
            && self
                .cached_builtin_kind(self.instance_class(handle)?)?
                .is_some()
        {
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: "__dict__".into(),
            });
        }
        let dictionary = self.dict()?;
        let _dictionary = self.root(Value::Object(dictionary))?;
        for (name, value) in values {
            self.dict_set(dictionary, Value::from(name), value)?;
        }
        self.replace_instance_dictionary(handle, dictionary)?;
        Ok(dictionary)
    }
    pub(crate) fn replace_instance_dictionary(
        &self,
        handle: ObjectHandle,
        dictionary: ObjectHandle,
    ) -> RuntimeResult<()> {
        if self.kind(handle)?==ObjectKind::UnicodeSubclass{return self.replace_unicode_dictionary(handle,dictionary);}
        if self.kind(handle)?==ObjectKind::IntSubclass{return self.replace_integer_dictionary(handle,dictionary);}
        if self.kind(handle)?==ObjectKind::Instance && !self.type_has_instance_dictionary(self.instance_class(handle)?)? {
            return Err(RuntimeError::AttributeMissing{object:handle,name:"__dict__".into()});
        }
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
        match state.slots[index].object.as_mut().unwrap() {
            Object::Instance {
                dictionary: storage,
                attributes,
                ..
            } => {
                *storage = Some(dictionary);
                attributes.clear();
            }
            Object::Exception { info, .. } => {
                info.dictionary = Some(dictionary);
                info.attributes.clear();
            }
            _ => return Err(RuntimeError::TypeError("expected instance".into())),
        };
        Ok(())
    }
}
