use super::*;

impl Heap {
    pub(crate) fn new_slice(&self, parts: [Value; 3]) -> RuntimeResult<ObjectHandle> {
        for part in &parts {
            self.validate(part)?;
        }
        self.allocate(Object::Slice(parts))
    }

    pub(crate) fn slice_parts(&self, handle: ObjectHandle) -> RuntimeResult<[Value; 3]> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Slice(parts) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected slice object".into()));
        };
        let parts = parts.clone();
        drop(state);
        self.pin_values(&parts)?;
        Ok(parts)
    }
}
