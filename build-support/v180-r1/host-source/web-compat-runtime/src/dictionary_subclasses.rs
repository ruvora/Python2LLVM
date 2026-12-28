//! Actual dict-subtype allocation and global lookup, sharing the native table.
use crate::*;
impl Heap {
    pub(crate) fn initialize_dictionary_subclass_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        if kind != BuiltinType::Dict {
            return Ok(());
        }
        let new = self.builtin_function(NativeFunction {
            code: dict_new,
            environment: Some(class),
            metadata: FunctionMetadata {
                name: "__new__".into(),
                qualname: "dict.__new__".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.bind_builtin_receiver(new, Value::Object(class))?;
        self.set_attr(class, "__new__", Value::Object(new))?;
        for (name, code) in [
            ("__init__", dict_init as NativeCode),
            ("__len__", dict_len),
            ("__getitem__", dict_getitem),
            ("__setitem__", dict_setitem),
            ("__delitem__", dict_delitem),
        ] {
            let method = if matches!(name, "__init__" | "__len__") {
                self.slot_wrapper_descriptor(class, name, None, code)?
            } else {
                self.method_descriptor(class, name, None, code)?
            };
            self.set_attr(class, name, Value::Object(method))?;
        }
        Ok(())
    }
    pub(crate) fn global_mapping_lookup(
        &self,
        dictionary: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<Option<Value>> {
        if self.dictionary_native_class(dictionary)?.is_none() {
            return self.dict_get(dictionary, &Value::from(name));
        }
        match get_item(self, Value::Object(dictionary), Value::from(name)) {
            Ok(v) => Ok(Some(v)),
            Err(e) if self.error_matches(&e, BuiltinType::KeyError)? => {
                if let RuntimeError::Raised(h) = e {
                    self.clear_exception(h)?;
                }
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
}
fn dict_new(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let class = call
        .varargs
        .first()
        .and_then(Value::object)
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Type))
        .ok_or_else(|| RuntimeError::TypeError("dict.__new__ requires a type argument".into()))?;
    Ok(Value::Object(heap.dictionary_subtype(class)?))
}
fn receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected dict receiver".into()))
}
fn dict_len(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "wrapper __len__() takes no keyword arguments".into(),
        ));
    }
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "expected 0 arguments, got {}",
            call.varargs.len()
        )));
    }
    Ok(Value::Int(heap.dict_len(receiver(heap, env)?)?.into()))
}

fn dict_init(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if call.varargs.len() > 1 {
        return Err(RuntimeError::TypeError(format!(
            "dict expected at most 1 argument, got {}",
            call.varargs.len()
        )));
    }
    let h = receiver(heap, env)?;
    if let Some(source) = call.varargs.first() {
        heap.dictionary_update_into(h, source.clone())?;
    }
    for (name, value) in call.varkw {
        heap.dict_set(h, Value::from(name), value)?;
    }
    Ok(Value::None)
}
fn dict_getitem(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if call.varargs.len() != 1 || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "__getitem__() takes exactly one argument".into(),
        ));
    }
    heap.dictionary_subscript(receiver(heap, env)?, call.varargs[0].clone())
}
fn dict_setitem(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if call.varargs.len() != 2 || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "__setitem__() takes exactly two arguments".into(),
        ));
    }
    heap.dict_set(
        receiver(heap, env)?,
        call.varargs[0].clone(),
        call.varargs[1].clone(),
    )?;
    Ok(Value::None)
}
fn dict_delitem(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if call.varargs.len() != 1 || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "__delitem__() takes exactly one argument".into(),
        ));
    }
    if heap
        .dict_remove(receiver(heap, env)?, &call.varargs[0])?
        .is_none()
    {
        return Err(heap.raise(heap.builtin_exception(
            BuiltinType::KeyError,
            vec![call.varargs[0].clone()],
            None,
        )?)?);
    }
    Ok(Value::None)
}
