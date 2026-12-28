use super::*;
impl Heap {
    pub(crate) fn allocate_super(&self, info: crate::SuperInfo) -> RuntimeResult<ObjectHandle> {
        for value in info.edges() {
            self.validate(&value)?;
        }
        self.allocate(Object::Super(info))
    }
    pub fn super_info(&self, handle: ObjectHandle) -> RuntimeResult<crate::SuperInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let info = match state.slots[index].object.as_ref().unwrap() {
            Object::Super(info) => info.clone(),
            _ => return Err(RuntimeError::TypeError("expected super object".into())),
        };
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
    pub(crate) fn replace_super_info(
        &self,
        handle: ObjectHandle,
        info: crate::SuperInfo,
    ) -> RuntimeResult<()> {
        for value in info.edges() {
            self.validate(&value)?;
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Super(stored) => {
                *stored = info;
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected super object".into())),
        }
    }
}
