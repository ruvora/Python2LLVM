//! Lazy adjacent grouping and its shared-source subgroup iterators.
use super::*;
use std::cell::Cell;

#[derive(Debug)]
struct KeyedValue {
    key: Value,
    item: Value,
}

#[derive(Debug, Default)]
struct Lookahead {
    target: Option<Value>,
    current: Option<KeyedValue>,
}

#[derive(Debug)]
pub(crate) struct GroupBy {
    source: Value,
    key_function: Value,
    lookahead: RefCell<Lookahead>,
    // A subgroup owns its parent. The parent only recognizes its current
    // subgroup by handle, which must not become a tracing edge in reverse.
    current_group: Cell<Option<ObjectHandle>>,
}

impl GroupBy {
    pub(super) fn edges(&self) -> Vec<Value> {
        let lookahead = self.lookahead.borrow();
        let mut values = vec![self.source.clone(), self.key_function.clone()];
        values.extend(lookahead.target.iter().cloned());
        if let Some(current) = &lookahead.current {
            values.extend([current.key.clone(), current.item.clone()]);
        }
        values
    }

    fn advance_source(&self, heap: &Heap) -> RuntimeResult<bool> {
        let Some(item) = advance(heap, &self.source)? else {
            return Ok(false);
        };
        let key = if matches!(self.key_function, Value::None) {
            item.get()?
        } else {
            heap.native_host_scope(|heap| {
                let mut arguments = CallArgs::default();
                arguments.positional(item.get()?);
                heap.call_value(self.key_function.clone(), arguments)
            })?.get()?
        };
        // A failed key call consumes its source item but leaves the previous
        // lookahead in place. Hold no state borrow during source/key calls.
        let item = item.get()?;
        self.lookahead.borrow_mut().current = Some(KeyedValue { key, item });
        Ok(true)
    }

    pub(super) fn next(&self, heap: &Heap, handle: ObjectHandle) -> RuntimeResult<RootGuard> {
        self.current_group.set(None);
        let key = loop {
            let (target, current) = {
                let look = self.lookahead.borrow();
                (look.target.clone(), look.current.as_ref().map(|value| value.key.clone()))
            };
            if let Some(current) = current {
                let keep = match target {
                    Some(target) => equal_keys(heap, &target, &current)?,
                    None => false,
                };
                if !keep {
                    break current;
                }
            }
            if !self.advance_source(heap)? {
                return stop(heap);
            }
        };
        self.lookahead.borrow_mut().target = Some(key.clone());
        let group = heap.itertools_grouper(handle, key.clone())?;
        let result = heap.tuple(vec![key, Value::Object(group)])?;
        heap.root(Value::Object(result))
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Grouper {
    parent: ObjectHandle,
    target: Value,
}

impl Grouper {
    pub(super) fn edges(&self) -> Vec<Value> {
        vec![Value::Object(self.parent), self.target.clone()]
    }

    pub(super) fn next(&self, heap: &Heap, handle: ObjectHandle) -> RuntimeResult<RootGuard> {
        let _parent = heap.root(Value::Object(self.parent))?;
        let parent = heap.itertools_groupby_state(self.parent)?;
        if parent.current_group.get() != Some(handle) {
            return stop(heap);
        }
        // Guard the shared parent while advancing either iterator. The generic
        // iterator guard on the subgroup itself only covers that one handle.
        let _step = heap.begin_itertools_operation(self.parent, false)?;
        let needs_item = parent.lookahead.borrow().current.is_none();
        if needs_item && !parent.advance_source(heap)? {
            return stop(heap);
        }
        let key = parent.lookahead.borrow().current.as_ref()
            .expect("successful groupby lookahead")
            .key.clone();
        if !equal_keys(heap, &self.target, &key)? {
            return stop(heap);
        }
        let item = parent.lookahead.borrow_mut().current.take()
            .expect("matched groupby lookahead").item;
        heap.root(item)
    }
}

fn equal_keys(heap: &Heap, left: &Value, right: &Value) -> RuntimeResult<bool> {
    if let Some(left) = left.object() && Some(left) == right.object() {
        // PyObject_RichCompareBool accepts identical objects before __eq__.
        return Ok(true);
    }
    let equal = compare_values(heap, left.clone(), right.clone(), Comparison::Equal)?;
    let _result = heap.root(equal.clone())?;
    truthy(heap, &equal)
}

impl Heap {
    pub(super) fn itertools_groupby(
        &self,
        iterable: Value,
        key_function: Value,
    ) -> RuntimeResult<ObjectHandle> {
        let _key = self.root(key_function.clone())?;
        let source = get_iterator(self, iterable)?;
        self.allocate_itertools(NativeItertoolsInfo {
            kind: ItertoolsKind::GroupBy,
            state: ItertoolsState::GroupBy(Rc::new(GroupBy {
                source: source.get()?,
                key_function,
                lookahead: RefCell::new(Lookahead::default()),
                current_group: Cell::new(None),
            })),
            running: false,
            repr_running: false,
        })
    }

    fn itertools_groupby_state(&self, handle: ObjectHandle) -> RuntimeResult<Rc<GroupBy>> {
        match self.itertools_snapshot(handle)?.state {
            ItertoolsState::GroupBy(state) => Ok(state),
            _ => Err(RuntimeError::TypeError("expected itertools.groupby".into())),
        }
    }

    pub(super) fn itertools_grouper(
        &self,
        parent: ObjectHandle,
        target: Value,
    ) -> RuntimeResult<ObjectHandle> {
        let state = self.itertools_groupby_state(parent)?;
        let group = self.allocate_itertools(NativeItertoolsInfo {
            kind: ItertoolsKind::Grouper,
            state: ItertoolsState::Grouper(Grouper { parent, target }),
            running: false,
            repr_running: false,
        })?;
        state.current_group.set(Some(group));
        Ok(group)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subgroup_traces_its_parent_and_buffered_value() -> RuntimeResult<()> {
        let heap = Heap::new();
        let item = Value::Object(heap.list(vec![Value::from(7)])?);
        let source = heap.list(vec![item.clone()])?;
        let parent = heap.itertools_groupby(Value::Object(source), Value::None)?;
        let pair = heap.itertools_next(parent)?;
        let pair_items = heap.tuple_items(pair.get()?.object().expect("groupby pair"))?;
        let group = heap.root(pair_items[1].clone())?;

        heap.list_replace(source, Vec::new())?;
        drop(pair);
        heap.collect()?;
        assert_eq!(next_value(&heap, &group.get()?)?.get()?, item);

        drop(group);
        heap.collect()?;
        assert!(heap.kind(parent).is_err());
        Ok(())
    }
}
