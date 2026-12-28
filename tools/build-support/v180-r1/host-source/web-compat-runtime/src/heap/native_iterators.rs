use super::*;
impl Heap {
    pub(crate) fn allocate_native_iterator(
        &self,
        info: crate::NativeIteratorInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::NativeIterator(info))
    }
    pub fn native_iterator_info(
        &self,
        object: ObjectHandle,
    ) -> RuntimeResult<crate::NativeIteratorInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(object)?;
        let Object::NativeIterator(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected native builtin iterator".into(),
            ));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
    pub(crate) fn native_iterator_take_index(
        &self,
        object: ObjectHandle,
    ) -> RuntimeResult<num_bigint::BigInt> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(object)?;
        let Object::NativeIterator(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected native builtin iterator".into(),
            ));
        };
        let n = info.index.clone();
        info.index += 1;
        Ok(n)
    }
}
