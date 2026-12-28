use super::*;
impl Heap {
    pub(crate) fn allocate_class_method_descriptor(
        &self,
        info: crate::MethodDescriptorInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::ClassMethodDescriptor(info))
    }
    pub(crate) fn allocate_method_wrapper(
        &self,
        info: crate::MethodWrapperInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::MethodWrapper(info))
    }
    pub fn method_wrapper_info(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<crate::MethodWrapperInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::MethodWrapper(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected method-wrapper".into()));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(&[Value::Object(info.descriptor), info.receiver.clone()])?;
        Ok(info)
    }
    pub(crate) fn store_native_method_doc(
        &self,
        handle: ObjectHandle,
        doc: Option<String>,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Function(function) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected native method".into()));
        };
        if !function.builtin {
            return Err(RuntimeError::TypeError(
                "expected native builtin method".into(),
            ));
        }
        function.doc = doc.map(Value::from).unwrap_or(Value::None);
        Ok(())
    }
    pub(crate) fn allocate_method_descriptor(
        &self,
        info: crate::MethodDescriptorInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::MethodDescriptor(info))
    }
    pub fn method_descriptor_info(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<crate::MethodDescriptorInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let (Object::MethodDescriptor(info) | Object::ClassMethodDescriptor(info)) =
            state.slots[index].object.as_ref().unwrap()
        else {
            return Err(RuntimeError::TypeError("expected method descriptor".into()));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(&[Value::Object(info.owner)])?;
        Ok(info)
    }
}
