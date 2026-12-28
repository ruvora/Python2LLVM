use super::*;

impl Heap {
    pub(crate) fn store_exception_group(
        &self,
        exception: ObjectHandle,
        info: crate::exception_groups::NativeExceptionGroup,
    ) -> RuntimeResult<()> {
        self.validate(&info.message)?;
        self.tuple_items(info.exceptions)?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(exception)?;
        if !matches!(state.slots[index].object, Some(Object::Exception { .. })) {
            return Err(RuntimeError::TypeError("expected exception".into()));
        }
        state.exception_groups.insert(exception, info);
        Ok(())
    }
    pub(crate) fn exception_group_info(
        &self,
        exception: ObjectHandle,
    ) -> RuntimeResult<Option<crate::exception_groups::NativeExceptionGroup>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_handle(exception)?;
        let info = state.exception_groups.get(&exception).cloned();
        drop(state);
        if let Some(info) = &info {
            self.pin_values(&info.edges())?;
        }
        Ok(info)
    }
    pub fn is_exception_group(&self, exception: ObjectHandle) -> RuntimeResult<bool> {
        Ok(self.exception_group_info(exception)?.is_some())
    }
    pub fn exception_group_children(&self, exception: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        self.exception_group_info(exception)?
            .map(|v| v.exceptions)
            .ok_or_else(|| RuntimeError::TypeError("expected a BaseExceptionGroup instance".into()))
    }
}

/// Does not root the exception: the native call owns the receiver root. This
/// guard only prevents native C-stack growth across nested repr callbacks.
pub(crate) struct GroupReprGuard {
    state: Weak<RefCell<State>>,
    exception: ObjectHandle,
}
impl Drop for GroupReprGuard {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            if let Ok(mut state) = state.try_borrow_mut() {
                state.exception_group_reprs.remove(&self.exception);
            }
        }
    }
}
impl Heap {
    pub(crate) fn begin_exception_group_repr(
        &self,
        exception: ObjectHandle,
    ) -> RuntimeResult<GroupReprGuard> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_handle(exception)?;
        if state.exception_group_reprs.len() >= 64 || !state.exception_group_reprs.insert(exception)
        {
            return Err(RuntimeError::Unsupported("recursive or deeply nested exception-group repr requires native recursion-limit support"));
        }
        Ok(GroupReprGuard {
            state: Rc::downgrade(&self.state),
            exception,
        })
    }
}
