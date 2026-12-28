use super::*;
impl Heap {
    // Template-specific empty tuple identity, without changing the public tuple
    // allocator or private marker tuples used by existing builtin ABIs.
    pub(crate) fn template_empty_tuple(&self) -> RuntimeResult<ObjectHandle> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        if let Some(handle) = state.template_empty_tuple {
            return Ok(handle);
        }
        drop(state);
        let tuple = self.tuple(vec![])?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        state.template_empty_tuple = Some(tuple);
        Ok(tuple)
    }
    pub(crate) fn allocate_template(
        &self,
        info: crate::TemplateInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::Template(info))
    }
    pub(crate) fn allocate_interpolation(
        &self,
        info: crate::InterpolationInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::Interpolation(info))
    }
    pub fn template_info(&self, handle: ObjectHandle) -> RuntimeResult<crate::TemplateInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let result = match state.slots[index].object.as_ref().unwrap() {
            Object::Template(info) => Ok(info.clone()),
            _ => Err(RuntimeError::TypeError("expected Template".into())),
        }?;
        drop(state);
        self.pin_values(&[
            Value::Object(result.strings),
            Value::Object(result.interpolations),
        ])?;
        Ok(result)
    }
    pub fn interpolation_info(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<crate::InterpolationInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let result = match state.slots[index].object.as_ref().unwrap() {
            Object::Interpolation(info) => Ok(info.clone()),
            _ => Err(RuntimeError::TypeError("expected Interpolation".into())),
        }?;
        drop(state);
        self.pin_values(std::slice::from_ref(&result.value))?;
        Ok(result)
    }
}
