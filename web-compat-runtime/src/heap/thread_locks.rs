use super::*;
use std::sync::Arc;
impl Heap {
    pub(crate) fn allocate_thread_lock(
        &self,
        state: Arc<crate::NativeThreadLock>,
        reentrant: bool,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(if reentrant {
            Object::ThreadRLock(state)
        } else {
            Object::ThreadLock(state)
        })
    }
    /// No Heap/Value crosses a thread boundary. Trusted host code may hold only
    /// this pure Rust synchronization primitive while using another OS thread.
    pub fn thread_lock_state(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<Arc<crate::NativeThreadLock>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_ref().unwrap() {
            Object::ThreadLock(lock) | Object::ThreadRLock(lock) => Ok(lock.clone()),
            _ => Err(RuntimeError::TypeError(
                "expected native thread lock".into(),
            )),
        }
    }
}
