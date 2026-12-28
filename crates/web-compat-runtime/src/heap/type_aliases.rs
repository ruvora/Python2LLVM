use super::*;
pub(crate) struct TypeAliasEvaluation {
    heap: Heap,
    owner: ObjectHandle,
}
impl Drop for TypeAliasEvaluation {
    fn drop(&mut self) {
        if let Ok(mut state) = self.heap.state.try_borrow_mut() {
            if let Ok(i) = state.validate_handle(self.owner) {
                if let Some(Object::TypeAlias(info)) = state.slots[i].object.as_mut() {
                    info.evaluating = false;
                }
            }
        }
    }
}
impl Heap {
    pub(crate) fn allocate_type_alias(
        &self,
        info: crate::NativeTypeAlias,
    ) -> RuntimeResult<ObjectHandle> {
        for v in info.edges() {
            self.validate(&v)?;
        }
        self.allocate(Object::TypeAlias(info))
    }
    pub fn type_alias_info(&self, h: ObjectHandle) -> RuntimeResult<crate::NativeTypeAlias> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::TypeAlias(info) = state.slots[i].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected TypeAliasType".into()));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
    pub(crate) fn begin_type_alias_evaluation(
        &self,
        h: ObjectHandle,
    ) -> RuntimeResult<TypeAliasEvaluation> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::TypeAlias(info) = state.slots[i].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected TypeAliasType".into()));
        };
        if info.evaluating {
            return Err(RuntimeError::Unsupported(
                "recursive type alias evaluation requires RecursionError support",
            ));
        }
        info.evaluating = true;
        Ok(TypeAliasEvaluation {
            heap: self.clone(),
            owner: h,
        })
    }
    pub(crate) fn cache_type_alias_value(
        &self,
        h: ObjectHandle,
        value: Value,
    ) -> RuntimeResult<()> {
        self.validate(&value)?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::TypeAlias(info) = state.slots[i].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected TypeAliasType".into()));
        };
        info.value = Some(value);
        Ok(())
    }
}
