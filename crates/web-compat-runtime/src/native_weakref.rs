//! Native `_weakref` provider. Callback dispatch uses tracing-GC boundaries;
//! ReferenceType subtypes retain native weak payloads, dictionaries and slots.
use crate::*;
fn args(call: &BoundCall, min: usize, max: usize, name: &str) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes no keyword arguments"
        )));
    }
    if call.varargs.len() < min || call.varargs.len() > max {
        return Err(RuntimeError::TypeError(format!(
            "{name} expected {} arguments, got {}",
            if min == max {
                min.to_string()
            } else {
                format!("{min} to {max}")
            },
            call.varargs.len()
        )));
    }
    Ok(())
}
fn proxy(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    args(&call, 1, 2, "proxy")?;
    let name = heap.type_metadata(heap.type_of(&call.varargs[0])?)?.name;
    let target = call.varargs[0].object().ok_or_else(|| {
        RuntimeError::TypeError(format!("cannot create weak reference to '{name}' object"))
    })?;
    heap.weak_proxy_with_callback(target, call.varargs.get(1).cloned())?.get()
}
fn count(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    args(&call, 1, 1, "_weakref.getweakrefcount")?;
    Ok(Value::Int(
        heap.weak_references_for(&call.varargs[0])?.len().into(),
    ))
}
fn references(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    args(&call, 1, 1, "_weakref.getweakrefs")?;
    Ok(Value::Object(
        heap.list(heap.weak_references_for(&call.varargs[0])?)?,
    ))
}
fn remove_dead(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    args(&call, 2, 2, "_weakref._remove_dead_weakref")?;
    let Some(dict) = call.varargs[0]
        .object()
        .filter(|d| heap.kind(*d) == Ok(ObjectKind::Dict))
    else {
        return Err(RuntimeError::TypeError(
            "_remove_dead_weakref() argument 1 must be dict".into(),
        ));
    };
    if let Some(value) = heap.dict_get(dict, &call.varargs[1])? {
        let dead = match value.object() {
            Some(h) => match heap.kind(h)? {
                ObjectKind::WeakReference => heap.weak_reference_info(h)?.cleared,
                ObjectKind::WeakProxy => heap.weak_proxy_info(h)?.reference.cleared,
                _ => return Err(RuntimeError::TypeError("not a weakref".into())),
            },
            _ => return Err(RuntimeError::TypeError("not a weakref".into())),
        };
        if dead {
            heap.dict_remove(dict, &call.varargs[1])?;
        }
    }
    Ok(Value::None)
}
pub fn initialize_weakref(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment
        .ok_or_else(|| RuntimeError::TypeError("_weakref initializer requires module".into()))?;
    for (name, kind) in [
        ("ref", BuiltinType::ReferenceType),
        ("ReferenceType", BuiltinType::ReferenceType),
        ("ProxyType", BuiltinType::ProxyType),
        ("CallableProxyType", BuiltinType::CallableProxyType),
    ] {
        let class = heap.builtin_type(kind)?;
        heap.set_attr(module, name, Value::Object(class))?;
    }
    for (name, code) in [
        ("proxy", proxy as NativeCode),
        ("getweakrefcount", count),
        ("getweakrefs", references),
        ("_remove_dead_weakref", remove_dead),
    ] {
        let function = heap.builtin_function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: name.into(),
                module: "_weakref".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        heap.bind_builtin_receiver(function, Value::Object(module))?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    Ok(Value::None)
}
pub(crate) fn weakref_definition() -> crate::modules::RegisteredModule {
    crate::modules::RegisteredModule::Native {
        spec: ModuleSpec {
            name: "_weakref".into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize_weakref,
        provenance: ModuleProvenance::default(),
    }
}
