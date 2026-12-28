//! Native PEP 604/3.14 Union values with separate hashable and unhashable members.
use crate::*;
#[derive(Clone, Debug)]
pub struct NativeUnionInfo {
    pub arguments: ObjectHandle,
    pub parameters: Option<ObjectHandle>,
    hashable: Vec<(Value, i64)>,
    unhashable: Vec<Value>,
}
impl NativeUnionInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        // Every value in either membership partition is in this argument tuple.
        std::iter::once(Value::Object(self.arguments))
            .chain(self.parameters.map(Value::Object))
            .collect()
    }
}
impl Heap {
    pub(crate) fn set_union_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<()> {
        if matches!(
            name,
            "__args__" | "__origin__" | "__parameters__" | "__name__" | "__qualname__"
        ) {
            let message = if name == "__args__" {
                "readonly attribute".into()
            } else {
                format!("attribute '{name}' of 'typing.Union' objects is not writable")
            };
            let exception = self.builtin_exception(
                BuiltinType::AttributeError,
                vec![Value::from(message)],
                None,
            )?;
            return Err(self.raise(exception)?);
        }
        self.type_expression_missing_setter(handle, name, "typing.Union")
    }
    pub fn type_union_or(&self, left: Value, right: Value) -> RuntimeResult<Value> {
        let allowed = |value: &Value| -> RuntimeResult<bool> {
            Ok(matches!(value, Value::None)
                || value.object().is_some_and(|handle| {
                    matches!(
                        self.kind(handle),
                        Ok(ObjectKind::Type | ObjectKind::GenericAlias | ObjectKind::Union | ObjectKind::TypeAlias)
                    )
                    || self.kind(handle)==Ok(ObjectKind::TypeParameter)
                        && self.type_parameter_info(handle).is_ok_and(|p|p.kind!=TypeParameterKind::TypeVarTuple)
                }))
        };
        if !allowed(&left)? || !allowed(&right)? {
            return Ok(Value::NotImplemented);
        }
        self.union_from_values(vec![left, right], false)
    }
    pub fn union_from_values(&self, values: Vec<Value>, checked: bool) -> RuntimeResult<Value> {
        let _depth = self.begin_type_expression()?;
        let mut roots = values
            .iter()
            .cloned()
            .map(|v| self.root(v))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let mut stack = values.into_iter().rev().collect::<Vec<_>>();
        let mut output = Vec::new();
        let mut hashable = Vec::new();
        let mut unhashable = Vec::new();
        let mut heap = self.clone();
        while let Some(mut value) = stack.pop() {
            roots.push(self.root(value.clone())?);
            if matches!(value, Value::None) {
                value = Value::Object(self.builtin_type(BuiltinType::NoneType)?);
            }
            if checked && matches!(value, Value::Unicode(_)) {
                value = Value::Object(self.forward_ref(
                    value,
                    Value::None,
                    Value::None,
                    Value::Bool(true),
                    Value::Bool(false),
                )?);
                roots.push(self.root(value.clone())?);
            }
            if let Some(union) = value
                .object()
                .filter(|h| self.kind(*h) == Ok(ObjectKind::Union))
            {
                stack.extend(
                    self.tuple_items(self.union_info(union)?.arguments)?
                        .into_iter()
                        .rev(),
                );
                continue;
            }
            match crate::native_hash::native_hash_value(&mut heap, value.clone()) {
                Ok(_) => {
                    // CPython probes hashability, looks up, then inserts.
                    // Custom hashes can observe each of those operations.
                    let lookup_hash = crate::native_hash::native_hash_value(&mut heap, value.clone())?;
                    if hashable_contains(self, &hashable, &value, lookup_hash)? {
                        continue;
                    }
                    let insert_hash = crate::native_hash::native_hash_value(&mut heap, value.clone())?;
                    if !hashable_contains(self, &hashable, &value, insert_hash)? {
                        hashable.push((value.clone(), insert_hash));
                    }
                }
                Err(error) => match self.prepare_error(error)? {
                    RuntimeError::Raised(exception) => {
                        self.clear_exception(exception)?;
                        if unhashable_contains(self, &unhashable, &value)? {
                            continue;
                        }
                        unhashable.push(value.clone());
                    }
                    error => return Err(error),
                },
            }
            output.push(value);
        }
        match output.len() {
            0 => Err(RuntimeError::TypeError(
                "Cannot take a Union of no types.".into(),
            )),
            1 => Ok(output.pop().unwrap()),
            _ => {
                let arguments = self.tuple(output)?;
                Ok(Value::Object(self.allocate_union(NativeUnionInfo {
                    arguments,
                    parameters: None,
                    hashable,
                    unhashable,
                })?))
            }
        }
    }
    pub fn union_parameters(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let _self = self.root(Value::Object(handle))?;
        let info = self.union_info(handle)?;
        if let Some(parameters) = info.parameters {
            return Ok(parameters);
        }
        let _depth = self.begin_type_expression()?;
        let parameters = self.collect_type_parameters(info.arguments)?;
        self.store_union_parameters(handle, parameters)?;
        Ok(parameters)
    }
    pub fn union_subscript(&self, handle: ObjectHandle, index: Value) -> RuntimeResult<Value> {
        let union = Value::Object(handle);
        let _roots = [self.root(union.clone())?, self.root(index.clone())?];
        let info = self.union_info(handle)?;
        let parameters = self.union_parameters(handle)?;
        let arguments = self.substitute_type_arguments(
            &union,
            self.tuple_items(info.arguments)?,
            parameters,
            index,
        )?;
        self.union_from_values(self.tuple_items(arguments)?, true)
    }
    pub fn union_repr(&self, handle: ObjectHandle) -> RuntimeResult<String> {
        let _self = self.root(Value::Object(handle))?;
        let _depth = self.begin_type_expression()?;
        let mut parts = Vec::new();
        for value in self.tuple_items(self.union_info(handle)?.arguments)? {
            parts.push(
                if value == Value::Object(self.builtin_type(BuiltinType::NoneType)?) {
                    "None".into()
                } else if value == Value::Object(self.builtin_type(BuiltinType::Union)?) {
                    "<class 'typing.Union'>".into()
                } else {
                    self.type_expression_repr(value)?
                },
            );
        }
        Ok(parts.join(" | "))
    }
    pub(crate) fn union_attribute(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let class = self.builtin_type(BuiltinType::Union)?;
        let info = self.union_info(handle)?;
        let value = match name {
            "__class__" | "__origin__" => Some(Value::Object(class)),
            "__args__" => Some(Value::Object(info.arguments)),
            "__parameters__" => Some(Value::Object(self.union_parameters(handle)?)),
            "__name__" | "__qualname__" => Some(Value::from("Union")),
            "__module__" => Some(Value::from("typing")),
            _ => None,
        };
        if let Some(value) = value {
            return self.root(value);
        }
        if let Some(method) = self.lookup_type_attr(class, name)? {
            return self.descriptor_get(method, Some(Value::Object(handle)), class);
        }
        Err(RuntimeError::AttributeMissing {
            object: handle,
            name: name.into(),
        })
    }
    pub(crate) fn initialize_union_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        if kind == BuiltinType::Type {
            for (name, code) in [("__or__", type_or as NativeCode), ("__ror__", type_ror)] {
                let descriptor = self.slot_wrapper_descriptor(class, name, None, code)?;
                self.set_attr(class, name, Value::Object(descriptor))?;
            }
        }
        if kind == BuiltinType::Union {
            let descriptor =
                self.class_method_descriptor(class, "__class_getitem__", None, class_union)?;
            self.set_attr(class, "__class_getitem__", Value::Object(descriptor))?;
            for (name, code) in [
                ("__repr__", union_repr as NativeCode),
                ("__getitem__", union_getitem),
                ("__eq__", union_eq),
                ("__ne__", union_ne),
                ("__or__", union_or),
                ("__ror__", union_ror),
                ("__hash__", union_hash),
            ] {
                let descriptor = self.slot_wrapper_descriptor(class, name, None, code)?;
                self.set_attr(class, name, Value::Object(descriptor))?;
            }
        }
        Ok(())
    }
}
fn receiver(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: &BoundCall,
    count: usize,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() || call.varargs.len() != count {
        return Err(RuntimeError::TypeError(
            "native type union slot received incompatible arguments".into(),
        ));
    }
    heap.native_method_receiver(env)
}
fn type_or(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    heap.type_union_or(receiver(heap, env, &call, 1)?, call.varargs[0].clone())
}
fn type_ror(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    heap.type_union_or(call.varargs[0].clone(), receiver(heap, env, &call, 1)?)
}
fn union_or(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    type_or(heap, env, call)
}
fn union_ror(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    type_ror(heap, env, call)
}
fn class_union(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() || call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(
            "Union.__class_getitem__ requires one argument".into(),
        ));
    }
    let index = call.varargs[0].clone();
    let values = match index
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Tuple))
    {
        Some(tuple) => heap.tuple_items(tuple)?,
        None => vec![index],
    };
    heap.union_from_values(values, true)
}
fn union_repr(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, 0)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected Union".into()))?;
    Ok(Value::from(heap.union_repr(handle)?))
}
fn union_getitem(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    heap.union_subscript(
        receiver(heap, env, &call, 1)?
            .object()
            .ok_or_else(|| RuntimeError::TypeError("expected Union".into()))?,
        call.varargs[0].clone(),
    )
}

fn same_member(heap: &Heap, existing: &Value, value: &Value) -> RuntimeResult<bool> {
    if existing == value {
        return Ok(true);
    }
    let comparison = compare_values(heap, existing.clone(), value.clone(), Comparison::Equal)?;
    let _comparison = heap.root(comparison.clone())?;
    truthy(heap, &comparison)
}

fn hashable_contains(heap: &Heap, members: &[(Value, i64)], value: &Value, hash: i64) -> RuntimeResult<bool> {
    for (existing, cached) in members {
        if *cached == hash && same_member(heap, existing, value)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn unhashable_contains(heap: &Heap, members: &[Value], value: &Value) -> RuntimeResult<bool> {
    for existing in members {
        if same_member(heap, existing, value)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn union_eq(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let left = receiver(heap, env, &call, 1)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected Union".into()))?;
    let Some(right) = call.varargs[0]
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Union))
    else {
        return Ok(Value::NotImplemented);
    };
    let left = heap.union_info(left)?;
    let right = heap.union_info(right)?;
    if left.hashable.len() != right.hashable.len() {
        return Ok(Value::Bool(false));
    }
    for (value, hash) in &left.hashable {
        if !hashable_contains(heap, &right.hashable, value, *hash)? {
            return Ok(Value::Bool(false));
        }
    }
    if left.unhashable.len() != right.unhashable.len() {
        return Ok(Value::Bool(false));
    }
    for (search, members) in [(&left.unhashable, &right.unhashable), (&right.unhashable, &left.unhashable)] {
        for value in search {
            if !unhashable_contains(heap, members, value)? {
                return Ok(Value::Bool(false));
            }
        }
    }
    Ok(Value::Bool(true))
}
fn union_ne(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = union_eq(heap, env, call)?;
    if matches!(value, Value::NotImplemented) {
        Ok(value)
    } else {
        Ok(Value::Bool(!truthy(heap, &value)?))
    }
}
fn union_hash(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, 0)?.object()
        .ok_or_else(|| RuntimeError::TypeError("expected Union".into()))?;
    let union = heap.union_info(handle)?;
    if !union.unhashable.is_empty() {
        let count = union.unhashable.len();
        for value in union.unhashable {
            crate::native_hash::native_hash_value(heap, value)?;
        }
        return Err(RuntimeError::TypeError(format!("union contains {count} unhashable elements")));
    }
    let hashes = union.hashable.into_iter().map(|(_, hash)| hash).collect::<Vec<_>>();
    Ok(Value::from(crate::native_hash::mix_frozen(&hashes)))
}
