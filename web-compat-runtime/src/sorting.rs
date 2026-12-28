//! Native sorted and list.sort over a proven, callback-free comparison domain.
//!
//! Iteration, reverse conversion and key functions retain Python protocols.
//! Exact tuples are admitted only when every shared field has one proven
//! comparison family. A bounded heterogeneous source-object fallback is enabled
//! only for sorted(); list.sort retains its existing supported domains.
use crate::*;
mod bounded;

#[derive(PartialEq, Eq)]
enum Domain {
    Numeric,
    Text,
    Bytes,
    Tuple(Vec<Domain>),
}

fn domain(heap: &Heap, value: &Value, depth: usize) -> RuntimeResult<Domain> {
    match value {
        Value::Bool(_) | Value::Int(_) => Ok(Domain::Numeric),
        Value::Float(number) if !number.is_nan() => Ok(Domain::Numeric),
        Value::Unicode(_) => Ok(Domain::Text),
        Value::Bytes(_) => Ok(Domain::Bytes),
        Value::Object(handle) if heap.kind(*handle)? == ObjectKind::Tuple => {
            let class = heap.tuple_native_class(*handle)?;
            if class.is_some() && class != Some(heap.builtin_type(BuiltinType::Tuple)?) {
                return Err(RuntimeError::Unsupported(
                    "sorted custom or boxed comparison keys require the CPython sorting schedule",
                ));
            }
            // Native resource boundary, not a claim about Python recursion limits.
            // Validation, domain merging and existing tuple comparison stay bounded.
            if depth >= 32 {
                return Err(RuntimeError::Unsupported(
                    "sorted exact tuple key nesting exceeds the native comparison depth",
                ));
            }
            heap.tuple_items(*handle)?
                .iter()
                .map(|item| domain(heap, item, depth + 1))
                .collect::<RuntimeResult<Vec<_>>>()
                .map(Domain::Tuple)
        }
        Value::Float(_) => Err(RuntimeError::Unsupported(
            "sorted with NaN keys requires the CPython sorting schedule",
        )),
        _ => Err(RuntimeError::Unsupported(
            "sorted custom or boxed comparison keys require the CPython sorting schedule",
        )),
    }
}

/// Unify the domain of every position that can be compared. A shorter tuple
/// contributes only its shared prefix: length is the final lexicographic key.
/// Numeric aliases may mix, but primitive families and tuple/primitive shapes
/// never mix at a shared position. Thus comparisons cannot invoke Python or
/// raise an incompatible-type error at a schedule-dependent comparison point.
fn merge_domain(family: &mut Domain, candidate: Domain) -> RuntimeResult<()> {
    match (family, candidate) {
        (Domain::Tuple(fields), Domain::Tuple(other)) => {
            for (index, field) in other.into_iter().enumerate() {
                if let Some(existing) = fields.get_mut(index) {
                    merge_domain(existing, field)?;
                } else {
                    fields.push(field);
                }
            }
            Ok(())
        }
        (left, right) if *left == right => Ok(()),
        _ => Err(RuntimeError::Unsupported(
            "sorted mixed primitive comparison families are not implemented",
        )),
    }
}

/// The bottom-up merge is stable in both directions. Comparison callbacks
/// cannot run: primitive leaves and exact tuple fields have a total order.
fn ordered_indices(heap: &Heap, keys: &[RootGuard], reverse: bool, bounded_objects: bool) -> RuntimeResult<Vec<usize>> {
    let count = keys.len();
    let mut indices: Vec<_> = (0..count).collect();
    if count < 2 {
        return Ok(indices);
    }
    let validation = (|| {
        let mut family = domain(heap, &keys[0].get()?, 0)?;
        for key in &keys[1..] {
            merge_domain(&mut family, domain(heap, &key.get()?, 0)?)?;
        }
        Ok(())
    })();
    if let Err(error) = validation {
        if bounded_objects && matches!(error, RuntimeError::Unsupported(_)) {
            if let Some(indices) = bounded::ordered_indices(heap, keys, reverse)? {
                return Ok(indices);
            }
        }
        return Err(error);
    }
    let mut scratch = vec![0; count];
    let mut width = 1;
    while width < count {
        let mut start = 0;
        while start < count {
            let middle = start.saturating_add(width).min(count);
            let end = middle.saturating_add(width).min(count);
            let (mut left, mut right, mut output) = (start, middle, start);
            while left < middle && right < end {
                let (a, b) = if reverse {
                    (indices[left], indices[right])
                } else {
                    (indices[right], indices[left])
                };
                let before =
                    compare_values(heap, keys[a].get()?, keys[b].get()?, Comparison::Less)?;
                // Take the left run on equality, preserving the original
                // identity and order of equal keys even for reverse=True.
                if truthy(heap, &before)? {
                    scratch[output] = indices[right];
                    right += 1;
                } else {
                    scratch[output] = indices[left];
                    left += 1;
                }
                output += 1;
            }
            for position in left..middle {
                scratch[output] = indices[position];
                output += 1;
            }
            for position in right..end {
                scratch[output] = indices[position];
                output += 1;
            }
            start = end;
        }
        std::mem::swap(&mut indices, &mut scratch);
        width = width.saturating_mul(2);
    }
    Ok(indices)
}

pub(crate) fn builtin_sorted(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "sorted expected 1 argument, got {}",
            call.varargs.len()
        )));
    }
    let source = call.varargs[0].clone();
    let _source = heap.root(source.clone())?;
    let iterator = get_iterator(heap, source.clone())?;
    // sorted uses list(iterable): its length hint belongs to the original
    // iterable, after iterator acquisition, before the first next operation.
    iterable_length_hint(heap, &source)?;
    let mut values = Vec::new();
    while let Some(value) = iterator_next(heap, &iterator.get()?)? {
        values.push(value);
    }
    let result = heap.list(
        values
            .iter()
            .map(RootGuard::get)
            .collect::<RuntimeResult<_>>()?,
    )?;
    let _result = heap.root(Value::Object(result))?;
    let (key, reverse) = sort_options(heap, call.varkw)?;
    let output = ordered_values(heap, &values, key.get()?, reverse, true)?;
    heap.list_replace(result, output)?;
    Ok(Value::Object(result))
}

pub(crate) fn list_sort(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(
            "sort() takes no positional arguments".into(),
        ));
    }
    let receiver = heap.native_method_receiver(environment)?;
    let _receiver = heap.root(receiver.clone())?;
    let receiver = receiver.object().expect("validated list.sort receiver");
    // Argument conversion can execute Python and must see the original list.
    let (key, reverse) = sort_options(heap, call.varkw)?;
    let key = key.get()?;
    let (original, previous) = heap.begin_list_sort(receiver)?;

    // The detached values are roots throughout every call to the key. Do not
    // hold a heap borrow while callbacks observe or mutate the empty receiver.
    let values = original
        .iter()
        .cloned()
        .map(|value| heap.root(value))
        .collect::<RuntimeResult<Vec<_>>>();
    let outcome = match &values {
        Ok(values) => ordered_values(heap, values, key, reverse, false),
        Err(error) => Err(error.clone()),
    };
    let (replacement, error) = match outcome {
        Ok(sorted) => (sorted, None),
        Err(error) => (original, Some(error)),
    };
    let mutated = heap.finish_list_sort(receiver, previous, replacement)?;
    if let Some(error) = error {
        return Err(error);
    }
    if mutated {
        return Err(RuntimeError::ValueError("list modified during sort".into()));
    }
    Ok(Value::None)
}

fn sort_options(
    heap: &Heap,
    keywords: Vec<(String, Value)>,
) -> RuntimeResult<(RootGuard, bool)> {
    let (mut key, mut reverse) = (Value::None, Value::Bool(false));
    for (name, value) in keywords {
        match name.as_str() {
            "key" => key = value,
            "reverse" => reverse = value,
            _ => {
                return Err(RuntimeError::TypeError(format!(
                    "sort() got an unexpected keyword argument '{name}'"
                )));
            }
        }
    }
    let key = heap.root(key)?;
    let _reverse = heap.root(reverse.clone())?;
    Ok((key, truthy(heap, &reverse)?))
}

fn ordered_values(
    heap: &mut Heap,
    values: &[RootGuard],
    key: Value,
    reverse: bool,
    bounded_objects: bool,
) -> RuntimeResult<Vec<Value>> {
    let order = if key == Value::None {
        ordered_indices(heap, values, reverse, bounded_objects)?
    } else {
        let _key = heap.root(key.clone())?;
        let mut keys = Vec::with_capacity(values.len());
        for value in values {
            keys.push(heap.call_value(
                key.clone(),
                CallArgs {
                    arguments: vec![Argument::Positional(value.get()?)],
                },
            )?);
        }
        ordered_indices(heap, &keys, reverse, bounded_objects)?
    };
    order
        .into_iter()
        .map(|index| values[index].get())
        .collect()
}
