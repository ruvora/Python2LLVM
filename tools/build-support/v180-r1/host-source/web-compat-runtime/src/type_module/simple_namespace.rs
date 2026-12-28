//! The mutable namespace represented by a normal traced instance dictionary.
use crate::*;

pub(crate) const CLASS: &str = "types.SimpleNamespace";

pub(crate) fn class(heap: &Heap) -> RuntimeResult<ObjectHandle> {
    if let Some(class) = heap.cached_native_class(CLASS)? {
        return Ok(class);
    }
    let class = heap.type_object(TypeMetadata {
        name: "SimpleNamespace".into(),
        module: "types".into(),
        bases: vec![heap.builtin_type(BuiltinType::Object)?],
    })?;
    let _class = heap.root(Value::Object(class))?;
    heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type)?))?;
    heap.set_attr(class, "__module__", Value::from("types"))?;
    heap.set_attr(class, "__doc__", Value::from("A simple attribute-based namespace."))?;
    heap.set_attr(class, "__hash__", Value::None)?;
    let dict = heap.getset_descriptor(class, "__dict__", None, Some(dictionary), Some(readonly_dict))?;
    heap.set_attr(class, "__dict__", Value::Object(dict))?;
    for (name, code, doc) in [
        ("__init__", initialize as NativeCode, "Initialize self.  See help(type(self)) for accurate signature."),
        ("__repr__", repr, "Return repr(self)."),
        ("__eq__", equal, "Return self==value."),
        ("__ne__", not_equal, "Return self!=value."),
    ] {
        let slot = heap.slot_wrapper_descriptor(class, name, Some(doc), code)?;
        heap.set_attr(class, name, Value::Object(slot))?;
    }
    let reduce = heap.method_descriptor(class, "__reduce__", None, reduce)?;
    heap.set_attr(class, "__reduce__", Value::Object(reduce))?;
    heap.cache_native_class(CLASS, class)?;
    Ok(class)
}

fn receiver(heap: &Heap, environment: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(environment)?.object()
        .ok_or_else(|| RuntimeError::TypeError("expected SimpleNamespace receiver".into()))
}

fn dictionary(heap: &mut Heap, environment: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.instance_dictionary(receiver(heap, environment)?)?))
}

fn readonly_dict(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let exception = heap.builtin_exception(BuiltinType::AttributeError, vec![Value::from("readonly attribute")], None)?;
    Err(heap.raise(exception)?)
}

fn initialize(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if call.varargs.len() > 1 {
        return Err(RuntimeError::TypeError(format!(
            "SimpleNamespace expected at most 1 argument, got {}", call.varargs.len(),
        )));
    }
    let namespace = heap.instance_dictionary(receiver(heap, environment)?)?;
    if let Some(source) = call.varargs.first() {
        let additions = heap.dict()?;
        let _additions = heap.root(Value::Object(additions))?;
        heap.dictionary_update_into(additions, source.clone())?;
        let items = heap.dict_items(additions)?;
        for (key, _) in &items {
            if heap.native_unicode(key)?.is_none() {
                return Err(RuntimeError::TypeError("keywords must be strings".into()));
            }
        }
        for (key, value) in items {
            heap.dict_set(namespace, key, value)?;
        }
    }
    for (name, value) in call.varkw {
        heap.dict_set(namespace, Value::from(name), value)?;
    }
    Ok(Value::None)
}

fn check_no_arguments(call: &BoundCall, name: &str) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!("{name}() takes no keyword arguments")));
    }
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(format!("{name}() takes no arguments ({} given)", call.varargs.len())));
    }
    Ok(())
}

fn repr(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    check_no_arguments(&call, "__repr__")?;
    let handle = receiver(heap, environment)?;
    let class = heap.instance_class(handle)?;
    let name = if heap.cached_native_class(CLASS)? == Some(class) {
        "namespace".to_owned()
    } else {
        heap.type_metadata(class)?.name
    };
    let Some(_guard) = heap.begin_mapping_repr(3, handle)? else {
        return Ok(Value::from(format!("{name}(...)")));
    };
    let dictionary = heap.instance_dictionary(handle)?;
    let _dictionary = heap.root(Value::Object(dictionary))?;
    let mut keys = Vec::new();
    for (key, _) in heap.dict_items(dictionary)? {
        if let Some(name) = heap.native_unicode(&key)? && !name.is_empty() {
            keys.push((heap.root(key)?, name));
        }
    }
    let mut fields = Vec::with_capacity(keys.len());
    for (key, name) in keys {
        if let Some(value) = heap.dict_get(dictionary, &key.get()?)? {
            let value = representation_value(heap, &value)?;
            fields.push(format!("{name}={value}"));
        }
    }
    Ok(Value::from(format!("{name}({})", fields.join(", "))))
}

fn compare(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall, operation: Comparison) -> RuntimeResult<Value> {
    let [other] = call.varargs.as_slice() else {
        return Err(RuntimeError::TypeError(format!("expected 1 argument, got {}", call.varargs.len())));
    };
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError("namespace comparison accepts no keyword arguments".into()));
    }
    let class = heap.cached_native_class(CLASS)?.expect("native SimpleNamespace class");
    if !heap.is_subclass(heap.type_of(other)?, class)? {
        return Ok(Value::NotImplemented);
    }
    let other = other.object().expect("native SimpleNamespace instance");
    compare_values(
        heap,
        Value::Object(heap.instance_dictionary(receiver(heap, environment)?)?),
        Value::Object(heap.instance_dictionary(other)?),
        operation,
    )
}

fn equal(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    compare(heap, environment, call, Comparison::Equal)
}

fn not_equal(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    compare(heap, environment, call, Comparison::NotEqual)
}

fn reduce(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    check_no_arguments(&call, "__reduce__")?;
    let handle = receiver(heap, environment)?;
    let arguments = heap.root(Value::Object(heap.tuple(Vec::new())?))?;
    let values = vec![
        Value::Object(heap.instance_class(handle)?),
        arguments.get()?,
        Value::Object(heap.instance_dictionary(handle)?),
    ];
    Ok(Value::Object(heap.tuple(values)?))
}
