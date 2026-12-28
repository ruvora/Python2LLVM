use super::*;
impl Heap {
    pub(crate) fn allocate_anext_awaitable(
        &self,
        info: crate::NativeAnextAwaitableInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.validate(&info.wrapped)?;
        self.validate(&info.default)?;
        self.allocate(Object::AnextAwaitable(info))
    }
    pub fn anext_awaitable_info(
        &self,
        h: ObjectHandle,
    ) -> RuntimeResult<crate::NativeAnextAwaitableInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(h)?;
        let Object::AnextAwaitable(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected anext_awaitable".into()));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
}
