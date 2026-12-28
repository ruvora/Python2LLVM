//! Native list slice mutation. Bounds are unpacked before RHS iteration;
//! normalization uses the list length after all user callbacks have completed.
use crate::{
    BuiltinType, Heap, ObjectHandle, ObjectKind, RootGuard, RuntimeError, RuntimeResult, Value,
};
use num_bigint::BigInt;
use num_traits::{ToPrimitive, Zero};

pub(crate) struct Bounds {
    start: Option<BigInt>,
    stop: Option<BigInt>,
    pub(crate) step: BigInt,
}

pub(crate) fn index(heap: &Heap, value: Option<Value>) -> RuntimeResult<Option<BigInt>> {
    let value = match value {
        None | Some(Value::None) => return Ok(None),
        Some(value) => value,
    };
    match value {
        Value::Int(value) => return Ok(Some(value)),
        Value::Bool(value) => return Ok(Some(u8::from(value).into())),
        _ => {}
    }
    let Some(result) = crate::invoke_special(heap, &value, "__index__", &[])? else {
        return Err(RuntimeError::TypeError(
            "slice indices must be integers or None or have an __index__ method".into(),
        ));
    };
    match result.get()? {
        Value::Int(value) => Ok(Some(value)),
        Value::Bool(_) => Err(RuntimeError::Unsupported(
            "deprecated bool return from __index__",
        )),
        other => Err(RuntimeError::TypeError(format!(
            "__index__ returned non-int (type {})",
            heap.type_metadata(heap.type_of(&other)?)?.name,
        ))),
    }
}

impl Bounds {
    pub(crate) fn unpack(
        heap: &Heap,
        start: Option<Value>,
        stop: Option<Value>,
        step: Option<Value>,
    ) -> RuntimeResult<Self> {
        let step = index(heap, step)?.unwrap_or_else(|| 1.into());
        if step.is_zero() {
            return Err(RuntimeError::ValueError("slice step cannot be zero".into()));
        }
        let start = index(heap, start)?;
        let stop = index(heap, stop)?;
        Ok(Self { start, stop, step })
    }

    fn normalized(&self, length: usize) -> (BigInt, BigInt) {
        self.normalized_for_length(BigInt::from(length))
    }

    pub(crate) fn normalized_for_length(&self, length: BigInt) -> (BigInt, BigInt) {
        let positive = self.step > BigInt::zero();
        let low = if positive {
            BigInt::zero()
        } else {
            (-1).into()
        };
        let high = if positive {
            length.clone()
        } else {
            &length - 1
        };
        let bound = |value: &Option<BigInt>, default: BigInt| {
            value.as_ref().map_or(default, |value| {
                let value = if value < &BigInt::zero() {
                    value + &length
                } else {
                    value.clone()
                };
                value.max(low.clone()).min(high.clone())
            })
        };
        let start = bound(
            &self.start,
            if positive {
                BigInt::zero()
            } else {
                &length - 1
            },
        );
        let stop = bound(
            &self.stop,
            if positive {
                length.clone()
            } else {
                (-1).into()
            },
        );
        (start, stop)
    }

    fn positions(&self, length: usize) -> Vec<usize> {
        let (mut position, stop) = self.normalized(length);
        let mut positions = Vec::new();
        while if self.step > BigInt::zero() {
            position < stop
        } else {
            position > stop
        } {
            positions.push(position.to_usize().expect("normalized list slice index"));
            position += &self.step;
        }
        positions
    }
}

fn custom_slice_slot(heap: &Heap, receiver: &Value, name: &str) -> RuntimeResult<bool> {
    let Some(class) = heap.special_class(receiver)? else { return Ok(false); };
    if receiver.object().is_some_and(|handle| heap.kind(handle) == Ok(ObjectKind::List))
        && heap.list_slot_is_canonical(receiver, name)? {
        return Ok(false);
    }
    Ok(heap.lookup_type_attr(class, name)?.is_some())
}

fn list_receiver(heap: &Heap, receiver: &Value, deletion: bool) -> RuntimeResult<ObjectHandle> {
    if let Some(handle) = receiver.object() {
        if heap.kind(handle)? == ObjectKind::List {
            if heap.list_native_class(handle)?.is_some() && !heap.list_slot_is_canonical(receiver,if deletion{"__delitem__"}else{"__setitem__"})? {return Err(RuntimeError::Unsupported("custom list slice mutation requires first-class slice objects"));}
            return Ok(handle);
        }
        if heap.kind(handle)? == ObjectKind::Dict {
            return Err(RuntimeError::Unsupported(
                "dictionary slice keys require first-class slice objects",
            ));
        }
    }
    if let Some(class) = heap.special_class(receiver)? {
        if heap
            .lookup_type_attr(
                class,
                if deletion {
                    "__delitem__"
                } else {
                    "__setitem__"
                },
            )?
            .is_some()
        {
            return Err(RuntimeError::Unsupported(
                "custom slice mutation requires first-class slice objects",
            ));
        }
    }
    Err(RuntimeError::TypeError(format!(
        "'{}' object does not support item {}",
        heap.type_metadata(heap.type_of(receiver)?)?.name,
        if deletion { "deletion" } else { "assignment" },
    )))
}

fn materialize(heap: &Heap, source: Value) -> RuntimeResult<Vec<RootGuard>> {
    let _source = heap.root(source.clone())?;
    if let Some(handle) = source.object() {
        let values = match heap.kind(handle)? {
            ObjectKind::List if heap.list_native_class(handle)?.is_none()=> Some(heap.list_items(handle)?),
            ObjectKind::Tuple if heap.tuple_native_class(handle)?.is_none()=> Some(heap.tuple_items(handle)?),
            _ => None,
        };
        if let Some(values) = values {
            return values.into_iter().map(|value| heap.root(value)).collect();
        }
    }
    // PySequence_Fast replaces only an acquisition-stage TypeError. Errors in
    // the second iter(), the hint, and next() preserve their original identity.
    let initial = match crate::get_iterator(heap, source) {
        Err(error) if heap.error_matches(&error, BuiltinType::TypeError)? => {
            if let RuntimeError::Raised(exception) = error {
                heap.clear_exception(exception)?;
            }
            return Err(RuntimeError::TypeError(
                "must assign iterable to extended slice".into(),
            ));
        }
        result => result?,
    };
    let iterator = crate::get_iterator(heap, initial.get()?)?;
    crate::iterable_length_hint(heap, &initial.get()?)?;
    let mut values = Vec::new();
    while let Some(value) = crate::iterator_next(heap, &iterator.get()?)? {
        values.push(value);
    }
    Ok(values)
}

pub fn set_slice(
    heap: &Heap,
    receiver: Value,
    start: Option<Value>,
    stop: Option<Value>,
    step: Option<Value>,
    source: Value,
) -> RuntimeResult<()> {
    set_slice_impl(heap, receiver, start, stop, step, source, None)
}

pub(crate) fn set_slice_impl(
    heap: &Heap,
    receiver: Value,
    start: Option<Value>,
    stop: Option<Value>,
    step: Option<Value>,
    source: Value,
    raw_list: Option<ObjectHandle>,
) -> RuntimeResult<()> {
    let _roots = std::iter::once(&receiver)
        .chain(start.iter())
        .chain(stop.iter())
        .chain(step.iter())
        .chain(std::iter::once(&source))
        .map(|value| heap.root(value.clone()))
        .collect::<RuntimeResult<Vec<_>>>()?;
    if raw_list.is_none() && custom_slice_slot(heap, &receiver, "__setitem__")? {
        let operand = crate::slice_objects::slice_operand(heap, start, stop, step)?;
        return crate::set_item(heap, receiver, operand.get()?, source);
    }
    let list = match raw_list { Some(list) => list, None => list_receiver(heap, &receiver, false)? };
    let bounds = Bounds::unpack(heap, start, stop, step)?;
    let source = materialize(heap, source)?;
    let replacement = source
        .iter()
        .map(RootGuard::get)
        .collect::<RuntimeResult<Vec<_>>>()?;
    let mut current = heap.list_items(list)?;
    if bounds.step == BigInt::from(1) {
        let (start, stop) = bounds.normalized(current.len());
        let start = start.to_usize().expect("normalized list start");
        let stop = stop.to_usize().expect("normalized list stop").max(start);
        current.splice(start..stop, replacement);
    } else {
        let positions = bounds.positions(current.len());
        if positions.len() != replacement.len() {
            return Err(RuntimeError::ValueError(format!(
                "attempt to assign sequence of size {} to extended slice of size {}",
                replacement.len(),
                positions.len(),
            )));
        }
        for (position, value) in positions.into_iter().zip(replacement) {
            current[position] = value;
        }
    }
    heap.list_replace(list, current)
}

pub fn delete_slice(
    heap: &Heap,
    receiver: Value,
    start: Option<Value>,
    stop: Option<Value>,
    step: Option<Value>,
) -> RuntimeResult<()> {
    delete_slice_impl(heap, receiver, start, stop, step, None)
}

pub(crate) fn delete_slice_impl(
    heap: &Heap,
    receiver: Value,
    start: Option<Value>,
    stop: Option<Value>,
    step: Option<Value>,
    raw_list: Option<ObjectHandle>,
) -> RuntimeResult<()> {
    let _roots = std::iter::once(&receiver)
        .chain(start.iter())
        .chain(stop.iter())
        .chain(step.iter())
        .map(|value| heap.root(value.clone()))
        .collect::<RuntimeResult<Vec<_>>>()?;
    if raw_list.is_none() && custom_slice_slot(heap, &receiver, "__delitem__")? {
        let operand = crate::slice_objects::slice_operand(heap, start, stop, step)?;
        return crate::delete_item(heap, receiver, operand.get()?);
    }
    let list = match raw_list { Some(list) => list, None => list_receiver(heap, &receiver, true)? };
    let bounds = Bounds::unpack(heap, start, stop, step)?;
    let mut current = heap.list_items(list)?;
    let mut positions = bounds.positions(current.len());
    positions.sort_unstable();
    let mut positions = positions.into_iter().peekable();
    let mut position = 0;
    current.retain(|_| {
        let remove = positions.peek() == Some(&position);
        if remove {
            positions.next();
        }
        position += 1;
        !remove
    });
    heap.list_replace(list, current)
}
