use super::*;
use crate::{NativeResumableInfo, NativeResume, ResumableFlow};

fn get(state: &State, h: ObjectHandle) -> RuntimeResult<&NativeResumableInfo> {
    let i = state.validate_handle(h)?;
    match state.slots[i].object.as_ref().unwrap() {
        Object::Generator(info) => info.resumable.as_ref(),
        Object::Coroutine(info) => info.resumable.as_ref(),
        Object::AsyncGenerator(info) => info.resumable.as_ref(),
        _ => None,
    }
    .ok_or(RuntimeError::Unsupported(
        "object has no AOT resumable state",
    ))
}
fn get_mut(state: &mut State, h: ObjectHandle) -> RuntimeResult<&mut NativeResumableInfo> {
    let i = state.validate_handle(h)?;
    match state.slots[i].object.as_mut().unwrap() {
        Object::Generator(info) => info.resumable.as_mut(),
        Object::Coroutine(info) => info.resumable.as_mut(),
        Object::AsyncGenerator(info) => info.resumable.as_mut(),
        _ => None,
    }
    .ok_or(RuntimeError::Unsupported(
        "object has no AOT resumable state",
    ))
}
fn require_running(state: &State, h: ObjectHandle) -> RuntimeResult<()> {
    let i = state.validate_handle(h)?;
    let running = match state.slots[i].object.as_ref().unwrap() {
        Object::Generator(info) => info.state == crate::GeneratorState::Running,
        Object::Coroutine(info) => info.state == crate::CoroutineState::Running,
        Object::AsyncGenerator(info) => info.state == crate::AsyncGeneratorState::Running,
        _ => false,
    };
    if running {
        Ok(())
    } else {
        Err(RuntimeError::Unsupported(
            "owned exception scope requires an active resumable frame",
        ))
    }
}
pub(crate) struct ResumableExceptionScope {
    state: Weak<RefCell<State>>,
    owner: ObjectHandle,
}
impl Drop for ResumableExceptionScope {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            let mut state = state.borrow_mut();
            let tokens = get(&state, self.owner)
                .map(|s| s.exceptions.iter().map(|(t, _)| *t).collect::<Vec<_>>())
                .unwrap_or_default();
            state.active_exceptions.retain(|(t, _)| !tokens.contains(t));
        }
    }
}
impl Heap {
    pub(crate) fn install_resumable(
        &self,
        h: ObjectHandle,
        resume: NativeResume,
        temp_count: usize,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let new = Some(NativeResumableInfo::new(resume, temp_count));
        match state.slots[i].object.as_mut().unwrap() {
            Object::Generator(info) => info.resumable = new,
            Object::Coroutine(info) => info.resumable = new,
            _ => return Err(RuntimeError::Unsupported("invalid AOT resumable owner")),
        };
        Ok(())
    }
    pub fn resumable_info(&self, h: ObjectHandle) -> RuntimeResult<NativeResumableInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let info = get(&state, h)?.clone();
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
    pub fn resumable_pc(&self, h: ObjectHandle) -> RuntimeResult<u32> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        Ok(get(&state, h)?.pc)
    }
    pub fn resumable_set_pc(&self, h: ObjectHandle, pc: u32) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        get_mut(&mut state, h)?.pc = pc;
        Ok(())
    }
    pub fn resumable_get_temp(&self, h: ObjectHandle, index: usize) -> RuntimeResult<Value> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let value = get(&state, h)?
            .temps
            .get(index)
            .and_then(Clone::clone)
            .ok_or(RuntimeError::Unsupported(
                "uninitialized or invalid AOT resumable temporary",
            ))?;
        drop(state);
        self.pin_values(std::slice::from_ref(&value))?;
        Ok(value)
    }
    pub fn resumable_set_temp(
        &self,
        h: ObjectHandle,
        index: usize,
        value: Value,
    ) -> RuntimeResult<()> {
        self.validate(&value)?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        *get_mut(&mut state, h)?
            .temps
            .get_mut(index)
            .ok_or(RuntimeError::Unsupported("invalid AOT resumable temporary"))? = Some(value);
        Ok(())
    }
    pub fn resumable_clear_temp(&self, h: ObjectHandle, index: usize) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        *get_mut(&mut state, h)?
            .temps
            .get_mut(index)
            .ok_or(RuntimeError::Unsupported("invalid AOT resumable temporary"))? = None;
        Ok(())
    }
    pub fn resumable_set_awaiting(
        &self,
        h: ObjectHandle,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        if let Some(value) = &value {
            self.validate(value)?;
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        get_mut(&mut state, h)?.awaiting = value;
        Ok(())
    }
    pub fn resumable_set_delegate(
        &self,
        h: ObjectHandle,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        if let Some(value) = &value {
            self.validate(value)?;
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        get_mut(&mut state, h)?.delegate = value;
        Ok(())
    }
    /// Retain an outcome while nested finally/with cleanup suspends. Validate
    /// every actual value before mutating the owner, without invoking Python.
    pub fn resumable_push_flow(&self, h: ObjectHandle, flow: ResumableFlow) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        get(&state, h)?;
        for value in flow.edges() {
            state.validate_value(&value)?;
        }
        get_mut(&mut state, h)?.pending_flows.push(flow);
        Ok(())
    }
    /// Returned snapshots are pinned to the active native frame. Rust callers
    /// outside a frame must explicitly root their object-valued payloads.
    pub fn resumable_peek_flow(&self, h: ObjectHandle) -> RuntimeResult<Option<ResumableFlow>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let flow = get(&state, h)?.pending_flows.last().cloned();
        drop(state);
        if let Some(flow) = &flow {
            self.pin_values(&flow.edges())?;
        }
        Ok(flow)
    }
    pub fn resumable_pop_flow(&self, h: ObjectHandle) -> RuntimeResult<Option<ResumableFlow>> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let flow = get_mut(&mut state, h)?.pending_flows.pop();
        drop(state);
        if let Some(flow) = &flow {
            self.pin_values(&flow.edges())?;
        }
        Ok(flow)
    }
    /// Discard all overridden cleanup outcomes, including their tracing edges.
    /// Pending exception acknowledgements remain the caller's responsibility.
    pub fn resumable_clear_flow(&self, h: ObjectHandle) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        get_mut(&mut state, h)?.pending_flows.clear();
        Ok(())
    }
    /// Plain owned exception state can survive suspension. The token is copied
    /// into the active stack only while this actual generator/coroutine runs.
    pub fn resumable_enter_exception(
        &self,
        h: ObjectHandle,
        exception: ObjectHandle,
    ) -> RuntimeResult<()> {
        self.exception_info(exception)?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        require_running(&state, h)?;
        let token = state.next_root;
        state.next_root = token.checked_add(1).ok_or(RuntimeError::Unsupported(
            "exception scope identity exhausted",
        ))?;
        get_mut(&mut state, h)?.exceptions.push((token, exception));
        state.active_exceptions.push((token, exception));
        state.pending_errors.remove(&exception);
        Ok(())
    }
    pub fn resumable_leave_exception(&self, h: ObjectHandle) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        require_running(&state, h)?;
        let (token, _) =
            get_mut(&mut state, h)?
                .exceptions
                .pop()
                .ok_or(RuntimeError::Unsupported(
                    "no owned resumable exception scope",
                ))?;
        state.active_exceptions.retain(|(t, _)| *t != token);
        Ok(())
    }
    pub(crate) fn resume_exception_scope(
        &self,
        h: ObjectHandle,
    ) -> RuntimeResult<ResumableExceptionScope> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let owned = get(&state, h)?.exceptions.clone();
        state.active_exceptions.extend(owned);
        Ok(ResumableExceptionScope {
            state: Rc::downgrade(&self.state),
            owner: h,
        })
    }
}
