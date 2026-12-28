use super::*;

#[derive(Clone, Debug)]
pub(crate) struct NativeUnicodeInfo {
    pub class: ObjectHandle,
    pub text: Rc<str>,
    pub dictionary: Option<ObjectHandle>,
    pub slot_values: Vec<Option<Value>>,
}
impl NativeUnicodeInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        std::iter::once(Value::Object(self.class))
            .chain(self.dictionary.map(Value::Object))
            .chain(self.slot_values.iter().flatten().cloned())
            .collect()
    }
}
impl Heap {
    /// Read immutable native Unicode data without invoking Python conversion
    /// slots. The returned Rc keeps only the text alive, not the Python object.
    pub fn native_unicode(&self, value: &Value) -> RuntimeResult<Option<Rc<str>>> {
        self.validate(value)?;
        match value {
            Value::Unicode(text) => Ok(Some(text.clone())),
            Value::Object(handle) if self.kind(*handle)? == ObjectKind::UnicodeSubclass => {
                let state = self
                    .state
                    .try_borrow()
                    .map_err(|_| RuntimeError::BorrowConflict)?;
                let index = state.validate_handle(*handle)?;
                let Object::UnicodeSubclass(info) = state.slots[index].object.as_ref().unwrap()
                else {
                    unreachable!()
                };
                Ok(Some(info.text.clone()))
            }
            _ => Ok(None),
        }
    }
    pub(crate) fn allocate_unicode_subclass(
        &self,
        class: ObjectHandle,
        text: Rc<str>,
    ) -> RuntimeResult<ObjectHandle> {
        let _class = self.root(Value::Object(class))?;
        let count = self.type_slot_layout(class)?.entries.len();
        self.allocate(Object::UnicodeSubclass(NativeUnicodeInfo {
            class,
            text,
            dictionary: None,
            slot_values: vec![None; count],
        }))
    }
    pub(crate) fn unicode_subclass_dictionary(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<ObjectHandle> {
        let _owner = self.root(Value::Object(handle))?;
        if !self.type_has_instance_dictionary(self.instance_class(handle)?)? {
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: "__dict__".into(),
            });
        }
        {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            let index = state.validate_handle(handle)?;
            let Object::UnicodeSubclass(info) = state.slots[index].object.as_ref().unwrap() else {
                return Err(RuntimeError::TypeError(
                    "expected native Unicode subtype".into(),
                ));
            };
            if let Some(dictionary) = info.dictionary {
                return Ok(dictionary);
            }
        }
        let dictionary = self.dict()?;
        self.replace_unicode_dictionary(handle, dictionary)?;
        Ok(dictionary)
    }
    pub(crate) fn replace_unicode_dictionary(
        &self,
        handle: ObjectHandle,
        dictionary: ObjectHandle,
    ) -> RuntimeResult<()> {
        if !self.type_has_instance_dictionary(self.instance_class(handle)?)? {
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: "__dict__".into(),
            });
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
        let index = state.validate_handle(handle)?;
        let Object::UnicodeSubclass(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected native Unicode subtype".into(),
            ));
        };
        info.dictionary = Some(dictionary);
        Ok(())
    }
    pub(crate) fn set_unicode_class(
        &self,
        handle: ObjectHandle,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        let string = self.builtin_type(BuiltinType::Str)?;
        if class == string
            || self.kind(class)? != ObjectKind::Type
            || !self.is_subclass(class, string)?
            || self.cached_builtin_kind(class)?.is_some()
        {
            return Err(RuntimeError::TypeError(
                "__class__ assignment only supported for mutable types or ModuleType subclasses"
                    .into(),
            ));
        }
        let current = self.instance_class(handle)?;
        let a = self.type_slot_layout(current)?;
        let b = self.type_slot_layout(class)?;
        if a.dictionary != b.dictionary
            || a.weakrefs != b.weakrefs
            || a.entries
                .iter()
                .map(|(_, name)| name)
                .ne(b.entries.iter().map(|(_, name)| name))
        {
            return Err(RuntimeError::TypeError(format!(
                "__class__ assignment: '{}' object layout differs from '{}'",
                self.type_metadata(class)?.name,
                self.type_metadata(current)?.name
            )));
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::UnicodeSubclass(info) = state.slots[index].object.as_mut().unwrap() else {
            unreachable!()
        };
        info.class = class;
        Ok(())
    }
}
