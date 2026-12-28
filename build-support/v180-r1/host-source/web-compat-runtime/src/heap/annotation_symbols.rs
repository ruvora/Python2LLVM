use super::*;
impl Heap {
    pub(crate) fn allocate_annotation_symbol(
        &self,
        info: crate::AnnotationSymbolInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::AnnotationSymbol(info))
    }
    pub fn annotation_symbol_info(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<crate::AnnotationSymbolInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::AnnotationSymbol(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected native annotation stringifier".into(),
            ));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
}
