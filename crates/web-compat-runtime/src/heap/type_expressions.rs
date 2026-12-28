use super::*;
pub(crate) struct TypeExpressionGuard {
    heap: Heap,
}
impl Drop for TypeExpressionGuard {
    fn drop(&mut self) {
        if let Ok(mut state) = self.heap.state.try_borrow_mut() {
            state.type_expression_depth -= 1;
        }
    }
}
impl Heap {
    pub(crate) fn begin_type_expression(&self) -> RuntimeResult<TypeExpressionGuard> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        if state.type_expression_depth >= 32 {
            return Err(RuntimeError::Unsupported(
                "native type-expression recursion safety limit reached; Python recursion-limit semantics are not implemented",
            ));
        }
        state.type_expression_depth += 1;
        Ok(TypeExpressionGuard { heap: self.clone() })
    }
    pub(crate) fn allocate_generic_alias(
        &self,
        info: crate::NativeGenericAliasInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate_native_generic_alias(info,None)
    }
    pub fn generic_alias_info(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<crate::NativeGenericAliasInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::GenericAlias(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected actual GenericAlias".into(),
            ));
        };
        let info = info.info.clone();
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
    pub(crate) fn store_generic_alias_parameters(
        &self,
        handle: ObjectHandle,
        parameters: ObjectHandle,
    ) -> RuntimeResult<()> {
        if self.kind(parameters)? != ObjectKind::Tuple {
            return Err(RuntimeError::TypeError(
                "type parameters must be tuple".into(),
            ));
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::GenericAlias(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected GenericAlias".into()));
        };
        info.info.parameters = Some(parameters);
        Ok(())
    }
    pub(crate) fn allocate_union(
        &self,
        info: crate::NativeUnionInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::Union(info))
    }
    pub fn union_info(&self, handle: ObjectHandle) -> RuntimeResult<crate::NativeUnionInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Union(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected actual Union".into()));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
    pub(crate) fn store_union_parameters(
        &self,
        handle: ObjectHandle,
        parameters: ObjectHandle,
    ) -> RuntimeResult<()> {
        if self.kind(parameters)? != ObjectKind::Tuple {
            return Err(RuntimeError::TypeError(
                "type parameters must be tuple".into(),
            ));
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Union(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected Union".into()));
        };
        info.parameters = Some(parameters);
        Ok(())
    }
    pub fn generic_alias_iterator(&self, source: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        if self.kind(source)? != ObjectKind::GenericAlias {
            return Err(RuntimeError::TypeError("expected GenericAlias".into()));
        }
        self.allocate(Object::Iterator(crate::iterators::IteratorState {
            source: Some(Value::Object(source)),
            index: 0,
            kind: crate::iterators::IteratorKind::GenericAlias,
        }))
    }
}
