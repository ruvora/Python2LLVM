//! Immediate async protocols. Real scheduling/CPS suspension is an explicit
//! boundary; no iterator is drained after its first yielded scheduling value.
use crate::{BuiltinType, Heap, ObjectKind, RootGuard, RuntimeError, RuntimeResult, Value};

pub(crate) fn type_name(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    let class = heap.type_of(value)?;
    let metadata = heap.type_metadata(class)?;
    Ok(
        if heap.cached_builtin_kind(class)?.is_some() && metadata.module != "builtins" {
            format!("{}.{}", metadata.module, metadata.name)
        } else {
            metadata.name
        },
    )
}
pub(crate) fn has_async_slot(heap: &Heap, value: &Value, name: &str) -> RuntimeResult<bool> {
    match heap.special_class(value)? {
        Some(class) => Ok(heap.lookup_type_attr(class, name)?.is_some()),
        None => Ok(false),
    }
}
pub(crate) fn is_async_iterator(heap: &Heap, value: &Value) -> RuntimeResult<bool> {
    if matches!(value.object(),Some(h)if heap.kind(h)==Ok(ObjectKind::AsyncGenerator)) {
        return Ok(true);
    }
    has_async_slot(heap, value, "__anext__")
}
/// Type-level lookup bypasses the instance dictionary and binds before calling.
/// A present None slot is a callable TypeError, not a missing protocol.
pub(crate) fn invoke_async_special(
    heap: &Heap,
    value: &Value,
    name: &str,
    args: &[Value],
) -> RuntimeResult<Option<RootGuard>> {
    let _receiver = heap.root(value.clone())?;
    let _arguments = args
        .iter()
        .map(|value| heap.root(value.clone()))
        .collect::<RuntimeResult<Vec<_>>>()?;
    let Some(class) = heap.special_class(value)? else {
        return Ok(None);
    };
    let _class = heap.root(Value::Object(class))?;
    let Some(method) = heap.lookup_type_attr(class, name)? else {
        return Ok(None);
    };
    let _method = heap.root(method.clone())?;
    let method = heap
        .clone()
        .descriptor_get(method, Some(value.clone()), class)?;
    crate::contexts::call_bound(heap, &method, args.to_vec()).map(Some)
}
pub(crate) fn next_await_iterator(heap: &Heap, iterator: &Value) -> RuntimeResult<RootGuard> {
    if let Some(handle) = iterator.object() {
        if matches!(
            heap.kind(handle)?,
            ObjectKind::Iterator
                | ObjectKind::Generator
                | ObjectKind::CoroutineWrapper
                | ObjectKind::AsyncGeneratorASend
                | ObjectKind::AsyncGeneratorAThrow
                | ObjectKind::AnextAwaitable
        ) {
            return crate::next_value(heap, iterator);
        }
    }
    match invoke_async_special(heap, iterator, "__next__", &[])? {
        Some(value) => Ok(value),
        None => Err(RuntimeError::TypeError(format!(
            "'{}' object is not an iterator",
            type_name(heap, iterator)?
        ))),
    }
}
fn acknowledge_stop_async(heap: &Heap, error: RuntimeError) -> RuntimeResult<Option<RootGuard>> {
    if let RuntimeError::Raised(exception) = error {
        heap.clear_exception(exception)?;
    }
    Ok(None)
}

pub fn get_async_iterator(heap: &Heap, value: Value) -> RuntimeResult<RootGuard> {
    let _value = heap.root(value.clone())?;
    if matches!(value.object(),Some(h)if heap.kind(h)==Ok(ObjectKind::AsyncGenerator)) {
        return heap.root(value);
    }
    let iterator = match invoke_async_special(heap, &value, "__aiter__", &[])? {
        Some(value) => value,
        None => {
            return Err(RuntimeError::TypeError(format!(
                "'async for' requires an object with __aiter__ method, got {}",
                type_name(heap, &value)?
            )));
        }
    };
    if !is_async_iterator(heap, &iterator.get()?)? {
        return Err(RuntimeError::TypeError(format!(
            "'async for' received an object from __aiter__ that does not implement __anext__: {}",
            type_name(heap, &iterator.get()?)?
        )));
    }
    Ok(iterator)
}
/// Both identities are retained: a native coroutine is driven through its
/// distinct await iterator, while cr_await must still expose the coroutine.
pub struct AsyncNext {
    pub awaitable: RootGuard,
    pub iterator: RootGuard,
}
pub fn acquire_async_next(heap: &Heap, iterator: &Value) -> RuntimeResult<AsyncNext> {
    let _iterator = heap.root(iterator.clone())?;
    let acquired = if let Some(h) = iterator
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::AsyncGenerator))
    {
        heap.async_generator_anext(h).map(Some)
    } else {
        invoke_async_special(heap, iterator, "__anext__", &[])
    };
    let awaitable = match acquired {
        Ok(Some(value)) => value,
        Ok(None) => {
            return Err(RuntimeError::TypeError(format!(
                "'async for' requires an iterator with __anext__ method, got {}",
                type_name(heap, iterator)?
            )));
        }
        Err(error) => return Err(error),
    };
    let value = awaitable.get()?;
    let await_iterator = match crate::coroutines::get_await_iterator(heap, value.clone()) {
        Ok(iterator) => iterator,
        Err(error) => {
            let error = heap.prepare_error(error)?;
            let RuntimeError::Raised(original) = error else {
                return Err(error);
            };
            let _original = heap.root(Value::Object(original))?;
            let error = heap.builtin_exception(
                BuiltinType::TypeError,
                vec![Value::from(format!(
                    "'async for' received an invalid object from __anext__: {}",
                    type_name(heap, &value)?
                ))],
                None,
            )?;
            heap.set_exception_links(error, Some(original), Some(original), true)?;
            heap.clear_exception(original)?;
            return Err(heap.raise_prepared(error)?);
        }
    };
    Ok(AsyncNext {
        awaitable,
        iterator: await_iterator,
    })
}
pub fn async_iterator_next_no_suspend(
    heap: &Heap,
    iterator: &Value,
) -> RuntimeResult<Option<RootGuard>> {
    let acquired = match acquire_async_next(heap, iterator) {
        Ok(value) => value,
        Err(error) if heap.error_matches(&error, BuiltinType::StopAsyncIteration)? => {
            return acknowledge_stop_async(heap, error);
        }
        Err(error) => return Err(error),
    };
    match crate::coroutines::drive_await_iterator_no_suspend(heap, &acquired.iterator.get()?) {
        Ok(value) => heap.root(value).map(Some),
        Err(error) if heap.error_matches(&error, BuiltinType::StopAsyncIteration)? => {
            acknowledge_stop_async(heap, error)
        }
        Err(error) => Err(error),
    }
}
