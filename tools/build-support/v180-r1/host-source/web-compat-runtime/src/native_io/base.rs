//! IOBase's lifecycle is independent of a concrete byte/text buffer payload.
use super::*;

const CLOSED_MARKER: &str = "__IOBase_closed";

fn internal_closed(heap: &mut Heap, receiver: Value) -> RuntimeResult<bool> {
    match heap.get_attribute(receiver, CLOSED_MARKER) {
        Ok(_) => Ok(true),
        Err(error) if heap.import_attribute_missing(&error)? => Ok(false),
        Err(error) => Err(error),
    }
}

pub(super) fn is_closed(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let receiver = heap.native_method_receiver(env)?;
    Ok(Value::Bool(internal_closed(heap, receiver)?))
}

pub(super) fn flush(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let receiver = heap.native_method_receiver(env)?;
    if internal_closed(heap, receiver)? {
        return Err(closed());
    }
    Ok(Value::None)
}

pub(super) fn capability(
    _: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    Ok(Value::Bool(false))
}

pub(super) fn close(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let receiver = heap.native_method_receiver(env)?;
    let _receiver = heap.root(receiver.clone())?;
    if internal_closed(heap, receiver.clone())? {
        return Ok(Value::None);
    }
    let flushed = (|| -> RuntimeResult<()> {
        let flush = heap.get_attribute(receiver.clone(), "flush")?;
        heap.call_value(flush.get()?, CallArgs::default())?;
        Ok(())
    })();
    let flushed = flushed.map_err(|error| match heap.prepare_error(error) {
        Ok(error) | Err(error) => error,
    });
    let _flush_error = match &flushed {
        Err(RuntimeError::Raised(error)) => Some(heap.root(Value::Object(*error))?),
        _ => None,
    };
    // A failed flush still closes the base stream, and a failed marker write
    // takes precedence while retaining the flush exception as its context.
    if let Err(error) = heap.set_attribute(receiver, CLOSED_MARKER, Value::Bool(true)) {
        let error = heap.prepare_error(error)?;
        if let (RuntimeError::Raised(later), Err(RuntimeError::Raised(earlier))) =
            (&error, &flushed)
            && later != earlier
        {
            let info = heap.exception_info(*later)?;
            heap.set_exception_links(*later, info.cause, Some(*earlier), info.suppress_context)?;
        }
        return Err(error);
    }
    flushed?;
    Ok(Value::None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invoke(heap: &mut Heap, receiver: Value, name: &str) -> RuntimeResult<Value> {
        let method = heap.get_attribute(receiver, name)?;
        heap.call_value(method.get()?, CallArgs::default())?.get()
    }

    #[test]
    fn raw_subclass_without_base_init_has_real_marker_lifecycle() -> RuntimeResult<()> {
        let mut heap = Heap::new();
        let module = heap.module("_io")?;
        let _module = heap.root(Value::Object(module))?;
        initialize_io(&mut heap, Some(module), BoundCall::default())?;
        let raw = heap.cached_native_class("_io._RawIOBase")?.unwrap();
        let class = heap.type_object(TypeMetadata {
            name: "SourceRaw".into(),
            module: "test".into(),
            bases: vec![raw],
        })?;
        let _class = heap.root(Value::Object(class))?;
        // This is the allocation state of a Python subclass whose __init__
        // does not invoke the native base initializer.
        let receiver = Value::Object(heap.allocate_instance_payload(class, None)?);
        let _receiver = heap.root(receiver.clone())?;
        assert_eq!(invoke(&mut heap, receiver.clone(), "flush")?, Value::None);
        assert_eq!(
            heap.get_attribute(receiver.clone(), "closed")?.get()?,
            Value::Bool(false)
        );
        invoke(&mut heap, receiver.clone(), "close")?;
        invoke(&mut heap, receiver.clone(), "close")?;
        invoke(&mut heap, receiver.clone(), "__init__")?;
        assert_eq!(
            heap.get_attribute(receiver.clone(), "closed")?.get()?,
            Value::Bool(true)
        );
        heap.set_attribute(receiver.clone(), CLOSED_MARKER, Value::Bool(false))?;
        assert_eq!(
            heap.get_attribute(receiver.clone(), "closed")?.get()?,
            Value::Bool(true)
        );
        heap.delete_attribute(receiver.clone(), CLOSED_MARKER)?;
        assert_eq!(
            heap.get_attribute(receiver, "closed")?.get()?,
            Value::Bool(false)
        );
        Ok(())
    }
}
