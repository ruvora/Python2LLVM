use super::*;
mod resumable;

#[derive(Clone, Debug)]
struct SavedBinding {
    name: String,
    old: Option<(usize, LocalSlot)>,
}
#[derive(Clone, Debug)]
pub(super) struct ComprehensionScope {
    token: u64,
    frame_id: u64,
    frame: ObjectHandle,
    locals: ObjectHandle,
    old_locals: ObjectHandle,
    old_optimized: bool,
    bindings: Vec<SavedBinding>,
    released: bool,
}
impl ComprehensionScope {
    pub(super) fn edges(&self) -> Vec<Value> {
        [self.frame, self.locals, self.old_locals]
            .into_iter()
            .map(Value::Object)
            .chain(
                self.bindings
                    .iter()
                    .filter_map(|binding| binding.old.as_ref().and_then(|(_, slot)| slot.edge()))
                    .map(Value::Object),
            )
            .collect()
    }
}

/// A persistent CPS binding snapshot. Only the resumable owner's temporary
/// slot traces this object; no process-wide scope stack keeps it alive.
#[derive(Clone, Debug)]
pub(super) struct ResumableComprehensionState {
    owner: ObjectHandle,
    scope: Option<ComprehensionScope>,
}
impl ResumableComprehensionState {
    pub(super) fn edges(&self)->Vec<Value>{
        std::iter::once(Value::Object(self.owner)).chain(self.scope.iter().flat_map(ComprehensionScope::edges)).collect()
    }
}

/// Weak registration like RootGuard: retaining this guard does not keep a
/// dropped Heap alive. The heap's scope records trace saved cells/namespaces.
/// Generated Rust drops guards lexically. Out-of-order host drops are deferred
/// until inner scopes release, preserving the same eventual restoration.
pub struct ComprehensionLocalsGuard {
    state: Weak<RefCell<State>>,
    token: u64,
    locals: ObjectHandle,
    armed: bool,
}
impl ComprehensionLocalsGuard {
    pub fn locals(&self) -> ObjectHandle {
        self.locals
    }
}
impl Drop for ComprehensionLocalsGuard {
    fn drop(&mut self) {
        if !self.armed {return;}
        let Some(state) = self.state.upgrade() else {
            return;
        };
        let mut state = state
            .try_borrow_mut()
            .expect("comprehension guards drop outside heap borrows");
        state
            .owner()
            .expect("comprehension guard remains on the heap owner thread");
        if let Some(scope) = state
            .comprehension_scopes
            .iter_mut()
            .find(|scope| scope.token == self.token)
        {
            scope.released = true;
        }
        while state
            .comprehension_scopes
            .last()
            .is_some_and(|scope| scope.released)
        {
            let scope = state.comprehension_scopes.pop().unwrap();
            if !scope.bindings.is_empty() {
                let index = state
                    .validate_handle(scope.locals)
                    .expect("scope traces local storage");
                let Object::LocalsStorage { bindings: slots, .. } =
                    state.slots[index].object.as_mut().unwrap()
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
            }
            if let Some(frame) = state
                .frames
                .iter_mut()
                .find(|frame| frame.id == scope.frame_id)
            {
                if let Some(source) = frame.source.as_mut() {
                    source.locals = scope.old_locals;
                    source.optimized = scope.old_optimized;
                }
            }
            let index = state
                .validate_handle(scope.frame)
                .expect("scope traces its materialized frame");
            let Object::Frame(frame) = state.slots[index].object.as_mut().unwrap() else {
                unreachable!()
            };
            frame.locals = scope.old_locals;
            frame.optimized = scope.old_optimized;
            // Keep the latest line/offset. An error leaving the comprehension
            // must retain its actual failure location when the caller traces it.
        }
    }
}
impl Heap {
    pub fn begin_comprehension(
        &self,
        parent_locals: Option<ObjectHandle>,
        targets: Vec<String>,
    ) -> RuntimeResult<ComprehensionLocalsGuard> {
        let (frame_id, old_locals, old_optimized) = {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            state.owner()?;
            let frame = state.frames.last().ok_or(RuntimeError::Unsupported(
                "an inlined comprehension requires an active native source frame",
            ))?;
            let source = frame.source.as_ref().ok_or(RuntimeError::Unsupported(
                "an inlined comprehension requires an active native source frame",
            ))?;
            (frame.id, source.locals, source.optimized)
        };
        let mut names = Vec::new();
        for name in targets {
            if name.contains('\0') {
                return Err(RuntimeError::ValueError(
                    "comprehension target name contains a null character".into(),
                ));
            }
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let class_free_backend =
            parent_locals.is_some() && !old_optimized && self.kind(old_locals)? == ObjectKind::Dict;
        if let Some(locals) = parent_locals {
            if self.kind(locals)? != ObjectKind::LocalsStorage {
                return Err(RuntimeError::TypeError(
                    "comprehension parent locals must be lexical storage".into(),
                ));
            }
            if locals != old_locals && !class_free_backend {
                return Err(RuntimeError::ValueError(
                    "comprehension parent locals do not belong to the active frame".into(),
                ));
            }
        }
        let materialized = self.get_frame(0)?;
        let frame = materialized.get()?.object().unwrap();
        let locals = match parent_locals {
            Some(locals) => locals,
            None => {
                let info = self.frame_info(frame)?;
                if let Some(locals) = info.fast_locals {
                    locals
                } else {
                    let metadata = self.code_info(info.code)?;
                    let mut slots = metadata.varnames;
                    slots.extend(metadata.cellvars);
                    slots.extend(names.iter().cloned());
                    self.locals_storage(slots)?
                }
            }
        };
        let _locals = self.root(Value::Object(locals))?;
        if parent_locals.is_none() {
            let existing = {
                let state = self
                    .state
                    .try_borrow()
                    .map_err(|_| RuntimeError::BorrowConflict)?;
                let index = state.validate_handle(locals)?;
                let Object::LocalsStorage { bindings, .. } =
                    state.slots[index].object.as_ref().unwrap()
                else {
                    unreachable!()
                };
                bindings
                    .iter()
                    .map(|(name, _)| name.clone())
                    .collect::<Vec<_>>()
            };
            for name in &names {
                if !existing.contains(name) {
                    self.locals_bind_cell(locals, name, self.cell(None)?)?;
                }
            }
        }
        let fresh = names
            .iter()
            .map(|name| Ok((name.clone(), self.cell(None)?)))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let _fresh = fresh
            .iter()
            .map(|(_, cell)| self.root(Value::Object(*cell)))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let token = state.next_root;
        state.next_root = token.checked_add(1).ok_or(RuntimeError::Unsupported(
            "comprehension scope identity exhausted",
        ))?;
        let index = state.validate_handle(locals)?;
        let Object::LocalsStorage { bindings: slots, .. } = state.slots[index].object.as_mut().unwrap()
        else {
            unreachable!()
        };
        let mut bindings = Vec::new();
        for (name, cell) in fresh {
            let old = if let Some(index) = slots.iter().position(|(key, _)| key == &name) {
                let old = std::mem::replace(&mut slots[index].1, LocalSlot::Cell(cell));
                Some((index, old))
            } else {
                slots.push((name.clone(), LocalSlot::Cell(cell)));
                None
            };
            bindings.push(SavedBinding { name, old });
        }
        let physical = state
            .frames
            .iter_mut()
            .find(|frame| frame.id == frame_id)
            .expect("no user callback runs during scope preparation");
        let source = physical.source.as_mut().unwrap();
        source.locals = locals;
        source.optimized = true;
        let index = state.validate_handle(frame)?;
        let Object::Frame(info) = state.slots[index].object.as_mut().unwrap() else {
            unreachable!()
        };
        info.locals = locals;
        info.optimized = true;
        if parent_locals.is_none() || class_free_backend {
            info.fast_locals = Some(locals);
        }
        state.comprehension_scopes.push(ComprehensionScope {
            token,
            frame_id,
            frame,
            locals,
            old_locals,
            old_optimized,
            bindings,
            released: false,
        });
        Ok(ComprehensionLocalsGuard {
            state: Rc::downgrade(&self.state),
            token,
            locals,
            armed: true,
        })
    }
}
