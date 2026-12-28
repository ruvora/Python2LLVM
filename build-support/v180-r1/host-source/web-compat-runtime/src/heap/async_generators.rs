use super::*;
use crate::async_generators::{AsyncOperationState, NativeAsyncGeneratorOperation};
use crate::{AsyncGeneratorState, NativeAsyncGeneratorInfo};
pub(crate) struct AsyncGeneratorResumeGuard {
    state: Weak<RefCell<State>>,
    generator: ObjectHandle,
    operation: ObjectHandle,
    id: u64,
    suspended: bool,
}
impl AsyncGeneratorResumeGuard {
    pub(crate) fn suspend(&mut self) {
        self.suspended = true;
    }
}
impl Drop for AsyncGeneratorResumeGuard {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            let mut state = state.borrow_mut();
            let frame = state.remove_frame(self.id).and_then(|frame| frame.materialized);
            if let Some(frame) = frame {
                if let Ok(i) = state.validate_handle(frame) {
                    if let Some(Object::Frame(info)) = state.slots[i].object.as_mut() {
                        info.active = false;
                        info.back = None;
                    }
                }
            }
            if let Ok(i) = state.validate_handle(self.generator) {
                if let Some(Object::AsyncGenerator(info)) = state.slots[i].object.as_mut() {
                    info.state = if self.suspended {
                        AsyncGeneratorState::Suspended
                    } else {
                        AsyncGeneratorState::Closed
                    };
                    if !self.suspended {
                        info.running_async = false;
                        info.globals = None;
                        info.locals = None;
                        info.frame = None;
                        info.resumable = None;
                    }
                }
            }
            if !self.suspended {
                if let Ok(i) = state.validate_handle(self.operation) {
                    if let Some(Object::AsyncGeneratorOperation(info)) =
                        state.slots[i].object.as_mut()
                    {
                        info.state = AsyncOperationState::Closed;
                    }
                }
            }
        }
    }
}
impl Heap {
    pub(crate) fn allocate_async_generator(
        &self,
        info: NativeAsyncGeneratorInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::AsyncGenerator(info))
    }
    pub(crate) fn allocate_async_generator_operation(
        &self,
        info: NativeAsyncGeneratorOperation,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::AsyncGeneratorOperation(info))
    }
    pub fn async_generator_info(&self, h: ObjectHandle) -> RuntimeResult<NativeAsyncGeneratorInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::AsyncGenerator(info) = state.slots[i].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected async generator".into()));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
    pub(crate) fn async_generator_operation(
        &self,
        h: ObjectHandle,
    ) -> RuntimeResult<NativeAsyncGeneratorOperation> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::AsyncGeneratorOperation(info) = state.slots[i].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected async generator operation".into(),
            ));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
    pub(crate) fn set_async_operation_state(
        &self,
        h: ObjectHandle,
        new: AsyncOperationState,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::AsyncGeneratorOperation(info) = state.slots[i].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected async generator operation".into(),
            ));
        };
        info.state = new;
        Ok(())
    }
    pub(crate) fn set_async_generator_running(
        &self,
        h: ObjectHandle,
        running: bool,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::AsyncGenerator(info) = state.slots[i].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected async generator".into()));
        };
        info.running_async = running;
        Ok(())
    }
    pub(crate) fn set_async_generator_closed(
        &self,
        h: ObjectHandle,
        closed: bool,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::AsyncGenerator(info) = state.slots[i].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected async generator".into()));
        };
        info.closed = closed;
        Ok(())
    }
    pub(crate) fn set_async_generator_name(
        &self,
        h: ObjectHandle,
        name: &str,
        value: String,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::AsyncGenerator(info) = state.slots[i].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected async generator".into()));
        };
        if name == "__name__" {
            info.name = value;
        } else {
            info.qualname = value;
        }
        Ok(())
    }
    pub(crate) fn resume_async_generator(
        &self,
        g: ObjectHandle,
        operation: ObjectHandle,
    ) -> RuntimeResult<AsyncGeneratorResumeGuard> {
        let info = self.async_generator_info(g)?;
        if matches!(
            info.state,
            AsyncGeneratorState::Running | AsyncGeneratorState::Closed
        ) {
            return Err(RuntimeError::ValueError(
                "async generator is not ready to resume".into(),
            ));
        }
        let frame = info.frame.ok_or(RuntimeError::Unsupported(
            "async generator has no actual frame",
        ))?;
        let native = self.frame_info(frame)?;
        let caller = {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            state.owner()?;
            state.source_frame_depth != 0
        };
        let caller = if caller {
            Some(self.get_frame(0)?)
        } else {
            None
        };
        let back = caller
            .as_ref()
            .map(|v| v.get().map(|v| v.object().unwrap()))
            .transpose()?;
        let guard = || AsyncGeneratorResumeGuard {
            state: Rc::downgrade(&self.state),
            generator: g,
            operation,
            id: native.id,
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
        let i = state.validate_handle(frame)?;
        let Object::Frame(info) = state.slots[i].object.as_mut().unwrap() else {
            unreachable!()
        };
        info.active = true;
        info.back = back;
        let i = state.validate_handle(g)?;
        let Object::AsyncGenerator(info) = state.slots[i].object.as_mut().unwrap() else {
            unreachable!()
        };
        info.state = AsyncGeneratorState::Running;
        state.push_frame(Frame {
            callee: native.callee,
            module_snapshot: native.module_snapshot,
            id: native.id,
            values: vec![Value::Object(g), Value::Object(frame)],
            builtins: Some(native.builtins),
            annotation_context: native.annotation_context,
            source: Some(FrameSource {
                code: native.code,
                globals: native.globals,
                locals: native.locals,
                lineno: native.lineno,
                offset: native.source_offset,
                optimized: native.optimized,
            }),
            materialized: Some(frame),
            request_phase: None,
        });
        Ok(guard())
    }
}
