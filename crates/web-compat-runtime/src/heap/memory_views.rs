use super::*;
use crate::memory_views::MemoryView;

impl Heap {
    pub(crate) fn allocate_memory_view(&self, view: MemoryView) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::MemoryView(Some(Box::new(view))))
    }

    pub(crate) fn memory_view(&self, handle: ObjectHandle) -> RuntimeResult<MemoryView> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let slot = state.validate_handle(handle)?;
        match state.slots[slot].object.as_ref().unwrap() {
            Object::MemoryView(Some(view)) => Ok((**view).clone()),
            Object::MemoryView(None) => Err(RuntimeError::ValueError(
                "operation forbidden on released memoryview object".into(),
            )),
            _ => Err(RuntimeError::TypeError("expected memoryview".into())),
        }
    }

    pub(crate) fn release_memory_view(&self, handle: ObjectHandle) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let slot = state.validate_handle(handle)?;
        let Some(Object::MemoryView(view)) = state.slots[slot].object.as_mut() else {
            return Err(RuntimeError::TypeError("expected memoryview".into()));
        };
        *view = None;
        Ok(())
    }
}
