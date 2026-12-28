//! Native tuple subtype values retain the actual immutable tuple payload.
use crate::*;
use num_traits::ToPrimitive;

impl Heap {
    pub(crate) fn tuple_slot_is_canonical(
        &self,
        receiver: &Value,
        name: &str,
    ) -> RuntimeResult<bool> {
        let Some(h) = receiver
            .object()
            .filter(|h| self.kind(*h) == Ok(ObjectKind::Tuple))
        else {
            return Ok(false);
        };
        let Some(class) = self.tuple_native_class(h)? else {
            return Ok(false);
        };
        let base = self.builtin_type(BuiltinType::Tuple)?;
        let original = self.get_attr(base, name)?;
        Ok(original.is_some() && self.lookup_type_attr(class, name)? == original)
    }
    pub(crate) fn tuple_attribute(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let _root = self.root(Value::Object(handle))?;
        let class = self
            .tuple_native_class(handle)?
            .unwrap_or(self.builtin_type(BuiltinType::Tuple)?);
        let candidate = self.lookup_type_attr(class, name)?;
        if let Some(value) = &candidate {
            if self.has_get(value)? && self.is_data(value)? {
                return self.descriptor_get(value.clone(), Some(Value::Object(handle)), class);
            }
        }
        if name == "__class__" && candidate.is_none() {
            return self.root(Value::Object(class));
        }
        if let Some(dict) = self.tuple_dictionary(handle)? {
            if let Some(value) = self.dict_get(dict, &Value::from(name))? {
                return self.root(value);
            }
        }
        if let Some(candidate) = candidate {
            return self.descriptor_get(candidate, Some(Value::Object(handle)), class);
        }
        Err(RuntimeError::AttributeMissing {
            object: handle,
            name: name.into(),
        })
    }
    pub(crate) fn mutate_tuple_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        let _root = self.root(Value::Object(handle))?;
        let _value = value.as_ref().map(|v| self.root(v.clone())).transpose()?;
        let class = self
            .tuple_native_class(handle)?
            .unwrap_or(self.builtin_type(BuiltinType::Tuple)?);
        let candidate = self.lookup_type_attr(class, name)?;
        if let Some(descriptor) = &candidate {
            if self.is_data(descriptor)? {
                return self.assign_native_descriptor(
                    descriptor.clone(),
                    Value::Object(handle),
                    value,
                );
            }
        }
        if name == "__class__" {
            return self.reject_object_attribute_mutation(handle, name);
        }
        if let Some(dict) = self.tuple_dictionary(handle)? {
            if let Some(value) = value {
                return self.dict_set(dict, Value::from(name), value);
            }
            if self.dict_remove(dict, &Value::from(name))?.is_some() {
                return Ok(());
            }
        }
        if candidate.is_some() {
            let error = self.builtin_exception(
                BuiltinType::AttributeError,
                vec![Value::from(format!(
                    "'{}' object attribute '{name}' is read-only",
                    self.type_metadata(class)?.name
                ))],
                None,
            )?;
            return Err(self.raise(error)?);
        }
        Err(RuntimeError::AttributeMissing {
            object: handle,
            name: name.into(),
        })
    }
    pub(crate) fn tuple_key_semantics(
        &self,
        handle: ObjectHandle,
        operation: &str,
    ) -> RuntimeResult<()> {
        if self.kind(handle)? != ObjectKind::Tuple {
            return Ok(());
        }
        let Some(class) = self.tuple_native_class(handle)? else {
            return Ok(());
        };
        let base = self.builtin_type(BuiltinType::Tuple)?;
        let hash = self.lookup_type_attr(class, "__hash__")?;
        if hash == Some(Value::None) {
            return Err(RuntimeError::TypeError(format!(
                "cannot use '{name}' as a {operation} (unhashable type: '{name}')",
                name = self.type_metadata(class)?.name
            )));
        }
        for name in ["__hash__", "__eq__"] {
            if self.lookup_type_attr(class, name)? != self.get_attr(base, name)? {
                return Err(RuntimeError::Unsupported(
                    "custom tuple subtype hashing/equality in native tables is not implemented",
                ));
            }
        }
        Ok(())
    }
    pub(crate) fn initialize_tuple_subclass_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        if kind != BuiltinType::Tuple {
            return Ok(());
        }
        let new = self.builtin_function(NativeFunction {
            code: tuple_new,
            environment: None,
            metadata: FunctionMetadata {
                name: "__new__".into(),
                qualname: "tuple.__new__".into(),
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
        for (name, code) in [
            ("__len__", tuple_len as NativeCode),
            ("__iter__", tuple_iter),
            ("__getitem__", tuple_getitem),
            ("__repr__", tuple_repr),
            ("__add__", tuple_add),
            ("__mul__", tuple_mul),
            ("__rmul__", tuple_mul),
            ("__contains__", tuple_contains),
            ("__eq__", tuple_eq),
            ("__ne__", tuple_ne),
            ("__lt__", tuple_lt),
            ("__le__", tuple_le),
            ("__gt__", tuple_gt),
            ("__ge__", tuple_ge),
        ] {
            let method = self.slot_wrapper_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(method))?;
        }
        Ok(())
    }
    pub(crate) fn tuple_raw_slice(
        &self,
        h: ObjectHandle,
        start: Option<Value>,
        stop: Option<Value>,
        step: Option<Value>,
    ) -> RuntimeResult<Value> {
        crate::access::get_slice_impl(self, Value::Object(h), start, stop, step, true)
    }
    pub(crate) fn tuple_construct(
        &self,
        class: ObjectHandle,
        iterable: Option<Value>,
    ) -> RuntimeResult<Value> {
        let _class = self.root(Value::Object(class))?;
        let _source = iterable
            .as_ref()
            .map(|v| self.root(v.clone()))
            .transpose()?;
        let mut values = Vec::new();
        if let Some(source) = iterable {
            if class == self.builtin_type(BuiltinType::Tuple)? {
                if let Some(h) = source
                    .object()
                    .filter(|h| self.kind(*h) == Ok(ObjectKind::Tuple))
                {
                    if self.tuple_native_class(h)?.is_none() {
                        return Ok(source);
                    }
                }
            }
            let iterator = get_iterator(self, source.clone())?;
            let mut roots = Vec::new();
            while let Some(value) = iterator_next(self, &iterator.get()?)? {
                let v = value.get()?;
                roots.push(self.root(v.clone())?);
                values.push(v);
            }
            return self.tuple_subtype(class, values).map(Value::Object);
        }
        self.tuple_subtype(class, values).map(Value::Object)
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
            "invalid tuple descriptor arguments".into(),
        ));
    }
    let h = heap
        .native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected tuple receiver".into()))?;
    if !matches!(heap.kind(h)?,ObjectKind::Tuple|ObjectKind::StatResult|ObjectKind::SysFlags|ObjectKind::TimeStruct) {
        return Err(RuntimeError::TypeError("expected tuple receiver".into()));
    }
    Ok(h)
}
fn raw_copy(heap: &Heap, h: ObjectHandle) -> RuntimeResult<RootGuard> {
    heap.root(Value::Object(heap.tuple(heap.tuple_items(h)?)?))
}
fn tuple_new(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let Some(value) = call.varargs.first() else {
        return Err(RuntimeError::TypeError(
            "tuple.__new__(): not enough arguments".into(),
        ));
    };
    let Some(class) = value
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Type))
    else {
        return Err(RuntimeError::TypeError(format!(
            "tuple.__new__(X): X is not a type object ({})",
            heap.type_metadata(heap.type_of(value)?)?.name
        )));
    };
    let tuple = heap.builtin_type(BuiltinType::Tuple)?;
    if !heap.is_subclass(class, tuple)? {
        return Err(RuntimeError::TypeError(format!(
            "tuple.__new__({}): {} is not a subtype of tuple",
            heap.type_metadata(class)?.name,
            heap.type_metadata(class)?.name
        )));
    }
    if class != tuple {
        for name in ["_thread._ExceptHookArgs", crate::native_sys_hash_info::CLASS] {
            if heap.cached_native_class(name)? == Some(class) {
                return Err(RuntimeError::TypeError(format!(
                    "tuple.__new__({name}) is not safe, use {name}.__new__()"
                )));
            }
        }
    }
    if !call.varkw.is_empty() {
        let object = heap.builtin_type(BuiltinType::Object)?;
        if class == tuple
            || heap.lookup_type_attr(class, "__init__")? == heap.get_attr(object, "__init__")?
        {
            return Err(RuntimeError::TypeError(
                "tuple() takes no keyword arguments".into(),
            ));
        }
    }
    if call.varargs.len() > 2 {
        return Err(RuntimeError::TypeError(format!(
            "tuple expected at most 1 argument, got {}",
            call.varargs.len() - 1
        )));
    }
    heap.tuple_construct(class, call.varargs.get(1).cloned())
}
fn tuple_len(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Int(
        heap.tuple_len(receiver(heap, env, &call, 0)?)?.into(),
    ))
}
fn tuple_iter(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 0)?;
    Ok(Value::Object(heap.native_iterator(
        crate::iterators::IteratorState {
            source: Some(Value::Object(h)),
            index: 0,
            kind: crate::iterators::IteratorKind::Tuple,
        },
    )?))
}
fn tuple_getitem(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    let index = &call.varargs[0];
    if let Some([start, stop, step]) = crate::slice_objects::item_parts(heap, index)? {
        return heap.tuple_raw_slice(h, Some(start), Some(stop), Some(step));
    }
    crate::access::sequence_index_item(heap, h, index, false)
}
fn tuple_repr(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 0)?;
    crate::ops::tuple_representation(heap, h).map(Value::from)
}
fn tuple_add(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    let other = &call.varargs[0];
    if !other.object().is_some_and(|h| {
        matches!(
            heap.kind(h),
            Ok(ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct)
        )
    }) {
        return Err(RuntimeError::TypeError(format!(
            "can only concatenate tuple (not \"{}\") to tuple",
            heap.type_metadata(heap.type_of(other)?)?.name
        )));
    }
    let mut values = heap.tuple_items(h)?;
    values.extend(heap.tuple_items(other.object().unwrap())?);
    Ok(Value::Object(heap.tuple(values)?))
}
fn tuple_mul(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    let Value::Int(count) = native_operator_index(heap, &call.varargs[0])? else {
        unreachable!()
    };
    let count = count
        .to_isize()
        .ok_or_else(|| {
            RuntimeError::OverflowError("cannot fit 'int' into an index-sized integer".into())
        })?
        .max(0) as usize;
    if count == 1 && heap.tuple_native_class(h)?.is_none() {
        return Ok(Value::Object(h));
    }
    let values = heap.tuple_items(h)?;
    let len = values
        .len()
        .checked_mul(count)
        .filter(|n| *n <= isize::MAX as usize)
        .ok_or_else(|| RuntimeError::OverflowError("repeated tuple is too long".into()))?;
    let mut result = Vec::new();
    result.try_reserve_exact(len).map_err(|_| {
        RuntimeError::Unsupported("native repeated tuple allocation exceeds available memory")
    })?;
    result.extend(values.iter().cycle().take(len).cloned());
    Ok(Value::Object(heap.tuple(result)?))
}
fn tuple_contains(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    let raw = raw_copy(heap, h)?;
    contains_value(heap, &raw.get()?, &call.varargs[0]).map(Value::Bool)
}
fn tuple_compare(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    op: Comparison,
) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    let Some(rhs) = call.varargs[0].object().filter(|h| {
        matches!(
            heap.kind(*h),
            Ok(ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct)
        )
    }) else {
        return Ok(Value::NotImplemented);
    };
    let left = raw_copy(heap, h)?;
    let right = raw_copy(heap, rhs)?;
    compare_values(heap, left.get()?, right.get()?, op)
}
macro_rules! compare{($($name:ident=>$op:ident),*)=>{$(fn $name(heap:&mut Heap,env:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{tuple_compare(heap,env,call,Comparison::$op)})*};}
compare!(tuple_eq=>Equal,tuple_ne=>NotEqual,tuple_lt=>Less,tuple_le=>LessEqual,tuple_gt=>Greater,tuple_ge=>GreaterEqual);
