use super::*;

impl Heap {
    pub(crate) fn allocate_getset_descriptor(
        &self,
        info: crate::GetSetDescriptorInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::GetSetDescriptor(info))
    }

    pub fn getset_descriptor_info(
        &self,
        descriptor: ObjectHandle,
    ) -> RuntimeResult<crate::GetSetDescriptorInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(descriptor)?;
        let Object::GetSetDescriptor(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected getset descriptor".into()));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(&[Value::Object(info.owner)])?;
        Ok(info)
    }

    pub(crate) fn getset_descriptor_qualname(
        &self,
        descriptor: ObjectHandle,
    ) -> RuntimeResult<String> {
        let _descriptor = self.root(Value::Object(descriptor))?;
        let info = self.getset_descriptor_info(descriptor)?;
        if let Some(qualname) = info.qualname_cache {
            return Ok(qualname);
        }
        // Read the owner's metadata with no heap-state borrow held. Cache only
        // the first successful read, as CPython does for mutable owner types.
        let qualname = format!("{}.{}", self.type_qualname(info.owner)?, info.name);
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(descriptor)?;
        let Object::GetSetDescriptor(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected getset descriptor".into()));
        };
        Ok(info.qualname_cache.get_or_insert(qualname).clone())
    }
}
