use crate::*;
use num_bigint::BigInt;
use num_traits::{Signed, ToPrimitive};

macro_rules! callback {($($name:ident),* $(,)?)=>{$(pub(super) fn $name(heap:&mut Heap,environment:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{run(heap,environment,call,stringify!($name))})*};}
callback!(
    append, extend, insert, pop, remove, clear, copy, reverse, count, index, get, setdefault,
    popitem, update
);
fn integer(heap: &Heap, value: &Value, clamp: bool) -> RuntimeResult<isize> {
    let value = match value {
        Value::Int(value) => value.clone(),
        Value::Bool(value) => u8::from(*value).into(),
        _ => {
            let Some(result) = invoke_special(heap, value, "__index__", &[])? else {
                return Err(RuntimeError::TypeError(format!(
                    "'{}' object cannot be interpreted as an integer",
                    heap.type_metadata(heap.type_of(value)?)?.name
                )));
            };
            match result.get()? {
                Value::Int(value) => value,
                Value::Bool(value) => u8::from(value).into(),
                other => {
                    return Err(RuntimeError::TypeError(format!(
                        "__index__ returned non-int (type {})",
                        heap.type_metadata(heap.type_of(&other)?)?.name
                    )));
                }
            }
        }
    };
    value
        .to_isize()
        .or_else(|| {
            clamp.then_some(if value.is_negative() {
                isize::MIN
            } else {
                isize::MAX
            })
        })
        .ok_or_else(|| {
            RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into())
        })
}
fn equal(heap: &Heap, left: Value, right: Value) -> RuntimeResult<bool> {
    let _left = heap.root(left.clone())?;
    if left.object().is_some() && left.object() == right.object() {
        return Ok(true);
    }
    truthy(heap, &compare_values(heap, left, right, Comparison::Equal)?)
}
fn keyerror(heap: &Heap, key: Value) -> RuntimeResult<RuntimeError> {
    let exception = heap.builtin_exception(BuiltinType::KeyError, vec![key], None)?;
    heap.raise(exception)
}
fn arity(
    call: &BoundCall,
    qualified: &str,
    name: &str,
    min: usize,
    max: usize,
    exactly_one: bool,
) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{qualified}() takes no keyword arguments"
        )));
    }
    let count = call.varargs.len();
    if count >= min && count <= max {
        return Ok(());
    }
    let message = if exactly_one {
        format!("{qualified}() takes exactly one argument ({count} given)")
    } else if max == 0 {
        format!("{qualified}() takes no arguments ({count} given)")
    } else if min == max {
        format!("{name} expected {min} arguments, got {count}")
    } else if count < min {
        format!(
            "{name} expected at least {min} argument{}, got {count}",
            if min == 1 { "" } else { "s" }
        )
    } else {
        format!(
            "{name} expected at most {max} argument{}, got {count}",
            if max == 1 { "" } else { "s" }
        )
    };
    Err(RuntimeError::TypeError(message))
}
fn run(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
    name: &str,
) -> RuntimeResult<Value> {
    let receiver = heap.native_method_receiver(environment)?;
    let handle = receiver.object().unwrap();
    let kind = heap.kind(handle)?;
    let typename = match kind {
        ObjectKind::List => "list",
        ObjectKind::Dict => "dict",
        ObjectKind::Tuple|ObjectKind::StatResult|ObjectKind::SysFlags|ObjectKind::TimeStruct => "tuple",
        _ => {
            return Err(RuntimeError::TypeError(
                "invalid container method receiver".into(),
            ));
        }
    };
    let qualified = format!("{typename}.{name}");
    if kind == ObjectKind::Dict {
        if name == "update" {
            if call.varargs.len() > 1 {
                return Err(RuntimeError::TypeError(format!(
                    "update expected at most 1 argument, got {}",
                    call.varargs.len()
                )));
            }
            if let Some(source) = call.varargs.first() {
                heap.dictionary_update_into(handle, source.clone())?;
            }
            for (key, value) in call.varkw {
                heap.dict_set(handle, Value::from(key), value)?;
            }
            return Ok(Value::None);
        }
        match name {
            "get" | "setdefault" => {
                arity(&call, &qualified, name, 1, 2, false)?;
                let key = &call.varargs[0];
                let found = heap.dict_get(handle, key)?;
                if let Some(value) = found {
                    return Ok(value);
                }
                let default = call.varargs.get(1).cloned().unwrap_or(Value::None);
                if name == "setdefault" {
                    heap.dict_set(handle, key.clone(), default.clone())?;
                }
                return Ok(default);
            }
            "pop" => {
                arity(&call, &qualified, name, 1, 2, false)?;
                let key = &call.varargs[0];
                if let Some(value) = heap.dict_remove(handle, key)? {
                    return Ok(value);
                }
                return call.varargs.get(1).cloned().map(Ok)
                    .unwrap_or_else(|| Err(keyerror(heap, key.clone())?));
            }
            "popitem" => {
                arity(&call, &qualified, name, 0, 0, false)?;
                let Some((key, value)) = heap.dictionary_popitem(handle)? else {
                    return Err(keyerror(
                        heap,
                        Value::from("popitem(): dictionary is empty"),
                    )?);
                };
                let _roots = [heap.root(key.clone())?, heap.root(value.clone())?];
                return Ok(Value::Object(heap.tuple(vec![key, value])?));
            }
            "clear" => {
                arity(&call, &qualified, name, 0, 0, false)?;
                for (key, _) in heap.dict_items(handle)? {
                    heap.dict_remove(handle, &key)?;
                }
                return Ok(Value::None);
            }
            "copy" => {
                arity(&call, &qualified, name, 0, 0, false)?;
                let result = heap.dict()?;
                let _result = heap.root(Value::Object(result))?;
                for (key, value) in heap.dict_items(handle)? {
                    heap.dict_set(result, key, value)?;
                }
                return Ok(Value::Object(result));
            }
            _ => {
                return Err(RuntimeError::Unsupported(
                    "dictionary method is not implemented",
                ));
            }
        }
    }
    match name {
        "append" => {
            arity(&call, &qualified, name, 1, 1, true)?;
            heap.list_append(handle, call.varargs[0].clone())?;
        }
        "extend" => {
            arity(&call, &qualified, name, 1, 1, true)?;
            heap.list_extend_native(handle,call.varargs[0].clone())?;
        }
        "insert" => {
            arity(&call, &qualified, name, 2, 2, false)?;
            let mut index = integer(heap, &call.varargs[0], false)?;
            let len = heap.list_len(handle)? as isize;
            if index < 0 {
                index = index.saturating_add(len).max(0);
            }
            let index = index.min(len) as usize;
            heap.list_insert_at(handle, index, call.varargs[1].clone())?;
        }
        "pop" => {
            arity(&call, &qualified, name, 0, 1, false)?;
            let index = match call.varargs.first() {
                Some(value) => integer(heap, value, false)?,
                None => -1,
            };
            let len = heap.list_len(handle)? as isize;
            if len == 0 {
                return Err(RuntimeError::IndexError("pop from empty list".into()));
            }
            let index = if index < 0 {
                index.saturating_add(len)
            } else {
                index
            };
            if index < 0 || index >= len {
                return Err(RuntimeError::IndexError("pop index out of range".into()));
            }
            return heap.list_remove_at(handle, index as usize)?
                .ok_or_else(|| RuntimeError::IndexError("pop index out of range".into()));
        }
        "clear" => {
            arity(&call, &qualified, name, 0, 0, false)?;
            heap.list_replace(handle, vec![])?;
        }
        "copy" => {
            arity(&call, &qualified, name, 0, 0, false)?;
            return Ok(Value::Object(heap.list(heap.list_items(handle)?)?));
        }
        "reverse" => {
            arity(&call, &qualified, name, 0, 0, false)?;
            heap.list_reverse_in_place(handle)?;
        }
        "count" | "index" | "remove" => {
            arity(
                &call,
                &qualified,
                name,
                1,
                if name == "index" { 3 } else { 1 },
                name != "index",
            )?;
            let mut position = if name == "index" && call.varargs.len() > 1 {
                integer(heap, &call.varargs[1], true)?
            } else {
                0
            };
            let mut end = if name == "index" && call.varargs.len() > 2 {
                integer(heap, &call.varargs[2], true)?
            } else {
                isize::MAX
            };
            let list = kind == ObjectKind::List;
            if position < 0 || end < 0 {
                let len = if list { heap.list_len(handle)? } else { heap.tuple_len(handle)? } as isize;
                if position < 0 { position = position.saturating_add(len).max(0); }
                if end < 0 { end = end.saturating_add(len).max(0); }
            }
            let mut count = 0usize;
            while position < end {
                let current = if list {
                    heap.list_item_at(handle, position as usize)?
                } else {
                    heap.tuple_item_at(handle, position as usize)?
                };
                let Some(value) = current else {
                    break;
                };
                if equal(heap, value, call.varargs[0].clone())? {
                    if name == "index" {
                        return Ok(Value::from(position as i64));
                    }
                    if name == "remove" {
                        heap.list_remove_at(handle, position as usize)?;
                        return Ok(Value::None);
                    }
                    count += 1;
                }
                position += 1;
            }
            if name == "count" {
                return Ok(Value::Int(BigInt::from(count)));
            }
            return Err(RuntimeError::ValueError(if name == "remove" {
                "list.remove(x): x not in list".into()
            } else if kind == ObjectKind::Tuple {
                "tuple.index(x): x not in tuple".into()
            } else {
                "list.index(x): x not in list".into()
            }));
        }
        _ => {
            return Err(RuntimeError::Unsupported(
                "native container method is not implemented",
            ));
        }
    }
    Ok(Value::None)
}
