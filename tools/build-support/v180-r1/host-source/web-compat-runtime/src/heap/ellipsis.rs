use super::*;
impl Heap {
    pub fn ellipsis(&self) -> RuntimeResult<ObjectHandle> {
        {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            state.owner()?;
            if let Some(handle) = state.ellipsis_singleton {
                return Ok(handle);
            }
        }
        let handle = self.allocate(Object::Ellipsis)?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.ellipsis_singleton = Some(handle);
        Ok(handle)
    }
}
