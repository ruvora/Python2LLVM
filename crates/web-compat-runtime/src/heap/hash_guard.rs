use super::*;

pub(crate) struct NativeHashGuard {
    heap: Heap,
}

impl Drop for NativeHashGuard {
    fn drop(&mut self) {
        if let Ok(mut state) = self.heap.state.try_borrow_mut() {
            state.native_hash_depth -= 1;
        }
    }
}

impl Heap {
    pub(crate) fn begin_native_key_lookup(&self) -> RuntimeResult<NativeHashGuard> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        if state.native_hash_depth >= 32 {
            return Err(RuntimeError::Unsupported(
                "native dictionary key callbacks reached the recursion safety limit",
            ));
        }
        state.native_hash_depth += 1;
        Ok(NativeHashGuard { heap: self.clone() })
    }
    pub(crate) fn begin_native_hash(&self) -> RuntimeResult<NativeHashGuard> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        if state.native_hash_depth >= 32 {
            return Err(RuntimeError::Unsupported(
                "native hash callbacks reached the recursion safety limit",
            ));
        }
        state.native_hash_depth += 1;
        Ok(NativeHashGuard { heap: self.clone() })
    }
}
