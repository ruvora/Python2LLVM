//! PEP 584 dictionary slots over the actual ordered dictionary table.
use crate::*;

pub(super) fn initialize(heap: &Heap, class: ObjectHandle) -> RuntimeResult<()> {
    for (name, doc, code) in [
        ("__or__", "Return self|value.", union as NativeCode),
        ("__ror__", "Return value|self.", reverse_union),
        ("__ior__", "Return self|=value.", inplace_union),
    ] {
        let descriptor = heap.slot_wrapper_descriptor(class, name, Some(doc), code)?;
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    Ok(())
}

fn argument(call: &BoundCall, name: &str) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "wrapper {name}() takes no keyword arguments"
        )));
    }
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "expected 1 argument, got {}",
            call.varargs.len()
        )));
    }
    Ok(call.varargs[0].clone())
}

fn combine(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
    reverse: bool,
) -> RuntimeResult<Value> {
    let receiver = heap.native_method_receiver(environment)?;
    let other = argument(&call, if reverse { "__ror__" } else { "__or__" })?;
    let Some(other_dictionary) = other
        .object()
        .filter(|object| heap.kind(*object) == Ok(ObjectKind::Dict))
    else {
        return Ok(Value::NotImplemented);
    };
    let receiver_dictionary = receiver.object().expect("checked dictionary slot receiver");
    let _roots = [heap.root(receiver)?, heap.root(other)?];
    let (first, last) = if reverse {
        (other_dictionary, receiver_dictionary)
    } else {
        (receiver_dictionary, other_dictionary)
    };
    // dict's own slots always construct an exact dict. Native defaultdict or
    // user-defined reflected slots retain their independent subtype behavior.
    let dictionary = heap.dict()?;
    let result = heap.root(Value::Object(dictionary))?;
    heap.dictionary_update_into(dictionary, Value::Object(first))?;
    heap.dictionary_update_into(dictionary, Value::Object(last))?;
    result.get()
}

fn union(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    combine(heap, env, call, false)
}

fn reverse_union(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    combine(heap, env, call, true)
}

fn inplace_union(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let receiver = heap.native_method_receiver(env)?;
    let other = argument(&call, "__ior__")?;
    let _receiver = heap.root(receiver.clone())?;
    heap.dictionary_update_into(
        receiver.object().expect("checked dictionary slot receiver"),
        other,
    )?;
    Ok(receiver)
}
