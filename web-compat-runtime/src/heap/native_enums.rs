use super::*;
impl Heap {
    pub(crate) fn allocate_int_enum(
        &self,
        info: crate::NativeIntEnumInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::IntEnumMember(info))
    }
    pub fn int_enum_info(&self, handle: ObjectHandle) -> RuntimeResult<crate::NativeIntEnumInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::IntEnumMember(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected actual IntEnum member".into(),
            ));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
}
