//! Lazy class-info traversal for the native issubclass builtin.
use crate::*;
use std::collections::HashMap;

fn is_tuple_kind(kind: ObjectKind) -> bool {
    matches!(
        kind,
        ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct
    )
}

pub(crate) fn builtin_issubclass(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "issubclass() takes no keyword arguments".into(),
        ));
    }
    if call.varargs.len() != 2 {
        return Err(RuntimeError::TypeError(format!(
            "issubclass expected 2 arguments, got {}",
            call.varargs.len()
        )));
    }
    let subject = call.varargs[0].clone();
    let mut pending = vec![call.varargs[1].clone()];
    let mut roots = vec![
        heap.root(subject.clone())?,
        heap.root(call.varargs[1].clone())?,
    ];
    while let Some(target) = pending.pop() {
        if let Some(handle) = target.object() {
            match heap.kind(handle)? {
                kind if is_tuple_kind(kind) => {
                    pending.extend(heap.tuple_items(handle)?.into_iter().rev());
                    continue;
                }
                ObjectKind::Union => {
                    pending.extend(
                        heap.tuple_items(heap.union_info(handle)?.arguments)?
                            .into_iter()
                            .rev(),
                    );
                    continue;
                }
                ObjectKind::Type if heap.uses_default_type_check(handle, "__subclasscheck__")? => {
                    if heap.type_subclass_matches(handle, &subject)? {
                        return Ok(Value::Bool(true));
                    }
                    continue;
                }
                _ => {}
            }
        }
        roots.push(heap.root(target.clone())?);
        if let Some(result) = invoke_special(
            heap,
            &target,
            "__subclasscheck__",
            std::slice::from_ref(&subject),
        )? {
            if truthy(heap, &result.get()?)? {
                return Ok(Value::Bool(true));
            }
            continue;
        }
        if subclass_matches(heap, &subject, &target)? {
            return Ok(Value::Bool(true));
        }
    }
    Ok(Value::Bool(false))
}

fn class_bases(heap: &Heap, value: &Value) -> RuntimeResult<Option<(ObjectHandle, RootGuard)>> {
    if value.object().is_none() {
        return Ok(None);
    }
    let Some(bases) = heap
        .optional_type_attribute(value.clone(), "__bases__")?
        .and_then(|bases| bases.object())
    else {
        return Ok(None);
    };
    if !is_tuple_kind(heap.kind(bases)?) {
        return Ok(None);
    }
    Ok(Some((bases, heap.root(Value::Object(bases))?)))
}

pub(crate) fn subclass_matches(heap: &Heap, subject: &Value, target: &Value) -> RuntimeResult<bool> {
    if let (Some(subject), Some(target)) = (subject.object(), target.object())
        && heap.kind(subject)? == ObjectKind::Type
        && heap.kind(target)? == ObjectKind::Type
    {
        return heap.is_subclass(subject, target);
    }

    let _roots = [heap.root(subject.clone())?, heap.root(target.clone())?];
    if class_bases(heap, subject)?.is_none() {
        return Err(RuntimeError::TypeError(
            "issubclass() arg 1 must be a class".into(),
        ));
    }
    if class_bases(heap, target)?.is_none() {
        return Err(RuntimeError::TypeError(
            "issubclass() arg 2 must be a class, a tuple of classes, or a union".into(),
        ));
    }

    // Walk the physical tuples depth first, retaining them across callbacks.
    // Check each path separately so a shared base can be looked up again.
    let mut active = HashMap::new();
    let mut branching_depth = 0;
    let mut pending = vec![BaseStep::Visit(subject.clone())];
    while let Some(step) = pending.pop() {
        match step {
            BaseStep::Visit(value) => {
                let Some(derived) = value.object() else {
                    continue;
                };
                if Some(derived) == target.object() {
                    return Ok(true);
                }
                let visits = active.entry(derived).or_insert(0);
                // A repeated getter can return different bases. Permit finite
                // revisits while bounding a cycle in a single-base chain.
                if *visits != 0 && *visits >= heap.recursion_limit()? {
                    return Err(subclass_recursion_error(heap)?);
                }
                *visits += 1;
                let Some((bases, root)) = class_bases(heap, &value)? else {
                    leave_base(&mut active, derived);
                    continue;
                };
                let items = heap.tuple_items(bases)?;
                let branched = items.len() > 1;
                if branched {
                    if branching_depth >= heap.recursion_limit()? {
                        return Err(subclass_recursion_error(heap)?);
                    }
                    branching_depth += 1;
                }
                pending.push(BaseStep::Leave {
                    derived,
                    branched,
                    _bases: root,
                });
                pending.extend(items.into_iter().rev().map(BaseStep::Visit));
            }
            BaseStep::Leave {
                derived, branched, ..
            } => {
                leave_base(&mut active, derived);
                branching_depth -= i32::from(branched);
            }
        }
    }
    Ok(false)
}

fn leave_base(active: &mut HashMap<ObjectHandle, i32>, derived: ObjectHandle) {
    let visits = active.get_mut(&derived).expect("base path entry");
    *visits -= 1;
    if *visits == 0 {
        active.remove(&derived);
    }
}

enum BaseStep {
    Visit(Value),
    Leave {
        derived: ObjectHandle,
        branched: bool,
        _bases: RootGuard,
    },
}

fn subclass_recursion_error(heap: &Heap) -> RuntimeResult<RuntimeError> {
    let exception = heap.builtin_exception(
        BuiltinType::RecursionError,
        vec![Value::from("maximum recursion depth exceeded in __issubclass__")],
        None,
    )?;
    heap.raise(exception)
}
