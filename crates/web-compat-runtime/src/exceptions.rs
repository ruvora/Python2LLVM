use crate::{
    BuiltinType, CallArgs, Heap, ObjectHandle, ObjectKind, RootGuard, RuntimeError, RuntimeResult,
    Value,
};
use std::collections::HashSet;
mod notes;

#[derive(Clone, Debug)]
pub enum Flow {
    Next,
    Return(Value),
    Break,
    Continue,
}

/// Own roots for outcomes that remain live while handlers or finally callbacks
/// execute. A Rust enum containing a raw handle alone is not a tracing root.
pub struct CapturedFlow {
    pub outcome: RuntimeResult<Flow>,
    _roots: Vec<RootGuard>,
}
impl CapturedFlow {
    pub fn new(heap: &Heap, outcome: RuntimeResult<Flow>) -> RuntimeResult<Self> {
        let roots = match &outcome {
            Ok(Flow::Return(value)) => vec![heap.root(value.clone())?],
            Err(RuntimeError::Raised(handle)) => vec![heap.root(Value::Object(*handle))?],
            Err(RuntimeError::AttributeMissing { object, .. }) => {
                vec![heap.root(Value::Object(*object))?]
            }
            _ => vec![],
        };
        Ok(Self {
            outcome,
            _roots: roots,
        })
    }
    pub fn is_next(&self) -> bool {
        matches!(&self.outcome, Ok(Flow::Next))
    }
    pub fn error(&self) -> Option<RuntimeError> {
        self.outcome.as_ref().err().cloned()
    }
    pub fn is_internal_failure(&self) -> bool {
        matches!(&self.outcome,Err(error) if !matches!(error,RuntimeError::Raised(_)))
    }
}

impl Heap {
    pub fn enter_flow_exception(
        &self,
        flow: &CapturedFlow,
    ) -> RuntimeResult<Option<crate::ActiveExceptionGuard>> {
        match &flow.outcome {
            Err(RuntimeError::Raised(handle)) => self.enter_exception(*handle).map(Some),
            _ => Ok(None),
        }
    }
    pub fn delete_binding(&self, namespace: ObjectHandle, name: &str) -> RuntimeResult<()> {
        let dictionary = match self.kind(namespace)? {
            ObjectKind::Dict => namespace,
            ObjectKind::Module => self.module_dict(namespace)?,
            _ => {
                return Err(RuntimeError::TypeError(
                    "expected a native binding namespace".into(),
                ));
            }
        };
        self.dict_remove(dictionary, &Value::from(name))?;
        Ok(())
    }
    /// Convert language errors into typed native exception objects. Internal
    /// capability/heap failures remain distinct and cannot be swallowed by a
    /// Python `except Exception` clause.
    pub fn prepare_error(&self, error: RuntimeError) -> RuntimeResult<RuntimeError> {
        let (kind, message, attribute) = match &error {
            RuntimeError::Raised(handle) => {
                self.prepare_exception_context(*handle)?;
                return self.raise_preserved(*handle);
            }
            RuntimeError::TypeError(message) => (BuiltinType::TypeError, message.clone(), None),
            RuntimeError::ValueError(message) => (BuiltinType::ValueError, message.clone(), None),
            RuntimeError::IndexError(message) => (BuiltinType::IndexError, message.clone(), None),
            RuntimeError::KeyError(message) => (BuiltinType::KeyError, message.clone(), None),
            RuntimeError::OverflowError(message) => {
                (BuiltinType::OverflowError, message.clone(), None)
            }
            RuntimeError::BufferError(message) => (BuiltinType::BufferError, message.clone(), None),
            RuntimeError::ZeroDivisionError(message) => {
                (BuiltinType::ZeroDivisionError, message.clone(), None)
            }
            RuntimeError::NameError(message) => (BuiltinType::NameError, message.clone(), None),
            RuntimeError::UnboundLocalError(message) => {
                (BuiltinType::UnboundLocalError, message.clone(), None)
            }
            RuntimeError::ImportError(message) => (BuiltinType::ImportError, message.clone(), None),
            RuntimeError::ModuleNotFoundError(message) => {
                (BuiltinType::ModuleNotFoundError, message.clone(), None)
            }
            RuntimeError::RuntimeError(message) => {
                (BuiltinType::RuntimeError, message.clone(), None)
            }
            RuntimeError::Unhashable(kind) => (
                BuiltinType::TypeError,
                format!("unhashable type: '{kind}'"),
                None,
            ),
            RuntimeError::Binding(error) => (BuiltinType::TypeError, format!("{error:?}"), None),
            RuntimeError::AttributeMissing { object, name } => {
                let type_name = match self.kind(*object)? {
                    ObjectKind::Instance => self.type_metadata(self.instance_class(*object)?)?.name,
                    ObjectKind::Exception => self.exception_info(*object)?.type_name,
                    ObjectKind::Module => "module".into(),
                    ObjectKind::Type => "type".into(),
                    _ => {
                        let class=self.type_of(&Value::Object(*object))?;
                        self.defaultdict_type_name(class)?.unwrap_or(self.type_metadata(class)?.name)
                    }
                };
                (
                    BuiltinType::AttributeError,
                    format!("'{type_name}' object has no attribute '{name}'"),
                    Some((*object, name.clone())),
                )
            }
            _ => return Ok(error),
        };
        let exception = self.builtin_exception(kind, vec![Value::from(message)], None)?;
        let _root = self.root(Value::Object(exception))?;
        if let Some((object, name)) = attribute {
            self.exception_store_attribute_context(exception, "obj", Some(Value::Object(object)))?;
            self.exception_store_attribute_context(exception, "name", Some(Value::from(name)))?;
        }
        self.prepare_exception_context(exception)?;
        self.raise_preserved(exception)
    }
    pub fn contextual_error(&self, error: RuntimeError) -> RuntimeError {
        match self
            .prepare_error(error)
            .and_then(|error| self.trace_error_here(error))
        {
            Ok(error) | Err(error) => error,
        }
    }
    fn prepare_exception_context(&self, exception: ObjectHandle) -> RuntimeResult<()> {
        if self.exception_info(exception)?.trace_state.context_ready {
            return Ok(());
        }
        self.attach_exception_context(exception)?;
        let mut state = self.exception_info(exception)?.trace_state;
        state.context_ready = true;
        self.set_exception_trace_state(exception, state)
    }
    fn attach_exception_context(&self, exception: ObjectHandle) -> RuntimeResult<()> {
        let Some(active) = self.active_exception()? else {
            return Ok(());
        };
        if active == exception {
            return Ok(());
        }
        let mut current = active;
        let mut visited = HashSet::new();
        while visited.insert(current) {
            let info = self.exception_info(current)?;
            match info.context {
                Some(next) if next == exception => {
                    self.set_exception_links(current, info.cause, None, info.suppress_context)?;
                    break;
                }
                Some(next) => current = next,
                None => break,
            }
        }
        let info = self.exception_info(exception)?;
        self.set_exception_links(exception, info.cause, Some(active), info.suppress_context)
    }
    pub fn exception_value(&self, error: &RuntimeError) -> RuntimeResult<Value> {
        match error {
            RuntimeError::Raised(handle) => {
                self.exception_info(*handle)?;
                Ok(Value::Object(*handle))
            }
            _ => Err(RuntimeError::Unsupported(
                "internal native errors do not have a Python exception value",
            )),
        }
    }
    pub fn matches_exception(&self, error: &RuntimeError, selector: &Value) -> RuntimeResult<bool> {
        let classes = match selector {
            Value::Object(handle) if self.kind(*handle)? == ObjectKind::Tuple => {
                self.tuple_items(*handle)?
            }
            value => vec![value.clone()],
        };
        let _roots = classes
            .iter()
            .map(|v| self.root(v.clone()))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let base = self.builtin_type(BuiltinType::BaseException)?;
        let mut validated = Vec::new();
        for value in classes {
            let class = value.object().ok_or_else(|| {
                RuntimeError::TypeError(
                    "catching classes that do not inherit from BaseException is not allowed".into(),
                )
            })?;
            if self.kind(class)? != ObjectKind::Type || !self.is_subclass(class, base)? {
                return Err(RuntimeError::TypeError(
                    "catching classes that do not inherit from BaseException is not allowed".into(),
                ));
            }
            validated.push(class);
        }
        let RuntimeError::Raised(exception) = error else {
            return Ok(false);
        };
        for class in validated {
            if self.exception_matches(*exception, class)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub fn bare_exception_match(&self, error: &RuntimeError) -> RuntimeResult<bool> {
        self.error_matches(error, BuiltinType::BaseException)
    }
    fn instantiate_exception(&self, value: Value) -> RuntimeResult<ObjectHandle> {
        let handle = value.object().ok_or_else(|| {
            RuntimeError::TypeError("exceptions must derive from BaseException".into())
        })?;
        match self.kind(handle)? {
            ObjectKind::Exception => Ok(handle),
            ObjectKind::Type => {
                if !self.is_subclass(handle, self.builtin_type(BuiltinType::BaseException)?)? {
                    return Err(RuntimeError::TypeError(
                        "exceptions must derive from BaseException".into(),
                    ));
                }
                let mut view = self.clone();
                let result = view.call(handle, CallArgs::default())?;
                let instance = result.get()?.object().ok_or_else(|| {
                    RuntimeError::TypeError("exception constructor returned a non-exception".into())
                })?;
                if self.kind(instance)? != ObjectKind::Exception {
                    return Err(RuntimeError::TypeError(
                        "exception constructor returned a non-exception".into(),
                    ));
                }
                Ok(instance)
            }
            _ => Err(RuntimeError::TypeError(
                "exceptions must derive from BaseException".into(),
            )),
        }
    }
    pub fn raised_value(&self, value: Value, cause: Option<Value>) -> RuntimeResult<RuntimeError> {
        let mut roots = vec![self.root(value.clone())?];
        if let Some(cause) = &cause {
            roots.push(self.root(cause.clone())?);
        }
        let exception = self.instantiate_exception(value)?;
        roots.push(self.root(Value::Object(exception))?);
        if let Some(cause) = cause {
            let cause = if matches!(cause, Value::None) {
                None
            } else {
                Some(self.instantiate_exception(cause)?)
            };
            let info = self.exception_info(exception)?;
            self.set_exception_links(exception, cause, info.context, true)?;
        }
        self.raise_explicit(exception)
    }
    /// A source raise/throw is a new event even when reusing the same object.
    /// Reset context before normalization; propagation and bare raise retain it.
    pub fn raise_explicit(&self, exception: ObjectHandle) -> RuntimeResult<RuntimeError> {
        let _root = self.root(Value::Object(exception))?;
        let mut state = self.exception_info(exception)?.trace_state;
        state.context_ready = false;
        self.set_exception_trace_state(exception, state)?;
        self.trace_explicit_raise(self.prepare_error(self.raise_preserved(exception)?)?)
    }
    pub fn reraise(&self) -> RuntimeResult<RuntimeError> {
        match self.active_exception()? {
            Some(exception) => self.trace_bare_raise(self.raise_preserved(exception)?),
            None => self.prepare_error(RuntimeError::RuntimeError(
                "No active exception to reraise".into(),
            )),
        }
    }
}
