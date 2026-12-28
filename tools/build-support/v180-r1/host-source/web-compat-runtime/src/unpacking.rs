use crate::{Heap, RootGuard, RuntimeError, RuntimeResult, Value, get_iterator, iterator_next};

/// Unpacked values stay alive through all target stores, including nested
/// unpacking and descriptors that collect or mutate the original iterable.
pub struct UnpackedValues {
    values: Vec<RootGuard>,
}
/// Extended unpacking consumes the entire RHS before target stores. The head
/// is read first; the remaining iterator is iterated again and its own length
/// hint is observed, as in CPython's UNPACK_EX/PySequence_List path.
pub fn unpack_extended(
    heap: &Heap,
    source: Value,
    before: i64,
    after: i64,
) -> RuntimeResult<UnpackedValues> {
    let before = usize::try_from(before)
        .map_err(|_| RuntimeError::ValueError("invalid native unpack count".into()))?;
    let after = usize::try_from(after)
        .map_err(|_| RuntimeError::ValueError("invalid native unpack count".into()))?;
    let required = before
        .checked_add(after)
        .ok_or(RuntimeError::Unsupported("native unpack width overflow"))?;
    let _source = heap.root(source.clone())?;
    let iterator = match get_iterator(heap, source.clone()) {
        Err(error) if heap.error_matches(&error, crate::BuiltinType::TypeError)? => {
            let protocol = match heap.special_class(&source)? {
                Some(class) => {
                    heap.lookup_type_attr(class, "__iter__")?.is_some()
                        || heap.lookup_type_attr(class, "__getitem__")?.is_some()
                }
                None => false,
            };
            if protocol {
                return Err(error);
            }
            if let RuntimeError::Raised(exception) = error {
                heap.clear_exception(exception)?;
            }
            return Err(RuntimeError::TypeError(format!(
                "cannot unpack non-iterable {} object",
                heap.type_metadata(heap.type_of(&source)?)?.name
            )));
        }
        result => result?,
    };
    let short = |got| {
        RuntimeError::ValueError(format!(
            "not enough values to unpack (expected at least {required}, got {got})"
        ))
    };
    let mut values = Vec::new();
    for _ in 0..before {
        let Some(value) = iterator_next(heap, &iterator.get()?)? else {
            return Err(short(values.len()));
        };
        values.push(value);
    }
    let remainder = get_iterator(heap, iterator.get()?)?;
    crate::iterable_length_hint(heap, &iterator.get()?)?;
    let mut rest = Vec::new();
    while let Some(value) = iterator_next(heap, &remainder.get()?)? {
        rest.push(value);
    }
    if rest.len() < after {
        return Err(short(before + rest.len()));
    }
    let middle = rest.len() - after;
    let starred = heap.list(
        rest[..middle]
            .iter()
            .map(RootGuard::get)
            .collect::<RuntimeResult<Vec<_>>>()?,
    )?;
    values.push(heap.root(Value::Object(starred))?);
    values.extend(rest.into_iter().skip(middle));
    Ok(UnpackedValues { values })
}
impl UnpackedValues {
    pub fn get(&self, index: i64) -> RuntimeResult<Value> {
        self.values
            .get(
                usize::try_from(index)
                    .map_err(|_| RuntimeError::IndexError("invalid native unpack index".into()))?,
            )
            .ok_or_else(|| RuntimeError::IndexError("invalid native unpack index".into()))?
            .get()
    }
}
pub fn unpack_sequence(heap: &Heap, source: Value, count: i64) -> RuntimeResult<UnpackedValues> {
    let count = usize::try_from(count)
        .map_err(|_| RuntimeError::ValueError("invalid native unpack count".into()))?;
    let _source = heap.root(source.clone())?;
    if let Some(handle) = source.object() {
        let values = match heap.kind(handle)? {
            crate::ObjectKind::List => Some(heap.list_items(handle)?),
            crate::ObjectKind::Tuple => Some(heap.tuple_items(handle)?),
            _ => None,
        };
        if let Some(values) = values {
            if values.len() < count {
                return Err(RuntimeError::ValueError(format!(
                    "not enough values to unpack (expected {count}, got {})",
                    values.len()
                )));
            }
            if values.len() > count {
                return Err(RuntimeError::ValueError(format!(
                    "too many values to unpack (expected {count}, got {})",
                    values.len()
                )));
            }
            return Ok(UnpackedValues {
                values: values
                    .into_iter()
                    .map(|value| heap.root(value))
                    .collect::<RuntimeResult<_>>()?,
            });
        }
    }
    let iterator = get_iterator(heap, source)?;
    let mut values = Vec::with_capacity(count);
    for _ in 0..count {
        let Some(value) = iterator_next(heap, &iterator.get()?)? else {
            return Err(RuntimeError::ValueError(format!(
                "not enough values to unpack (expected {count}, got {})",
                values.len()
            )));
        };
        values.push(value);
    }
    if iterator_next(heap, &iterator.get()?)?.is_some() {
        return Err(RuntimeError::ValueError(format!(
            "too many values to unpack (expected {count})"
        )));
    }
    Ok(UnpackedValues { values })
}
