//! Native generators and generator expressions. Each continuation is an AOT
//! Rust callback; execution never replays source or interprets Python bytecode.
use crate::{
    BoundCall, BuiltinType, FunctionMetadata, Heap, NativeCodeMetadata, NativeFunction,
    ObjectHandle, ObjectKind, RootGuard, RuntimeError, RuntimeResult, Signature, Value,
};

pub type GeneratorStep = fn(&mut Heap, ObjectHandle) -> RuntimeResult<Option<Value>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeneratorState {
    Created,
    Running,
    Suspended,
    Closed,
}

#[derive(Clone, Debug)]
pub struct NativeGeneratorInfo {
    pub globals: Option<ObjectHandle>,
    pub locals: Option<ObjectHandle>,
    pub iterator: Option<Value>,
    pub frame: Option<ObjectHandle>,
    pub code: ObjectHandle,
    pub name: String,
    pub qualname: String,
    pub state: GeneratorState,
    pub(crate) step: GeneratorStep,
    pub(crate) resumable: Option<crate::NativeResumableInfo>,
}
impl NativeGeneratorInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        self.globals
            .iter()
            .chain(self.locals.iter())
            .chain(self.frame.iter())
            .copied()
            .map(Value::Object)
            .chain(std::iter::once(Value::Object(self.code)))
            .chain(self.iterator.iter().cloned())
            .chain(self.resumable.iter().flat_map(|state| state.edges()))
            .collect()
    }
}

fn stopped(heap: &Heap) -> RuntimeResult<RootGuard> {
    let exception = heap.builtin_exception(BuiltinType::StopIteration, vec![], None)?;
    Err(heap.raise(exception)?)
}
pub(crate) fn pep479(heap: &Heap, error: RuntimeError) -> RuntimeResult<RuntimeError> {
    if !heap.error_matches(&error, BuiltinType::StopIteration)? {
        return Ok(error);
    }
    let RuntimeError::Raised(original) = error else {
        return Err(RuntimeError::Unsupported(
            "StopIteration has no native exception identity",
        ));
    };
    let _root = heap.root(Value::Object(original))?;
    let replacement = heap.builtin_exception(
        BuiltinType::RuntimeError,
        vec![Value::from("generator raised StopIteration")],
        None,
    )?;
    heap.set_exception_links(replacement, Some(original), Some(original), true)?;
    heap.clear_exception(original)?;
    heap.raise_prepared(replacement)
}

impl Heap {
    /// Create an actual, initially detached frame. The first iterator has
    /// already been evaluated by the generator-expression factory.
    pub fn generator_new(
        &self,
        step: GeneratorStep,
        metadata: NativeCodeMetadata,
        globals: ObjectHandle,
        locals: ObjectHandle,
        first_iterator: Value,
        source_offset: u32,
    ) -> RuntimeResult<ObjectHandle> {
        let _globals = self.root(Value::Object(globals))?;
        let _locals = self.root(Value::Object(locals))?;
        let _iterator = self.root(first_iterator.clone())?;
        let code = match self.executing_function_code(&metadata)? {
            Some(code) => code,
            None => self.native_code(metadata.clone())?,
        };
        let frame = self.detached_generator_frame(code, globals, locals, source_offset)?;
        self.allocate_generator(NativeGeneratorInfo {
            globals: Some(globals),
            locals: Some(locals),
            iterator: Some(first_iterator),
            frame: Some(frame),
            code,
            name: metadata.name,
            qualname: metadata.qualname,
            state: GeneratorState::Created,
            step,
            resumable: None,
        })
    }
    pub fn generator_next(&self, generator: ObjectHandle) -> RuntimeResult<RootGuard> {
        self.generator_send(generator, Value::None)
    }
    pub fn generator_send(
        &self,
        generator: ObjectHandle,
        value: Value,
    ) -> RuntimeResult<RootGuard> {
        let _root = self.root(Value::Object(generator))?;
        let _value = self.root(value.clone())?;
        let info = self.generator_info(generator)?;
        match info.state {
            GeneratorState::Running => {
                return Err(RuntimeError::ValueError(
                    "generator already executing".into(),
                ));
            }
            GeneratorState::Closed => return stopped(self),
            GeneratorState::Created if value != Value::None => {
                return Err(RuntimeError::TypeError(
                    "can't send non-None value to a just-started generator".into(),
                ));
            }
            _ => {}
        }
        if info.resumable.is_some() {
            return self.resumable_generator_send(generator, crate::ResumeInput::Send(value));
        }
        if info.state == GeneratorState::Created {
            // CPython loads .0 into its resumable FOR_ITER state on the first
            // execution. FrameLocalsProxy writes before that load are live;
            // writes after suspension do not replace the saved loop iterator.
            if let Some(locals) = info.locals {
                let iterator = match self.kind(locals)? {
                    ObjectKind::LocalsStorage => self.locals_get(locals, &Value::from(".0"))?,
                    ObjectKind::Dict => self.dict_get(locals, &Value::from(".0"))?,
                    _ => None,
                };
                if let Some(iterator) = iterator {
                    self.generator_set_iterator(generator, iterator)?;
                }
            }
        }
        let mut guard = self.resume_generator(generator)?;
        let outcome = (info.step)(&mut self.clone(), generator);
        match outcome {
            Ok(Some(value)) => {
                let result = self.root(value)?;
                guard.suspend();
                drop(guard);
                Ok(result)
            }
            Ok(None) => {
                drop(guard);
                stopped(self)
            }
            Err(error) => {
                let error = self.propagate_frame_error(error);
                drop(guard);
                Err(pep479(self, error)?)
            }
        }
    }
    /// Generator expressions have no finally/yield-from cleanup body. Closing
    /// discards this execution state and deliberately does not close .0.
    pub fn generator_close(&self, generator: ObjectHandle) -> RuntimeResult<Value> {
        let _root = self.root(Value::Object(generator))?;
        let info = self.generator_info(generator)?;
        if info.state == GeneratorState::Running {
            return Err(RuntimeError::ValueError(
                "generator already executing".into(),
            ));
        }
        if info.resumable.is_some() && info.state == GeneratorState::Suspended {
            return self.resumable_generator_close(generator);
        }
        self.finish_generator(generator)?;
        Ok(Value::None)
    }
    /// One-argument throw is exact for these expression state machines: they
    /// contain no exception handlers. Legacy throw(type,value,tb) is a separate
    /// unsupported API, not silently normalized here.
    pub fn generator_throw(
        &self,
        generator: ObjectHandle,
        value: Value,
    ) -> RuntimeResult<RootGuard> {
        let _root = self.root(Value::Object(generator))?;
        let _value = self.root(value.clone())?;
        let info = self.generator_info(generator)?;
        if info.state == GeneratorState::Running {
            return Err(RuntimeError::ValueError(
                "generator already executing".into(),
            ));
        }
        let exception = match value.object() {
            Some(handle) if self.kind(handle)? == ObjectKind::Exception => handle,
            Some(class)
                if self.kind(class)? == ObjectKind::Type
                    && self
                        .is_subclass(class, self.builtin_type(BuiltinType::BaseException)?)? =>
            {
                let result = self.clone().call(class, crate::CallArgs::default())?;
                let handle = result.get()?.object().ok_or_else(|| {
                    RuntimeError::TypeError("exception constructor returned a non-exception".into())
                })?;
                if self.kind(handle)? != ObjectKind::Exception {
                    return Err(RuntimeError::TypeError(
                        "exception constructor returned a non-exception".into(),
                    ));
                }
                handle
            }
            _ => {
                return Err(RuntimeError::TypeError(format!(
                    "exceptions must be classes or instances deriving from BaseException, not {}",
                    self.type_metadata(self.type_of(&value)?)?.name
                )));
            }
        };
        let _exception = self.root(Value::Object(exception))?;
        let info = self.generator_info(generator)?;
        if info.state == GeneratorState::Running {
            return Err(RuntimeError::ValueError(
                "generator already executing".into(),
            ));
        }
        if info.state == GeneratorState::Closed {
            return Err(self.raise(exception)?);
        }
        if info.resumable.is_some() && info.state == GeneratorState::Suspended {
            return self.resumable_generator_send(generator, crate::ResumeInput::Throw(exception));
        }
        let guard = self.resume_generator(generator)?;
        let error = self.raise_explicit(exception)?;
        let error = self.propagate_frame_error(error);
        drop(guard);
        Err(if info.state == GeneratorState::Created {
            error
        } else {
            pep479(self, error)?
        })
    }
    pub(crate) fn generator_attribute(
        &self,
        generator: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let info = self.generator_info(generator)?;
        let value = match name {
            "__class__" => Value::Object(self.builtin_type(BuiltinType::Generator)?),
            "__name__" => Value::from(info.name),
            "__qualname__" => Value::from(info.qualname),
            "gi_code" => Value::Object(info.code),
            "gi_frame" => info.frame.map(Value::Object).unwrap_or(Value::None),
            "gi_running" => Value::Bool(info.state == GeneratorState::Running),
            "gi_suspended" => Value::Bool(info.state == GeneratorState::Suspended),
            "gi_yieldfrom" => {
                if info.state == GeneratorState::Suspended {
                    info.resumable
                        .and_then(|info| info.delegate)
                        .unwrap_or(Value::None)
                } else {
                    Value::None
                }
            }
            "__iter__" | "__next__" | "send" | "close" | "throw" => {
                let code = match name {
                    "__iter__" => generator_iter as crate::NativeCode,
                    "__next__" => generator_next,
                    "send" => generator_send,
                    "close" => generator_close,
                    _ => generator_throw,
                };
                let function = self.builtin_function(NativeFunction {
                    code,
                    environment: Some(generator),
                    metadata: FunctionMetadata {
                        name: name.into(),
                        qualname: format!("generator.{name}"),
                        module: "builtins".into(),
                        signature: Signature {
                            varargs: Some("args".into()),
                            varkw: Some("kwargs".into()),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                })?;
                self.bind_builtin_receiver(function, Value::Object(generator))?;
                Value::Object(function)
            }
            _ => return Err(self.generator_attribute_error(generator, name, false, false)?),
        };
        self.root(value)
    }
    pub(crate) fn set_generator_attribute(
        &self,
        generator: ObjectHandle,
        name: &str,
        value: Value,
    ) -> RuntimeResult<()> {
        self.validate(&value)?;
        if name == "__class__" {
            if !matches!(value,Value::Object(class) if self.kind(class)?==ObjectKind::Type) {
                return Err(RuntimeError::TypeError(format!(
                    "__class__ must be set to a class, not '{}' object",
                    self.type_metadata(self.type_of(&value)?)?.name
                )));
            }
            return Err(RuntimeError::TypeError(
                "__class__ assignment only supported for mutable types or ModuleType subclasses"
                    .into(),
            ));
        }
        if matches!(name, "__name__" | "__qualname__") {
            let Value::Unicode(value) = value else {
                return Err(RuntimeError::TypeError(format!(
                    "{name} must be set to a string object"
                )));
            };
            return self.generator_set_name(generator, name, &value);
        }
        Err(self.generator_attribute_error(
            generator,
            name,
            matches!(
                name,
                "gi_frame" | "gi_code" | "gi_running" | "gi_suspended" | "gi_yieldfrom"
            ),
            true,
        )?)
    }
    fn generator_attribute_error(
        &self,
        generator: ObjectHandle,
        name: &str,
        readonly: bool,
        setting: bool,
    ) -> RuntimeResult<RuntimeError> {
        let message = if readonly {
            format!("attribute '{name}' of 'generator' objects is not writable")
        } else {
            format!(
                "'generator' object has no attribute '{name}'{}",
                if setting {
                    " and no __dict__ for setting new attributes"
                } else {
                    ""
                }
            )
        };
        let exception = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(message)],
            None,
        )?;
        self.exception_store_attribute_context(exception, "obj", Some(Value::Object(generator)))?;
        self.exception_store_attribute_context(exception, "name", Some(Value::from(name)))?;
        self.raise(exception)
    }
}
fn method_args(args: &BoundCall, name: &str, count: usize) -> RuntimeResult<()> {
    if !args.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "generator.{name}() takes no keyword arguments"
        )));
    }
    if args.varargs.len() != count {
        let got = args.varargs.len();
        return Err(RuntimeError::TypeError(match name {
            "__iter__" | "__next__" => format!("expected 0 arguments, got {got}"),
            "send" => format!("generator.send() takes exactly one argument ({got} given)"),
            "throw" => format!("throw expected at least 1 argument, got {got}"),
            _ => format!("generator.{name}() takes no arguments ({got} given)"),
        }));
    }
    Ok(())
}
fn generator_iter(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    method_args(&args, "__iter__", 0)?;
    heap.generator_info(env.unwrap())?;
    Ok(Value::Object(env.unwrap()))
}
fn generator_next(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    method_args(&args, "__next__", 0)?;
    heap.generator_next(env.unwrap())?.get()
}
fn generator_send(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    method_args(&args, "send", 1)?;
    heap.generator_send(env.unwrap(), args.varargs[0].clone())?
        .get()
}
fn generator_close(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    method_args(&args, "close", 0)?;
    heap.generator_close(env.unwrap())
}
fn generator_throw(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    if args.varargs.len() > 1 {
        return Err(RuntimeError::Unsupported(
            "legacy generator.throw(type,value,traceback) is not implemented",
        ));
    }
    method_args(&args, "throw", 1)?;
    heap.generator_throw(env.unwrap(), args.varargs[0].clone())?
        .get()
}
