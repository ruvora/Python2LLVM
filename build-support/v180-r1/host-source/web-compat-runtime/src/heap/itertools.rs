use super::*;
use crate::itertools::{ItertoolsState, NativeItertoolsInfo};
pub(crate) struct ItertoolsOperation {
    heap: Heap,
    handle: ObjectHandle,
    repr: bool,
}
impl Drop for ItertoolsOperation {
    fn drop(&mut self) {
        if let Ok(mut state) = self.heap.state.try_borrow_mut() {
            if let Ok(i) = state.validate_handle(self.handle) {
                if let Some(Object::ItertoolsIterator(info)) = &mut state.slots[i].object {
                    if self.repr {
                        info.repr_running = false;
                    } else {
                        info.running = false;
                    }
                }
            }
        }
    }
}
impl Heap {
    pub(crate) fn allocate_itertools(
        &self,
        info: NativeItertoolsInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::ItertoolsIterator(info))
    }
    pub(crate) fn itertools_snapshot(&self, h: ObjectHandle) -> RuntimeResult<NativeItertoolsInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::ItertoolsIterator(info) = state.slots[i].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected native itertools iterator".into(),
            ));
        };
        Ok(info.clone())
    }
    pub fn itertools_info(&self, h: ObjectHandle) -> RuntimeResult<NativeItertoolsInfo> {
        let info = self.itertools_snapshot(h)?;
        self.pin_values(&info.edges())?;
        Ok(info)
    }
    pub(crate) fn itertools_kind(&self, h: ObjectHandle) -> RuntimeResult<crate::ItertoolsKind> {
        Ok(self.itertools_snapshot(h)?.kind)
    }
    pub(crate) fn store_itertools_state(
        &self,
        h: ObjectHandle,
        value: ItertoolsState,
    ) -> RuntimeResult<()> {
        for edge in value.edges() {
            self.validate(&edge)?;
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::ItertoolsIterator(info) = state.slots[i].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected native itertools iterator".into(),
            ));
        };
        info.state = value;
        Ok(())
    }
    pub(crate) fn clear_itertools_islice(&self, h: ObjectHandle) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::ItertoolsIterator(NativeItertoolsInfo {
            state: ItertoolsState::Islice { source, .. },
            ..
        }) = state.slots[i].object.as_mut().unwrap()
        else {
            return Err(RuntimeError::TypeError(
                "expected native itertools.islice".into(),
            ));
        };
        *source = None;
        Ok(())
    }
    pub(crate) fn begin_itertools_operation(
        &self,
        h: ObjectHandle,
        repr: bool,
    ) -> RuntimeResult<ItertoolsOperation> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::ItertoolsIterator(info) = state.slots[i].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected native itertools iterator".into(),
            ));
        };
        let flag = if repr {
            &mut info.repr_running
        } else {
            &mut info.running
        };
        if *flag {
            return Err(RuntimeError::Unsupported(if repr {
                "recursive native itertools representation is not implemented"
            } else {
                "reentrant next() on the same native itertools iterator is not implemented"
            }));
        }
        *flag = true;
        Ok(ItertoolsOperation {
            heap: self.clone(),
            handle: h,
            repr,
        })
    }
}
