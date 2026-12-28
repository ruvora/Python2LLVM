//! Actual coroutine suspension around a statically compiled Rust continuation.
use crate::*;
impl Heap {
    pub fn coroutine_new_resumable(
        &self,
        resume: NativeResume,
        metadata: NativeCodeMetadata,
        globals: ObjectHandle,
        locals: ObjectHandle,
        source_offset: u32,
        temp_count: usize,
    ) -> RuntimeResult<ObjectHandle> {
        let c = self.coroutine_new(
            crate::resumable::absent_coroutine,
            metadata,
            globals,
            locals,
            source_offset,
        )?;
        self.install_resumable(c, resume, temp_count)?;
        Ok(c)
    }
    fn run_resumable_coroutine(
        &self,
        c: ObjectHandle,
        input: ResumeInput,
    ) -> RuntimeResult<(ResumeOutcome, RootGuard)> {
        let _owner = self.root(Value::Object(c))?;
        let _input = crate::resumable::root_input(self, &input)?;
        let entry = self.resumable_info(c)?.resume;
        let mut frame = self.resume_coroutine(c)?;
        let exceptions = self.resume_exception_scope(c)?;
        match entry(&mut self.clone(), c, input) {
            Ok(outcome) => {
                let value = self.root(outcome.value().clone())?;
                match outcome {
                    ResumeOutcome::AwaitYield(_) => frame.suspend(),
                    ResumeOutcome::Return(_) => {}
                    _ => {
                        return Err(RuntimeError::Unsupported(
                            "invalid suspension kind for a native coroutine",
                        ));
                    }
                }
                drop(exceptions);
                drop(frame);
                Ok((outcome, value))
            }
            Err(error) => {
                let error = self.propagate_frame_error(error);
                drop(exceptions);
                drop(frame);
                Err(error)
            }
        }
    }
    pub(crate) fn resumable_coroutine_send(
        &self,
        c: ObjectHandle,
        input: ResumeInput,
    ) -> RuntimeResult<RootGuard> {
        match self.run_resumable_coroutine(c, input) {
            Ok((ResumeOutcome::AwaitYield(_), root)) => Ok(root),
            Ok((ResumeOutcome::Return(_), root)) => {
                crate::coroutines::return_value(self, root.get()?)
            }
            Ok(_) => unreachable!(),
            Err(e) => Err(crate::coroutines::pep479(self, e)?),
        }
    }
    pub(crate) fn resumable_coroutine_close(&self, c: ObjectHandle) -> RuntimeResult<Value> {
        let exception = self.builtin_exception(BuiltinType::GeneratorExit, vec![], None)?;
        let _exception = self.root(Value::Object(exception))?;
        let result = self.run_resumable_coroutine(c, ResumeInput::Throw(exception));
        self.clear_exception(exception)?;
        match result {
            Ok((ResumeOutcome::Return(_), root)) => root.get(),
            Ok((ResumeOutcome::AwaitYield(_), _)) => Err(RuntimeError::RuntimeError(
                "coroutine ignored GeneratorExit".into(),
            )),
            Ok(_) => unreachable!(),
            Err(e) if self.error_matches(&e, BuiltinType::GeneratorExit)? => {
                if let RuntimeError::Raised(h) = e {
                    self.clear_exception(h)?;
                }
                Ok(Value::None)
            }
            Err(e) => Err(crate::coroutines::pep479(self, e)?),
        }
    }
}
