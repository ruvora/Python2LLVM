//! Native context-manager protocols. Immediate helpers and split async phases
//! share saved method binding; the split phases retain plain traced state
//! while a static native continuation awaits enter or exit.
use crate::{
    Argument, CallArgs, CapturedFlow, Flow, Heap, ObjectHandle, ObjectKind, RootGuard,
    RuntimeError, RuntimeResult, Value, truthy,
};
mod suspended;
pub use suspended::*;

/// Keeps the original manager, already-bound exit callable and entered value
/// strongly alive through assignment, the body, cleanup and arbitrary GC.
pub struct ContextEntry {
    _manager: RootGuard,
    exit: RootGuard,
    entered: RootGuard,
}
impl ContextEntry {
    pub fn entered_value(&self) -> RuntimeResult<Value> {
        self.entered.get()
    }
    /// Plain values for tracing suspension storage, in manager/exit/entered
    /// order. Store them in the resumable owner before dropping this entry;
    /// this Vec alone is not a GC root.
    pub fn suspension_values(&self) -> RuntimeResult<Vec<Value>> {
        Ok(vec![
            self._manager.get()?,
            self.exit.get()?,
            self.entered.get()?,
        ])
    }
    /// Restore temporary roots around cleanup without repeating descriptor
    /// lookup or __enter__. The saved exit callable retains its original bind.
    pub fn from_suspension_values(heap: &Heap, values: &[Value]) -> RuntimeResult<Self> {
        let [manager, exit, entered] = values else {
            return Err(RuntimeError::Unsupported(
                "invalid context suspension snapshot",
            ));
        };
        Ok(Self {
            _manager: heap.root(manager.clone())?,
            exit: heap.root(exit.clone())?,
            entered: heap.root(entered.clone())?,
        })
    }
}

fn class_name(heap: &Heap, class: ObjectHandle) -> RuntimeResult<String> {
    let metadata = heap.type_metadata(class)?;
    let name = heap.type_qualname(class)?;
    Ok(
        if metadata.module == "builtins" || metadata.module == "__main__" {
            name
        } else {
            format!("{}.{name}", metadata.module)
        },
    )
}

fn descriptor_has_get(heap: &Heap, value: &Value) -> RuntimeResult<bool> {
    if let Some(handle) = value.object() {
        match heap.kind(handle)? {
            ObjectKind::Function => return Ok(!heap.function_is_builtin(handle)?),
            ObjectKind::StaticMethod
            | ObjectKind::ClassMethod
            | ObjectKind::MethodDescriptor
            | ObjectKind::ClassMethodDescriptor
            | ObjectKind::WrapperDescriptor => return Ok(true),
            _ => {}
        }
    }
    match heap.special_class(value)? {
        Some(class) => Ok(heap.lookup_type_attr(class, "__get__")?.is_some()),
        None => Ok(false),
    }
}

fn missing_method(heap: &Heap, class: ObjectHandle, name: &str) -> RuntimeResult<RuntimeError> {
    let mut message = format!(
        "'{}' object does not support the context manager protocol (missed {name} method)",
        class_name(heap, class)?
    );
    // CPython's hint inspects descriptor capabilities without invoking them.
    let mut suggest = true;
    for other in ["__aenter__", "__aexit__"] {
        match heap.lookup_type_attr(class, other)? {
            Some(value) if descriptor_has_get(heap, &value)? => {}
            _ => suggest = false,
        }
    }
    if suggest {
        message.push_str(" but it supports the asynchronous context manager protocol. Did you mean to use 'async with'?");
    }
    Ok(RuntimeError::TypeError(message))
}

fn bind_special(
    heap: &Heap,
    manager: &Value,
    class: ObjectHandle,
    name: &str,
) -> RuntimeResult<RootGuard> {
    let value = match heap.lookup_type_attr(class, name)? {
        Some(value) => value,
        None => return Err(missing_method(heap, class, name)?),
    };
    let _value = heap.root(value.clone())?;
    let mut facade = heap.clone();
    facade.descriptor_get(value, Some(manager.clone()), class)
}

pub(crate) fn call_bound(
    heap: &Heap,
    callable: &RootGuard,
    values: Vec<Value>,
) -> RuntimeResult<RootGuard> {
    let value = callable.get()?;
    let class = heap.type_of(&value)?;
    let can_call = match value.object() {
        Some(handle) => match heap.kind(handle)? {
            ObjectKind::Function
            | ObjectKind::BoundMethod
            | ObjectKind::Type
            | ObjectKind::GenericAlias
            | ObjectKind::ConstEvaluator
            | ObjectKind::WeakReference
            | ObjectKind::MethodDescriptor
            | ObjectKind::ClassMethodDescriptor
            | ObjectKind::WrapperDescriptor
            | ObjectKind::MethodWrapper => true,
            ObjectKind::WeakProxy => heap.weak_proxy_info(handle)?.callable,
            ObjectKind::Instance | ObjectKind::Exception => {
                heap.lookup_type_attr(class, "__call__")?.is_some()
            }
            _ => false,
        },
        None => false,
    };
    if !can_call {
        return Err(RuntimeError::TypeError(format!(
            "'{}' object is not callable",
            class_name(heap, class)?
        )));
    }
    let mut facade = heap.clone();
    facade.call(
        value.object().unwrap(),
        CallArgs {
            arguments: values.into_iter().map(Argument::Positional).collect(),
        },
    )
}

/// Resolve and bind exit before enter, then invoke enter. Instance attributes
/// never replace type-level special methods. Failure here never invokes exit.
pub fn enter_context(heap: &Heap, manager: Value) -> RuntimeResult<ContextEntry> {
    let root = heap.root(manager.clone())?;
    let class = heap.type_of(&manager)?;
    let _class = heap.root(Value::Object(class))?;
    let exit = bind_special(heap, &manager, class, "__exit__")?;
    let enter = bind_special(heap, &manager, class, "__enter__")?;
    let entered = call_bound(heap, &enter, vec![])?;
    Ok(ContextEntry {
        _manager: root,
        exit,
        entered,
    })
}

/// Run the saved exit callable exactly once for this generated with operation.
/// Only a Python exception outcome tests its result for suppression. Internal
/// capability failures run cleanup with None arguments and remain unswallowable.
pub fn complete_context(
    heap: &Heap,
    entry: &ContextEntry,
    flow: CapturedFlow,
) -> RuntimeResult<CapturedFlow> {
    complete_context_impl(heap, entry, flow, false)
}
fn complete_context_impl(
    heap: &Heap,
    entry: &ContextEntry,
    flow: CapturedFlow,
    asynchronous: bool,
) -> RuntimeResult<CapturedFlow> {
    // Native callers may supply raw language errors; normalize those while
    // retaining distinct capability/heap failures, as generated Python does.
    let flow = match flow.error() {
        Some(error) if !matches!(error, RuntimeError::Raised(_)) => {
            let error = heap.contextual_error(error);
            if matches!(error, RuntimeError::Raised(_)) {
                CapturedFlow::new(heap, Err(error))?
            } else {
                flow
            }
        }
        _ => flow,
    };
    let internal = flow.is_internal_failure();
    let exception = match &flow.outcome {
        Err(RuntimeError::Raised(exception)) => Some(*exception),
        _ => None,
    };
    let _active = exception
        .map(|exception| heap.enter_exception(exception))
        .transpose()?;
    let arguments = if let Some(exception) = exception {
        let info = heap.exception_info(exception)?;
        vec![
            Value::Object(heap.type_of(&Value::Object(exception))?),
            Value::Object(exception),
            info.traceback.map(Value::Object).unwrap_or(Value::None),
        ]
    } else {
        vec![Value::None, Value::None, Value::None]
    };
    let exit = call_bound(heap, &entry.exit, arguments).and_then(|value| {
        if asynchronous {
            let result = await_context_result(heap, value.get()?, "__aexit__")?;
            heap.root(result)
        } else {
            Ok(value)
        }
    });
    if internal {
        // Preserve an internal compiler/runtime boundary even when cleanup
        // raises a Python exception; acknowledge any discarded pending root.
        if let Err(RuntimeError::Raised(exception)) = exit {
            heap.clear_exception(exception)?;
        }
        return Ok(flow);
    }
    let exit = match exit {
        Ok(value) => value,
        Err(error) => return CapturedFlow::new(heap, Err(heap.contextual_error(error))),
    };
    if let Some(exception) = exception {
        match truthy(heap, &exit.get()?) {
            Ok(true) => {
                heap.clear_exception(exception)?;
                CapturedFlow::new(heap, Ok(Flow::Next))
            }
            Ok(false) => Ok(flow),
            Err(error) => CapturedFlow::new(heap, Err(heap.contextual_error(error))),
        }
    } else {
        Ok(flow)
    }
}

/// Uses the same rooted outcome/cleanup contract as ContextEntry while awaiting
/// enter and exit results through the immediate-completion protocol only.
pub struct AsyncContextEntry(ContextEntry);
impl AsyncContextEntry {
    pub fn entered_value(&self) -> RuntimeResult<Value> {
        self.0.entered_value()
    }
    pub fn suspension_values(&self) -> RuntimeResult<Vec<Value>> {
        self.0.suspension_values()
    }
    pub fn from_suspension_values(heap: &Heap, values: &[Value]) -> RuntimeResult<Self> {
        ContextEntry::from_suspension_values(heap, values).map(Self)
    }
}
fn missing_async_method(
    heap: &Heap,
    class: ObjectHandle,
    name: &str,
) -> RuntimeResult<RuntimeError> {
    let mut message = format!(
        "'{}' object does not support the asynchronous context manager protocol (missed {name} method)",
        class_name(heap, class)?
    );
    let mut suggest = true;
    for slot in ["__enter__", "__exit__"] {
        match heap.lookup_type_attr(class, slot)? {
            Some(value) if descriptor_has_get(heap, &value)? => {}
            _ => suggest = false,
        }
    }
    if suggest {
        message
            .push_str(" but it supports the context manager protocol. Did you mean to use 'with'?");
    }
    Ok(RuntimeError::TypeError(message))
}
fn bind_async_special(
    heap: &Heap,
    manager: &Value,
    class: ObjectHandle,
    name: &str,
) -> RuntimeResult<RootGuard> {
    let value = match heap.lookup_type_attr(class, name)? {
        Some(value) => value,
        None => return Err(missing_async_method(heap, class, name)?),
    };
    let _value = heap.root(value.clone())?;
    heap.clone()
        .descriptor_get(value, Some(manager.clone()), class)
}
fn await_context_result(heap: &Heap, value: Value, name: &str) -> RuntimeResult<Value> {
    let entering = match name {
        "__aenter__" => true,
        "__aexit__" => false,
        _ => {
            return Err(RuntimeError::Unsupported(
                "invalid async-context await phase",
            ));
        }
    };
    let iterator = get_async_context_await_iterator(heap, value, entering)?;
    crate::coroutines::drive_await_iterator_no_suspend(heap, &iterator.get()?)
}
pub fn enter_async_context(heap: &Heap, manager: Value) -> RuntimeResult<AsyncContextEntry> {
    let root = heap.root(manager.clone())?;
    let class = heap.type_of(&manager)?;
    let _class = heap.root(Value::Object(class))?;
    let exit = bind_async_special(heap, &manager, class, "__aexit__")?;
    let enter = bind_async_special(heap, &manager, class, "__aenter__")?;
    let awaitable = call_bound(heap, &enter, vec![])?;
    let entered = heap.root(await_context_result(heap, awaitable.get()?, "__aenter__")?)?;
    Ok(AsyncContextEntry(ContextEntry {
        _manager: root,
        exit,
        entered,
    }))
}
pub fn complete_async_context(
    heap: &Heap,
    entry: &AsyncContextEntry,
    flow: CapturedFlow,
) -> RuntimeResult<CapturedFlow> {
    complete_context_impl(heap, &entry.0, flow, true)
}
