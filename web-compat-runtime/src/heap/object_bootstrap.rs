use super::*;
impl Heap {
    pub(crate) fn cached_builtin_kind(
        &self,
        class: ObjectHandle,
    ) -> RuntimeResult<Option<BuiltinType>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_handle(class)?;
        Ok(state
            .builtin_types
            .iter()
            .find_map(|(kind, handle)| (*handle == class).then_some(*kind)))
    }
}
