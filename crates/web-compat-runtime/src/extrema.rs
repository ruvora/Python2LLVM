//! Native min/max with lazy iterator and key callback semantics.
use crate::*;

pub(crate) fn builtin_min(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    extremum(heap, call, "min", Comparison::Less)
}

pub(crate) fn builtin_max(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    extremum(heap, call, "max", Comparison::Greater)
}

fn extremum(
    heap: &mut Heap,
    call: BoundCall,
    name: &str,
    order: Comparison,
) -> RuntimeResult<Value> {
    if call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{name} expected at least 1 argument, got 0"
        )));
    }
    let mut key = None;
    let mut default = None;
    for (keyword, value) in &call.varkw {
        match keyword.as_str() {
            "key" => key = (*value != Value::None).then_some(value),
            "default" => default = Some(value),
            other => {
                return Err(RuntimeError::TypeError(format!(
                    "{name}() got an unexpected keyword argument '{other}'"
                )));
            }
        }
    }
    if call.varargs.len() > 1 && default.is_some() {
        return Err(RuntimeError::TypeError(format!(
            "Cannot specify a default for {name}() with multiple positional arguments"
        )));
    }
    let iterator = if call.varargs.len() == 1 {
        Some(get_iterator(heap, call.varargs[0].clone())?)
    } else {
        None
    };
    let mut arguments = call.varargs.iter();
    let mut best: Option<(RootGuard, RootGuard)> = None;
    loop {
        let item = match &iterator {
            Some(iterator) => iterator_next(heap, &iterator.get()?)?,
            None => arguments
                .next()
                .map(|value| heap.root(value.clone()))
                .transpose()?,
        };
        let Some(item) = item else { break };
        let score = match key {
            Some(key) => heap.call_value(
                key.clone(),
                CallArgs {
                    arguments: vec![Argument::Positional(item.get()?)],
                },
            )?,
            None => heap.root(item.get()?)?,
        };
        let replace = match &best {
            Some((_, old)) => {
                let comparison = compare_values(heap, score.get()?, old.get()?, order)?;
                truthy(heap, &comparison)?
            }
            None => true,
        };
        if replace {
            best = Some((item, score));
        }
    }
    match best {
        Some((item, _)) => item.get(),
        None => default.cloned().ok_or_else(|| {
            RuntimeError::ValueError(format!("{name}() iterable argument is empty"))
        }),
    }
}
