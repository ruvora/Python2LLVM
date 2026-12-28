use super::*;
use crate::{CoroutineState, NativeCoroutineInfo};
pub(crate) struct CoroutineResumeGuard {
    state: Weak<RefCell<State>>,
    coroutine: ObjectHandle,
    id: u64,
    suspended: bool,
}
impl CoroutineResumeGuard {
    pub(crate) fn suspend(&mut self) {
        self.suspended = true;
    }
}
impl Drop for CoroutineResumeGuard {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            let mut state = state.borrow_mut();
            let frame = state.remove_frame(self.id).and_then(|frame| frame.materialized);
            if let Some(frame) = frame {
                if let Ok(index) = state.validate_handle(frame) {
                    if let Some(Object::Frame(info)) = state.slots[index].object.as_mut() {
                        info.active = false;
                        info.back = None;
                    }
                }
            }
            if let Ok(index) = state.validate_handle(self.coroutine) {
                if let Some(Object::Coroutine(info)) = state.slots[index].object.as_mut() {
                    info.state = if self.suspended {
                        CoroutineState::Suspended
                    } else {
                        CoroutineState::Closed
                    };
                    if !self.suspended {
                        info.globals = None;
                        info.locals = None;
                        info.frame = None;
                        info.resumable = None;
                    }
                }
            }
        }
    }
}
impl Heap {
    pub(crate) fn allocate_coroutine(
        &self,
        info: NativeCoroutineInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::Coroutine(info))
    }
    pub(crate) fn allocate_coroutine_wrapper(
        &self,
        coroutine: ObjectHandle,
    ) -> RuntimeResult<ObjectHandle> {
        self.coroutine_info(coroutine)?;
        self.allocate(Object::CoroutineWrapper(coroutine))
    }
    pub fn coroutine_wrapper_target(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::CoroutineWrapper(coroutine) = state.slots[index].object.as_ref().unwrap()
        else {
            return Err(RuntimeError::TypeError("expected coroutine_wrapper".into()));
        };
        let coroutine = *coroutine;
        drop(state);
        self.pin_values(&[Value::Object(coroutine)])?;
        Ok(coroutine)
    }
    pub fn coroutine_info(&self, handle: ObjectHandle) -> RuntimeResult<NativeCoroutineInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Coroutine(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected coroutine".into()));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
    pub(crate) fn resume_coroutine(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<CoroutineResumeGuard> {
        let info = self.coroutine_info(handle)?;
        if !matches!(
            info.state,
            CoroutineState::Created | CoroutineState::Suspended
        ) {
            return Err(RuntimeError::ValueError(
                "coroutine is not ready to resume".into(),
            ));
        }
        let frame = info
            .frame
            .ok_or_else(|| RuntimeError::RuntimeError("coroutine has no resumable frame".into()))?;
        let info = self.frame_info(frame)?;
        let has_caller = {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            state.owner()?;
            state.source_frame_depth != 0
        };
        let caller = if has_caller {
            Some(self.get_frame(0)?)
        } else {
            None
        };
        let back = caller
            .as_ref()
            .map(|root| root.get().map(|value| value.object().unwrap()))
            .transpose()?;
        let guard = || CoroutineResumeGuard {
            state: Rc::downgrade(&self.state),
            coroutine: handle,
            id: info.id,
            suspended: false,
        };
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        if state.source_frame_limit_reached() {
            drop(state);
            let _close = guard();
            return Err(self.exceeded_source_recursion_limit()?);
        }
        let index = state.validate_handle(frame)?;
        let Object::Frame(native) = state.slots[index].object.as_mut().unwrap() else {
            unreachable!()
        };
        native.active = true;
        native.back = back;
        let index = state.validate_handle(handle)?;
        let Object::Coroutine(coroutine) = state.slots[index].object.as_mut().unwrap() else {
            unreachable!()
        };
        coroutine.state = CoroutineState::Running;
        state.push_frame(Frame {
            callee: info.callee,
            module_snapshot: info.module_snapshot,
            id: info.id,
            values: vec![Value::Object(handle), Value::Object(frame)],
            builtins: Some(info.builtins),
            annotation_context: info.annotation_context,
            source: Some(FrameSource {
                code: info.code,
                globals: info.globals,
                locals: info.locals,
                lineno: info.lineno,
                offset: info.source_offset,
                optimized: info.optimized,
            }),
            materialized: Some(frame),
            request_phase: None,
        });
        Ok(guard())
    }
    pub(crate) fn finish_coroutine(&self, handle: ObjectHandle) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Coroutine(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected coroutine".into()));
        };
        info.state = CoroutineState::Closed;
        info.globals = None;
        info.locals = None;
        info.frame = None;
        info.resumable = None;
        Ok(())
    }
    pub(crate) fn coroutine_set_name(
        &self,
        handle: ObjectHandle,
        name: &str,
        value: &str,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Coroutine(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected coroutine".into()));
        };
        if name == "__name__" {
            info.name = value.into();
        } else {
            info.qualname = value.into();
        }
        Ok(())
    }
}
