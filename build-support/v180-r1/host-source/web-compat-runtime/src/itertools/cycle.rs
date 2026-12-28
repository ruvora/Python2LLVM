//! A lazy first pass whose saved values are replayed after source exhaustion.
use super::*;

#[derive(Debug)]
struct State {
    source: Option<Value>,
    saved: Vec<Value>,
    index: usize,
}

#[derive(Debug)]
pub(crate) struct Cycle(RefCell<State>);

impl Cycle {
    pub(super) fn edges(&self) -> Vec<Value> {
        let state = self.0.borrow();
        state.source.iter().chain(&state.saved).cloned().collect()
    }

    pub(super) fn next(&self, heap: &Heap) -> RuntimeResult<RootGuard> {
        let source = self.0.borrow().source.clone();
        if let Some(source) = source {
            // A source callback may re-enter and exhaust this cycle. Keep
            // the active source alive without borrowing the cursor state.
            let _source = heap.root(source.clone())?;
            if let Some(item) = advance(heap, &source)? {
                let saved = snapshot(heap, &item)?;
                let result = {
                    let mut state = self.0.borrow_mut();
                    state.saved.try_reserve(1).map(|()| state.saved.push(saved))
                };
                if result.is_err() {
                    return Err(memory_error(heap)?);
                }
                return Ok(item);
            }
            self.0.borrow_mut().source = None;
        }

        let item = {
            let mut state = self.0.borrow_mut();
            state.saved.get(state.index).cloned().map(|item| {
                state.index += 1;
                if state.index == state.saved.len() {
                    state.index = 0;
                }
                item
            })
        };
        match item {
            Some(item) => heap.root(item),
            None => stop(heap),
        }
    }
}

impl Heap {
    pub(super) fn itertools_cycle(&self, iterable: Value) -> RuntimeResult<ObjectHandle> {
        let _iterable = self.root(iterable.clone())?;
        let source = self.native_host_scope(|heap| get_iterator(heap, iterable))?;
        self.allocate_itertools(NativeItertoolsInfo {
            kind: ItertoolsKind::Cycle,
            state: ItertoolsState::Cycle(Rc::new(Cycle(RefCell::new(State {
                source: Some(snapshot(self, &source)?),
                saved: Vec::new(),
                index: 0,
            })))),
            running: false,
            repr_running: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycle_releases_exhausted_source_and_traces_exact_cached_values() -> RuntimeResult<()> {
        let heap = Heap::new();
        let item = Value::Object(heap.list(vec![Value::from(1)])?);
        let source = heap.list(vec![item.clone()])?;
        let iterator = heap.itertools_cycle(Value::Object(source))?;
        let root = heap.root(Value::Object(iterator))?;
        assert_eq!(heap.itertools_next(iterator)?.get()?, item);
        assert_eq!(heap.itertools_next(iterator)?.get()?, item);

        heap.collect()?;
        assert!(heap.kind(source).is_err());
        assert_eq!(heap.itertools_next(iterator)?.get()?, item);

        drop(root);
        heap.collect()?;
        assert!(heap.kind(item.object().expect("cached list item")).is_err());
        Ok(())
    }
}
