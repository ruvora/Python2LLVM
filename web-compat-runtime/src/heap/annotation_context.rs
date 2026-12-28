use super::*;
impl Heap {
    pub(crate) fn allocate_annotation_context(
        &self,
        info: crate::AnnotationContextSpec,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::AnnotationContext(AnnotationContextObject {
            spec: info,
            symbols: vec![],
            next_extra_name: 1,
        }))
    }
    pub(crate) fn annotation_next_extra_name(&self, context: ObjectHandle) -> RuntimeResult<String> {
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(context)?;
        let Object::AnnotationContext(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected annotation context".into()));
        };
        let number = info.next_extra_name;
        info.next_extra_name = number.checked_add(1)
            .ok_or_else(|| RuntimeError::OverflowError("too many annotation captures".into()))?;
        Ok(format!("__annotationlib_name_{number}__"))
    }
    pub fn annotation_context_info(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<crate::AnnotationContextSpec> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::AnnotationContext(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected native annotation context".into(),
            ));
        };
        let info = info.spec.clone();
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
    pub(crate) fn annotation_track_symbol(
        &self,
        context: ObjectHandle,
        symbol: ObjectHandle,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_handle(symbol)?;
        let index = state.validate_handle(context)?;
        let Object::AnnotationContext(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected annotation context".into(),
            ));
        };
        info.symbols.push(symbol);
        Ok(())
    }
    pub(crate) fn annotation_context_symbols(
        &self,
        context: ObjectHandle,
    ) -> RuntimeResult<Vec<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(context)?;
        let Object::AnnotationContext(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected annotation context".into(),
            ));
        };
        let symbols = info.symbols.clone();
        drop(state);
        self.pin_values(
            &symbols
                .iter()
                .copied()
                .map(Value::Object)
                .collect::<Vec<_>>(),
        )?;
        Ok(symbols)
    }
    pub(crate) fn annotation_set_fake_closure(
        &self,
        context: ObjectHandle,
        closure: Option<ObjectHandle>,
    ) -> RuntimeResult<()> {
        if let Some(closure) = closure {
            if self.kind(closure)? != ObjectKind::Tuple {
                return Err(RuntimeError::TypeError(
                    "annotation fake closure must be tuple".into(),
                ));
            }
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(context)?;
        let Object::AnnotationContext(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected annotation context".into(),
            ));
        };
        info.spec.fake_closure = closure;
        Ok(())
    }
}
