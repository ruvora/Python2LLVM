use super::*;
use crate::native_deque::DequeState;

impl Heap {
    pub(crate) fn allocate_deque(&self, deque: DequeState) -> RuntimeResult<ObjectHandle> {
        for value in &deque.items {
            self.validate(value)?;
        }
        self.allocate(Object::Deque(Box::new(deque)))
    }

    pub(crate) fn read_deque<T>(
        &self,
        handle: ObjectHandle,
        read: impl FnOnce(&DequeState) -> T,
    ) -> RuntimeResult<T> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Some(Object::Deque(deque)) = &state.slots[index].object else {
            return Err(RuntimeError::TypeError("expected deque".into()));
        };
        Ok(read(deque))
    }

    pub(crate) fn mutate_deque<T>(
        &self,
        handle: ObjectHandle,
        mutate: impl FnOnce(&mut DequeState) -> RuntimeResult<T>,
    ) -> RuntimeResult<T> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Some(Object::Deque(deque)) = &mut state.slots[index].object else {
            return Err(RuntimeError::TypeError("expected deque".into()));
        };
        mutate(deque)
    }

    pub(crate) fn mark_deque_iterator_mutated(&self, handle: ObjectHandle) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Some(Object::Iterator(IteratorState {
            kind: crate::iterators::IteratorKind::Deque { failed, .. },
            ..
        })) = &mut state.slots[index].object
        else {
            return Err(RuntimeError::TypeError("expected deque iterator".into()));
        };
        *failed = true;
        Ok(())
    }
}
