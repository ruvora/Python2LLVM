use super::*;

impl Heap {
    /// Internal native lookup, without materializing a Python frame snapshot.
    /// Active AOT frames already trace the actual exposed globals dictionary.
    pub(crate) fn type_construction_globals(&self) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        Ok(state
            .frames
            .iter()
            .rev()
            .find_map(|frame| frame.source.as_ref().map(|source| source.globals)))
    }
}
