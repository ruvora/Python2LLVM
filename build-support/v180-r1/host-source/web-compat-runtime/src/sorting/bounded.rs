//! Bounded CPython 3.14.8 run detection and stable binary insertion schedule.
//!
//! Derived algorithm: Objects/listobject.c count_run and binarysort, PSF-2.0.
//! Pinned source SHA256: 9bea0c5d2101a2619f34cab86b4895a1236e4cc19f55ce55694b5e7909bf6127.
//! Original source/license: target/compat-modules/native-sorting-design/upstream.json.
//! No merges or homogeneous cached-richcompare optimization are claimed here.
use crate::*;

/// None preserves the caller's existing capability boundary. Admission itself
/// invokes no Python callbacks and does not unwrap boxed keys into primitives.
pub(super) fn ordered_indices(
    heap: &Heap,
    keys: &[RootGuard],
    reverse: bool,
) -> RuntimeResult<Option<Vec<usize>>> {
    if !(2..64).contains(&keys.len()) {
        return Ok(None);
    }
    let mut first_class = None;
    let mut heterogeneous = false;
    let mut source_object = false;
    for key in keys {
        let key = key.get()?;
        if let Some(handle) = key.object() {
            // Actual ordinary Python instances have generic rich-comparison
            // slots. Native payload/container optimizations are separate work.
            if heap.kind(handle)? != ObjectKind::Instance
                || heap.native_instance_payload(handle)?.is_some()
            {
                return Ok(None);
            }
            source_object = true;
        }
        let class = heap.type_of(&key)?;
        match first_class {
            Some(first) if first != class => heterogeneous = true,
            None => first_class = Some(class),
            _ => {}
        }
    }
    if !source_object || !heterogeneous {
        return Ok(None);
    }
    let mut indices: Vec<usize> = (0..keys.len()).collect();
    if reverse {
        indices.reverse();
    }
    let mut less = |left: usize, right: usize| rich_less(heap, keys[left].get()?, keys[right].get()?);
    let run = count_run(&mut indices, &mut less)?;
    binary_insertion(&mut indices, run, &mut less)?;
    if reverse {
        indices.reverse();
    }
    Ok(Some(indices))
}

fn rich_slot(
    heap: &Heap,
    receiver: &Value,
    other: &Value,
    name: &str,
) -> RuntimeResult<Option<bool>> {
    if receiver.object().is_none() {
        // The other operand is an ordinary source instance, so an exact
        // primitive's own comparison cannot handle it or invoke user code.
        // Comparisons between two primitives are handled before this helper.
        return Ok(None);
    }
    let class = heap.type_of(receiver)?;
    let _class = heap.root(Value::Object(class))?;
    let Some(slot) = heap.lookup_type_attr(class, name)? else {
        return Ok(None);
    };
    let _slot = heap.root(slot.clone())?;
    let mut callback_heap = heap.clone();
    let method = callback_heap.descriptor_get(slot, Some(receiver.clone()), class)?;
    let mut args = CallArgs::default();
    args.positional(other.clone());
    let result = callback_heap.call_value(method.get()?, args)?;
    let value = result.get()?;
    if value == Value::NotImplemented {
        return Ok(None);
    }
    truthy(heap, &value).map(Some)
}

fn rich_less(heap: &Heap, left: Value, right: Value) -> RuntimeResult<bool> {
    let _roots = [heap.root(left.clone())?, heap.root(right.clone())?];
    if left.object().is_none() && right.object().is_none() {
        match compare_values(heap, left.clone(), right.clone(), Comparison::Less) {
            Ok(value) => return truthy(heap, &value),
            Err(RuntimeError::TypeError(_)) => {}
            Err(error) => return Err(error),
        }
    } else {
        let left_class = heap.type_of(&left)?;
        let right_class = heap.type_of(&right)?;
        let reflected_first =
            left_class != right_class && heap.is_subclass(right_class, left_class)?;
        if reflected_first {
            if let Some(result) = rich_slot(heap, &right, &left, "__gt__")? {
                return Ok(result);
            }
        }
        if let Some(result) = rich_slot(heap, &left, &right, "__lt__")? {
            return Ok(result);
        }
        if !reflected_first {
            if let Some(result) = rich_slot(heap, &right, &left, "__gt__")? {
                return Ok(result);
            }
        }
    }
    Err(RuntimeError::TypeError(format!(
        "'<' not supported between instances of '{}' and '{}'",
        heap.type_metadata(heap.type_of(&left)?)?.name,
        heap.type_metadata(heap.type_of(&right)?)?.name,
    )))
}

fn reverse_equal_suffix(indices: &mut [usize], n: usize, equal: &mut usize) {
    if *equal != 0 {
        indices[n - *equal - 1..n].reverse();
        *equal = 0;
    }
}

fn count_run(
    indices: &mut [usize],
    less: &mut impl FnMut(usize, usize) -> RuntimeResult<bool>,
) -> RuntimeResult<usize> {
    let mut n = 1;
    while n < indices.len() {
        if less(indices[n], indices[n - 1])? {
            break;
        }
        n += 1;
    }
    if n == indices.len() {
        return Ok(n);
    }
    if n > 1 {
        if less(indices[0], indices[n - 1])? {
            return Ok(n);
        }
        indices[..n].reverse();
    }
    n += 1;
    let mut equal = 0;
    while n < indices.len() {
        if less(indices[n], indices[n - 1])? {
            reverse_equal_suffix(indices, n, &mut equal);
        } else if less(indices[n - 1], indices[n])? {
            break;
        } else {
            equal += 1;
        }
        n += 1;
    }
    reverse_equal_suffix(indices, n, &mut equal);
    indices[..n].reverse();
    while n < indices.len() {
        if less(indices[n], indices[n - 1])? {
            break;
        }
        n += 1;
    }
    Ok(n)
}

fn binary_insertion(
    indices: &mut [usize],
    sorted: usize,
    less: &mut impl FnMut(usize, usize) -> RuntimeResult<bool>,
) -> RuntimeResult<()> {
    for current in sorted.max(1)..indices.len() {
        let pivot = indices[current];
        let (mut left, mut right) = (0, current);
        while left < right {
            let middle = (left + right) / 2;
            if less(pivot, indices[middle])? {
                right = middle
            } else {
                left = middle + 1
            }
        }
        indices[left..=current].rotate_right(1);
    }
    Ok(())
}
