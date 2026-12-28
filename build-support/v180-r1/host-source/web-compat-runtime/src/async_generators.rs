//! Actual async-generator and operation objects over the AOT resume engine.
//! Finalization hooks and automatic unawaited-operation warnings are a separate
//! explicit boundary; operations in the supported corpus are consumed/closed.
use crate::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AsyncGeneratorState {
    Created,
    Running,
    Suspended,
    Closed,
}
#[derive(Clone, Debug)]
pub struct NativeAsyncGeneratorInfo {
    pub globals: Option<ObjectHandle>,
    pub locals: Option<ObjectHandle>,
    pub frame: Option<ObjectHandle>,
    pub code: ObjectHandle,
    pub name: String,
    pub qualname: String,
    pub state: AsyncGeneratorState,
    pub running_async: bool,
    pub closed: bool,
    pub(crate) resumable: Option<NativeResumableInfo>,
}
impl NativeAsyncGeneratorInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        self.globals
            .iter()
            .chain(self.locals.iter())
            .chain(self.frame.iter())
            .copied()
            .map(Value::Object)
            .chain(std::iter::once(Value::Object(self.code)))
            .chain(self.resumable.iter().flat_map(|state| state.edges()))
            .collect()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AsyncOperationState {
    Created,
    Iterating,
    Closed,
}
#[derive(Clone, Debug)]
pub(crate) enum AsyncOperationKind {
    Send(Value),
    Throw(Value),
    Close,
}
#[derive(Clone, Debug)]
pub(crate) struct NativeAsyncGeneratorOperation {
    pub generator: ObjectHandle,
    pub state: AsyncOperationState,
    pub kind: AsyncOperationKind,
}
impl NativeAsyncGeneratorOperation {
    pub(crate) fn edges(&self) -> Vec<Value> {
        let mut values = vec![Value::Object(self.generator)];
        match &self.kind {
            AsyncOperationKind::Send(v) | AsyncOperationKind::Throw(v) => values.push(v.clone()),
            _ => {}
        }
        values
    }
    pub(crate) fn is_send(&self) -> bool {
        matches!(self.kind, AsyncOperationKind::Send(_))
    }
}
fn stopped(heap: &Heap, kind: BuiltinType, value: Option<Value>) -> RuntimeResult<RootGuard> {
    let arguments = match value.clone() {
        Some(value) if value != Value::None => vec![value],
        _ => vec![],
    };
    let e = heap.builtin_exception(kind, arguments, None)?;
    if let Some(value) = value {
        heap.set_stop_iteration_value(e, value)?;
    }
    Err(heap.raise(e)?)
}
fn normalize(heap: &Heap, value: Value) -> RuntimeResult<ObjectHandle> {
    match value.object() {
        Some(h) if heap.kind(h)? == ObjectKind::Exception => {
            if heap.exception_info(h)?.class.is_none() {
                return Err(RuntimeError::Unsupported(
                    "unclassified host exception cannot be injected into async generator",
                ));
            }
            Ok(h)
        }
        Some(class)
            if heap.kind(class)? == ObjectKind::Type
                && heap.is_subclass(class, heap.builtin_type(BuiltinType::BaseException)?)? =>
        {
            let value = heap.clone().call(class, CallArgs::default())?.get()?;
            let h = value
                .object()
                .filter(|h| heap.kind(*h) == Ok(ObjectKind::Exception))
                .ok_or_else(|| {
                    RuntimeError::TypeError("exception constructor returned a non-exception".into())
                })?;
            Ok(h)
        }
        _ => Err(RuntimeError::TypeError(format!(
            "exceptions must be classes or instances deriving from BaseException, not {}",
            heap.type_metadata(heap.type_of(&value)?)?.name
        ))),
    }
}
fn pep479(heap: &Heap, error: RuntimeError) -> RuntimeResult<RuntimeError> {
    let stop = if heap.error_matches(&error, BuiltinType::StopIteration)? {
        "StopIteration"
    } else if heap.error_matches(&error, BuiltinType::StopAsyncIteration)? {
        "StopAsyncIteration"
    } else {
        return Ok(error);
    };
    let RuntimeError::Raised(original) = error else {
        return Err(RuntimeError::Unsupported(
            "async-generator stop has no native identity",
        ));
    };
    let _root = heap.root(Value::Object(original))?;
    let e = heap.builtin_exception(
        BuiltinType::RuntimeError,
        vec![Value::from(format!("async generator raised {stop}"))],
        None,
    )?;
    heap.set_exception_links(e, Some(original), Some(original), true)?;
    heap.clear_exception(original)?;
    heap.raise_prepared(e)
}
impl Heap {
    pub fn async_generator_new(
        &self,
        resume: NativeResume,
        metadata: NativeCodeMetadata,
        globals: ObjectHandle,
        locals: ObjectHandle,
        offset: u32,
        temp_count: usize,
    ) -> RuntimeResult<ObjectHandle> {
        if metadata.flags & 512 == 0 || metadata.flags & (32 | 128) != 0 {
            return Err(RuntimeError::ValueError("async-generator code requires CO_ASYNC_GENERATOR without generator/coroutine flags".into()));
        }
        let _roots = [
            self.root(Value::Object(globals))?,
            self.root(Value::Object(locals))?,
        ];
        let code = self.native_code(metadata.clone())?;
        let frame = self.detached_generator_frame(code, globals, locals, offset)?;
        self.allocate_async_generator(NativeAsyncGeneratorInfo {
            globals: Some(globals),
            locals: Some(locals),
            frame: Some(frame),
            code,
            name: metadata.name,
            qualname: metadata.qualname,
            state: AsyncGeneratorState::Created,
            running_async: false,
            closed: false,
            resumable: Some(NativeResumableInfo::new(resume, temp_count)),
        })
    }
    pub fn async_generator_anext(&self, g: ObjectHandle) -> RuntimeResult<RootGuard> {
        self.async_generator_asend(g, Value::None)
    }
    pub fn async_generator_asend(&self, g: ObjectHandle, value: Value) -> RuntimeResult<RootGuard> {
        self.async_generator_info(g)?;
        self.validate(&value)?;
        let op = self.allocate_async_generator_operation(NativeAsyncGeneratorOperation {
            generator: g,
            state: AsyncOperationState::Created,
            kind: AsyncOperationKind::Send(value),
        })?;
        self.root(Value::Object(op))
    }
    pub fn async_generator_athrow(
        &self,
        g: ObjectHandle,
        value: Value,
    ) -> RuntimeResult<RootGuard> {
        self.async_generator_info(g)?;
        self.validate(&value)?;
        let op = self.allocate_async_generator_operation(NativeAsyncGeneratorOperation {
            generator: g,
            state: AsyncOperationState::Created,
            kind: AsyncOperationKind::Throw(value),
        })?;
        self.root(Value::Object(op))
    }
    pub fn async_generator_aclose(&self, g: ObjectHandle) -> RuntimeResult<RootGuard> {
        self.async_generator_info(g)?;
        let op = self.allocate_async_generator_operation(NativeAsyncGeneratorOperation {
            generator: g,
            state: AsyncOperationState::Created,
            kind: AsyncOperationKind::Close,
        })?;
        self.root(Value::Object(op))
    }
    fn run_async_generator(
        &self,
        g: ObjectHandle,
        operation: ObjectHandle,
        input: ResumeInput,
    ) -> RuntimeResult<(ResumeOutcome, RootGuard)> {
        let _owner = self.root(Value::Object(g))?;
        let _input = crate::resumable::root_input(self, &input)?;
        let info = self.async_generator_info(g)?;
        if info.state == AsyncGeneratorState::Running {
            return Err(RuntimeError::ValueError(
                "async generator already executing".into(),
            ));
        }
        if info.state == AsyncGeneratorState::Closed {
            return Err(RuntimeError::Unsupported(
                "finished async generator reached resume body",
            ));
        }
        if info.state == AsyncGeneratorState::Created
            && matches!(&input,ResumeInput::Send(v)if *v!=Value::None)
        {
            return Err(RuntimeError::TypeError(
                "can't send non-None value to a just-started async generator".into(),
            ));
        }
        let mut frame = self.resume_async_generator(g, operation)?;
        let exceptions = self.resume_exception_scope(g)?;
        if info.state == AsyncGeneratorState::Created {
            if let ResumeInput::Throw(e) = input {
                let error = self.raise_explicit(e)?;
                let error = self.propagate_frame_error(error);
                drop(exceptions);
                drop(frame);
                return Err(error);
            }
        }
        match (info
            .resumable
            .as_ref()
            .ok_or(RuntimeError::Unsupported(
                "async generator has no AOT state",
            ))?
            .resume)(&mut self.clone(), g, input)
        {
            Ok(outcome) => {
                let root = self.root(outcome.value().clone())?;
                match &outcome {
                    ResumeOutcome::AwaitYield(_) | ResumeOutcome::AsyncYield(_) => frame.suspend(),
                    ResumeOutcome::Return(Value::None) => {}
                    ResumeOutcome::Return(_) => {
                        return Err(RuntimeError::Unsupported(
                            "async generator cannot return a non-None value",
                        ));
                    }
                    _ => {
                        return Err(RuntimeError::Unsupported(
                            "invalid suspension kind for async generator",
                        ));
                    }
                }
                drop(exceptions);
                drop(frame);
                Ok((outcome, root))
            }
            Err(e) => {
                let e = self.propagate_frame_error(e);
                drop(exceptions);
                drop(frame);
                Err(pep479(self, e)?)
            }
        }
    }
    fn operation_closed_error(&self, op: &NativeAsyncGeneratorOperation) -> RuntimeError {
        RuntimeError::RuntimeError(
            if op.is_send() {
                "cannot reuse already awaited __anext__()/asend()"
            } else {
                "cannot reuse already awaited aclose()/athrow()"
            }
            .into(),
        )
    }
    fn begin_operation(
        &self,
        op: ObjectHandle,
        input: ResumeInput,
        direct_throw: bool,
    ) -> RuntimeResult<ResumeInput> {
        let info = self.async_generator_operation(op)?;
        if info.state == AsyncOperationState::Closed {
            return Err(self.operation_closed_error(&info));
        }
        if info.state == AsyncOperationState::Iterating {
            return Ok(input);
        }
        let generator = self.async_generator_info(info.generator)?;
        if generator.running_async {
            self.set_async_operation_state(op, AsyncOperationState::Closed)?;
            let name = match info.kind {
                AsyncOperationKind::Send(_) => "anext",
                AsyncOperationKind::Throw(_) => "athrow",
                AsyncOperationKind::Close => "aclose",
            };
            return Err(RuntimeError::RuntimeError(format!(
                "{name}(): asynchronous generator is already running"
            )));
        }
        if !direct_throw
            && !info.is_send()
            && matches!(&input,ResumeInput::Send(v)if *v!=Value::None)
        {
            return Err(RuntimeError::RuntimeError(
                "can't send non-None value to a just-started coroutine".into(),
            ));
        }
        self.set_async_operation_state(op, AsyncOperationState::Iterating)?;
        self.set_async_generator_running(info.generator, true)?;
        let input = if direct_throw {
            input
        } else {
            match info.kind {
                AsyncOperationKind::Send(value) => match input {
                    ResumeInput::Send(Value::None) => ResumeInput::Send(value),
                    other => other,
                },
                AsyncOperationKind::Throw(value) => ResumeInput::Throw(normalize(self, value)?),
                AsyncOperationKind::Close => {
                    self.set_async_generator_closed(info.generator, true)?;
                    ResumeInput::Throw(self.builtin_exception(
                        BuiltinType::GeneratorExit,
                        vec![],
                        None,
                    )?)
                }
            }
        };
        Ok(input)
    }
    fn drive_operation(&self, op: ObjectHandle, input: ResumeInput) -> RuntimeResult<RootGuard> {
        let info = self.async_generator_operation(op)?;
        let g = info.generator;
        let closing = matches!(info.kind, AsyncOperationKind::Close);
        let result = self.run_async_generator(g, op, input);
        match result {
            Ok((ResumeOutcome::AwaitYield(_), root)) => Ok(root),
            Ok((ResumeOutcome::AsyncYield(_), root)) => {
                self.set_async_generator_running(g, false)?;
                self.set_async_operation_state(op, AsyncOperationState::Closed)?;
                if closing {
                    Err(RuntimeError::RuntimeError(
                        "async generator ignored GeneratorExit".into(),
                    ))
                } else {
                    stopped(self, BuiltinType::StopIteration, Some(root.get()?))
                }
            }
            Ok((ResumeOutcome::Return(_), _)) => {
                self.set_async_generator_running(g, false)?;
                self.set_async_generator_closed(g, true)?;
                self.set_async_operation_state(op, AsyncOperationState::Closed)?;
                stopped(
                    self,
                    if closing {
                        BuiltinType::StopIteration
                    } else {
                        BuiltinType::StopAsyncIteration
                    },
                    None,
                )
            }
            Ok(_) => unreachable!(),
            Err(error) => {
                self.set_async_generator_running(g, false)?;
                self.set_async_operation_state(op, AsyncOperationState::Closed)?;
                let ending = self.error_matches(&error, BuiltinType::StopAsyncIteration)?
                    || self.error_matches(&error, BuiltinType::GeneratorExit)?;
                if ending {
                    self.set_async_generator_closed(g, true)?;
                }
                if ending && closing {
                    if let RuntimeError::Raised(h) = error {
                        self.clear_exception(h)?;
                    }
                    stopped(self, BuiltinType::StopIteration, None)
                } else {
                    Err(error)
                }
            }
        }
    }
    pub fn async_generator_operation_send(
        &self,
        op: ObjectHandle,
        value: Value,
    ) -> RuntimeResult<RootGuard> {
        let _owner = self.root(Value::Object(op))?;
        let _value = self.root(value.clone())?;
        let info = self.async_generator_operation(op)?;
        if info.state == AsyncOperationState::Closed {
            return Err(self.operation_closed_error(&info));
        }
        let generator = self.async_generator_info(info.generator)?;
        if generator.state == AsyncGeneratorState::Closed {
            self.set_async_operation_state(op, AsyncOperationState::Closed)?;
            return stopped(
                self,
                if info.is_send() {
                    BuiltinType::StopAsyncIteration
                } else {
                    BuiltinType::StopIteration
                },
                None,
            );
        }
        if info.state == AsyncOperationState::Created
            && !info.is_send()
            && generator.closed
            && !generator.running_async
        {
            self.set_async_operation_state(op, AsyncOperationState::Closed)?;
            return stopped(self, BuiltinType::StopAsyncIteration, None);
        }
        let input = match self.begin_operation(op, ResumeInput::Send(value), false) {
            Ok(input) => input,
            Err(error) => {
                if self.async_generator_operation(op)?.state == AsyncOperationState::Iterating {
                    self.set_async_operation_state(op, AsyncOperationState::Closed)?;
                    self.set_async_generator_running(info.generator, false)?;
                }
                return Err(error);
            }
        };
        self.drive_operation(op, input)
    }
    pub fn async_generator_operation_throw(
        &self,
        op: ObjectHandle,
        value: Value,
    ) -> RuntimeResult<RootGuard> {
        let _owner = self.root(Value::Object(op))?;
        let _value = self.root(value.clone())?;
        let info = self.async_generator_operation(op)?;
        if info.state == AsyncOperationState::Closed {
            return Err(self.operation_closed_error(&info));
        }
        self.begin_operation(op, ResumeInput::Send(Value::None), true)?;
        let exception = match normalize(self, value) {
            Ok(e) => e,
            Err(error) => {
                self.set_async_operation_state(op, AsyncOperationState::Closed)?;
                self.set_async_generator_running(info.generator, false)?;
                return Err(error);
            }
        };
        let _exception = self.root(Value::Object(exception))?;
        let input = self.begin_operation(op, ResumeInput::Throw(exception), true)?;
        if self.async_generator_info(info.generator)?.state == AsyncGeneratorState::Closed {
            self.set_async_generator_running(info.generator, false)?;
            self.set_async_operation_state(op, AsyncOperationState::Closed)?;
            return Err(self.raise(exception)?);
        }
        self.drive_operation(op, input)
    }
    pub fn async_generator_operation_close(&self, op: ObjectHandle) -> RuntimeResult<Value> {
        let info = self.async_generator_operation(op)?;
        if info.state == AsyncOperationState::Closed {
            return Ok(Value::None);
        }
        let e = self.builtin_exception(BuiltinType::GeneratorExit, vec![], None)?;
        match self.async_generator_operation_throw(op, Value::Object(e)) {
            Ok(_) => Err(RuntimeError::RuntimeError(
                "coroutine ignored GeneratorExit".into(),
            )),
            Err(error)
                if self.error_matches(&error, BuiltinType::StopIteration)?
                    || self.error_matches(&error, BuiltinType::StopAsyncIteration)?
                    || self.error_matches(&error, BuiltinType::GeneratorExit)? =>
            {
                if let RuntimeError::Raised(h) = error {
                    self.clear_exception(h)?;
                }
                Ok(Value::None)
            }
            Err(error) => Err(error),
        }
    }
}

impl Heap {
    fn async_generator_attribute_error(
        &self,
        h: ObjectHandle,
        name: &str,
        setting: bool,
        readonly: bool,
    ) -> RuntimeResult<RuntimeError> {
        let typ = self.type_metadata(self.type_of(&Value::Object(h))?)?.name;
        let message = if readonly {
            format!("attribute '{name}' of '{typ}' objects is not writable")
        } else {
            format!(
                "'{typ}' object has no attribute '{name}'{}",
                if setting {
                    " and no __dict__ for setting new attributes"
                } else {
                    ""
                }
            )
        };
        let e = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(message)],
            None,
        )?;
        self.exception_store_attribute_context(e, "obj", Some(Value::Object(h)))?;
        self.exception_store_attribute_context(e, "name", Some(Value::from(name)))?;
        self.raise(e)
    }
    pub(crate) fn async_generator_attribute(
        &self,
        h: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let generator = self.kind(h)? == ObjectKind::AsyncGenerator;
        let mut value = None;
        if generator {
            let info = self.async_generator_info(h)?;
            value = match name {
                "__class__" => Some(Value::Object(
                    self.builtin_type(BuiltinType::AsyncGenerator)?,
                )),
                "__name__" => Some(Value::from(info.name)),
                "__qualname__" => Some(Value::from(info.qualname)),
                "ag_code" => Some(Value::Object(info.code)),
                "ag_frame" => Some(info.frame.map(Value::Object).unwrap_or(Value::None)),
                "ag_running" => Some(Value::Bool(info.running_async)),
                "ag_suspended" => Some(Value::Bool(info.state == AsyncGeneratorState::Suspended)),
                "ag_await" => Some(if info.state == AsyncGeneratorState::Suspended {
                    info.resumable
                        .and_then(|s| s.awaiting)
                        .unwrap_or(Value::None)
                } else {
                    Value::None
                }),
                _ => None,
            };
        } else if name == "__class__" {
            value = Some(Value::Object(self.type_of(&Value::Object(h))?));
        }
        if let Some(value) = value {
            return self.root(value);
        }
        let supported = if generator {
            matches!(
                name,
                "__aiter__" | "__anext__" | "asend" | "athrow" | "aclose"
            )
        } else {
            matches!(
                name,
                "__await__" | "__iter__" | "__next__" | "send" | "throw" | "close"
            )
        };
        if !supported {
            return Err(self.async_generator_attribute_error(h, name, false, false)?);
        }
        let typ = self.type_metadata(self.type_of(&Value::Object(h))?)?.name;
        let _h = self.root(Value::Object(h))?;
        let env = self.tuple(vec![Value::Object(h), Value::from(name)])?;
        let f = self.builtin_function(NativeFunction {
            code: async_method,
            environment: Some(env),
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: format!("{typ}.{name}"),
                module: "builtins".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.bind_builtin_receiver(f, Value::Object(h))?;
        self.set_function_attribute(f, "__module__", Value::None)?;
        self.root(Value::Object(f))
    }
    pub(crate) fn mutate_async_generator_attribute(
        &self,
        h: ObjectHandle,
        name: &str,
        value: Value,
    ) -> RuntimeResult<()> {
        self.validate(&value)?;
        if self.kind(h)? == ObjectKind::AsyncGenerator
            && matches!(name, "__name__" | "__qualname__")
        {
            let Value::Unicode(value) = value else {
                return Err(RuntimeError::TypeError(format!(
                    "{name} must be set to a string object"
                )));
            };
            return self.set_async_generator_name(h, name, value.to_string());
        }
        if name == "__class__" {
            return Err(RuntimeError::TypeError(
                "__class__ assignment only supported for mutable types or ModuleType subclasses"
                    .into(),
            ));
        }
        Err(self.async_generator_attribute_error(
            h,
            name,
            true,
            matches!(
                name,
                "ag_code" | "ag_frame" | "ag_running" | "ag_suspended" | "ag_await"
            ),
        )?)
    }
}
fn async_method(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let env = heap.tuple_items(env.unwrap())?;
    let h = env[0].object().unwrap();
    let Value::Unicode(name) = &env[1] else {
        unreachable!()
    };
    let generator = heap.kind(h)? == ObjectKind::AsyncGenerator;
    let typ = heap.type_metadata(heap.type_of(&Value::Object(h))?)?.name;
    if !args.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{typ}.{name}() takes no keyword arguments"
        )));
    }
    let count = if matches!(name.as_ref(), "send" | "throw" | "asend" | "athrow") {
        1
    } else {
        0
    };
    if args.varargs.len() != count {
        if matches!(name.as_ref(), "throw" | "athrow") && args.varargs.len() > 1 {
            return Err(RuntimeError::Unsupported(
                "legacy async-generator throw(type,value,tb) is not implemented",
            ));
        }
        return Err(RuntimeError::TypeError(if count == 0 {
            format!(
                "{typ}.{name}() takes no arguments ({} given)",
                args.varargs.len()
            )
        } else {
            format!(
                "{typ}.{name}() takes exactly one argument ({} given)",
                args.varargs.len()
            )
        }));
    }
    match (generator, name.as_ref()) {
        (true, "__aiter__") | (false, "__await__" | "__iter__") => Ok(Value::Object(h)),
        (true, "__anext__") => heap.async_generator_anext(h)?.get(),
        (true, "asend") => heap
            .async_generator_asend(h, args.varargs[0].clone())?
            .get(),
        (true, "athrow") => heap
            .async_generator_athrow(h, args.varargs[0].clone())?
            .get(),
        (true, "aclose") => heap.async_generator_aclose(h)?.get(),
        (false, "send") => heap
            .async_generator_operation_send(h, args.varargs[0].clone())?
            .get(),
        (false, "__next__") => heap.async_generator_operation_send(h, Value::None)?.get(),
        (false, "throw") => heap
            .async_generator_operation_throw(h, args.varargs[0].clone())?
            .get(),
        (false, "close") => heap.async_generator_operation_close(h),
        _ => unreachable!(),
    }
}
