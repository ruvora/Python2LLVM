//! Actual mutable native list storage with subtype dictionaries and named slots.
use crate::*;
use num_traits::ToPrimitive;
impl Heap {
    pub(crate) fn list_slot_is_canonical(&self, value: &Value, name: &str) -> RuntimeResult<bool> {
        let Some(h) = value
            .object()
            .filter(|h| self.kind(*h) == Ok(ObjectKind::List))
        else {
            return Ok(false);
        };
        let Some(class) = self.list_native_class(h)? else {
            return Ok(false);
        };
        let base = self.builtin_type(BuiltinType::List)?;
        let original = self.get_attr(base, name)?;
        Ok(original.is_some() && self.lookup_type_attr(class, name)? == original)
    }
    pub(crate) fn list_attribute(
        &mut self,
        h: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let _root = self.root(Value::Object(h))?;
        let class = self
            .list_native_class(h)?
            .unwrap_or(self.builtin_type(BuiltinType::List)?);
        let candidate = self.lookup_type_attr(class, name)?;
        if let Some(d) = &candidate {
            if self.has_get(d)? && self.is_data(d)? {
                return self.descriptor_get(d.clone(), Some(Value::Object(h)), class);
            }
        }
        if name == "__class__" && candidate.is_none() {
            return self.root(Value::Object(class));
        }
        if let Some(dict) = self.list_dictionary(h)? {
            if let Some(value) = self.dict_get(dict, &Value::from(name))? {
                return self.root(value);
            }
        }
        if let Some(d) = candidate {
            return self.descriptor_get(d, Some(Value::Object(h)), class);
        }
        Err(RuntimeError::AttributeMissing {
            object: h,
            name: name.into(),
        })
    }
    pub(crate) fn mutate_list_attribute(
        &self,
        h: ObjectHandle,
        name: &str,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        let _root = self.root(Value::Object(h))?;
        let _value = value.as_ref().map(|v| self.root(v.clone())).transpose()?;
        let class = self
            .list_native_class(h)?
            .unwrap_or(self.builtin_type(BuiltinType::List)?);
        let candidate = self.lookup_type_attr(class, name)?;
        if let Some(d) = &candidate {
            if self.is_data(d)? {
                return self.assign_native_descriptor(d.clone(), Value::Object(h), value);
            }
        }
        if name == "__class__" {
            return self.reject_object_attribute_mutation(h, name);
        }
        if let Some(dict) = self.list_dictionary(h)? {
            if let Some(value) = value {
                return self.dict_set(dict, Value::from(name), value);
            }
            if self.dict_remove(dict, &Value::from(name))?.is_some() {
                return Ok(());
            }
        }
        if candidate.is_some() {
            return Err(self.raise(self.builtin_exception(
                BuiltinType::AttributeError,
                vec![Value::from(format!(
                    "'{}' object attribute '{name}' is read-only",
                    self.type_metadata(class)?.name
                ))],
                None,
            )?)?);
        }
        Err(RuntimeError::AttributeMissing {
            object: h,
            name: name.into(),
        })
    }
    pub(crate) fn list_extend_native(&self, h: ObjectHandle, source: Value) -> RuntimeResult<()> {
        let _roots = [self.root(Value::Object(h))?, self.root(source.clone())?];
        if source.object() == Some(h) {
            for value in self.list_items(h)? {
                self.list_append(h, value)?;
            }
            return Ok(());
        }
        if let Some(source_h) = source.object() {
            let values = match self.kind(source_h)? {
                ObjectKind::List if self.list_native_class(source_h)?.is_none() => {
                    Some(self.list_items(source_h)?)
                }
                ObjectKind::Tuple if self.tuple_native_class(source_h)?.is_none() => {
                    Some(self.tuple_items(source_h)?)
                }
                _ => None,
            };
            if let Some(values) = values {
                for value in values {
                    self.list_append(h, value)?;
                }
                return Ok(());
            }
        }
        let iterator = get_iterator(self, source.clone())?;
        native_operator_call(self, "length_hint", &[source])?;
        while let Some(value) =
            self.native_host_scope(|heap| iterator_next(heap, &iterator.get()?))?
        {
            self.native_host_scope(|_| self.list_append(h, value.get()?))?;
        }
        Ok(())
    }
    pub(crate) fn initialize_list_subclass_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        if kind != BuiltinType::List {
            return Ok(());
        }
        let new = self.builtin_function(NativeFunction {
            code: list_new,
            environment: None,
            metadata: FunctionMetadata {
                name: "__new__".into(),
                qualname: "list.__new__".into(),
                module: "builtins".into(),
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
        self.set_attr(class, "__hash__", Value::None)?;
        for (name, code) in [
            ("__init__", list_init as NativeCode),
            ("__len__", list_len),
            ("__iter__", list_iter),
            ("__getitem__", list_getitem),
            ("__setitem__", list_setitem),
            ("__delitem__", list_delitem),
            ("__repr__", list_repr),
            ("__contains__", list_contains),
            ("__add__", list_add),
            ("__mul__", list_mul),
            ("__rmul__", list_mul),
            ("__iadd__", list_iadd),
            ("__imul__", list_imul),
            ("__eq__", list_eq),
            ("__ne__", list_ne),
            ("__lt__", list_lt),
            ("__le__", list_le),
            ("__gt__", list_gt),
            ("__ge__", list_ge),
        ] {
            let d = self.slot_wrapper_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(d))?;
        }
        Ok(())
    }
    pub(crate) fn list_initialize(
        &self,
        h: ObjectHandle,
        source: Option<Value>,
    ) -> RuntimeResult<()> {
        let _root = self.root(Value::Object(h))?;
        let _source = source.as_ref().map(|s| self.root(s.clone())).transpose()?;
        self.list_replace(h, vec![])?;
        if let Some(source) = source {
            self.list_extend_native(h, source)?;
        }
        Ok(())
    }
}
fn receiver(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: &BoundCall,
    count: usize,
) -> RuntimeResult<ObjectHandle> {
    if call.varargs.len() != count || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "invalid list descriptor arguments".into(),
        ));
    }
    let h = heap
        .native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected list receiver".into()))?;
    if heap.kind(h)? != ObjectKind::List {
        return Err(RuntimeError::TypeError("expected list receiver".into()));
    }
    Ok(h)
}
fn list_new(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let Some(value) = call.varargs.first() else {
        return Err(RuntimeError::TypeError(
            "list.__new__(): not enough arguments".into(),
        ));
    };
    let Some(class) = value
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Type))
    else {
        return Err(RuntimeError::TypeError(format!(
            "list.__new__(X): X is not a type object ({})",
            heap.type_metadata(heap.type_of(value)?)?.name
        )));
    };
    heap.list_subtype(class, vec![]).map(Value::Object)
}
fn list_init(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "list() takes no keyword arguments".into(),
        ));
    }
    if call.varargs.len() > 1 {
        return Err(RuntimeError::TypeError(format!(
            "list expected at most 1 argument, got {}",
            call.varargs.len()
        )));
    }
    let h = heap
        .native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected list receiver".into()))?;
    heap.list_initialize(h, call.varargs.first().cloned())?;
    Ok(Value::None)
}
fn list_len(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Int(
        heap.list_len(receiver(heap, env, &call, 0)?)?.into(),
    ))
}
fn list_iter(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 0)?;
    Ok(Value::Object(heap.native_iterator(
        crate::iterators::IteratorState {
            source: Some(Value::Object(h)),
            index: 0,
            kind: crate::iterators::IteratorKind::List,
        },
    )?))
}
fn index(heap: &Heap, value: &Value, length: usize) -> RuntimeResult<usize> {
    let Value::Int(mut n) = native_operator_index(heap, value)? else {
        unreachable!()
    };
    if n.to_isize().is_none() {
        return Err(RuntimeError::IndexError(
            "cannot fit 'int' into an index-sized integer".into(),
        ));
    }
    if n < 0.into() {
        n += length;
    }
    n.to_usize()
        .filter(|n| *n < length)
        .ok_or_else(|| RuntimeError::IndexError("list index out of range".into()))
}
fn list_getitem(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    if let Some([start, stop, step]) = crate::slice_objects::item_parts(heap, &call.varargs[0])? {
        return crate::access::get_slice_impl(heap, Value::Object(h), Some(start), Some(stop), Some(step), true);
    }
    let index_value = native_operator_index(heap, &call.varargs[0])?;
    let position = index(heap, &index_value, heap.list_len(h)?)?;
    heap.list_item_at(h, position)?.ok_or_else(|| RuntimeError::IndexError("list index out of range".into()))
}
fn list_setitem(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 2)?;
    if let Some([start, stop, step]) = crate::slice_objects::item_parts(heap, &call.varargs[0])? {
        crate::slices::set_slice_impl(heap, Value::Object(h), Some(start), Some(stop), Some(step), call.varargs[1].clone(), Some(h))?;
        return Ok(Value::None);
    }
    let index_value = native_operator_index(heap, &call.varargs[0])?;
    let i = index(heap, &index_value, heap.list_len(h)?).map_err(|e| match e {
        RuntimeError::IndexError(_) => {
            RuntimeError::IndexError("list assignment index out of range".into())
        }
        e => e,
    })?;
    heap.list_set(h, i, call.varargs[1].clone())?;
    Ok(Value::None)
}
fn list_delitem(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    if let Some([start, stop, step]) = crate::slice_objects::item_parts(heap, &call.varargs[0])? {
        crate::slices::delete_slice_impl(heap, Value::Object(h), Some(start), Some(stop), Some(step), Some(h))?;
        return Ok(Value::None);
    }
    let index_value = native_operator_index(heap, &call.varargs[0])?;
    let i = index(heap, &index_value, heap.list_len(h)?).map_err(|e| match e {
        RuntimeError::IndexError(_) => {
            RuntimeError::IndexError("list assignment index out of range".into())
        }
        e => e,
    })?;
    heap.list_remove_at(h, i)?;
    Ok(Value::None)
}
fn list_repr(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 0)?;
    crate::ops::list_representation(heap, h).map(Value::from)
}
fn list_contains(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    let target = &call.varargs[0];
    let mut index = 0;
    loop {
        let value = heap.native_host_scope(|heap| {
            heap.list_item_at(h, index)?
                .map(|v| heap.root(v))
                .transpose()
        })?;
        let Some(value) = value else {
            return Ok(Value::Bool(false));
        };
        let equal = heap.native_host_scope(|heap| {
            let value = value.get()?;
            if value.object().is_some() && value.object() == target.object() {
                return Ok(true);
            }
            truthy(
                heap,
                &compare_values(heap, value, target.clone(), Comparison::Equal)?,
            )
        })?;
        if equal {
            return Ok(Value::Bool(true));
        }
        index += 1;
    }
}
fn list_add(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    let other = &call.varargs[0];
    let Some(other) = other
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::List))
    else {
        return Err(RuntimeError::TypeError(format!(
            "can only concatenate list (not \"{}\") to list",
            heap.type_metadata(heap.type_of(other)?)?.name
        )));
    };
    let mut values = heap.list_items(h)?;
    values.extend(heap.list_items(other)?);
    heap.list(values).map(Value::Object)
}
fn repeated(heap: &Heap, h: ObjectHandle, count: &Value) -> RuntimeResult<Vec<Value>> {
    let Value::Int(n) = native_operator_index(heap, count)? else {
        unreachable!()
    };
    let n = n
        .to_isize()
        .ok_or_else(|| {
            RuntimeError::OverflowError("cannot fit 'int' into an index-sized integer".into())
        })?
        .max(0) as usize;
    let values = heap.list_items(h)?;
    let len = values
        .len()
        .checked_mul(n)
        .filter(|n| *n <= isize::MAX as usize)
        .ok_or_else(|| RuntimeError::OverflowError("repeated list is too long".into()))?;
    let mut result = Vec::new();
    result.try_reserve_exact(len).map_err(|_| {
        RuntimeError::Unsupported("native repeated list allocation exceeds available memory")
    })?;
    result.extend(values.iter().cycle().take(len).cloned());
    Ok(result)
}
fn list_mul(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    let values = repeated(heap, h, &call.varargs[0])?;
    heap.list(values).map(Value::Object)
}
fn list_iadd(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    heap.list_extend_native(h, call.varargs[0].clone())?;
    Ok(Value::Object(h))
}
fn list_imul(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    let values = repeated(heap, h, &call.varargs[0])?;
    heap.list_replace(h, values)?;
    Ok(Value::Object(h))
}
fn list_compare(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    op: Comparison,
) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    let Some(other) = call.varargs[0]
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::List))
    else {
        return Ok(Value::NotImplemented);
    };
    if h == other {
        return Ok(Value::Bool(matches!(
            op,
            Comparison::Equal | Comparison::LessEqual | Comparison::GreaterEqual
        )));
    }
    let a = heap.root(Value::Object(heap.list(heap.list_items(h)?)?))?;
    let b = heap.root(Value::Object(heap.list(heap.list_items(other)?)?))?;
    compare_values(heap, a.get()?, b.get()?, op)
}
macro_rules! compare{($($name:ident=>$op:ident),*)=>{$(fn $name(heap:&mut Heap,env:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{list_compare(heap,env,call,Comparison::$op)})*};}
compare!(list_eq=>Equal,list_ne=>NotEqual,list_lt=>Less,list_le=>LessEqual,list_gt=>Greater,list_ge=>GreaterEqual);
