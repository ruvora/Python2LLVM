use super::*;
impl Heap {
    pub(crate) fn allocate_integer_subclass(
        &self,
        class: ObjectHandle,
        integer: num_bigint::BigInt,
    ) -> RuntimeResult<ObjectHandle> {
        let _class = self.root(Value::Object(class))?;
        let dictionary = if self.type_has_instance_dictionary(class)? {
            Some(self.dict()?)
        } else {
            None
        };
        let _dictionary = dictionary
            .map(|h| self.root(Value::Object(h)))
            .transpose()?;
        self.allocate(Object::IntSubclass(
            crate::native_integers::NativeIntegerInfo {
                class,
                integer,
                dictionary,
            },
        ))
    }
    pub(crate) fn integer_subclass_info(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<crate::native_integers::NativeIntegerInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(handle)?;
        let Object::IntSubclass(info) = state.slots[i].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected actual native int subtype".into(),
            ));
        };
        Ok(info.clone())
    }
    pub(crate) fn replace_integer_dictionary(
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
        let i = state.validate_handle(handle)?;
        let Object::IntSubclass(info) = state.slots[i].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected actual native int subtype".into(),
            ));
        };
        if info.dictionary.is_none() {
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: "__dict__".into(),
            });
        }
        info.dictionary = Some(dictionary);
        Ok(())
    }
    pub(crate) fn set_integer_class(
        &self,
        handle: ObjectHandle,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        let info = self.integer_subclass_info(handle)?;
        let base = self.builtin_type(BuiltinType::Int)?;
        if class == base
            || self.kind(class)? != ObjectKind::Type
            || !self.is_subclass(class, base)?
            || self.cached_builtin_kind(class)?.is_some()
        {
            return Err(RuntimeError::TypeError(
                "__class__ assignment only supported for mutable types or ModuleType subclasses"
                    .into(),
            ));
        }
        if self.type_has_instance_dictionary(class)? != info.dictionary.is_some() {
            return Err(RuntimeError::TypeError(format!(
                "__class__ assignment: '{}' object layout differs from '{}'",
                self.type_metadata(class)?.name,
                self.type_metadata(info.class)?.name
            )));
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(handle)?;
        if let Object::IntSubclass(info) = state.slots[i].object.as_mut().unwrap() {
            info.class = class;
            Ok(())
        } else {
            unreachable!()
        }
    }
}
