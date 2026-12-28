use crate::{
    Heap, ObjectHandle, ObjectKind, RuntimeError, RuntimeResult, Value, invoke_special, truthy,
};
use num_bigint::BigInt;
use num_traits::{FromPrimitive, ToPrimitive, Zero};
use std::{cmp::Ordering, collections::HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Comparison {
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Is,
    IsNot,
    In,
    NotIn,
}
impl Comparison {
    fn swapped(self) -> Self {
        match self {
            Self::Less => Self::Greater,
            Self::LessEqual => Self::GreaterEqual,
            Self::Greater => Self::Less,
            Self::GreaterEqual => Self::LessEqual,
            other => other,
        }
    }
    fn slot(self) -> &'static str {
        match self {
            Self::Equal => "__eq__",
            Self::NotEqual => "__ne__",
            Self::Less => "__lt__",
            Self::LessEqual => "__le__",
            Self::Greater => "__gt__",
            Self::GreaterEqual => "__ge__",
            _ => unreachable!(),
        }
    }
    pub(crate) fn ordering(self, order: Option<Ordering>) -> bool {
        match self {
            Self::Equal => order == Some(Ordering::Equal),
            Self::NotEqual => order != Some(Ordering::Equal),
            Self::Less => order == Some(Ordering::Less),
            Self::LessEqual => matches!(order, Some(Ordering::Less | Ordering::Equal)),
            Self::Greater => order == Some(Ordering::Greater),
            Self::GreaterEqual => matches!(order, Some(Ordering::Greater | Ordering::Equal)),
            _ => unreachable!(),
        }
    }
}
fn integer(value: &Value) -> Option<BigInt> {
    match value {
        Value::Int(n) => Some(n.clone()),
        Value::Bool(b) => Some(BigInt::from(u8::from(*b))),
        _ => None,
    }
}
pub(crate) fn int_float_order(n: &BigInt, f: f64) -> Option<Ordering> {
    if f.is_nan() {
        return None;
    }
    if f.is_infinite() {
        return Some(if f.is_sign_positive() {
            Ordering::Less
        } else {
            Ordering::Greater
        });
    }
    let truncated = BigInt::from_f64(f.trunc()).expect("finite float converts to integer");
    let order = n.cmp(&truncated);
    Some(if order == Ordering::Equal && f.fract() != 0.0 {
        if f.is_sign_positive() {
            Ordering::Less
        } else {
            Ordering::Greater
        }
    } else {
        order
    })
}
fn primitive_order(left: &Value, right: &Value) -> Option<Option<Ordering>> {
    if let (Some(a), Some(b)) = (integer(left), integer(right)) {
        return Some(Some(a.cmp(&b)));
    }
    match (left, right) {
        (Value::Float(a), Value::Float(b)) => Some(a.partial_cmp(b)),
        (Value::Float(a), b) if integer(b).is_some() => {
            Some(int_float_order(&integer(b).unwrap(), *a).map(Ordering::reverse))
        }
        (a, Value::Float(b)) if integer(a).is_some() => {
            Some(int_float_order(&integer(a).unwrap(), *b))
        }
        (Value::Unicode(a), Value::Unicode(b)) => Some(Some(a.cmp(b))),
        (Value::Bytes(a), Value::Bytes(b)) => Some(Some(a.cmp(b))),
        _ => None,
    }
}
fn class(heap: &Heap, value: &Value) -> RuntimeResult<Option<ObjectHandle>> {
    match value.object() {
        Some(h) => match heap.kind(h)? {
            ObjectKind::Instance | ObjectKind::UnicodeSubclass => Ok(Some(heap.instance_class(h)?)),
            ObjectKind::Range | ObjectKind::MemoryView | ObjectKind::Deque => Ok(Some(heap.type_of(value)?)),
            ObjectKind::Tuple=>heap.tuple_native_class(h),
            ObjectKind::List=>heap.list_native_class(h),
            ObjectKind::Set | ObjectKind::FrozenSet => Ok(Some(heap.type_of(value)?)),
            ObjectKind::GenericAlias=>Ok(Some(heap.generic_alias_actual_class(h)?)),
            ObjectKind::Context => Ok(Some(heap.builtin_type(crate::BuiltinType::Context)?)),
            ObjectKind::WeakReference => Ok(Some(heap.weak_reference_class(h)?)),
            ObjectKind::Type => heap.metaclass(h),
            _ => Ok(None),
        },
        None if matches!(value, Value::Float(_)) => Ok(Some(heap.builtin_type(crate::BuiltinType::Float)?)),
        None => Ok(None),
    }
}
fn identity(left: &Value, right: &Value) -> RuntimeResult<bool> {
    if let (Value::Unicode(a),Value::Unicode(b))=(left,right){if std::rc::Rc::ptr_eq(a,b){return Ok(true);}}
    if let (Value::Int(a), Value::Int(b)) = (left, right) {
        if a != b {
            return Ok(false);
        }
        if a.to_i16().is_some_and(|number| (-5..=256).contains(&number)) {
            return Ok(true);
        }
    }
    match (left, right) {
        (Value::None, Value::None) | (Value::NotImplemented, Value::NotImplemented) => Ok(true),
        (Value::Bool(a), Value::Bool(b)) => Ok(a == b),
        (Value::Object(a), Value::Object(b)) => Ok(a == b),
        (Value::Bytes(a), Value::Bytes(b)) => Ok(std::rc::Rc::ptr_eq(a, b)),
        (Value::None, _)
        | (_, Value::None)
        | (Value::Bool(_), _)
        | (_, Value::Bool(_))
        | (Value::Object(_), _)
        | (_, Value::Object(_))
        | (Value::Bytes(_), _)
        | (_, Value::Bytes(_))
        | (Value::NotImplemented, _)
        | (_, Value::NotImplemented) => Ok(false),
        _ => Err(RuntimeError::Unsupported(
            "scalar numeric/string object identity is not implemented",
        )),
    }
}
pub fn compare_values(
    heap: &Heap,
    left: Value,
    right: Value,
    operation: Comparison,
) -> RuntimeResult<Value> {
    heap.validate(&left)?;
    heap.validate(&right)?;
    let _roots = [heap.root(left.clone())?, heap.root(right.clone())?];
    match operation {
        Comparison::Is | Comparison::IsNot => {
            return identity(&left, &right)
                .map(|v| Value::Bool(v == (operation == Comparison::Is)));
        }
        Comparison::In | Comparison::NotIn => {
            return contains_value(heap, &right, &left)
                .map(|v| Value::Bool(v == (operation == Comparison::In)));
        }
        _ => {}
    }
    compare_inner(heap, left, right, operation, &mut HashSet::new())
}

/// A single comparison against a string constant needs no object dispatch
/// when the other operand is an exact built-in string.
pub fn compare_string_literal(
    heap: &Heap,
    left: Value,
    right: &str,
    not_equal: bool,
) -> RuntimeResult<Value> {
    if let Value::Unicode(text) = &left {
        return Ok(Value::Bool((text.as_ref() == right) != not_equal));
    }
    let operation = if not_equal { Comparison::NotEqual } else { Comparison::Equal };
    compare_values(heap, left, Value::from(right), operation)
}

pub fn test_string_literal(
    heap: &Heap,
    left: Value,
    right: &str,
    not_equal: bool,
) -> RuntimeResult<bool> {
    let result = compare_string_literal(heap, left, right, not_equal)?;
    if let Value::Bool(value) = result {
        return Ok(value);
    }
    let _result = heap.root(result.clone())?;
    truthy(heap, &result)
}

fn compare_inner(
    heap: &Heap,
    left: Value,
    right: Value,
    operation: Comparison,
    active: &mut HashSet<(ObjectHandle, ObjectHandle)>,
) -> RuntimeResult<Value> {
    if left.object().is_none() && right.object().is_none() {
        if let Some(order) = primitive_order(&left, &right) {
            return Ok(Value::Bool(operation.ordering(order)));
        }
    }
    if heap.exact_set_operand(&left)? && heap.exact_set_operand(&right)? {
        return heap.compare_set_members(left.object().expect("set handle"), &right, operation);
    }
    let (lc, rc) = (class(heap, &left)?, class(heap, &right)?);
    let reverse_first = match (lc, rc) {
        (Some(a), Some(b)) => a != b && heap.is_subclass(b, a)?,
        _ => false,
    };
    let mut candidates = Vec::new();
    if reverse_first {
        candidates.push((&right, &left, operation.swapped()));
    }
    candidates.push((&left, &right, operation));
    if !reverse_first {
        candidates.push((&right, &left, operation.swapped()));
    }
    for (receiver, argument, op) in candidates {
        if heap.tuple_slot_is_canonical(receiver,op.slot())? || heap.list_slot_is_canonical(receiver,op.slot())? {continue;}
        if op==Comparison::Equal && heap.native_comparison_shadows_object_eq(receiver)? {continue;}
        if op==Comparison::NotEqual && heap.native_comparison_shadows_object_ne(receiver)? {continue;}
        // Forward only when the proxy's comparison is reached. A left custom
        // operand must first observe the original right proxy, while a custom
        // operand reflected from a left proxy observes the backing dictionary.
        if let Some(handle) = receiver.object() {
            if heap.kind(handle)? == ObjectKind::MappingProxy {
                return compare_inner(
                    heap,
                    Value::Object(heap.mapping_proxy_dictionary(handle)?),
                    argument.clone(),
                    op,
                    active,
                );
            }
        }
        if let Some(result) =
            invoke_special(heap, receiver, op.slot(), std::slice::from_ref(argument))?
        {
            let result = result.get()?;
            if !matches!(result, Value::NotImplemented) {
                return Ok(result);
            }
        } else if op == Comparison::NotEqual {
            // object.__ne__ delegates to a user __eq__ when no __ne__ exists.
            if let Some(result) =
                invoke_special(heap, receiver, "__eq__", std::slice::from_ref(argument))?
            {
                let result = result.get()?;
                if !matches!(result, Value::NotImplemented) {
                    return Ok(Value::Bool(!truthy(heap, &result)?));
                }
            }
        }
    }
    if matches!(operation, Comparison::Equal | Comparison::NotEqual)
        && left.object().is_some() && right.object().is_some()
        && heap.object_slot_is_canonical(&left, "__eq__")?
        && heap.object_slot_is_canonical(&right, "__eq__")?
        && !heap.native_comparison_shadows_object_eq(&left)?
        && !heap.native_comparison_shadows_object_eq(&right)?
        && (operation==Comparison::Equal
            || (!heap.native_comparison_shadows_object_ne(&left)?
                && !heap.native_comparison_shadows_object_ne(&right)?))
    {
        // Explicit identity aliases before a native container base replace
        // its value-equality semantics. Both reflected slots already ran.
        let same = left.object().is_some() && left.object()==right.object();
        return Ok(Value::Bool(same == (operation==Comparison::Equal)));
    }
    if let Some(order) = primitive_order(&left, &right) {
        return Ok(Value::Bool(operation.ordering(order)));
    }
    // An exact bytes operand has no dynamic special class. Keep its native
    // fallback after giving the subclass's comparison a chance to run.
    if matches!(left, Value::Bytes(_)) || matches!(right, Value::Bytes(_)) {
        if let (Some(left), Some(right)) = (heap.native_bytes(&left)?, heap.native_bytes(&right)?) {
            return Ok(Value::Bool(operation.ordering(Some(left.cmp(&right)))));
        }
    }
    if let (Some(a), Some(b)) = (left.object(), right.object()) {
        let kind = heap.kind(a)?;
        if kind == ObjectKind::Cell && heap.kind(b)? == ObjectKind::Cell {
            return match (heap.cell_get(a)?, heap.cell_get(b)?) {
                (None, None) => Ok(Value::Bool(operation.ordering(Some(Ordering::Equal)))),
                (None, Some(_)) => Ok(Value::Bool(operation.ordering(Some(Ordering::Less)))),
                (Some(_), None) => Ok(Value::Bool(operation.ordering(Some(Ordering::Greater)))),
                (Some(left), Some(right)) => {
                    if !active.insert((a, b)) {
                        return Err(RuntimeError::Unsupported(
                            "recursive cell comparison needs Python RecursionError support",
                        ));
                    }
                    let result = compare_inner(heap, left, right, operation, active);
                    active.remove(&(a, b));
                    result
                }
            };
        }
        if kind == ObjectKind::Dict
            && heap.kind(b)? == ObjectKind::Dict
            && matches!(operation, Comparison::Equal | Comparison::NotEqual)
        {
            if a == b {
                return Ok(Value::Bool(operation == Comparison::Equal));
            }
            if !active.insert((a, b)) {
                return Err(RuntimeError::Unsupported(
                    "recursive dictionary comparison needs Python RecursionError support",
                ));
            }
            let result = (|| {
                let entries = heap.dict_items(a)?;
                if entries.len() != heap.dict_len(b)? {
                    return Ok(false);
                }
                let _roots = entries
                    .iter()
                    .flat_map(|(k, v)| [k, v])
                    .map(|v| heap.root(v.clone()))
                    .collect::<RuntimeResult<Vec<_>>>()?;
                for (key, value) in entries {
                    let Some(other) = heap.dict_get(b, &key)? else {
                        return Ok(false);
                    };
                    let _root = heap.root(other.clone())?;
                    if value.object().is_some() && value.object() == other.object() {
                        continue;
                    }
                    if matches!(&value,Value::Float(n) if n.is_nan())
                        || matches!(&other,Value::Float(n) if n.is_nan())
                    {
                        return Err(RuntimeError::Unsupported(
                            "NaN identity within dictionary comparison is not implemented",
                        ));
                    }
                    if !truthy(
                        heap,
                        &compare_inner(heap, value, other, Comparison::Equal, active)?,
                    )? {
                        return Ok(false);
                    }
                }
                Ok(true)
            })();
            active.remove(&(a, b));
            return result.map(|equal| Value::Bool(equal == (operation == Comparison::Equal)));
        }
        if (matches!(kind, ObjectKind::List | ObjectKind::Slice) && heap.kind(b)? == kind)
            || (matches!(kind, ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct)
                && matches!(heap.kind(b)?, ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct))
        {
            if a == b {
                return Ok(Value::Bool(operation.ordering(Some(Ordering::Equal))));
            }
            if !active.insert((a, b)) {
                return Err(RuntimeError::Unsupported(
                    "recursive container comparison needs Python RecursionError support",
                ));
            }
            let result = (|| {
                let (xs, ys) = if kind == ObjectKind::List {
                    (heap.list_items(a)?, heap.list_items(b)?)
                } else if kind == ObjectKind::Slice {
                    (heap.slice_parts(a)?.to_vec(), heap.slice_parts(b)?.to_vec())
                } else {
                    (heap.tuple_items(a)?, heap.tuple_items(b)?)
                };
                let _roots = xs
                    .iter()
                    .chain(&ys)
                    .map(|v| heap.root(v.clone()))
                    .collect::<RuntimeResult<Vec<_>>>()?;
                for (x, y) in xs.iter().zip(&ys) {
                    if matches!(x,Value::Float(n) if n.is_nan())
                        || matches!(y,Value::Float(n) if n.is_nan())
                    {
                        return Err(RuntimeError::Unsupported(
                            "NaN identity within container comparison is not implemented",
                        ));
                    }
                    if x.object().is_some() && x.object() == y.object() {
                        continue;
                    }
                    let equal =
                        compare_inner(heap, x.clone(), y.clone(), Comparison::Equal, active)?;
                    if !truthy(heap, &equal)? {
                        return if matches!(operation, Comparison::Equal | Comparison::NotEqual) {
                            Ok(Value::Bool(operation == Comparison::NotEqual))
                        } else {
                            compare_inner(heap, x.clone(), y.clone(), operation, active)
                        };
                    }
                }
                Ok(Value::Bool(
                    operation.ordering(Some(xs.len().cmp(&ys.len()))),
                ))
            })();
            active.remove(&(a, b));
            return result;
        }
    }
    if matches!(operation, Comparison::Equal | Comparison::NotEqual) {
        let equal = match (&left, &right) {
            (Value::Object(a), Value::Object(b)) => a == b,
            _ => left == right,
        };
        return Ok(Value::Bool(equal == (operation == Comparison::Equal)));
    }
    Err(RuntimeError::TypeError(format!(
        "ordering is not supported between {} and {}",
        left.kind(),
        right.kind()
    )))
}
pub fn contains_value(heap: &Heap, container: &Value, item: &Value) -> RuntimeResult<bool> {
    heap.validate(container)?;
    heap.validate(item)?;
    let _roots = [heap.root(container.clone())?, heap.root(item.clone())?];
    if heap.exact_set_operand(container)? {
        return heap.set_contains(container.object().expect("set handle"), item);
    }
    if let Some(result) =
        invoke_special(heap, container, "__contains__", std::slice::from_ref(item))?
    {
        return truthy(heap, &result.get()?);
    }
    if let Value::Unicode(text)=container {if let Some(part)=heap.native_unicode(item)?{return Ok(text.contains(part.as_ref()));}}
    if let Value::Bytes(bytes) = container {
        let part = crate::bytearrays::find_needle(heap, item)?;
        return Ok(part.is_empty() || bytes.windows(part.len()).any(|window| window == part.as_ref()));
    }
    match (container, item) {
        (Value::Unicode(text), Value::Unicode(part)) => Ok(text.contains(part.as_ref())),
        (Value::Unicode(_), _) => Err(RuntimeError::TypeError(
            "string membership requires a string left operand".into(),
        )),
        (Value::Object(h), _) => match heap.kind(*h)? {
            ObjectKind::Dict => Ok(heap.dict_get(*h, item)?.is_some()),
            ObjectKind::MappingProxy => Ok(heap
                .dict_get(heap.mapping_proxy_dictionary(*h)?, item)?
                .is_some()),
            ObjectKind::Set | ObjectKind::FrozenSet => heap.set_contains(*h, item),
            ObjectKind::List | ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct => {
                let list = heap.kind(*h)? == ObjectKind::List;
                let mut index = 0;
                loop {
                    let value = if list {
                        heap.list_item_at(*h, index)?
                    } else {
                        heap.tuple_item_at(*h, index)?
                    };
                    let Some(value) = value else {
                        return Ok(false);
                    };
                    let _root = heap.root(value.clone())?;
                    if value.object().is_some() && value.object() == item.object() {
                        return Ok(true);
                    }
                    if truthy(
                        heap,
                        &compare_values(heap, value, item.clone(), Comparison::Equal)?,
                    )? {
                        return Ok(true);
                    }
                    index += 1;
                }
            }
            _ => {
                let iterator = crate::get_iterator(heap, container.clone())?;
                while let Some(value) = crate::iterator_next(heap, &iterator.get()?)? {
                    let value = value.get()?;
                    if value.object().is_some() && value.object() == item.object() {
                        return Ok(true);
                    }
                    if truthy(
                        heap,
                        &compare_values(heap, value, item.clone(), Comparison::Equal)?,
                    )? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
        },
        _ => Err(RuntimeError::TypeError(
            "value does not support membership".into(),
        )),
    }
}
fn bytearray_index(heap: &Heap, index: &Value) -> RuntimeResult<BigInt> {
    if !has_index(heap, index)? {
        let name = heap.type_metadata(heap.type_of(index)?)?.name;
        return Err(RuntimeError::TypeError(format!("bytearray indices must be integers or slices, not {name}")));
    }
    index_value(heap, index)
}

fn index_value(heap: &Heap, index: &Value) -> RuntimeResult<BigInt> {
    if let Some(n) = integer(index) {
        return Ok(n);
    }
    if let Some(result) = invoke_special(heap, index, "__index__", &[])? {
        return integer(&result.get()?)
            .ok_or_else(|| RuntimeError::TypeError("__index__ returned a non-integer".into()));
    }
    Err(RuntimeError::TypeError(
        "sequence indices must be integers".into(),
    ))
}
fn has_index(heap: &Heap, index: &Value) -> RuntimeResult<bool> {
    if integer(index).is_some() {
        return Ok(true);
    }
    match heap.special_class(index)? {
        Some(class) => Ok(heap.lookup_type_attr(class, "__index__")?.is_some()),
        None => Ok(false),
    }
}
fn position(mut index: BigInt, length: usize, message: &str) -> RuntimeResult<usize> {
    if index.to_isize().is_none() {
        return Err(RuntimeError::IndexError(
            "cannot fit 'int' into an index-sized integer".into(),
        ));
    }
    if index < BigInt::zero() {
        index += BigInt::from(length);
    }
    index
        .to_usize()
        .filter(|i| *i < length)
        .ok_or_else(|| RuntimeError::IndexError(message.into()))
}
pub(crate) fn sequence_index_item(heap: &Heap, handle: crate::ObjectHandle, index: &Value, list: bool) -> RuntimeResult<Value> {
    if !has_index(heap, index)? {
        return Err(RuntimeError::TypeError(format!(
            "{} indices must be integers or slices, not {}",
            if list { "list" } else { "tuple" },
            heap.type_metadata(heap.type_of(index)?)?.name,
        )));
    }
    let index = index_value(heap, index)?;
    let (length, message) = if list {
        (heap.list_len(handle)?, "list index out of range")
    } else {
        (heap.tuple_len(handle)?, "tuple index out of range")
    };
    let index = position(index, length, message)?;
    let value = if list { heap.list_item_at(handle, index)? } else { heap.tuple_item_at(handle, index)? };
    value.ok_or_else(|| RuntimeError::IndexError(message.into()))
}
pub fn get_item(heap: &Heap, receiver: Value, index: Value) -> RuntimeResult<Value> {
    let small_index = match &index {
        Value::Int(value) => value.to_isize(),
        Value::Bool(value) => Some(isize::from(*value)),
        _ => None,
    };
    if let (Some(handle), Some(position)) = (receiver.object(), small_index) {
        if let Some(value) = heap.exact_sequence_item(handle, position)? {
            return Ok(value);
        }
    } else {
        heap.validate(&receiver)?;
        heap.validate(&index)?;
    }
    let _roots = [heap.root(receiver.clone())?, heap.root(index.clone())?];
    if let Some(result) =
        invoke_special(heap, &receiver, "__getitem__", std::slice::from_ref(&index))?
    {
        return result.get();
    }
    if let Some([start, stop, step]) = crate::slice_objects::item_parts(heap, &index)? {
        let native_sequence = match &receiver {
            Value::Unicode(_) | Value::Bytes(_) => true,
            Value::Object(handle) => matches!(heap.kind(*handle)?,
                ObjectKind::List | ObjectKind::ByteArray | ObjectKind::Tuple | ObjectKind::StatResult
                | ObjectKind::TimeStruct | ObjectKind::SysFlags | ObjectKind::Range),
            _ => false,
        };
        if native_sequence {
            return get_slice(heap, receiver, Some(start), Some(stop), Some(step));
        }
    }
    match &receiver {
        Value::Unicode(text) => {
            let missing_index = if matches!(index, Value::Int(_) | Value::Bool(_)) {
                false
            } else {
                match heap.special_class(&index)? {
                    Some(class) => heap.lookup_type_attr(class, "__index__")?.is_none(),
                    None => true,
                }
            };
            if missing_index {
                return Err(RuntimeError::TypeError(format!(
                    "string indices must be integers, not '{}'",
                    heap.type_metadata(heap.type_of(&index)?)?.name
                )));
            }
            let index = index_value(heap, &index)?;
            let chars = text.chars().collect::<Vec<_>>();
            Ok(Value::from(
                chars[position(index, chars.len(), "string index out of range")?].to_string(),
            ))
        }
        Value::Bytes(bytes) => {
            if !has_index(heap, &index)? {
                return Err(RuntimeError::TypeError(format!(
                    "byte indices must be integers or slices, not {}",
                    heap.type_metadata(heap.type_of(&index)?)?.name,
                )));
            }
            let index = index_value(heap, &index)?;
            Ok(Value::from(i64::from(
                bytes[position(index, bytes.len(), "index out of range")?],
            )))
        }
        Value::Object(handle) => match heap.kind(*handle)? {
            ObjectKind::ByteArray => {
                let index = bytearray_index(heap, &index)?;
                heap.bytearray_data(*handle, |data| {
                    position(index, data.len(), "bytearray index out of range")
                        .map(|i| Value::from(i64::from(data[i])))
                })?
            }
            ObjectKind::FrameLocalsProxy => heap.frame_local_get(*handle, &index),
            ObjectKind::MappingProxy => get_item(
                heap,
                Value::Object(heap.mapping_proxy_dictionary(*handle)?),
                index,
            ),
            ObjectKind::List => sequence_index_item(heap, *handle, &index, true),
            ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct => {
                sequence_index_item(heap, *handle, &index, false)
            }
            ObjectKind::Dict => heap.dictionary_subscript(*handle, index),
            ObjectKind::Type => heap.type_subscript(*handle, index),
            _ => Err(RuntimeError::TypeError(format!(
                "'{}' object is not subscriptable",
                heap.type_metadata(heap.type_of(&receiver)?)?.name
            ))),
        },
        _ => Err(RuntimeError::TypeError(format!(
            "'{}' object is not subscriptable",
            heap.type_metadata(heap.type_of(&receiver)?)?.name
        ))),
    }
}
pub fn set_item(heap: &Heap, receiver: Value, index: Value, value: Value) -> RuntimeResult<()> {
    heap.validate(&receiver)?;
    heap.validate(&index)?;
    heap.validate(&value)?;
    let _roots = [
        heap.root(receiver.clone())?,
        heap.root(index.clone())?,
        heap.root(value.clone())?,
    ];
    if invoke_special(
        heap,
        &receiver,
        "__setitem__",
        &[index.clone(), value.clone()],
    )?
    .is_some()
    {
        return Ok(());
    }
    match receiver.object() {
        Some(handle) => match heap.kind(handle)? {
            ObjectKind::List => {
                if let Some([start, stop, step]) = crate::slice_objects::item_parts(heap, &index)? {
                    return crate::set_slice(heap, receiver, Some(start), Some(stop), Some(step), value);
                }
                let index = index_value(heap, &index)?;
                heap.list_set(
                    handle,
                    position(
                        index,
                        heap.list_len(handle)?,
                        "list assignment index out of range",
                    )?,
                    value,
                )
            }
            ObjectKind::ByteArray => {
                let index = bytearray_index(heap, &index)?;
                let octet = crate::bytearrays::to_octet(heap, &value)?;
                heap.mutate_bytearray(handle, false, |buffer| {
                    let index = position(index, buffer.len(), "bytearray index out of range")?;
                    buffer[index] = octet;
                    Ok(())
                })
            }
            ObjectKind::Dict => heap.dict_set(handle, index, value),
            ObjectKind::MappingProxy => Err(RuntimeError::TypeError(
                "'mappingproxy' object does not support item assignment".into(),
            )),
            ObjectKind::FrameLocalsProxy => heap.frame_local_set(handle, index, value),
            _ => Err(RuntimeError::TypeError(
                "value does not support item assignment".into(),
            )),
        },
        None => Err(RuntimeError::TypeError(
            "value does not support item assignment".into(),
        )),
    }
}

/// Delete an item once, preserving the source receiver and index while a user
/// deletion/index callback runs. Dictionary misses retain the actual key.
pub fn delete_item(heap: &Heap, receiver: Value, index: Value) -> RuntimeResult<()> {
    let _roots = [heap.root(receiver.clone())?, heap.root(index.clone())?];
    if invoke_special(heap, &receiver, "__delitem__", std::slice::from_ref(&index))?.is_some() {
        return Ok(());
    }
    if let Some(handle) = receiver.object() {
        match heap.kind(handle)? {
            ObjectKind::List => {
                if let Some([start, stop, step]) = crate::slice_objects::item_parts(heap, &index)? {
                    return crate::delete_slice(heap, receiver, Some(start), Some(stop), Some(step));
                }
                let index = if let Some(index) = integer(&index) {
                    index
                } else if let Some(result) = invoke_special(heap, &index, "__index__", &[])? {
                    let value = result.get()?;
                    let Some(index) = integer(&value) else {
                        return Err(RuntimeError::TypeError(format!(
                            "__index__ returned non-int (type {})",
                            heap.type_metadata(heap.type_of(&value)?)?.name
                        )));
                    };
                    index
                } else {
                    return Err(RuntimeError::TypeError(format!(
                        "list indices must be integers or slices, not {}",
                        heap.type_metadata(heap.type_of(&index)?)?.name
                    )));
                };
                let mut values = heap.list_items(handle)?;
                let index = position(index, values.len(), "list assignment index out of range")?;
                values.remove(index);
                return heap.list_replace(handle, values);
            }
            ObjectKind::Dict => {
                if heap.dict_remove(handle, &index)?.is_none() {
                    let exception =
                        heap.builtin_exception(crate::BuiltinType::KeyError, vec![index], None)?;
                    return Err(heap.raise(exception)?);
                }
                return Ok(());
            }
            _ => {}
        }
    }
    Err(RuntimeError::TypeError(format!(
        "'{}' object doesn't support item deletion",
        heap.type_metadata(heap.type_of(&receiver)?)?.name
    )))
}

/// LIST_EXTEND semantics for a starred display. The caller owns the new list;
/// yielded values are appended immediately and a failed iterable keeps prior
/// mutations. Calling a mutable Python `list.extend` attribute is unnecessary.
pub fn extend_list_literal(heap: &Heap, list: ObjectHandle, source: Value) -> RuntimeResult<()> {
    if heap.kind(list)? != ObjectKind::List {
        return Err(RuntimeError::TypeError(
            "literal extension destination must be a list".into(),
        ));
    }
    let _roots = [heap.root(Value::Object(list))?, heap.root(source.clone())?];
    if let Some(handle) = source.object() {
        let values = match heap.kind(handle)? {
            ObjectKind::List => Some(heap.list_items(handle)?),
            ObjectKind::Tuple => Some(heap.tuple_items(handle)?),
            _ => None,
        };
        if let Some(values) = values {
            for value in values {
                heap.list_append(list, value)?;
            }
            return Ok(());
        }
    }
    let has_protocol = match &source {
        Value::Unicode(_) | Value::Bytes(_) => true,
        Value::Object(handle)
            if matches!(
                heap.kind(*handle)?,
                ObjectKind::Dict
                    | ObjectKind::MappingProxy
                    | ObjectKind::FrameLocalsProxy
                    | ObjectKind::Iterator
                    | ObjectKind::Generator
                    | ObjectKind::Template
                    | ObjectKind::Set
                    | ObjectKind::FrozenSet
            ) =>
        {
            true
        }
        _ => match heap.special_class(&source)? {
            Some(class) => {
                heap.lookup_type_attr(class, "__iter__")?.is_some()
                    || heap.lookup_type_attr(class, "__getitem__")?.is_some()
            }
            None => false,
        },
    };
    let iterator = match crate::get_iterator(heap, source.clone()) {
        Err(error)
            if !has_protocol && heap.error_matches(&error, crate::BuiltinType::TypeError)? =>
        {
            if let RuntimeError::Raised(exception) = error {
                heap.clear_exception(exception)?;
            }
            return Err(RuntimeError::TypeError(format!(
                "Value after * must be an iterable, not {}",
                heap.type_metadata(heap.type_of(&source)?)?.name
            )));
        }
        result => result?,
    };
    crate::iterable_length_hint(heap, &source)?;
    while let Some(value) = crate::iterator_next(heap, &iterator.get()?)? {
        heap.list_append(list, value.get()?)?;
    }
    Ok(())
}

/// Slice bounds are converted in Python's step, start, stop order. Very large
/// integers are clipped without narrowing before normalization.
pub fn get_slice(
    heap: &Heap,
    receiver: Value,
    start: Option<Value>,
    stop: Option<Value>,
    step: Option<Value>,
) -> RuntimeResult<Value> {
    get_slice_impl(heap, receiver, start, stop, step, false)
}

pub(crate) fn get_slice_impl(
    heap: &Heap,
    receiver: Value,
    start: Option<Value>,
    stop: Option<Value>,
    step: Option<Value>,
    raw_sequence: bool,
) -> RuntimeResult<Value> {
    let _roots = std::iter::once(&receiver)
        .chain(start.iter())
        .chain(stop.iter())
        .chain(step.iter())
        .map(|v| heap.root(v.clone()))
        .collect::<RuntimeResult<Vec<_>>>()?;
    if let Some(proxy)=receiver.object().filter(|h|heap.kind(*h)==Ok(ObjectKind::WeakProxy)) {let target=heap.weak_proxy_target(proxy)?;return get_slice(heap,target.get()?,start,stop,step);}
    if let Some(handle)=receiver.object(){if heap.kind(handle)?==ObjectKind::Range{return heap.range_slice(handle,start,stop,step);}}
    if let Some(h)=receiver.object().filter(|h|!raw_sequence && heap.kind(*h)==Ok(ObjectKind::Tuple)) {
        if heap.tuple_native_class(h)?.is_some() {
            if !heap.tuple_slot_is_canonical(&receiver,"__getitem__")? {
                let slice = crate::slice_objects::slice_operand(heap, start, stop, step)?;
                return get_item(heap, receiver, slice.get()?);
            }
            return heap.tuple_raw_slice(h,start,stop,step);
        }
    }
    let canonical_list_slice=receiver.object().is_some_and(|h|heap.kind(h)==Ok(ObjectKind::List)) && heap.list_slot_is_canonical(&receiver,"__getitem__")?;
    if !raw_sequence && class(heap, &receiver)?.is_some() && !canonical_list_slice {
        let slice = crate::slice_objects::slice_operand(heap, start, stop, step)?;
        return get_item(heap, receiver, slice.get()?);
    }
    match &receiver {
        Value::Unicode(_) | Value::Bytes(_) => {}
        Value::Object(handle)
            if matches!(
                heap.kind(*handle)?,
                ObjectKind::List | ObjectKind::ByteArray | ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct
            ) => {}
        Value::Object(handle) if heap.kind(*handle)? == ObjectKind::Dict => {
            return Err(RuntimeError::Unsupported(
                "dictionary slice keys require first-class slice objects",
            ));
        }
        _ => {
            return Err(RuntimeError::TypeError(
                "value does not support slicing".into(),
            ));
        }
    }
    let step = match step {
        Some(v) if !matches!(v, Value::None) => index_value(heap, &v)?,
        _ => BigInt::from(1),
    };
    if step.is_zero() {
        return Err(RuntimeError::ValueError("slice step cannot be zero".into()));
    }
    let start = match start {
        Some(v) if !matches!(v, Value::None) => Some(index_value(heap, &v)?),
        _ => None,
    };
    let stop = match stop {
        Some(v) if !matches!(v, Value::None) => Some(index_value(heap, &v)?),
        _ => None,
    };
    let length = if let Some(handle) = receiver.object() {
        match heap.kind(handle)? {
            ObjectKind::List => heap.list_len(handle)?,
            ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct => heap.tuple_len(handle)?,
            _ => crate::length(heap, &receiver)?,
        }
    } else {
        crate::length(heap, &receiver)?
    };
    let limit = BigInt::from(length);
    let positive = step > BigInt::zero();
    let lower = if positive {
        BigInt::zero()
    } else {
        BigInt::from(-1)
    };
    let upper = if positive { limit.clone() } else { &limit - 1 };
    let bound = |value: Option<BigInt>, default: BigInt| -> BigInt {
        match value {
            Some(mut index) => {
                if index < BigInt::zero() {
                    index += &limit;
                }
                index.max(lower.clone()).min(upper.clone())
            }
            _ => default,
        }
    };
    let mut index = bound(start, if positive { BigInt::zero() } else { &limit - 1 });
    let stop = bound(
        stop,
        if positive {
            limit.clone()
        } else {
            BigInt::from(-1)
        },
    );
    let mut positions = Vec::new();
    while if positive { index < stop } else { index > stop } {
        positions.push(index.to_usize().expect("normalized slice index"));
        index += &step;
    }
    match receiver {
        Value::Unicode(text) => {
            let chars = text.chars().collect::<Vec<_>>();
            Ok(Value::from(
                positions.into_iter().map(|i| chars[i]).collect::<String>(),
            ))
        }
        Value::Bytes(bytes) => Ok(Value::from(
            positions.into_iter().map(|i| bytes[i]).collect::<Vec<_>>(),
        )),
        Value::Object(handle) => match heap.kind(handle)? {
            ObjectKind::ByteArray => {
                let bytes = heap.bytearray_data(handle, |data| positions.into_iter().map(|i| data[i]).collect())?;
                Ok(Value::Object(heap.bytearray(bytes)?))
            }
            ObjectKind::List => {
                Ok(Value::Object(heap.list(heap.sequence_slice_items(handle, true, positions)?)?))
            }
            ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct => {
                Ok(Value::Object(heap.tuple(heap.sequence_slice_items(handle, false, positions)?)?))
            }
            _ => Err(RuntimeError::TypeError(
                "value does not support slicing".into(),
            )),
        },
        _ => Err(RuntimeError::TypeError(
            "value does not support slicing".into(),
        )),
    }
}
