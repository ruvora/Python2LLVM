//! Generator-function lifecycle around a statically compiled continuation.
use crate::*;
impl Heap {
    pub fn generator_new_resumable(
        &self,
        resume: NativeResume,
        metadata: NativeCodeMetadata,
        globals: ObjectHandle,
        locals: ObjectHandle,
        source_offset: u32,
        temp_count: usize,
    ) -> RuntimeResult<ObjectHandle> {
        if metadata.flags & 32 == 0 || metadata.flags & (128 | 512) != 0 {
            return Err(RuntimeError::ValueError("native generator code requires CO_GENERATOR without coroutine/async-generator flags".into()));
        }
        let generator = self.generator_new(
            crate::resumable::absent_generator,
            metadata,
            globals,
            locals,
            Value::None,
            source_offset,
        )?;
        self.install_resumable(generator, resume, temp_count)?;
        Ok(generator)
    }
    fn run_resumable_generator(
        &self,
        generator: ObjectHandle,
        input: ResumeInput,
    ) -> RuntimeResult<(ResumeOutcome, RootGuard)> {
        let _owner = self.root(Value::Object(generator))?;
        let _input = crate::resumable::root_input(self, &input)?;
        let entry = self.resumable_info(generator)?.resume;
        let mut frame = self.resume_generator(generator)?;
        let exceptions = self.resume_exception_scope(generator)?;
        let result = entry(&mut self.clone(), generator, input);
        match result {
            Ok(outcome) => {
                let value = self.root(outcome.value().clone())?;
                match &outcome {
                    ResumeOutcome::Yield(_) => frame.suspend(),
                    ResumeOutcome::Return(_) => {}
                    _ => {
                        return Err(RuntimeError::Unsupported(
                            "invalid suspension kind for a synchronous generator",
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
    pub(crate) fn resumable_generator_send(
        &self,
        generator: ObjectHandle,
        input: ResumeInput,
    ) -> RuntimeResult<RootGuard> {
        match self.run_resumable_generator(generator, input) {
            Ok((ResumeOutcome::Yield(_), root)) => Ok(root),
            Ok((ResumeOutcome::Return(_), root)) => {
                let value = root.get()?;
                let arguments = if value == Value::None {
                    vec![]
                } else {
                    vec![value.clone()]
                };
                let e = self.builtin_exception(BuiltinType::StopIteration, arguments, None)?;
                self.set_stop_iteration_value(e, value)?;
                Err(self.raise(e)?)
            }
            Ok(_) => unreachable!(),
            Err(e) => Err(crate::generators::pep479(self, e)?),
        }
    }
    pub(crate) fn resumable_generator_close(
        &self,
        generator: ObjectHandle,
    ) -> RuntimeResult<Value> {
        let exception = self.builtin_exception(BuiltinType::GeneratorExit, vec![], None)?;
        let _exception = self.root(Value::Object(exception))?;
        let result = self.run_resumable_generator(generator, ResumeInput::Throw(exception));
        // A caught injected GeneratorExit is no longer a pending outer error.
        self.clear_exception(exception)?;
        match result {
            Ok((ResumeOutcome::Return(_), root)) => root.get(),
            Ok((ResumeOutcome::Yield(_), _)) => Err(RuntimeError::RuntimeError(
                "generator ignored GeneratorExit".into(),
            )),
            Ok(_) => unreachable!(),
            Err(e) if self.error_matches(&e, BuiltinType::GeneratorExit)? => {
                if let RuntimeError::Raised(h) = e {
                    self.clear_exception(h)?;
                }
                Ok(Value::None)
            }
            Err(e) => Err(crate::generators::pep479(self, e)?),
        }
    }
}
