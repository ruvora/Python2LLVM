use super::*;

impl Heap {
    /// Keep the line error details traced without exposing them through the
    /// Python exception's ordinary attribute dictionary or args.
    pub(crate) fn store_pydantic_error_data(
        &self,
        exception: ObjectHandle,
        value: Value,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_value(&value)?;
        let index = state.validate_handle(exception)?;
        match &mut state.slots[index].object {
            Some(Object::Exception { info, .. }) => {
                info.value = value;
                Ok(())
            }
            _ => Err(RuntimeError::TypeError(
                "expected native pydantic-core exception".into(),
            )),
        }
    }
}
