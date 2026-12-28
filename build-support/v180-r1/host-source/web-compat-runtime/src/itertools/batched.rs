use super::*;

pub(super) fn construct(heap: &Heap, call: &CallArgs) -> RuntimeResult<ObjectHandle> {
    let count = call.arguments.len();
    if count > 3 {
        return Err(RuntimeError::TypeError(format!(
            "batched() takes at most 3 arguments ({count} given)"
        )));
    }
    let positional = call
        .arguments
        .iter()
        .filter(|arg| matches!(arg, Argument::Positional(_)))
        .count();
    if positional > 2 {
        return Err(RuntimeError::TypeError(format!(
            "batched() takes exactly 2 positional arguments ({positional} given)"
        )));
    }
    let [iterable, size, strict]: [Option<Value>; 3] = super::protocol::named(
        call,
        "batched",
        &["iterable", "n", "strict"],
    )?
    .try_into()
    .expect("three bound batched arguments");
    let iterable = iterable.ok_or_else(|| {
        RuntimeError::TypeError("batched() missing required argument 'iterable' (pos 1)".into())
    })?;
    let size = size.ok_or_else(|| {
        RuntimeError::TypeError("batched() missing required argument 'n' (pos 2)".into())
    })?;
    let size = index(heap, &size)?.to_isize().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into())
    })?;
    let strict = strict
        .as_ref()
        .map(|value| heap.native_host_scope(|heap| truthy(heap, value)))
        .transpose()?
        .unwrap_or(false);
    if size < 1 {
        return Err(RuntimeError::ValueError("n must be at least one".into()));
    }
    let source = heap.native_host_scope(|heap| get_iterator(heap, iterable))?;
    heap.allocate_itertools(NativeItertoolsInfo {
        kind: ItertoolsKind::Batched,
        state: ItertoolsState::Batched {
            source: Some(snapshot(heap, &source)?),
            size: size as usize,
            strict,
        },
        running: false,
        repr_running: false,
    })
}

pub(super) fn next_batch(
    heap: &Heap,
    handle: ObjectHandle,
    source: Option<Value>,
    size: usize,
    strict: bool,
) -> RuntimeResult<RootGuard> {
    let Some(source) = source else {
        return stop(heap);
    };
    // A source callback can advance the same batch iterator and release its source.
    let _source = heap.root(source.clone())?;
    let mut items = Vec::new();
    if items.try_reserve_exact(size).is_err() {
        return Err(memory_error(heap)?);
    }
    for _ in 0..size {
        match advance(heap, &source) {
            Ok(Some(item)) => items.push(item),
            // A partial non-strict batch can be followed by items from a source
            // that resumes after StopIteration. An empty batch ends it for good.
            Ok(None) if !strict && !items.is_empty() => break,
            result => {
                heap.store_itertools_state(
                    handle,
                    ItertoolsState::Batched {
                        source: None,
                        size,
                        strict,
                    },
                )?;
                result?;
                if items.is_empty() {
                    return stop(heap);
                }
                return Err(RuntimeError::ValueError("batched(): incomplete batch".into()));
            }
        }
    }
    let mut values = Vec::new();
    if values.try_reserve_exact(items.len()).is_err() {
        return Err(memory_error(heap)?);
    }
    for item in &items {
        values.push(snapshot(heap, item)?);
    }
    heap.root(Value::Object(heap.tuple(values)?))
}
