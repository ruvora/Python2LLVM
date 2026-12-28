use super::*;
impl Heap {
    pub(crate) fn store_os_error(
        &self,
        e: ObjectHandle,
        info: crate::NativeOsError,
    ) -> RuntimeResult<()> {
        for value in info.edges() {
            self.validate(&value)?;
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(e)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Exception { info: exception, .. } => {
                exception.os_error = Some(info);
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected OSError".into())),
        }
    }
}
