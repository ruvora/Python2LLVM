//! Default reduction of actual ordinary instances, using real stock copyreg
//! callables. This never reconstructs arbitrary input or executes pickle data.
use super::*;

fn typename(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    Ok(heap.type_metadata(heap.type_of(value)?)?.name)
}
fn ordinary(heap: &Heap, value: &Value) -> RuntimeResult<(ObjectHandle, ObjectHandle)> {
    let handle = value
        .object()
        .filter(|handle| heap.kind(*handle) == Ok(ObjectKind::Instance))
        .ok_or(RuntimeError::Unsupported(
            "default native object reduction requires an ordinary Python instance layout",
        ))?;
    let class = heap.instance_class(handle)?;
    let object = heap.builtin_type(BuiltinType::Object)?;
    for base in heap.type_mro(class)? {
        if base != object && heap.cached_builtin_kind(base)?.is_some() {
            return Err(RuntimeError::Unsupported(
                "default reduction of native builtin payload layouts is not implemented",
            ));
        }
    }
    Ok((handle, class))
}
fn copyreg(heap: &mut Heap) -> RuntimeResult<RootGuard> {
    // CP consults the actual sys.modules value first, including explicit None.
    if let Some(module) = heap.dict_get(heap.modules_dict()?, &Value::from("copyreg"))? {
        return heap.root(module);
    }
    heap.import_module("copyreg")
}
fn call_method(
    heap: &mut Heap,
    owner: Value,
    name: &str,
    values: Vec<Value>,
) -> RuntimeResult<RootGuard> {
    let method = heap.get_attribute(owner, name)?;
    heap.call_value(
        method.get()?,
        CallArgs {
            arguments: values.into_iter().map(Argument::Positional).collect(),
        },
    )
}
fn tuple(heap: &Heap, value: &Value) -> RuntimeResult<Option<ObjectHandle>> {
    Ok(value.object().filter(|handle| {
        matches!(
            heap.kind(*handle),
            Ok(ObjectKind::Tuple
                | ObjectKind::StatResult
                | ObjectKind::SysFlags
                | ObjectKind::TimeStruct)
        )
    }))
}
fn required_tuple(heap: &Heap, value: &Value, message: &str) -> RuntimeResult<ObjectHandle> {
    if let Some(tuple) = tuple(heap, value)? {
        return Ok(tuple);
    }
    Err(RuntimeError::TypeError(format!(
        "{message}, not '{}'",
        typename(heap, value)?
    )))
}

pub(super) fn reduce_ex(heap: &mut Heap, receiver: Value, protocol: i32) -> RuntimeResult<Value> {
    let _receiver = heap.root(receiver.clone())?;
    let class = heap.type_of(&receiver)?;
    let _class = heap.root(Value::Object(class))?;
    if let Some(reducer) = heap.optional_type_attribute(receiver.clone(), "__reduce__")? {
        let _reducer = heap.root(reducer.clone())?;
        let class_reducer = heap.get_attribute(Value::Object(class), "__reduce__")?;
        let canonical = heap.get_attr(heap.builtin_type(BuiltinType::Object)?, "__reduce__")?;
        if Some(class_reducer.get()?) != canonical {
            return heap.call_value(reducer, CallArgs::default())?.get();
        }
    }
    common(heap, receiver, protocol)
}

fn common(heap: &mut Heap, receiver: Value, protocol: i32) -> RuntimeResult<Value> {
    let _receiver = heap.root(receiver.clone())?;
    let (_, class) = ordinary(heap, &receiver)?;
    if protocol < 2 {
        return Err(RuntimeError::Unsupported(
            "ordinary native object reduction for protocols below 2 is not implemented",
        ));
    }
    // Special lookup bypasses instance shadows and custom __getattribute__,
    // exactly as the __getnewargs__ protocol requires.
    let mut argument_roots = Vec::new();
    let (arguments, keywords) = if let Some(result) =
        invoke_special(heap, &receiver, "__getnewargs_ex__", &[])?
    {
        let value = result.get()?;
        let result_tuple = required_tuple(heap, &value, "__getnewargs_ex__ should return a tuple")?;
        let values = heap.tuple_items(result_tuple)?;
        if values.len() != 2 {
            return Err(RuntimeError::ValueError(format!(
                "__getnewargs_ex__ should return a tuple of length 2, not {}",
                values.len()
            )));
        }
        let args = required_tuple(
            heap,
            &values[0],
            "first item of the tuple returned by __getnewargs_ex__ must be a tuple",
        )?;
        let Some(kwargs) = values[1]
            .object()
            .filter(|handle| heap.kind(*handle) == Ok(ObjectKind::Dict))
        else {
            return Err(RuntimeError::TypeError(format!(
                "second item of the tuple returned by __getnewargs_ex__ must be a dict, not '{}'",
                typename(heap, &values[1])?
            )));
        };
        argument_roots.push(heap.root(Value::Object(args))?);
        argument_roots.push(heap.root(Value::Object(kwargs))?);
        (Some(args), Some(kwargs))
    } else if let Some(result) = invoke_special(heap, &receiver, "__getnewargs__", &[])? {
        let value = result.get()?;
        let args = required_tuple(heap, &value, "__getnewargs__ should return a tuple")?;
        argument_roots.push(heap.root(Value::Object(args))?);
        (Some(args), None)
    } else {
        (None, None)
    };
    let module = copyreg(heap)?;
    let use_keywords = keywords
        .map(|keywords| heap.dict_len(keywords))
        .transpose()?
        .unwrap_or(0)
        != 0;
    let constructor = heap.get_attribute(
        module.get()?,
        if use_keywords {
            "__newobj_ex__"
        } else {
            "__newobj__"
        },
    )?;
    let new_arguments = if use_keywords {
        heap.tuple(vec![
            Value::Object(class),
            Value::Object(arguments.expect("validated newargs")),
            Value::Object(keywords.unwrap()),
        ])?
    } else {
        let mut values = vec![Value::Object(class)];
        if let Some(arguments) = arguments {
            values.extend(heap.tuple_items(arguments)?);
        }
        heap.tuple(values)?
    };
    let _arguments = heap.root(Value::Object(new_arguments))?;
    let state = call_method(heap, receiver, "__getstate__", vec![])?;
    Ok(Value::Object(heap.tuple(vec![
        constructor.get()?,
        Value::Object(new_arguments),
        state.get()?,
        Value::None,
        Value::None,
    ])?))
}

fn no_arguments(call: &BoundCall, name: &str) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "object.{name}() takes no keyword arguments"
        )));
    }
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "object.{name}() takes no arguments ({} given)",
            call.varargs.len()
        )));
    }
    Ok(())
}
pub(super) fn reduce(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    no_arguments(&call, "__reduce__")?;
    let receiver = heap.native_method_receiver(env)?;
    common(heap, receiver, 0)
}
pub(super) fn getstate(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    no_arguments(&call, "__getstate__")?;
    let receiver = heap.native_method_receiver(env)?;
    let _receiver = heap.root(receiver.clone())?;
    let (instance, class) = ordinary(heap, &receiver)?;
    let state = if heap.type_has_instance_dictionary(class)? {
        let dictionary = heap.instance_dictionary(instance)?;
        if heap.dict_len(dictionary)? == 0 {
            Value::None
        } else {
            Value::Object(dictionary)
        }
    } else {
        Value::None
    };
    let _state = heap.root(state.clone())?;
    let slotnames = if let Some(names) = heap.get_attr(class, "__slotnames__")? {
        if names != Value::None
            && !names
                .object()
                .is_some_and(|handle| heap.kind(handle) == Ok(ObjectKind::List))
        {
            return Err(RuntimeError::TypeError(format!(
                "{}.__slotnames__ should be a list or None, not {}",
                heap.type_metadata(class)?.name,
                typename(heap, &names)?
            )));
        }
        heap.root(names)?
    } else {
        let module = copyreg(heap)?;
        let names = call_method(
            heap,
            module.get()?,
            "_slotnames",
            vec![Value::Object(class)],
        )?;
        if names.get()? != Value::None
            && !names
                .get()?
                .object()
                .is_some_and(|handle| heap.kind(handle) == Ok(ObjectKind::List))
        {
            return Err(RuntimeError::TypeError(
                "copyreg._slotnames didn't return a list or None".into(),
            ));
        }
        names
    };
    let Some(names) = slotnames.get()?.object() else {
        return Ok(state);
    };
    let length = heap.list_len(names)?;
    if length == 0 {
        return Ok(state);
    }
    let slots = heap.dict()?;
    let _slots = heap.root(Value::Object(slots))?;
    for index in 0..length {
        let name = heap.list_items(names)?[index].clone();
        let _name = heap.root(name.clone())?;
        let text = match &name {
            Value::Unicode(text) => text.clone(),
            _ if heap.native_unicode(&name)?.is_some() => {
                return Err(RuntimeError::Unsupported(
                    "default object state with non-exact native string slot names requires attribute-name identity support",
                ));
            }
            _ => {
                return Err(RuntimeError::TypeError(format!(
                    "attribute name must be string, not '{}'",
                    typename(heap, &name)?
                )));
            }
        };
        if let Some(value) = heap.optional_type_attribute(receiver.clone(), &text)? {
            heap.dict_set(slots, name, value)?;
        }
        if heap.list_len(names)? != length {
            return Err(RuntimeError::RuntimeError(
                "__slotnames__ changed size during iteration".into(),
            ));
        }
    }
    if heap.dict_len(slots)? == 0 {
        Ok(state)
    } else {
        Ok(Value::Object(
            heap.tuple(vec![state, Value::Object(slots)])?,
        ))
    }
}
