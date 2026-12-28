use super::*;

pub(crate) struct AtexitRunGuard {
    state: Weak<RefCell<State>>,
}
impl Drop for AtexitRunGuard {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            if let Ok(mut state) = state.try_borrow_mut() {
                state.atexit.entries.clear();
                state.atexit.run_depth -= 1;
            }
        }
    }
}

impl Heap {
    pub(crate) fn atexit_register(
        &self,
        callback: Value,
        arguments: CallArgs,
    ) -> RuntimeResult<()> {
        self.validate(&callback)?;
        for value in arguments.values() {
            self.validate(value)?;
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        let id = state.atexit.next_id;
        state.atexit.next_id = id.checked_add(1).ok_or(RuntimeError::Unsupported(
            "atexit registration identity exhausted",
        ))?;
        state.atexit.entries.push(crate::native_atexit::Entry {
            id,
            callback,
            arguments,
        });
        Ok(())
    }
    pub(crate) fn atexit_snapshot(&self) -> RuntimeResult<Vec<crate::native_atexit::Entry>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        Ok(state.atexit.entries.clone())
    }
    pub(crate) fn atexit_count(&self) -> RuntimeResult<usize> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        Ok(state.atexit.entries.len())
    }
    pub(crate) fn atexit_remove(&self, id: u64) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        state.atexit.entries.retain(|entry| entry.id != id);
        Ok(())
    }
    pub(crate) fn atexit_clear(&self) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        state.atexit.entries.clear();
        Ok(())
    }
    pub(crate) fn atexit_begin_run(
        &self,
    ) -> RuntimeResult<(AtexitRunGuard, Vec<crate::native_atexit::Entry>)> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        if state.atexit.run_depth >= 32 {
            return Err(RuntimeError::Unsupported(
                "recursive atexit execution reached the native stack safety limit",
            ));
        }
        state.atexit.run_depth += 1;
        let snapshot = state.atexit.entries.clone();
        Ok((
            AtexitRunGuard {
                state: Rc::downgrade(&self.state),
            },
            snapshot,
        ))
    }
}
