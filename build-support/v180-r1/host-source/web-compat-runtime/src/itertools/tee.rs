//! Lazy branches over one iterator. Shared blocks retain values for lagging
//! readers and are released once no branch can observe them.
use super::*;
use std::cell::{Cell, OnceCell};
use std::fmt;

const BLOCK_VALUES: usize = 57;

#[derive(Default)]
struct TeeBlock {
    values: RefCell<Vec<Value>>,
    next: OnceCell<Rc<TeeBlock>>,
}

impl Drop for TeeBlock {
    fn drop(&mut self) {
        // A lagging branch can own a long chain. Release its uniquely owned
        // suffix iteratively so dropping it does not recurse on the host stack.
        let mut next = self.next.take();
        while let Some(block) = next {
            let Ok(mut block) = Rc::try_unwrap(block) else {
                break;
            };
            next = block.next.take();
        }
    }
}

#[derive(Clone)]
struct TeePosition {
    block: Rc<TeeBlock>,
    index: usize,
}

struct TeeSource {
    iterator: Value,
    pulling: Cell<bool>,
}

struct PullGuard<'a>(&'a Cell<bool>);

impl Drop for PullGuard<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

pub(crate) struct TeeBranch {
    source: Rc<TeeSource>,
    position: RefCell<TeePosition>,
}

impl fmt::Debug for TeeBranch {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("TeeBranch").finish_non_exhaustive()
    }
}

impl TeeBranch {
    fn new(iterator: Value) -> Self {
        Self {
            source: Rc::new(TeeSource {
                iterator,
                pulling: Cell::new(false),
            }),
            position: RefCell::new(TeePosition {
                block: Rc::new(TeeBlock::default()),
                index: 0,
            }),
        }
    }

    fn copy(&self) -> Self {
        Self {
            source: self.source.clone(),
            position: RefCell::new(self.position.borrow().clone()),
        }
    }

    pub(super) fn edges(&self) -> Vec<Value> {
        let position = self.position.borrow();
        let mut values = vec![self.source.iterator.clone()];
        let mut block = Some(position.block.as_ref());
        while let Some(current) = block {
            values.extend(current.values.borrow().iter().cloned());
            block = current.next.get().map(Rc::as_ref);
        }
        values
    }

    pub(super) fn next(&self, heap: &Heap) -> RuntimeResult<RootGuard> {
        let position = {
            let mut position = self.position.borrow_mut();
            if position.index == BLOCK_VALUES {
                position.block = position.block.next
                    .get_or_init(|| Rc::new(TeeBlock::default()))
                    .clone();
                position.index = 0;
            }
            position.clone()
        };
        let cached = position.block.values.borrow().get(position.index).cloned();
        let rooted = if let Some(cached) = cached {
            heap.root(cached)?
        } else {
            if self.source.pulling.replace(true) {
                return Err(RuntimeError::RuntimeError(
                    "cannot re-enter the tee iterator".into(),
                ));
            }
            let _pull = PullGuard(&self.source.pulling);
            if position.block.values.borrow_mut().try_reserve(1).is_err() {
                return Err(memory_error(heap)?);
            }
            // Read the underlying iterator without holding a branch or block
            // borrow. Callbacks may advance other branches over cached values.
            let Some(rooted) = advance(heap, &self.source.iterator)? else {
                return stop(heap);
            };
            let item = snapshot(heap, &rooted)?;
            position.block.values.borrow_mut().push(item);
            rooted
        };
        self.position.borrow_mut().index += 1;
        Ok(rooted)
    }
}

impl Heap {
    fn allocate_tee_branch(&self, branch: TeeBranch) -> RuntimeResult<ObjectHandle> {
        self.allocate_itertools(NativeItertoolsInfo {
            kind: ItertoolsKind::Tee,
            state: ItertoolsState::Tee(Rc::new(branch)),
            running: false,
            repr_running: false,
        })
    }

    pub(super) fn itertools_tee_branch(&self, iterable: Value) -> RuntimeResult<ObjectHandle> {
        let source = get_iterator(self, iterable)?;
        let value = source.get()?;
        let branch = if let Some(handle) = value.object()
            && self.kind(handle)? == ObjectKind::ItertoolsIterator
            && let ItertoolsState::Tee(branch) = self.itertools_snapshot(handle)?.state
        {
            branch.copy()
        } else {
            TeeBranch::new(value)
        };
        self.allocate_tee_branch(branch)
    }

    pub(super) fn itertools_tee_copy(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let ItertoolsState::Tee(branch) = self.itertools_snapshot(handle)?.state else {
            return Err(RuntimeError::TypeError("expected itertools._tee".into()));
        };
        self.allocate_tee_branch(branch.copy())
    }
}

pub(super) fn tee(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "itertools.tee() takes no keyword arguments".into(),
        ));
    }
    let (iterable, count) = match call.varargs.as_slice() {
        [iterable] => (iterable, 2),
        [iterable, count] => {
            let count = index(heap, count)?.to_isize().ok_or_else(|| {
                RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into())
            })?;
            let count = usize::try_from(count)
                .map_err(|_| RuntimeError::ValueError("n must be >= 0".into()))?;
            (iterable, count)
        }
        [] => {
            return Err(RuntimeError::TypeError(
                "tee expected at least 1 argument, got 0".into(),
            ));
        }
        args => {
            return Err(RuntimeError::TypeError(format!(
                "tee expected at most 2 arguments, got {}", args.len()
            )));
        }
    };
    let mut branches = Vec::new();
    if branches.try_reserve_exact(count).is_err() {
        return Err(memory_error(heap)?);
    }
    if count != 0 {
        let source = get_iterator(heap, iterable.clone())?;
        let first = heap.itertools_tee_branch(source.get()?)?;
        branches.push(Value::Object(first));
        for _ in 1..count {
            branches.push(Value::Object(heap.itertools_tee_copy(first)?));
        }
    }
    Ok(Value::Object(heap.tuple(branches)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_values_remain_traced_after_removal_from_the_source() -> RuntimeResult<()> {
        let heap = Heap::new();
        let item = Value::Object(heap.list(Vec::new())?);
        let source = heap.list(vec![item.clone()])?;
        let first = heap.itertools_tee_branch(Value::Object(source))?;
        let first = heap.root(Value::Object(first))?;
        let second = heap.itertools_tee_branch(first.get()?)?;
        let second = heap.root(Value::Object(second))?;

        assert_eq!(next_value(&heap, &first.get()?)?.get()?, item);
        heap.list_replace(source, Vec::new())?;
        drop(first);
        heap.collect()?;
        assert_eq!(next_value(&heap, &second.get()?)?.get()?, item);
        Ok(())
    }
}
