use super::*;
use crate::{GeneratorState, NativeGeneratorInfo};

/// Resumption is distinct from a normal call frame: the materialized source
/// frame survives suspension with the same identity, but no caller link.
pub(crate) struct GeneratorResumeGuard {
    state: Weak<RefCell<State>>,
    generator: ObjectHandle,
    id: u64,
    suspended: bool,
}
impl GeneratorResumeGuard {
    pub(crate) fn suspend(&mut self) {
        self.suspended = true;
    }
}
impl Drop for GeneratorResumeGuard {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            let mut state = state.borrow_mut();
            let frame = state
                .remove_frame(self.id)
                .and_then(|frame| frame.materialized);
            if let Some(frame) = frame {
                if let Ok(index) = state.validate_handle(frame) {
                    if let Some(Object::Frame(info)) = state.slots[index].object.as_mut() {
                        info.active = false;
                        info.back = None;
                    }
                }
            }
            if let Ok(index) = state.validate_handle(self.generator) {
                if let Some(Object::Generator(info)) = state.slots[index].object.as_mut() {
                    info.state = if self.suspended {
                        GeneratorState::Suspended
                    } else {
                        GeneratorState::Closed
                    };
                    if !self.suspended {
                        info.globals = None;
                        info.locals = None;
                        info.iterator = None;
                        info.frame = None;
                        info.resumable = None;
                    }
                }
            }
        }
    }
}
impl Heap {
    pub(crate) fn generator_is_iterable_coroutine(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<bool> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Generator(generator) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected generator".into()));
        };
        let code = state.validate_handle(generator.code)?;
        let Object::Code(code) = state.slots[code].object.as_ref().unwrap() else {
            unreachable!()
        };
        Ok(code.metadata.flags & 0x100 != 0)
    }
    pub(crate) fn allocate_generator(
        &self,
        info: NativeGeneratorInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::Generator(info))
    }
    pub fn generator_info(&self, handle: ObjectHandle) -> RuntimeResult<NativeGeneratorInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Generator(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected generator".into()));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
    pub(crate) fn detached_generator_frame(
        &self,
        code: ObjectHandle,
        globals: ObjectHandle,
        locals: ObjectHandle,
        offset: u32,
    ) -> RuntimeResult<ObjectHandle> {
        let globals = match self.kind(globals)? {
            ObjectKind::Module => self.module_dict(globals)?,
            ObjectKind::Dict => globals,
            _ => {
                return Err(RuntimeError::TypeError(
                    "generator globals must be a module or dict".into(),
                ));
            }
        };
        if !matches!(
            self.kind(locals)?,
            ObjectKind::Dict | ObjectKind::LocalsStorage
        ) {
            return Err(RuntimeError::TypeError(
                "generator locals must be a native locals storage or dict".into(),
            ));
        }
        let metadata = self.code_info(code)?;
        let annotation_context = self.current_annotation_context()?;
        let globals = match annotation_context {
            Some(context) => self.annotation_context_info(context)?.lookup_dict,
            None => globals,
        };
        let builtins = match self.current_frame_builtins()? {
            Some(Value::Object(handle)) if self.kind(handle)? == ObjectKind::Module => {
                Value::Object(self.module_dict(handle)?)
            }
            Some(value) => value,
            None => Value::Object(self.builtins()?),
        };
        let id = {
            let mut state = self
                .state
                .try_borrow_mut()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            state.owner()?;
            let id = state.next_frame;
            state.next_frame = id
                .checked_add(1)
                .ok_or(RuntimeError::Unsupported("call frame identity exhausted"))?;
            id
        };
        self.allocate(Object::Frame(NativeFrameInfo {
            callee: self.generator_frame_callee(code)?,
            module_snapshot: self
                .dict_get(globals, &Value::from("__name__"))?
                .unwrap_or(Value::None),
            id,
            code,
            globals,
            locals,
            fast_locals: None,
            annotation_context,
            builtins,
            back: None,
            lineno: metadata.first_lineno,
            source_offset: offset,
            optimized: metadata.flags & 1 != 0,
            active: false,
        }))
    }
    pub(crate) fn resume_generator(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<GeneratorResumeGuard> {
        let info = self.generator_info(handle)?;
        if info.state == GeneratorState::Running {
            return Err(RuntimeError::ValueError(
                "generator already executing".into(),
            ));
        }
        let frame = info
            .frame
            .ok_or_else(|| RuntimeError::ValueError("generator has no resumable frame".into()))?;
        let frame_info = self.frame_info(frame)?;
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
            .map(|caller| caller.get().map(|value| value.object().unwrap()))
            .transpose()?;
        let guard = || GeneratorResumeGuard {
            state: Rc::downgrade(&self.state),
            generator: handle,
            id: frame_info.id,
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
        let Object::Generator(generator) = state.slots[index].object.as_mut().unwrap() else {
            unreachable!()
        };
        generator.state = GeneratorState::Running;
        state.push_frame(Frame {
            callee: frame_info.callee,
            module_snapshot: frame_info.module_snapshot,
            id: frame_info.id,
            values: vec![Value::Object(handle), Value::Object(frame)],
            builtins: Some(frame_info.builtins),
            annotation_context: frame_info.annotation_context,
            source: Some(FrameSource {
                code: frame_info.code,
                globals: frame_info.globals,
                locals: frame_info.locals,
                lineno: frame_info.lineno,
                offset: frame_info.source_offset,
                optimized: frame_info.optimized,
            }),
            materialized: Some(frame),
            request_phase: None,
        });
        Ok(guard())
    }
    pub(crate) fn finish_generator(&self, handle: ObjectHandle) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Generator(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected generator".into()));
        };
        info.state = GeneratorState::Closed;
        info.globals = None;
        info.locals = None;
        info.iterator = None;
        info.frame = None;
        info.resumable = None;
        Ok(())
    }
    pub(crate) fn generator_set_name(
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
        let Object::Generator(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected generator".into()));
        };
        match name {
            "__name__" => info.name = value.into(),
            "__qualname__" => info.qualname = value.into(),
            _ => unreachable!(),
        };
        Ok(())
    }
    pub(crate) fn generator_set_iterator(
        &self,
        handle: ObjectHandle,
        iterator: Value,
    ) -> RuntimeResult<()> {
        self.validate(&iterator)?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Generator(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected generator".into()));
        };
        info.iterator = Some(iterator);
        Ok(())
    }
}
