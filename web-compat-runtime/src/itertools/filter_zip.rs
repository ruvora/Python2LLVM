use super::*;

#[derive(Debug)]
struct ZipCursor {
    sources: Vec<Option<Value>>,
    active: usize,
}

#[derive(Debug)]
pub(crate) struct ZipLongest {
    fill: Value,
    cursor: RefCell<ZipCursor>,
}

impl ZipLongest {
    pub(super) fn edges(&self) -> Vec<Value> {
        let cursor = self.cursor.borrow();
        std::iter::once(&self.fill)
            .chain(cursor.sources.iter().flatten())
            .cloned()
            .collect()
    }

    pub(super) fn next(&self, heap: &Heap) -> RuntimeResult<RootGuard> {
        let width = {
            let cursor = self.cursor.borrow();
            if cursor.active == 0 {
                drop(cursor);
                return stop(heap);
            }
            cursor.sources.len()
        };
        let mut row = Vec::new();
        let mut retained = Vec::new();
        if row.try_reserve_exact(width).is_err() || retained.try_reserve_exact(width).is_err() {
            return Err(memory_error(heap)?);
        }

        for column in 0..width {
            let source = self.cursor.borrow().sources[column].clone();
            let Some(source) = source else {
                row.push(self.fill.clone());
                continue;
            };
            let _source = heap.root(source.clone())?;
            match advance(heap, &source) {
                Ok(Some(value)) => {
                    row.push(snapshot(heap, &value)?);
                    retained.push(value);
                }
                Ok(None) => {
                    let mut cursor = self.cursor.borrow_mut();
                    if cursor.active == 0
                        || (cursor.active == 1 && cursor.sources[column].is_some())
                    {
                        // CPython retains the final input after normal exhaustion.
                        cursor.active = 0;
                        drop(cursor);
                        return stop(heap);
                    }
                    if cursor.sources[column].take().is_some() {
                        cursor.active -= 1;
                    }
                    row.push(self.fill.clone());
                }
                Err(error) => {
                    self.cursor.borrow_mut().active = 0;
                    return Err(error);
                }
            }
        }
        heap.root(Value::Object(heap.tuple(row)?))
    }
}

pub(super) fn next_filterfalse(
    heap: &Heap,
    function: Option<&Value>,
    source: &Value,
) -> RuntimeResult<RootGuard> {
    loop {
        let item = heap.native_host_scope(|heap| next_value(heap, source))?;
        let keep = heap.native_host_scope(|heap| {
            let item = item.get()?;
            match function {
                Some(function) => {
                    let mut call = CallArgs::default();
                    call.positional(item);
                    let result = heap.call_value(function.clone(), call)?;
                    truthy(heap, &result.get()?).map(|passed| !passed)
                }
                None => truthy(heap, &item).map(|passed| !passed),
            }
        })?;
        if keep {
            return Ok(item);
        }
    }
}

impl Heap {
    pub fn itertools_filterfalse(
        &self,
        function: Value,
        iterable: Value,
    ) -> RuntimeResult<ObjectHandle> {
        let _roots = [self.root(function.clone())?, self.root(iterable.clone())?];
        let source = self.native_host_scope(|heap| get_iterator(heap, iterable))?;
        self.allocate_itertools(NativeItertoolsInfo {
            kind: ItertoolsKind::FilterFalse,
            state: ItertoolsState::FilterFalse {
                function: (function != Value::None).then_some(function),
                source: snapshot(self, &source)?,
            },
            running: false,
            repr_running: false,
        })
    }

    pub fn itertools_zip_longest(
        &self,
        iterables: Vec<Value>,
        fill: Value,
    ) -> RuntimeResult<ObjectHandle> {
        let _fill = self.root(fill.clone())?;
        let _iterables = iterables
            .iter()
            .cloned()
            .map(|value| self.root(value))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let mut sources = Vec::new();
        let mut retained = Vec::new();
        let active = iterables.len();
        if sources.try_reserve_exact(active).is_err() || retained.try_reserve_exact(active).is_err() {
            return Err(memory_error(self)?);
        }
        for iterable in iterables {
            let iterator = self.native_host_scope(|heap| get_iterator(heap, iterable))?;
            sources.push(Some(snapshot(self, &iterator)?));
            retained.push(iterator);
        }
        self.allocate_itertools(NativeItertoolsInfo {
            kind: ItertoolsKind::ZipLongest,
            state: ItertoolsState::ZipLongest(Rc::new(ZipLongest {
                fill,
                cursor: RefCell::new(ZipCursor { sources, active }),
            })),
            running: false,
            repr_running: false,
        })
    }
}
