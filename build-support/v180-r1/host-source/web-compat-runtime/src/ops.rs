use crate::{
    Argument, BuiltinType, CallArgs, Heap, ObjectHandle, ObjectKind, RootGuard, RuntimeError, RuntimeResult,
    Value,
};
use num_bigint::BigInt;
use num_traits::{Signed, ToPrimitive, Zero};
use std::collections::HashSet;
use std::io::Write;

fn integer(value: &Value) -> Option<BigInt> {
    match value {
        Value::Int(n) => Some(n.clone()),
        Value::Bool(b) => Some(BigInt::from(u8::from(*b))),
        _ => None,
    }
}
fn float(value: &Value) -> RuntimeResult<f64> {
    match value {
        Value::Float(n) => Ok(*n),
        _ => integer(value)
            .and_then(|n| n.to_f64())
            .filter(|n| n.is_finite())
            .ok_or_else(|| RuntimeError::TypeError("cannot convert this value to float".into())),
    }
}
fn numeric(heap: &Heap, lhs: &Value, rhs: &Value, op: char) -> RuntimeResult<Value> {
    if (lhs.object().is_some() && heap.native_float(lhs)?.is_some())
        || (rhs.object().is_some() && heap.native_float(rhs)?.is_some())
    {
        let left = heap.type_metadata(heap.type_of(lhs)?)?.name;
        let right = heap.type_metadata(heap.type_of(rhs)?)?.name;
        return Err(RuntimeError::TypeError(format!(
            "unsupported operand type(s) for {op}: '{left}' and '{right}'"
        )));
    }
    if let (Some(a), Some(b)) = (integer(lhs), integer(rhs)) {
        return Ok(Value::Int(match op {
            '+' => a + b,
            '-' => a - b,
            '*' => a * b,
            _ => unreachable!(),
        }));
    }
    if matches!(lhs, Value::Float(_)) || matches!(rhs, Value::Float(_)) {
        let (a, b) = (float(lhs)?, float(rhs)?);
        return Ok(Value::Float(match op {
            '+' => a + b,
            '-' => a - b,
            '*' => a * b,
            _ => unreachable!(),
        }));
    }
    Err(RuntimeError::TypeError(format!(
        "unsupported native operands for {op}: {} and {}",
        lhs.kind(),
        rhs.kind()
    )))
}

fn dispatch_class(heap: &Heap, value: &Value, name: &str) -> RuntimeResult<Option<ObjectHandle>> {
    if matches!(value, Value::Float(_)) && crate::native_float_numeric::binary_slot(name) {
        return Ok(Some(heap.builtin_type(BuiltinType::Float)?));
    }
    // Exact dictionaries keep the existing direct item/iterator paths. Only
    // the PEP 584 numeric slots participate in canonical dict slot dispatch.
    if matches!(name, "__or__" | "__ror__" | "__ior__") {
        if let Some(dictionary) = value
            .object()
            .filter(|object| heap.kind(*object) == Ok(ObjectKind::Dict))
        {
            return Ok(Some(
                heap.dictionary_native_class(dictionary)?
                    .unwrap_or(heap.builtin_type(BuiltinType::Dict)?),
            ));
        }
    }
    heap.special_class(value)
}

/// Invoke a class/MRO special method with descriptor binding and protected
/// operands. A missing slot is None; an explicit None slot is a callable error.
/// The mutable facade shares the same heap and owner thread, not a copied graph.
pub fn invoke_special(
    heap: &Heap,
    receiver: &Value,
    name: &str,
    arguments: &[Value],
) -> RuntimeResult<Option<RootGuard>> {
    let mut heap = heap.clone();
    let mut roots = vec![heap.root(receiver.clone())?];
    for value in arguments {
        roots.push(heap.root(value.clone())?);
    }
    let Some(class) = dispatch_class(&heap, receiver, name)? else {
        return Ok(None);
    };
    roots.push(heap.root(Value::Object(class))?);
    let Some(method) = heap.lookup_type_attr(class, name)? else {
        return Ok(None);
    };
    roots.push(heap.root(method.clone())?);
    let bound = heap.descriptor_get(method, Some(receiver.clone()), class)?;
    let callable = bound
        .get()?
        .object()
        .ok_or_else(|| RuntimeError::TypeError(format!("{name} is not callable")))?;
    heap.call(
        callable,
        CallArgs {
            arguments: arguments
                .iter()
                .cloned()
                .map(Argument::Positional)
                .collect(),
        },
    )
    .map(Some)
}

fn raw_special(heap: &Heap, value: &Value, name: &str) -> RuntimeResult<Option<Value>> {
    dispatch_class(heap, value, name)?
        .map(|class| heap.lookup_type_attr(class, name))
        .transpose()
        .map(Option::flatten)
}

fn accepted_special(
    heap: &Heap,
    receiver: &Value,
    name: &str,
    other: &Value,
) -> RuntimeResult<Option<Value>> {
    // Canonical str concatenation is the sequence fallback after numeric slots.
    if name == "__add__" && heap.unicode_add_is_canonical(receiver)? {
        return Ok(None);
    }
    if matches!(name,"__add__"|"__mul__"|"__rmul__") && (heap.tuple_slot_is_canonical(receiver,name)? || heap.list_slot_is_canonical(receiver,name)? || heap.bytes_slot_is_canonical(receiver, name)?) {return Ok(None);}
    match invoke_special(heap, receiver, name, std::slice::from_ref(other))? {
        Some(result) => {
            let value = result.get()?;
            if matches!(value, Value::NotImplemented) {
                Ok(None)
            } else {
                Ok(Some(value))
            }
        }
        None => Ok(None),
    }
}

// Python user classes share a generic binary slot. The right reflected method
// runs first only for a strict subclass with a different reflected definition.
pub(crate) fn binary_special(
    heap: &Heap,
    lhs: &Value,
    rhs: &Value,
    forward: &str,
    reflected: &str,
) -> RuntimeResult<Option<Value>> {
    if lhs.object().is_none() && rhs.object().is_none() {
        return Ok(None);
    }
    let _lhs = heap.root(lhs.clone())?;
    let _rhs = heap.root(rhs.clone())?;
    let left_class = dispatch_class(heap, lhs, forward)?;
    let right_class = dispatch_class(heap, rhs, reflected)?;
    let same_type = left_class.is_some() && left_class == right_class;
    let right_method = raw_special(heap, rhs, reflected)?;
    let right_first = match (left_class, right_class) {
        (Some(left), Some(right)) if left != right && heap.is_subclass(right, left)? => {
            right_method.is_some() && right_method != raw_special(heap, lhs, reflected)?
        }
        _ => false,
    };
    if right_first {
        if let Some(value) = accepted_special(heap, rhs, reflected, lhs)? {
            return Ok(Some(value));
        }
    }
    if let Some(value) = accepted_special(heap, lhs, forward, rhs)? {
        return Ok(Some(value));
    }
    if !same_type && !right_first {
        if let Some(value) = accepted_special(heap, rhs, reflected, lhs)? {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

pub fn add(heap: &Heap, lhs: Value, rhs: Value) -> RuntimeResult<Value> {
    heap.validate(&lhs)?;
    heap.validate(&rhs)?;
    if let Some(result) = binary_special(heap, &lhs, &rhs, "__add__", "__radd__")? {
        return Ok(result);
    }
    if heap.unicode_add_is_canonical(&lhs)? {
        return heap.concat_unicode(&lhs, &rhs);
    }
    if let Some(left) = lhs
        .object()
        .filter(|handle| heap.kind(*handle).ok() == Some(ObjectKind::Template))
    {
        if let Some(right) = rhs
            .object()
            .filter(|handle| heap.kind(*handle).ok() == Some(ObjectKind::Template))
        {
            return Ok(Value::Object(heap.template_concat(left, right)?));
        }
        return Err(RuntimeError::TypeError(format!(
            "can only concatenate string.templatelib.Template (not \"{}\") to string.templatelib.Template",
            crate::templates::qualified_type_name(heap, &rhs)?
        )));
    }
    if rhs
        .object()
        .is_some_and(|handle| heap.kind(handle).ok() == Some(ObjectKind::Template))
    {
        return Err(RuntimeError::TypeError(format!(
            "unsupported operand type(s) for +: '{}' and 'string.templatelib.Template'",
            crate::templates::qualified_type_name(heap, &lhs)?
        )));
    }
    match (&lhs, &rhs) {
        (Value::Bytes(a), Value::Bytes(b)) => {
            let mut result = a.to_vec();
            result.extend_from_slice(b);
            Ok(Value::from(result))
        }
        (Value::Bytes(a), other) => heap.concat_bytes(a, other),
        (Value::Object(a), Value::Object(b))
            if heap.kind(*a)? == ObjectKind::List && heap.kind(*b)? == ObjectKind::List =>
        {
            let mut values = heap.list_items(*a)?;
            values.extend(heap.list_items(*b)?);
            Ok(Value::Object(heap.list(values)?))
        }
        (Value::Object(a), Value::Object(b))
            if heap.kind(*a)? == ObjectKind::Tuple && heap.kind(*b)? == ObjectKind::Tuple =>
        {
            let mut values = heap.tuple_items(*a)?;
            values.extend(heap.tuple_items(*b)?);
            Ok(Value::Object(heap.tuple(values)?))
        }
        _ if heap.bytes_slot_is_canonical(&lhs, "__add__")? => {
            let left = heap.native_bytes(&lhs)?.expect("canonical bytes sequence");
            heap.concat_bytes(&left, &rhs)
        }
        _ if (lhs.object().is_some() && heap.native_unicode(&lhs)?.is_some())
            || (matches!(&lhs, Value::Bool(_) | Value::Int(_) | Value::Float(_))
                && (matches!(&rhs, Value::Unicode(_))
                    || (rhs.object().is_some() && heap.native_unicode(&rhs)?.is_some()))) =>
        {
            let left = heap.type_metadata(heap.type_of(&lhs)?)?.name;
            let right = heap.type_metadata(heap.type_of(&rhs)?)?.name;
            Err(RuntimeError::TypeError(format!(
                "unsupported operand type(s) for +: '{left}' and '{right}'"
            )))
        }
        _ => numeric(heap, &lhs, &rhs, '+'),
    }
}
pub fn subtract(heap: &Heap, lhs: Value, rhs: Value) -> RuntimeResult<Value> {
    heap.validate(&lhs)?;
    heap.validate(&rhs)?;
    if let Some(result) = binary_special(heap, &lhs, &rhs, "__sub__", "__rsub__")? {
        return Ok(result);
    }
    numeric(heap, &lhs, &rhs, '-')
}
pub fn multiply(heap: &Heap, lhs: Value, rhs: Value) -> RuntimeResult<Value> {
    heap.validate(&lhs)?;
    heap.validate(&rhs)?;
    if let Some(result) = binary_special(heap, &lhs, &rhs, "__mul__", "__rmul__")? {
        return Ok(result);
    }
    numeric(heap, &lhs, &rhs, '*')
}
pub fn negate(heap: &Heap, value: Value) -> RuntimeResult<Value> {
    heap.validate(&value)?;
    if let Some(result) = invoke_special(heap, &value, "__neg__", &[])? {
        return result.get();
    }
    match value {
        Value::Float(value) => Ok(Value::Float(-value)),
        other => integer(&other)
            .map(|n| Value::Int(-n))
            .ok_or(RuntimeError::Unsupported(
                "custom unary numeric slots are not implemented",
            )),
    }
}

fn index_integer(heap: &Heap, value: Value) -> RuntimeResult<BigInt> {
    if let Some(integer) = integer(&value) {
        return Ok(integer);
    }
    if let Some(result) = invoke_special(heap, &value, "__index__", &[])? {
        let result = result.get()?;
        return integer(&result)
            .ok_or_else(|| RuntimeError::TypeError("__index__ returned non-int".into()));
    }
    Err(RuntimeError::TypeError(format!(
        "'{}' object cannot be interpreted as an integer",
        value.kind()
    )))
}

/// Python len for native containers or a user class-level __len__/__index__.
pub fn length(heap: &Heap, value: &Value) -> RuntimeResult<usize> {
    if let Some(handle) = value.object() {
        if let Some(length) = heap.exact_sequence_len(handle)? {
            return Ok(length);
        }
    } else {
        heap.validate(value)?;
    }
    if let Some(h)=value.object().filter(|h|heap.kind(*h)==Ok(ObjectKind::List)) {if heap.list_native_class(h)?.is_some(){let result=invoke_special(heap,value,"__len__",&[])?.ok_or_else(||RuntimeError::TypeError("list subtype has no __len__".into()))?;let n=index_integer(heap,result.get()?)?;if n.is_negative(){return Err(RuntimeError::ValueError("__len__() should return >= 0".into()));}return n.to_usize().filter(|n|*n<=isize::MAX as usize).ok_or_else(||RuntimeError::OverflowError("cannot fit 'int' into an index-sized integer".into()));}}
    if let Some(h)=value.object().filter(|h|heap.kind(*h)==Ok(ObjectKind::Tuple)) {
        if heap.tuple_native_class(h)?.is_some() {
            let result=invoke_special(heap,value,"__len__",&[])?.ok_or_else(||RuntimeError::TypeError("tuple subtype has no __len__".into()))?;
            let n=index_integer(heap,result.get()?)?;
            if n.is_negative(){return Err(RuntimeError::ValueError("__len__() should return >= 0".into()));}
            return n.to_usize().filter(|n|*n<=isize::MAX as usize).ok_or_else(||RuntimeError::OverflowError("cannot fit 'int' into an index-sized integer".into()));
        }
    }
    let _root = heap.root(value.clone())?;
    match value {
        Value::Unicode(value) => return Ok(value.chars().count()),
        Value::Bytes(value) => return Ok(value.len()),
        Value::Object(handle) => match heap.kind(*handle)? {
            ObjectKind::List => return heap.list_len(*handle),
            ObjectKind::ByteArray => return heap.bytearray_data(*handle, |data| data.len()),
            ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct => {
                return heap.tuple_len(*handle);
            }
            ObjectKind::Dict => return heap.dict_len(*handle),
            ObjectKind::DictKeys | ObjectKind::DictValues | ObjectKind::DictItems=>return heap.dictionary_view_len(*handle),
            ObjectKind::MappingProxy => {
                return heap.dict_len(heap.mapping_proxy_dictionary(*handle)?);
            }
            ObjectKind::Set | ObjectKind::FrozenSet if heap.set_native_class(*handle)?.is_none() => {
                return heap.set_len(*handle);
            }
            ObjectKind::ItertoolsIterator => return Err(RuntimeError::TypeError(format!("object of type 'itertools.{}' has no len()",heap.itertools_kind(*handle)?.builtin().name()))),
            ObjectKind::Template | ObjectKind::Interpolation => {
                return Err(RuntimeError::TypeError(format!(
                    "object of type '{}' has no len()",
                    crate::templates::qualified_type_name(heap, value)?
                )));
            }
            ObjectKind::FrameLocalsProxy => return Ok(heap.frame_locals_pairs(*handle)?.len()),
            _ => {}
        },
        _ => {}
    }
    let result = invoke_special(heap, value, "__len__", &[])?.ok_or_else(|| {
        RuntimeError::TypeError(format!("object of type '{}' has no len()", value.kind()))
    })?;
    let value = index_integer(heap, result.get()?)?;
    if value.is_negative() {
        return Err(RuntimeError::ValueError(
            "__len__() should return >= 0".into(),
        ));
    }
    value
        .to_usize()
        .filter(|value| *value <= isize::MAX as usize)
        .ok_or_else(|| {
            RuntimeError::OverflowError("cannot fit 'int' into an index-sized integer".into())
        })
}

pub fn truthy(heap: &Heap, value: &Value) -> RuntimeResult<bool> {
    heap.validate(value)?;
    if let Some(h)=value.object().filter(|h|heap.kind(*h)==Ok(ObjectKind::List)) {if heap.list_native_class(h)?.is_some(){if let Some(result)=invoke_special(heap,value,"__bool__",&[])? {return match result.get()? {Value::Bool(v)=>Ok(v),other=>Err(RuntimeError::TypeError(format!("__bool__ should return bool, returned {}",heap.type_metadata(heap.type_of(&other)?)?.name)))};}return length(heap,value).map(|n|n!=0);}}
    if let Some(h)=value.object().filter(|h|heap.kind(*h)==Ok(ObjectKind::Tuple)) {
        if heap.tuple_native_class(h)?.is_some() {
            if let Some(result)=invoke_special(heap,value,"__bool__",&[])? {return match result.get()? {Value::Bool(v)=>Ok(v),other=>Err(RuntimeError::TypeError(format!("__bool__ should return bool, returned {}",heap.type_metadata(heap.type_of(&other)?)?.name)))};}
            return length(heap,value).map(|n|n!=0);
        }
    }
    Ok(match value {
        Value::None => false,
        Value::NotImplemented => {
            return Err(RuntimeError::TypeError(
                "NotImplemented should not be used in a boolean context".into(),
            ));
        }
        Value::Bool(value) => *value,
        Value::Int(value) => !value.is_zero(),
        Value::Float(value) => *value != 0.0,
        Value::Unicode(value) => !value.is_empty(),
        Value::Bytes(value) => !value.is_empty(),
        Value::Object(handle) => match heap.kind(*handle)? {
            ObjectKind::Range => !heap.range_info(*handle)?.length.is_zero(),
            ObjectKind::Context => heap.context_len(*handle)? != 0,
            ObjectKind::List => heap.list_len(*handle)? != 0,
            ObjectKind::ByteArray => heap.bytearray_data(*handle, |data| !data.is_empty())?,
            ObjectKind::Deque => heap.read_deque(*handle, |deque| !deque.items.is_empty())?,
            ObjectKind::MemoryView => heap.memory_view(*handle)?.length != 0,
            ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct => heap.tuple_len(*handle)? != 0,
            ObjectKind::Dict => heap.dict_len(*handle)? != 0,
            ObjectKind::DictKeys | ObjectKind::DictValues | ObjectKind::DictItems=>heap.dictionary_view_len(*handle)?!=0,
            ObjectKind::MappingProxy => heap.dict_len(heap.mapping_proxy_dictionary(*handle)?)? != 0,
            ObjectKind::Set | ObjectKind::FrozenSet => {
                if heap.set_native_class(*handle)?.is_none() {
                    return Ok(heap.set_len(*handle)? != 0);
                }
                if let Some(result) = invoke_special(heap, value, "__bool__", &[])? {
                    return match result.get()? {
                        Value::Bool(result) => Ok(result),
                        other => Err(RuntimeError::TypeError(format!(
                            "__bool__ should return bool, returned {}",
                            heap.type_metadata(heap.type_of(&other)?)?.name
                        ))),
                    };
                }
                length(heap, value)? != 0
            }
            ObjectKind::FrameLocalsProxy => !heap.frame_locals_pairs(*handle)?.is_empty(),
            ObjectKind::Instance | ObjectKind::Type => {
                if let Some(result) = invoke_special(heap, value, "__bool__", &[])? {
                    return match result.get()? {
                        Value::Bool(result) => Ok(result),
                        other => Err(RuntimeError::TypeError(format!(
                            "__bool__ should return bool, returned {}",
                            heap.type_metadata(heap.type_of(&other)?)?.name
                        ))),
                    };
                }
                if raw_special(heap, value, "__len__")?.is_some() {
                    length(heap, value)? != 0
                } else {
                    true
                }
            }
            _ => true,
        },
    })
}
/// Matches the existing strict runtime float spelling, including exponent sign/padding.
pub fn format_float(value: f64) -> String {
    if value.is_nan() {
        return "nan".into();
    }
    if value == f64::INFINITY {
        return "inf".into();
    }
    if value == f64::NEG_INFINITY {
        return "-inf".into();
    }
    let formatted = format!("{value:?}");
    if let Some((mantissa, exponent)) = formatted.split_once('e') {
        let exponent: i32 = exponent.parse().expect("Rust emits a numeric exponent");
        return format!("{mantissa}e{exponent:+03}");
    }
    formatted
}
pub(crate) fn unicode_repr(value: &str) -> String {
    let quote = if value.contains('\'') && !value.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut text = String::new();
    text.push(quote);
    for character in value.chars() {
        match character {
            '\n' => text.push_str("\\n"),
            '\r' => text.push_str("\\r"),
            '\t' => text.push_str("\\t"),
            '\\' => text.push_str("\\\\"),
            c if c == quote => {
                text.push('\\');
                text.push(c);
            }
            c if crate::unicode_repr::is_printable(c) => text.push(c),
            c => {
                let code = c as u32;
                if code <= 0xff {
                    text.push_str(&format!("\\x{code:02x}"));
                } else if code <= 0xffff {
                    text.push_str(&format!("\\u{code:04x}"));
                } else {
                    text.push_str(&format!("\\U{code:08x}"));
                }
            }
        }
    }
    text.push(quote);
    text
}

pub(crate) fn bytes_repr(value: &[u8]) -> String {
    let quote = if value.contains(&b'\'') && !value.contains(&b'"') {
        b'"'
    } else {
        b'\''
    };
    let mut text = String::from("b");
    text.push(quote as char);
    for byte in value.iter() {
        match *byte {
            b'\n' => text.push_str("\\n"),
            b'\r' => text.push_str("\\r"),
            b'\t' => text.push_str("\\t"),
            b'\\' => text.push_str("\\\\"),
            b if b == quote => {
                text.push('\\');
                text.push(b as char);
            }
            b @ 32..=126 => text.push(b as char),
            b => text.push_str(&format!("\\x{b:02x}")),
        }
    }
    text.push(quote as char);
    text
}

// Explicit tasks avoid Rust stack recursion for deeply nested container graphs.
// Only the current traversal path is active: a repeated, non-cyclic alias must
// render again. No user callbacks/collection run while snapshots are inspected.
enum ReprTask {
    Value(Value, bool),
    Text(&'static str),
    DequeEnd(Option<usize>),
    Exit(ObjectHandle),
    ListItem(ObjectHandle, usize),
    DictItem(ObjectHandle, usize, bool),
}
pub(crate) fn printable(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    render(heap, value, false, None)
}
pub(crate) fn representation(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    render(heap, value, true, None)
}
pub(crate) fn dictionary_representation(heap:&Heap,h:ObjectHandle)->RuntimeResult<String>{render(heap,&Value::Object(h),true,Some(h))}
pub(crate) fn tuple_representation(heap:&Heap,h:ObjectHandle)->RuntimeResult<String>{render(heap,&Value::Object(h),true,Some(h))}
pub(crate) fn list_representation(heap:&Heap,h:ObjectHandle)->RuntimeResult<String>{render(heap,&Value::Object(h),true,Some(h))}
pub(crate) fn base_exception_representation(heap:&Heap,h:ObjectHandle,repr:bool)->RuntimeResult<String>{render(heap,&Value::Object(h),repr,Some(h))}
fn render(heap: &Heap, value: &Value, repr: bool, raw_tuple:Option<ObjectHandle>) -> RuntimeResult<String> {
    let _root = heap.root(value.clone())?;
    let mut roots = Vec::new();
    let mut output = String::new();
    let mut active = HashSet::new();
    let mut repr_guards = std::collections::HashMap::new();
    let mut raw_dictionary_pending = true;
    let mut tasks = vec![ReprTask::Value(value.clone(), repr)];
    while let Some(task) = tasks.pop() {
        match task {
            ReprTask::Text(text) => output.push_str(text),
            ReprTask::DequeEnd(maxlen) => {
                output.push(']');
                if let Some(maxlen) = maxlen { output.push_str(&format!(", maxlen={maxlen}")); }
                output.push(')');
            }
            ReprTask::Exit(handle) => {
                active.remove(&handle);
                repr_guards.remove(&handle);
            }
            ReprTask::ListItem(handle, index) => {
                if let Some(value) = heap.list_item_at(handle, index)? {
                    if index != 0 {
                        output.push_str(", ");
                    }
                    roots.push(heap.root(value.clone())?);
                    tasks.push(ReprTask::ListItem(handle, index + 1));
                    tasks.push(ReprTask::Value(value, true));
                }
            }
            ReprTask::DictItem(handle, cursor, printed) => {
                if let (_, Some((serial, key, value))) = heap.dictionary_view_cursor(handle, cursor, false)? {
                    roots.push(heap.root(key.clone())?);
                    roots.push(heap.root(value.clone())?);
                    if printed {
                        output.push_str(", ");
                    }
                    tasks.push(ReprTask::DictItem(handle, serial + 1, true));
                    tasks.push(ReprTask::Value(value, true));
                    tasks.push(ReprTask::Text(": "));
                    tasks.push(ReprTask::Value(key, true));
                }
            }
            ReprTask::Value(value, repr) => {
                heap.validate(&value)?;
                match value {
                    Value::None => output.push_str("None"),
                    Value::NotImplemented => output.push_str("NotImplemented"),
                    Value::Bool(true) => output.push_str("True"),
                    Value::Bool(false) => output.push_str("False"),
                    Value::Int(value) => output.push_str(&value.to_string()),
                    Value::Float(value) => output.push_str(&format_float(value)),
                    Value::Unicode(value) => {
                        if repr {
                            output.push_str(&unicode_repr(&value));
                        } else {
                            output.push_str(&value);
                        }
                    }
                    Value::Bytes(value) => output.push_str(&bytes_repr(&value)),
                    Value::Object(handle) => {
                        let kind = heap.kind(handle)?;
                        if kind == ObjectKind::Deque {
                            if !active.insert(handle) {
                                output.push_str("[...]");
                                continue;
                            }
                            let (items, maxlen) = heap.read_deque(handle, |deque| (deque.items.clone(), deque.maxlen))?;
                            output.push_str("deque([");
                            tasks.push(ReprTask::Exit(handle));
                            tasks.push(ReprTask::DequeEnd(maxlen));
                            for (index, item) in items.into_iter().enumerate().rev() {
                                roots.push(heap.root(item.clone())?);
                                tasks.push(ReprTask::Value(item, true));
                                if index != 0 { tasks.push(ReprTask::Text(", ")); }
                            }
                            continue;
                        }
                        if kind == ObjectKind::ByteArray {
                            output.push_str("bytearray(");
                            output.push_str(&heap.bytearray_data(handle, bytes_repr)?);
                            output.push(')');
                            continue;
                        }
                        if kind == ObjectKind::Ellipsis {
                            output.push_str("Ellipsis");
                            continue;
                        }
                        let receiver = Value::Object(handle);
                        let method = if repr { "__repr__" } else { "__str__" };
                        // Final native views expose their canonical __repr__
                        // wrapper, whose implementation reuses this renderer.
                        // Dispatch directly to the native branch once.
                        let native_tuple=kind==ObjectKind::Tuple && (raw_tuple==Some(handle) || heap.tuple_slot_is_canonical(&receiver,method)? || (!repr && heap.tuple_slot_is_canonical(&receiver,"__repr__")?));
                        let native_list=kind==ObjectKind::List && (raw_tuple==Some(handle) || heap.list_slot_is_canonical(&receiver,method)? || (!repr && heap.list_slot_is_canonical(&receiver,"__repr__")?));
                        if kind==ObjectKind::Tuple && raw_tuple==Some(handle) && active.contains(&handle) && !heap.tuple_slot_is_canonical(&receiver,"__repr__")? {return Err(RuntimeError::Unsupported("recursive tuple subtype custom repr is not implemented"));}
                        if kind==ObjectKind::List && raw_tuple==Some(handle) && active.contains(&handle) && !heap.list_slot_is_canonical(&receiver,"__repr__")? {return Err(RuntimeError::Unsupported("recursive list subtype custom repr is not implemented"));}
                        let native_exception=kind==ObjectKind::Exception && raw_tuple==Some(handle);
                        let native_dictionary=kind==ObjectKind::Dict && raw_tuple==Some(handle) && raw_dictionary_pending;
                        if native_dictionary {raw_dictionary_pending=false;}
                        let native_container = heap.container_repr_is_canonical(&receiver, kind)?
                            && (repr || heap.object_slot_is_canonical(&receiver, method)?);
                        let native_view=native_dictionary || native_exception || native_tuple || native_list || native_container || matches!(kind,ObjectKind::DictKeys|ObjectKind::DictValues|ObjectKind::DictItems|ObjectKind::GetSetDescriptor|ObjectKind::MemberDescriptor);
                        let custom = if native_view || heap.object_slot_is_canonical(&receiver,method)? {None}else{invoke_special(heap, &receiver, method, &[])?};
                        let custom = if custom.is_none() && !repr && kind != ObjectKind::Exception && !native_view {
                            if heap.object_slot_is_canonical(&receiver,"__repr__")? {None}else{invoke_special(heap, &receiver, "__repr__", &[])?}
                        } else {
                            custom
                        };
                        if let Some(custom) = custom {
                            let value=custom.get()?;
                            let text = match heap.native_unicode(&value)? {
                                Some(text) => text,
                                None => {
                                    return Err(RuntimeError::TypeError(format!(
                                        "{method} returned non-string (type {})",
                                        heap.type_metadata(heap.type_of(&value)?)?.name
                                    )));
                                }
                            };
                            output.push_str(&text);
                            continue;
                        }
                        if matches!(kind,ObjectKind::ThreadLock|ObjectKind::ThreadRLock){output.push_str(&heap.thread_lock_representation(handle)?);continue;}
                        if matches!(kind,ObjectKind::RegexPattern|ObjectKind::RegexMatch){output.push_str(&heap.regex_representation(handle)?);continue;}
                        if kind==ObjectKind::GetSetDescriptor {output.push_str(&heap.getset_descriptor_representation(handle)?);continue;}
                        if kind==ObjectKind::MemberDescriptor {output.push_str(&heap.member_descriptor_representation(handle)?);continue;}
                        if kind == ObjectKind::Super {
                            output.push_str(&heap.super_representation(handle)?);
                            continue;
                        }
                        if kind == ObjectKind::StatResult {
                            output.push_str(&heap.stat_representation(handle)?);
                            continue;
                        }
                        if kind == ObjectKind::TimeStruct {
                            output.push_str(&heap.time_struct_representation(handle)?);
                            continue;
                        }
                        if kind == ObjectKind::SysFlags {
                            output.push_str(&heap.sys_flags_representation(handle)?);
                            continue;
                        }
                        if kind == ObjectKind::TypeParameter {
                            output.push_str(&heap.type_parameter_representation(handle)?);
                            continue;
                        }
                        if kind == ObjectKind::Type {
                            output.push_str(&heap.native_type_representation(handle)?);
                            continue;
                        }
                        if kind == ObjectKind::TypeAlias {
                            if let Value::Unicode(name) = heap.type_alias_info(handle)?.name {
                                output.push_str(&name);
                            }
                            continue;
                        }
                        if kind == ObjectKind::NoDefault {
                            output.push_str("typing.NoDefault");
                            continue;
                        }
                        if kind == ObjectKind::ConstEvaluator {
                            output.push_str("<constevaluator ");
                            let value = heap.const_evaluator_value(handle)?;
                            roots.push(heap.root(value.clone())?);
                            tasks.push(ReprTask::Text(">"));
                            tasks.push(ReprTask::Value(value, true));
                            continue;
                        }
                        if kind == ObjectKind::ParamSpecProjection {
                            let info = heap.param_spec_projection_info(handle)?;
                            let name = if let Some(h) = info
                                .origin
                                .object()
                                .filter(|h| heap.kind(*h) == Ok(ObjectKind::TypeParameter))
                            {
                                let parameter=heap.type_parameter_info(h)?;
                                if parameter.kind==crate::TypeParameterKind::ParamSpec {Some(parameter.name)}else{None}
                            } else {
                                None
                            };
                            if let Some(name)=name {output.push_str(&format!("{name}.{}",if info.kwargs{"kwargs"}else{"args"}));}
                            else {roots.push(heap.root(info.origin.clone())?);tasks.push(ReprTask::Text(if info.kwargs{".kwargs"}else{".args"}));tasks.push(ReprTask::Value(info.origin,true));}
                            continue;
                        }
                        if matches!(
                            kind,
                            ObjectKind::MethodDescriptor
                                | ObjectKind::WrapperDescriptor
                                | ObjectKind::ClassMethodDescriptor
                        ) {
                            let info = heap.method_descriptor_info(handle)?;
                            output.push_str(&format!(
                                "<{} '{}' of '{}' objects>",
                                if kind == ObjectKind::WrapperDescriptor {
                                    "slot wrapper"
                                } else {
                                    "method"
                                },
                                info.name,
                                heap.type_qualname(info.owner)?
                            ));
                            continue;
                        }
                        if matches!(kind,ObjectKind::DictKeys|ObjectKind::DictValues|ObjectKind::DictItems) {
                            if !active.insert(handle) {output.push_str("...");continue;}
                            let (_,view_kind)=heap.dictionary_view_info(handle)?;
                            let iterator=heap.dictionary_view_iterator(handle,false)?;
                            let mut values=Vec::new();
                            while let Some(value)=crate::iterator_next(heap,&iterator.get()?)? {let value=value.get()?;roots.push(heap.root(value.clone())?);values.push(value);}
                            let list=heap.list(values)?;roots.push(heap.root(Value::Object(list))?);
                            output.push_str(view_kind.builtin().name());output.push('(');
                            tasks.push(ReprTask::Exit(handle));tasks.push(ReprTask::Text(")"));tasks.push(ReprTask::Value(Value::Object(list),true));continue;
                        }
                        if kind == ObjectKind::MappingProxy {
                            let dictionary = heap.mapping_proxy_dictionary(handle)?;
                            roots.push(heap.root(Value::Object(dictionary))?);
                            if repr {
                                output.push_str("mappingproxy(");
                                tasks.push(ReprTask::Text(")"));
                            }
                            tasks.push(ReprTask::Value(Value::Object(dictionary), repr));
                            continue;
                        }
                        if matches!(kind, ObjectKind::Set | ObjectKind::FrozenSet) {
                            let subtype = heap.set_native_class(handle)?;
                            let label = match subtype {
                                Some(class) => heap.type_metadata(class)?.name,
                                None if kind == ObjectKind::Set => "set".into(),
                                None => "frozenset".into(),
                            };
                            let values = heap.set_items(handle)?;
                            if values.is_empty() {
                                output.push_str(&label);
                                output.push_str("()");
                                continue;
                            }
                            let Some(guard) = heap.begin_mapping_repr(2, handle)? else {
                                output.push_str(&label);
                                output.push_str("(...)");
                                continue;
                            };
                            repr_guards.insert(handle, guard);
                            tasks.push(ReprTask::Exit(handle));
                            let wrapped = subtype.is_some() || kind == ObjectKind::FrozenSet;
                            if wrapped {
                                output.push_str(&label);
                                output.push('(');
                            }
                            output.push('{');
                            tasks.push(ReprTask::Text(if wrapped { "})" } else { "}" }));
                            for (index, value) in values.into_iter().enumerate().rev() {
                                roots.push(heap.root(value.clone())?);
                                tasks.push(ReprTask::Value(value, true));
                                if index != 0 {
                                    tasks.push(ReprTask::Text(", "));
                                }
                            }
                            continue;
                        }
                        if kind == ObjectKind::Template {
                            let info = heap.template_info(handle)?;
                            output.push_str("Template(strings=");
                            tasks.push(ReprTask::Text(")"));
                            tasks.push(ReprTask::Value(Value::Object(info.interpolations), true));
                            tasks.push(ReprTask::Text(", interpolations="));
                            tasks.push(ReprTask::Value(Value::Object(info.strings), true));
                            continue;
                        }
                        if kind == ObjectKind::Interpolation {
                            let info = heap.interpolation_info(handle)?;
                            roots.push(heap.root(info.value.clone())?);
                            output.push_str("Interpolation(");
                            tasks.push(ReprTask::Text(")"));
                            tasks.push(ReprTask::Value(Value::from(info.format_spec), true));
                            tasks.push(ReprTask::Text(", "));
                            tasks.push(ReprTask::Value(
                                info.conversion
                                    .map(|value| Value::from(value.to_string()))
                                    .unwrap_or(Value::None),
                                true,
                            ));
                            tasks.push(ReprTask::Text(", "));
                            tasks.push(ReprTask::Value(Value::from(info.expression), true));
                            tasks.push(ReprTask::Text(", "));
                            tasks.push(ReprTask::Value(info.value, true));
                            continue;
                        }
                        if kind == ObjectKind::Exception {
                            let mut info = heap.exception_info(handle)?;
                            if let Some(class)=info.class {info.type_name=heap.type_metadata(class)?.name;}
                            for value in &info.arguments {
                                roots.push(heap.root(value.clone())?);
                            }
                            if !active.insert(handle) {
                                return Err(RuntimeError::Unsupported(
                                    "recursive exception formatting needs RecursionError support",
                                ));
                            }
                            tasks.push(ReprTask::Exit(handle));
                            if repr {
                                output.push_str(&info.type_name);
                                output.push('(');
                                tasks.push(ReprTask::Text(")"));
                                for (index, value) in info.arguments.into_iter().enumerate().rev() {
                                    tasks.push(ReprTask::Value(value, true));
                                    if index != 0 {
                                        tasks.push(ReprTask::Text(", "));
                                    }
                                }
                            } else if info.arguments.len() == 1 {
                                let key_error = if native_exception {false}else if let Some(key) =
                                    heap.cached_builtin_type(crate::BuiltinType::KeyError)?
                                {
                                    heap.exception_matches(handle, key)?
                                } else {
                                    false
                                };
                                tasks.push(ReprTask::Value(
                                    info.arguments.into_iter().next().unwrap(),
                                    key_error,
                                ));
                            } else if !info.arguments.is_empty() {
                                let tuple = heap.tuple(info.arguments)?;
                                tasks.push(ReprTask::Value(Value::Object(tuple), true));
                            }
                            continue;
                        }
                        let (open, close, recursive) = match kind {
                            ObjectKind::Instance|ObjectKind::Property=>{output.push_str(&heap.default_object_representation(&receiver)?);continue;}
                            ObjectKind::List => ("[", "]", "[...]"),
                            ObjectKind::Tuple => ("(", ")", "(...)"),
                            ObjectKind::Slice => ("slice(", ")", "slice(...)") ,
                            ObjectKind::Dict => ("{", "}", "{...}"),
                            _ => {
                                return Err(RuntimeError::Unsupported(
                                    "general object str/repr printing is not implemented",
                                ));
                            }
                        };
                        if kind==ObjectKind::Dict {
                            match heap.begin_mapping_repr(0,handle)? {
                                Some(guard)=>{repr_guards.insert(handle,guard);},
                                None=>{output.push_str(recursive);continue;}
                            }
                        }
                        if !active.insert(handle) {
                            output.push_str(recursive);
                            continue;
                        }
                        output.push_str(open);
                        tasks.push(ReprTask::Exit(handle));
                        tasks.push(ReprTask::Text(close));
                        if kind == ObjectKind::List {
                            tasks.push(ReprTask::ListItem(handle, 0));
                        } else if kind == ObjectKind::Dict {
                            tasks.push(ReprTask::DictItem(handle, 0, false));
                        } else {
                            let values = if kind == ObjectKind::Slice {
                                heap.slice_parts(handle)?.into_iter().collect()
                            } else {
                                heap.tuple_items(handle)?
                            };
                            if kind == ObjectKind::Tuple && values.len() == 1 {
                                tasks.push(ReprTask::Text(","));
                            }
                            for (index, value) in values.into_iter().enumerate().rev() {
                                roots.push(heap.root(value.clone())?);
                                tasks.push(ReprTask::Value(value, true));
                                if index != 0 {
                                    tasks.push(ReprTask::Text(", "));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(output)
}
pub fn print_values(heap: &Heap, values: &[Value]) -> RuntimeResult<()> {
    let text = values
        .iter()
        .map(|v| printable(heap, v))
        .collect::<RuntimeResult<Vec<_>>>()?
        .join(" ");
    writeln!(std::io::stdout().lock(), "{text}").map_err(|e| RuntimeError::TypeError(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TypeMetadata;

    #[test]
    fn mapping_proxy_repr_follows_live_dictionary_and_cycles() {
        let heap = Heap::new();
        let dictionary = heap.dict().unwrap();
        let proxy = heap.mapping_proxy(dictionary).unwrap();
        heap.dict_set(dictionary, Value::from("p"), Value::Object(proxy))
            .unwrap();
        assert_eq!(
            representation(&heap, &Value::Object(proxy)).unwrap(),
            "mappingproxy({'p': mappingproxy({...})})"
        );
    }

    #[test]
    fn container_repr_quotes_elements_and_preserves_numeric_key_aliases() {
        let heap = Heap::new();
        let list = heap
            .list(vec![
                Value::from(1i64),
                Value::from("two"),
                Value::from(vec![255]),
            ])
            .unwrap();
        assert_eq!(
            printable(&heap, &Value::Object(list)).unwrap(),
            "[1, 'two', b'\\xff']"
        );
        assert_eq!(printable(&heap, &Value::from("two")).unwrap(), "two");
        let tuple = heap.tuple(vec![Value::Bool(true), Value::None]).unwrap();
        assert_eq!(
            printable(&heap, &Value::Object(tuple)).unwrap(),
            "(True, None)"
        );
        let singleton = heap.tuple(vec![Value::from("one")]).unwrap();
        assert_eq!(
            printable(&heap, &Value::Object(singleton)).unwrap(),
            "('one',)"
        );
        let empty = heap.tuple(vec![]).unwrap();
        assert_eq!(printable(&heap, &Value::Object(empty)).unwrap(), "()");
        let dict = heap.dict().unwrap();
        heap.dict_set(dict, Value::Bool(true), Value::from("first"))
            .unwrap();
        heap.dict_set(dict, Value::Float(1.0), Value::from("last"))
            .unwrap();
        assert_eq!(
            printable(&heap, &Value::Object(dict)).unwrap(),
            "{True: 'last'}"
        );
    }

    #[test]
    fn recursive_repr_uses_active_path_and_keeps_noncyclic_aliases() {
        let heap = Heap::new();
        let list = heap.list(vec![]).unwrap();
        heap.list_append(list, Value::Object(list)).unwrap();
        assert_eq!(printable(&heap, &Value::Object(list)).unwrap(), "[[...]]");
        let dict = heap.dict().unwrap();
        heap.dict_set(dict, Value::from("self"), Value::Object(dict))
            .unwrap();
        assert_eq!(
            printable(&heap, &Value::Object(dict)).unwrap(),
            "{'self': {...}}"
        );
        let list = heap.list(vec![]).unwrap();
        let tuple = heap.tuple(vec![Value::Object(list)]).unwrap();
        heap.list_append(list, Value::Object(tuple)).unwrap();
        assert_eq!(
            printable(&heap, &Value::Object(tuple)).unwrap(),
            "([(...)],)"
        );
        let child = heap.list(vec![Value::from("alias")]).unwrap();
        let pair = heap
            .list(vec![Value::Object(child), Value::Object(child)])
            .unwrap();
        assert_eq!(
            printable(&heap, &Value::Object(pair)).unwrap(),
            "[['alias'], ['alias']]"
        );
    }

    #[test]
    fn repr_escapes_ucd_controls_but_keeps_printable_unicode() {
        assert_eq!(unicode_repr("'"), "\"'\"");
        assert_eq!(unicode_repr("'\""), "'\\\'\"'");
        assert_eq!(
            unicode_repr("\0\u{7f}\u{85}\u{a0}\u{200b}\u{e000}\u{0378}\u{10ffff}"),
            "'\\x00\\x7f\\x85\\xa0\\u200b\\ue000\\u0378\\U0010ffff'"
        );
        assert_eq!(unicode_repr("한글 e\u{301} 😀"), "'한글 e\u{301} 😀'");
        assert_eq!(
            bytes_repr(b"'\"\\\0\t\n\r\x7f\xff"),
            "b'\\\'\"\\\\\\x00\\t\\n\\r\\x7f\\xff'"
        );
    }

    #[test]
    fn repr_is_iterative_and_preserves_default_instances_and_handle_errors() {
        let heap = Heap::new();
        let mut value = Value::None;
        for _ in 0..10_000 {
            value = Value::Object(heap.list(vec![value]).unwrap());
        }
        let text = printable(&heap, &value).unwrap();
        assert_eq!(text.len(), 20_004);
        assert!(text.starts_with("[[[["));
        assert!(text.ends_with("]]]]"));
        let class = heap
            .type_object(TypeMetadata {
                name: "Sample".into(),
                module: "tests".into(),
                bases: vec![],
            })
            .unwrap();
        let instance = heap.instance(class).unwrap();
        assert_eq!(
            printable(&heap, &Value::Object(instance)).unwrap(),
            format!("<tests.Sample object at 0x{:x}>", heap.object_address(instance).unwrap())
        );
        let foreign = Heap::new();
        assert!(matches!(
            printable(&foreign, &value),
            Err(RuntimeError::ForeignHeap { .. })
        ));
        heap.collect().unwrap();
        assert!(matches!(
            printable(&heap, &value),
            Err(RuntimeError::StaleHandle(_))
        ));
    }
}
