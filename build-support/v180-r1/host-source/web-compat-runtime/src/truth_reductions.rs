//! Lazy truth reductions. User iterator and truth callbacks retain their order.
use crate::*;

fn reduce(heap: &Heap, args: BoundCall, all: bool) -> RuntimeResult<Value> {
    let name = if all { "all" } else { "any" };
    if !args.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes no keyword arguments"
        )));
    }
    if args.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes exactly one argument ({} given)",
            args.varargs.len()
        )));
    }
    let iterator = get_iterator(heap, args.varargs[0].clone())?;
    while let Some(value) = iterator_next(heap, &iterator.get()?)? {
        let truth = truthy(heap, &value.get()?)?;
        if truth != all {
            return Ok(Value::Bool(truth));
        }
    }
    Ok(Value::Bool(all))
}

pub(crate) fn builtin_all(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    reduce(heap, args, true)
}
pub(crate) fn builtin_any(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    reduce(heap, args, false)
}
