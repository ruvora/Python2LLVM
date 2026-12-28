//! Lazy iter(callable, sentinel), following CPython 3.14.8 iterobject.c.
//! The existing iterator source edge owns a private tuple of both live values;
//! exhaustion drops that edge. No builder, Python VM or eager callback is used.
use crate::iterators::{IteratorKind, IteratorState};
use crate::*;

impl Heap {
    pub fn callable_iterator(&self, callable: Value, sentinel: Value) -> RuntimeResult<RootGuard> {
        let _roots = [self.root(callable.clone())?, self.root(sentinel.clone())?];
        if !self.annotation_callable(&callable)? {
            return Err(RuntimeError::TypeError(
                "iter(v, w): v must be callable".into(),
            ));
        }
        let captures = self.tuple(vec![callable, sentinel])?;
        let _captures = self.root(Value::Object(captures))?;
        let iterator = self.native_iterator(IteratorState {
            source: Some(Value::Object(captures)),
            index: 0,
            kind: IteratorKind::CallableSentinel,
        })?;
        self.root(Value::Object(iterator))
    }
}

fn stopped(heap: &Heap) -> RuntimeResult<RootGuard> {
    let exception = heap.builtin_exception(BuiltinType::StopIteration, vec![], None)?;
    Err(heap.raise(exception)?)
}
fn finish(heap: &Heap, iterator: ObjectHandle) -> RuntimeResult<RootGuard> {
    heap.exhaust_iterator(iterator)?;
    stopped(heap)
}
fn identical(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Object(left), Value::Object(right)) => left == right,
        (Value::None, Value::None) | (Value::NotImplemented, Value::NotImplemented) => true,
        (Value::Bool(left), Value::Bool(right)) => left == right,
        (Value::Unicode(left), Value::Unicode(right)) => std::rc::Rc::ptr_eq(left, right),
        (Value::Bytes(left), Value::Bytes(right)) => std::rc::Rc::ptr_eq(left, right),
        _ => false,
    }
}

pub(crate) fn next(heap: &Heap, iterator: ObjectHandle, source: Value) -> RuntimeResult<RootGuard> {
    // iterator_state deliberately does not caller-pin this kind. Its source
    // remains traced by the iterator until these explicit step roots exist.
    let _source = heap.root(source.clone())?;
    let pair = heap.native_host_scope(|heap| {
        heap.tuple_items(source.object().ok_or(RuntimeError::Unsupported(
            "callable iterator is missing its native captures",
        ))?)
    })?;
    let [callable, sentinel] = pair.as_slice() else {
        return Err(RuntimeError::Unsupported(
            "invalid callable iterator capture layout",
        ));
    };
    let _roots = [heap.root(callable.clone())?, heap.root(sentinel.clone())?];
    let result = match heap
        .clone()
        .call_value(callable.clone(), CallArgs::default())
    {
        Ok(result) => result,
        Err(error) => {
            if heap.error_matches(&error, BuiltinType::StopIteration)? {
                if let RuntimeError::Raised(exception) = error {
                    heap.clear_exception(exception)?;
                }
                return finish(heap, iterator);
            }
            // Ordinary errors do not close the callable iterator.
            return Err(error);
        }
    };
    // A recursive callable can exhaust this iterator before returning. CP
    // then discards the outer result without running the sentinel comparison.
    if heap.iterator_state(iterator)?.source.is_none() {
        return stopped(heap);
    }
    let value = result.get()?;
    if identical(sentinel, &value) {
        return finish(heap, iterator);
    }
    if matches!((sentinel, &value), (Value::Float(left), Value::Float(right)) if left.is_nan() && right.is_nan())
    {
        return Err(RuntimeError::Unsupported(
            "NaN callable sentinel comparison requires boxed float identity",
        ));
    }
    // Sentinel is the left rich-comparison operand; reflected subclass
    // priority and a non-bool comparison result follow the normal protocol.
    let equal = compare_values(heap, sentinel.clone(), value, Comparison::Equal)?;
    let _equal = heap.root(equal.clone())?;
    if truthy(heap, &equal)? {
        finish(heap, iterator)
    } else {
        Ok(result)
    }
}
