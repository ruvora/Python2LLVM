use super::*;
impl Heap {
    pub(crate) fn stat_result(&self, info: crate::NativeStatResult) -> RuntimeResult<ObjectHandle> {
        for value in info.edges() {
            self.validate(&value)?;
        }
        self.allocate(Object::StatResult(info))
    }
    pub fn stat_result_info(&self, h: ObjectHandle) -> RuntimeResult<crate::NativeStatResult> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let info = match state.slots[i].object.as_ref().unwrap() {
            Object::StatResult(info) => info.clone(),
            _ => return Err(RuntimeError::TypeError("expected stat_result".into())),
        };
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
}
