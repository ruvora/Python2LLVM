//! Actual native no-await coroutine objects and their distinct await iterators.
//! Bodies are lazy AOT Rust callbacks. Await/CPS suspension, automatic finalizer
//! warnings and origin tracking remain separate explicit feature boundaries.
use crate::{
    BoundCall, BuiltinType, CallArgs, FunctionMetadata, Heap, NativeCode, NativeCodeMetadata,
    NativeFunction, ObjectHandle, ObjectKind, RootGuard, RuntimeError, RuntimeResult, Signature,
    Value,
};

/// Drive only an immediately completing await protocol. A yielded value is a
/// real scheduling boundary, never permission to run the iterator to completion.
/// CoroutineWrapper is an internal iterator here, not itself an awaitable.
pub fn await_no_suspend(heap: &Heap, awaitable: Value) -> RuntimeResult<Value> {
    let _awaitable = heap.root(awaitable.clone())?;
    let iterator = get_await_iterator(heap, awaitable)?;
    drive_await_iterator_no_suspend(heap, &iterator.get()?)
}
pub fn get_await_iterator(heap: &Heap, awaitable: Value) -> RuntimeResult<RootGuard> {
    let _awaitable = heap.root(awaitable.clone())?;
    if let Some(generator) = awaitable.object().filter(|handle| heap.kind(*handle) == Ok(ObjectKind::Generator)) {
        if heap.generator_is_iterable_coroutine(generator)? { return heap.root(awaitable); }
    }
    if matches!(awaitable.object(),Some(h)if matches!(heap.kind(h),Ok(ObjectKind::AsyncGeneratorASend|ObjectKind::AsyncGeneratorAThrow|ObjectKind::AnextAwaitable)))
    {
        return heap.root(awaitable);
    }
    let iterator = if let Some(handle) = awaitable
        .object()
        .filter(|handle| heap.kind(*handle) == Ok(ObjectKind::Coroutine))
    {
        heap.coroutine_await(handle)?
    } else {
        let Some(iterator) =
            crate::async_protocol::invoke_async_special(heap, &awaitable, "__await__", &[])?
        else {
            return Err(RuntimeError::TypeError(format!(
                "'{}' object can't be awaited",
                crate::async_protocol::type_name(heap, &awaitable)?
            )));
        };
        let value = iterator.get()?;
        let valid = if let Some(handle) = value.object() {
            match heap.kind(handle)? {
                ObjectKind::Coroutine => {
                    return Err(RuntimeError::TypeError(
                        "__await__() returned a coroutine".into(),
                    ));
                }
                ObjectKind::Generator if heap.generator_is_iterable_coroutine(handle)? => {
                    return Err(RuntimeError::TypeError("__await__() returned a coroutine".into()));
                }
                ObjectKind::Iterator
                | ObjectKind::Generator
                | ObjectKind::CoroutineWrapper
                | ObjectKind::AsyncGeneratorASend
                | ObjectKind::AsyncGeneratorAThrow
                | ObjectKind::AnextAwaitable => true,
                _ => match heap.special_class(&value)? {
                    Some(class) => heap.lookup_type_attr(class, "__next__")?.is_some(),
                    None => false,
                },
            }
        } else {
            false
        };
        if !valid {
            return Err(RuntimeError::TypeError(format!(
                "__await__() returned non-iterator of type '{}'",
                heap.type_metadata(heap.type_of(&value)?)?.name
            )));
        }
        iterator
    };
    Ok(iterator)
}
pub(crate) fn drive_await_iterator_no_suspend(
    heap: &Heap,
    iterator: &Value,
) -> RuntimeResult<Value> {
    let _iterator = heap.root(iterator.clone())?;
    match crate::async_protocol::next_await_iterator(heap, iterator) {
        Ok(_) => Err(RuntimeError::Unsupported(
            "native await suspended; scheduler/CPS support is not implemented",
        )),
        Err(error) if heap.error_matches(&error, BuiltinType::StopIteration)? => {
            let RuntimeError::Raised(exception) = error else {
                return Err(RuntimeError::Unsupported(
                    "await completion has no native exception identity",
                ));
            };
            let value = heap.root(heap.exception_info(exception)?.value)?;
            heap.clear_exception(exception)?;
            value.get()
        }
        Err(error) => Err(error),
    }
}
pub type CoroutineBody = fn(&mut Heap, ObjectHandle) -> RuntimeResult<Value>;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoroutineState {
    Created,
    Running,
    Suspended,
    Closed,
}
#[derive(Clone, Debug)]
pub struct NativeCoroutineInfo {
    pub globals: Option<ObjectHandle>,
    pub locals: Option<ObjectHandle>,
    pub frame: Option<ObjectHandle>,
    pub code: ObjectHandle,
    pub name: String,
    pub qualname: String,
    pub state: CoroutineState,
    pub(crate) body: CoroutineBody,
    pub(crate) resumable: Option<crate::NativeResumableInfo>,
}
impl NativeCoroutineInfo {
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
fn reuse_error() -> RuntimeError {
    RuntimeError::RuntimeError("cannot reuse already awaited coroutine".into())
}
pub(crate) fn return_value(heap: &Heap, value: Value) -> RuntimeResult<RootGuard> {
    let _root = heap.root(value.clone())?;
    let arguments = if value == Value::None {
        vec![]
    } else {
        vec![value.clone()]
    };
    let error = heap.builtin_exception(BuiltinType::StopIteration, arguments, None)?;
    heap.set_stop_iteration_value(error, value)?;
    Err(heap.raise(error)?)
}
pub(crate) fn pep479(heap: &Heap, error: RuntimeError) -> RuntimeResult<RuntimeError> {
    if !heap.error_matches(&error, BuiltinType::StopIteration)? {
        return Ok(error);
    }
    let RuntimeError::Raised(original) = error else {
        return Err(RuntimeError::Unsupported(
            "StopIteration lacks a native exception identity",
        ));
    };
    let _root = heap.root(Value::Object(original))?;
    let replacement = heap.builtin_exception(
        BuiltinType::RuntimeError,
        vec![Value::from("coroutine raised StopIteration")],
        None,
    )?;
    heap.set_exception_links(replacement, Some(original), Some(original), true)?;
    heap.clear_exception(original)?;
    heap.raise_prepared(replacement)
}
impl Heap {
    pub fn coroutine_new(
        &self,
        body: CoroutineBody,
        metadata: NativeCodeMetadata,
        globals: ObjectHandle,
        locals: ObjectHandle,
        source_offset: u32,
    ) -> RuntimeResult<ObjectHandle> {
        let _globals = self.root(Value::Object(globals))?;
        let _locals = self.root(Value::Object(locals))?;
        if metadata.flags & 128 == 0 || metadata.flags & 32 != 0 {
            return Err(RuntimeError::ValueError(
                "native coroutine code must have CO_COROUTINE and no CO_GENERATOR flag".into(),
            ));
        }
        let code = self.native_code(metadata.clone())?;
        let frame = self.detached_generator_frame(code, globals, locals, source_offset)?;
        self.allocate_coroutine(NativeCoroutineInfo {
            globals: Some(globals),
            locals: Some(locals),
            frame: Some(frame),
            code,
            name: metadata.name,
            qualname: metadata.qualname,
            state: CoroutineState::Created,
            body,
            resumable: None,
        })
    }
    pub fn coroutine_send(
        &self,
        coroutine: ObjectHandle,
        value: Value,
    ) -> RuntimeResult<RootGuard> {
        let _root = self.root(Value::Object(coroutine))?;
        let _value = self.root(value.clone())?;
        let info = self.coroutine_info(coroutine)?;
        match info.state {
            CoroutineState::Closed => return Err(reuse_error()),
            CoroutineState::Running => {
                return Err(RuntimeError::ValueError(
                    "coroutine already executing".into(),
                ));
            }
            CoroutineState::Created if value != Value::None => {
                return Err(RuntimeError::TypeError(
                    "can't send non-None value to a just-started coroutine".into(),
                ));
            }
            _ => {}
        }
        if info.resumable.is_some() {
            return self.resumable_coroutine_send(coroutine, crate::ResumeInput::Send(value));
        }
        let guard = self.resume_coroutine(coroutine)?;
        let outcome = (info.body)(&mut self.clone(), coroutine);
        match outcome {
            Ok(value) => {
                let value = self.root(value)?;
                drop(guard);
                return_value(self, value.get()?)
            }
            Err(error) => {
                let error = self.propagate_frame_error(error);
                drop(guard);
                Err(pep479(self, error)?)
            }
        }
    }
    pub fn coroutine_close(&self, coroutine: ObjectHandle) -> RuntimeResult<Value> {
        let _root = self.root(Value::Object(coroutine))?;
        let info = self.coroutine_info(coroutine)?;
        if info.state == CoroutineState::Running {
            return Err(RuntimeError::ValueError(
                "coroutine already executing".into(),
            ));
        }
        if info.state == CoroutineState::Suspended && info.resumable.is_some() {
            return self.resumable_coroutine_close(coroutine);
        }
        self.finish_coroutine(coroutine)?;
        Ok(Value::None)
    }
    pub fn coroutine_throw(
        &self,
        coroutine: ObjectHandle,
        value: Value,
    ) -> RuntimeResult<RootGuard> {
        let _root = self.root(Value::Object(coroutine))?;
        let _value = self.root(value.clone())?;
        self.coroutine_info(coroutine)?;
        // Argument normalization precedes running/closed checks in CPython.
        let exception = match value.object() {
            Some(handle) if self.kind(handle)? == ObjectKind::Exception => {
                if self.exception_info(handle)?.class.is_none() {
                    return Err(RuntimeError::Unsupported(
                        "unclassified host exceptions cannot be thrown into a Python coroutine",
                    ));
                }
                handle
            }
            Some(class)
                if self.kind(class)? == ObjectKind::Type
                    && self
                        .is_subclass(class, self.builtin_type(BuiltinType::BaseException)?)? =>
            {
                let result = self.clone().call(class, CallArgs::default())?;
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
        match self.coroutine_info(coroutine)?.state {
            CoroutineState::Closed => return Err(reuse_error()),
            CoroutineState::Running => {
                return Err(RuntimeError::ValueError(
                    "coroutine already executing".into(),
                ));
            }
            _ => {}
        }
        let info = self.coroutine_info(coroutine)?;
        if info.state == CoroutineState::Suspended && info.resumable.is_some() {
            return self.resumable_coroutine_send(coroutine, crate::ResumeInput::Throw(exception));
        }
        let guard = self.resume_coroutine(coroutine)?;
        let error = self.raise_explicit(exception)?;
        let error = self.propagate_frame_error(error);
        drop(guard);
        Err(error)
    }
    pub fn coroutine_await(&self, coroutine: ObjectHandle) -> RuntimeResult<RootGuard> {
        self.coroutine_info(coroutine)?;
        let wrapper = self.allocate_coroutine_wrapper(coroutine)?;
        self.root(Value::Object(wrapper))
    }
    pub(crate) fn coroutine_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let wrapper = self.kind(handle)? == ObjectKind::CoroutineWrapper;
        let coroutine = if wrapper {
            self.coroutine_wrapper_target(handle)?
        } else {
            handle
        };
        let info = self.coroutine_info(coroutine)?;
        let value = match name {
            "__class__" => Value::Object(self.builtin_type(if wrapper {
                BuiltinType::CoroutineWrapper
            } else {
                BuiltinType::Coroutine
            })?),
            "__name__" if !wrapper => Value::from(info.name),
            "__qualname__" if !wrapper => Value::from(info.qualname),
            "cr_code" if !wrapper => Value::Object(info.code),
            "cr_frame" if !wrapper => info.frame.map(Value::Object).unwrap_or(Value::None),
            "cr_running" if !wrapper => Value::Bool(info.state == CoroutineState::Running),
            "cr_suspended" if !wrapper => Value::Bool(info.state == CoroutineState::Suspended),
            "cr_await" if !wrapper => {
                if info.state == CoroutineState::Suspended {
                    info.resumable
                        .and_then(|info| info.awaiting)
                        .unwrap_or(Value::None)
                } else {
                    Value::None
                }
            }
            "cr_origin" if !wrapper => {
                return Err(RuntimeError::Unsupported(
                    "coroutine origin tracking is not implemented",
                ));
            }
            "send" | "throw" | "close" | "__await__" | "__iter__" | "__next__" => {
                if (wrapper && name == "__await__")
                    || (!wrapper && matches!(name, "__iter__" | "__next__"))
                {
                    return Err(self.coroutine_attribute_error(handle, name, false)?);
                }
                let code = match name {
                    "send" => method_send as NativeCode,
                    "throw" => method_throw,
                    "close" => method_close,
                    "__await__" => method_await,
                    "__iter__" => method_iter,
                    _ => method_next,
                };
                let function = self.builtin_function(NativeFunction {
                    code,
                    environment: Some(handle),
                    metadata: FunctionMetadata {
                        name: name.into(),
                        qualname: format!(
                            "{}.{name}",
                            if wrapper {
                                "coroutine_wrapper"
                            } else {
                                "coroutine"
                            }
                        ),
                        module: "builtins".into(),
                        signature: Signature {
                            varargs: Some("args".into()),
                            varkw: Some("kwargs".into()),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                })?;
                self.bind_builtin_receiver(function, Value::Object(handle))?;
                self.set_function_attribute(function, "__module__", Value::None)?;
                Value::Object(function)
            }
            _ => return Err(self.coroutine_attribute_error(handle, name, false)?),
        };
        self.root(value)
    }
    pub(crate) fn mutate_coroutine_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
        value: Value,
    ) -> RuntimeResult<()> {
        self.validate(&value)?;
        let wrapper = self.kind(handle)? == ObjectKind::CoroutineWrapper;
        if name == "__class__" {
            if !matches!(value,Value::Object(class)if self.kind(class)?==ObjectKind::Type) {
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
        if !wrapper && matches!(name, "__name__" | "__qualname__") {
            let Value::Unicode(value) = value else {
                return Err(RuntimeError::TypeError(format!(
                    "{name} must be set to a string object"
                )));
            };
            return self.coroutine_set_name(handle, name, &value);
        }
        Err(self.coroutine_attribute_error(handle, name, true)?)
    }
    fn coroutine_attribute_error(
        &self,
        handle: ObjectHandle,
        name: &str,
        setting: bool,
    ) -> RuntimeResult<RuntimeError> {
        let wrapper = self.kind(handle)? == ObjectKind::CoroutineWrapper;
        let kind = if wrapper {
            "coroutine_wrapper"
        } else {
            "coroutine"
        };
        let message = if setting
            && !wrapper
            && matches!(
                name,
                "cr_frame" | "cr_code" | "cr_running" | "cr_suspended" | "cr_await"
            ) {
            format!("attribute '{name}' of 'coroutine' objects is not writable")
        } else {
            format!(
                "'{kind}' object has no attribute '{name}'{}",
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
        self.raise(exception)
    }
}
fn target(heap: &Heap, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
    if heap.kind(handle)? == ObjectKind::CoroutineWrapper {
        heap.coroutine_wrapper_target(handle)
    } else {
        heap.coroutine_info(handle)?;
        Ok(handle)
    }
}
fn arity(
    heap: &Heap,
    handle: ObjectHandle,
    name: &str,
    args: &BoundCall,
    count: usize,
) -> RuntimeResult<()> {
    let kind = if heap.kind(handle)? == ObjectKind::CoroutineWrapper {
        "coroutine_wrapper"
    } else {
        "coroutine"
    };
    if !args.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{kind}.{name}() takes no keyword arguments"
        )));
    }
    let got = args.varargs.len();
    if got != count {
        return Err(RuntimeError::TypeError(match name {
            "send" => format!("{kind}.send() takes exactly one argument ({got} given)"),
            "throw" => format!("throw expected at least 1 argument, got {got}"),
            "__iter__" | "__next__" | "__await__" => format!("expected 0 arguments, got {got}"),
            _ => format!("{kind}.{name}() takes no arguments ({got} given)"),
        }));
    }
    Ok(())
}
fn method_send(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    arity(heap, env, "send", &args, 1)?;
    heap.coroutine_send(target(heap, env)?, args.varargs[0].clone())?
        .get()
}
fn method_throw(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    if args.varargs.len() > 1 {
        return Err(RuntimeError::Unsupported(
            "legacy coroutine.throw(type,value,traceback) is not implemented",
        ));
    }
    arity(heap, env, "throw", &args, 1)?;
    heap.coroutine_throw(target(heap, env)?, args.varargs[0].clone())?
        .get()
}
fn method_close(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    arity(heap, env, "close", &args, 0)?;
    heap.coroutine_close(target(heap, env)?)
}
fn method_await(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    arity(heap, env, "__await__", &args, 0)?;
    heap.coroutine_await(env)?.get()
}
fn method_iter(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    arity(heap, env, "__iter__", &args, 0)?;
    heap.coroutine_wrapper_target(env)?;
    Ok(Value::Object(env))
}
fn method_next(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    arity(heap, env, "__next__", &args, 0)?;
    heap.coroutine_send(target(heap, env)?, Value::None)?.get()
}
