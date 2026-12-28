use super::*;

impl Heap {
    /// Require the owner's actual running source frame. A different resumable
    /// object or a nested source callback cannot restore another owner's cells.
    fn comprehension_owner_frame(
        &self,
        owner: ObjectHandle,
    ) -> RuntimeResult<(ObjectHandle, ObjectHandle)> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(owner)?;
        let frame = match state.slots[index].object.as_ref().unwrap() {
            Object::Generator(info)
                if info.state == crate::GeneratorState::Running && info.resumable.is_some() =>
            {
                info.frame
            }
            Object::Coroutine(info)
                if info.state == crate::CoroutineState::Running && info.resumable.is_some() =>
            {
                info.frame
            }
            Object::AsyncGenerator(info)
                if info.state == crate::AsyncGeneratorState::Running
                    && info.resumable.is_some() =>
            {
                info.frame
            }
            _ => {
                return Err(RuntimeError::RuntimeError(
                    "comprehension binding state requires its running native resumable owner"
                        .into(),
                ));
            }
        }
        .ok_or_else(|| {
            RuntimeError::RuntimeError("native resumable owner has no source frame".into())
        })?;
        let physical = state
            .frames
            .iter()
            .rev()
            .find(|frame| frame.source.is_some())
            .ok_or_else(|| {
                RuntimeError::RuntimeError(
                    "comprehension binding state requires an active source frame".into(),
                )
            })?;
        if physical.materialized != Some(frame) {
            return Err(RuntimeError::RuntimeError(
                "comprehension binding state belongs to a different source frame".into(),
            ));
        }
        let source = physical.source.as_ref().unwrap();
        let index = state.validate_handle(source.locals)?;
        if !matches!(
            state.slots[index].object,
            Some(Object::LocalsStorage { .. })
        ) {
            return Err(RuntimeError::Unsupported(
                "resumable comprehensions require an optimized lexical source frame",
            ));
        }
        Ok((frame, source.locals))
    }

    /// Prepare exactly the existing PEP 709 cell swap, then atomically transfer
    /// its tracing ownership from the synchronous guard stack to a plain object.
    /// The caller stores the returned value in an owner temporary before yield.
    pub fn begin_resumable_comprehension(
        &self,
        owner: ObjectHandle,
        targets: Vec<String>,
    ) -> RuntimeResult<RootGuard> {
        let _owner = self.root(Value::Object(owner))?;
        let (frame, locals) = self.comprehension_owner_frame(owner)?;
        let mut guard = self.begin_comprehension(Some(locals), targets)?;
        let scope = {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            state
                .comprehension_scopes
                .last()
                .filter(|scope| scope.token == guard.token && scope.frame == frame)
                .cloned()
                .ok_or_else(|| {
                    RuntimeError::RuntimeError(
                        "native comprehension scope transfer lost its active record".into(),
                    )
                })?
        };
        // While allocation/rooting happens, the original RAII record traces
        // all saved cells and restores them if any preparation step fails.
        let persistent =
            self.allocate(Object::ComprehensionState(ResumableComprehensionState {
                owner,
                scope: Some(scope),
            }))?;
        let result = self.root(Value::Object(persistent))?;
        {
            let mut state = self
                .state
                .try_borrow_mut()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            let index = state
                .comprehension_scopes
                .iter()
                .position(|scope| scope.token == guard.token)
                .ok_or_else(|| {
                    RuntimeError::RuntimeError(
                        "native comprehension scope transfer lost its active record".into(),
                    )
                })?;
            state.comprehension_scopes.remove(index);
            guard.armed = false;
        }
        drop(guard);
        Ok(result)
    }

    /// End in generated lexical LIFO order, restoring both the saved cells and
    /// the currently resumed physical frame, whose lifetime ends at suspension.
    /// Once cleared, repeated exits are harmless even after the owner completes.
    pub fn end_resumable_comprehension(&self, persistent: ObjectHandle) -> RuntimeResult<()> {
        let _persistent = self.root(Value::Object(persistent))?;
        let info = {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            let index = state.validate_handle(persistent)?;
            match state.slots[index].object.as_ref().unwrap() {
                Object::ComprehensionState(info) => info.clone(),
                _ => {
                    return Err(RuntimeError::TypeError(
                        "expected native comprehension binding state".into(),
                    ));
                }
            }
        };
        let Some(scope) = info.scope else {
            return Ok(());
        };
        let (frame, locals) = self.comprehension_owner_frame(info.owner)?;
        if frame != scope.frame || locals != scope.locals {
            return Err(RuntimeError::RuntimeError(
                "comprehension binding state belongs to a different source frame".into(),
            ));
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(scope.locals)?;
        let Object::LocalsStorage { bindings: slots, .. } = state.slots[index].object.as_mut().unwrap()
        else {
            unreachable!()
        };
        for saved in scope.bindings {
            match (
                slots.iter().position(|(name, _)| name == &saved.name),
                saved.old,
            ) {
                (Some(index), Some((_, old))) => slots[index].1 = old,
                (None, Some((index, old))) => {
                    slots.insert(index.min(slots.len()), (saved.name, old))
                }
                (Some(index), None) => {
                    slots.remove(index);
                }
                (None, None) => {}
            }
        }
        let physical = state
            .frames
            .iter_mut()
            .rev()
            .find(|frame| frame.materialized == Some(scope.frame))
            .expect("owner frame validated before mutation");
        let source = physical.source.as_mut().expect("active source frame");
        source.locals = scope.old_locals;
        source.optimized = scope.old_optimized;
        let index = state.validate_handle(scope.frame)?;
        let Object::Frame(frame) = state.slots[index].object.as_mut().unwrap() else {
            unreachable!()
        };
        frame.locals = scope.old_locals;
        frame.optimized = scope.old_optimized;
        let index = state.validate_handle(persistent)?;
        let Object::ComprehensionState(info) = state.slots[index].object.as_mut().unwrap() else {
            unreachable!()
        };
        info.scope = None;
        Ok(())
    }
}
