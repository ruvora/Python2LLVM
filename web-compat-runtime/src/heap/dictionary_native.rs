use super::*;
impl Heap {
    pub(crate) fn dictionary_subtype(&self, class: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let base = self.builtin_type(BuiltinType::Dict)?;
        if !self.is_subclass(class, base)? {
            return Err(RuntimeError::TypeError(
                "dict.__new__: class is not a dict subtype".into(),
            ));
        }
        if class == base {
            return self.dict();
        }
        let attributes = if self.type_has_instance_dictionary(class)?{Some(self.dict()?)}else{None};
        self.allocate(Object::Dict(Dictionary {
            slot_values:vec![None;self.type_slot_layout(class)?.entries.len()],
            native_class: Some(class),
            attribute_dictionary: attributes,
            ..Default::default()
        }))
    }
    pub fn dictionary_native_class(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Dict(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected dict".into()));
        };
        let class = info.native_class;
        drop(state);
        self.pin_values(&class.into_iter().map(Value::Object).collect::<Vec<_>>())?;
        Ok(class)
    }
    pub(crate) fn configure_annotation_dictionary(
        &self,
        handle: ObjectHandle,
        class: ObjectHandle,
        context: ObjectHandle,
    ) -> RuntimeResult<()> {
        if !self.is_subclass(class, self.builtin_type(BuiltinType::Dict)?)? {
            return Err(RuntimeError::TypeError(
                "annotation namespace class must derive from dict".into(),
            ));
        }
        self.annotation_context_info(context)?;
        let _roots = [
            self.root(Value::Object(handle))?,
            self.root(Value::Object(class))?,
            self.root(Value::Object(context))?,
        ];
        let attributes = self.dict()?;
        let slot_values=vec![None;self.type_slot_layout(class)?.entries.len()];
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Dict(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected dict".into()));
        };
        if let Some(existing) = info.missing_context {
            return if existing == context && info.native_class == Some(class) {
                Ok(())
            } else {
                Err(RuntimeError::Unsupported(
                    "an annotation dictionary cannot be rebound to another execution context",
                ))
            };
        }
        info.native_class = Some(class);
        info.slot_values=slot_values;
        info.attribute_dictionary = Some(attributes);
        info.missing_context = Some(context);
        Ok(())
    }
    pub(crate) fn dictionary_missing_context(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Dict(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected dict".into()));
        };
        let context = info.missing_context;
        drop(state);
        self.pin_values(&context.into_iter().map(Value::Object).collect::<Vec<_>>())?;
        Ok(context)
    }
    pub(crate) fn dictionary_attribute_dictionary(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<ObjectHandle> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Dict(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected dict".into()));
        };
        let dictionary =
            info.attribute_dictionary
                .ok_or_else(|| RuntimeError::AttributeMissing {
                    object: handle,
                    name: "__dict__".into(),
                })?;
        drop(state);
        self.pin_values(&[Value::Object(dictionary)])?;
        Ok(dictionary)
    }
}
