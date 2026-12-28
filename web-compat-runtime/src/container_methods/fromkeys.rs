use crate::*;

pub(super) fn fromkeys(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "dict.fromkeys() takes no keyword arguments".into(),
        ));
    }
    let count = call.varargs.len();
    if count == 0 || count > 2 {
        let bound = if count == 0 {
            "at least 1 argument"
        } else {
            "at most 2 arguments"
        };
        return Err(RuntimeError::TypeError(format!(
            "fromkeys expected {bound}, got {count}"
        )));
    }
    let class = heap
        .native_method_receiver(environment)?
        .object()
        .ok_or_else(|| {
            RuntimeError::TypeError("dict.fromkeys requires a dictionary class".into())
        })?;
    let result = heap.call(class, CallArgs::default())?;
    let value = call.varargs.get(1).cloned().unwrap_or(Value::None);
    let iterator = get_iterator(heap, call.varargs[0].clone())?;
    while let Some(key) = iterator_next(heap, &iterator.get()?)? {
        set_item(heap, result.get()?, key.get()?, value.clone())?;
    }
    result.get()
}
