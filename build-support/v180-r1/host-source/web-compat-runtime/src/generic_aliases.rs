//! Actual native PEP 585 aliases, independent of any Python source evaluator.
use crate::*;
mod subclasses;
mod substitution;
#[derive(Clone, Debug)]
pub struct NativeGenericAliasInfo {
    pub origin: Value,
    pub arguments: ObjectHandle,
    pub parameters: Option<ObjectHandle>,
    pub unpacked: bool,
}
impl NativeGenericAliasInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        [self.origin.clone(), Value::Object(self.arguments)]
            .into_iter()
            .chain(self.parameters.map(Value::Object))
            .collect()
    }
}
impl Heap {
    pub fn generic_alias(
        &self,
        origin: Value,
        arguments: Value,
        unpacked: bool,
    ) -> RuntimeResult<ObjectHandle> {
        let _roots = [self.root(origin.clone())?, self.root(arguments.clone())?];
        let arguments = match arguments
            .object()
            .filter(|h| self.kind(*h) == Ok(ObjectKind::Tuple))
        {
            Some(tuple) => tuple,
            None => self.tuple(vec![arguments])?,
        };
        self.allocate_generic_alias(NativeGenericAliasInfo {
            origin,
            arguments,
            parameters: None,
            unpacked,
        })
    }
    pub fn type_subscript(&self, class: ObjectHandle, index: Value) -> RuntimeResult<Value> {
        let _roots = [self.root(Value::Object(class))?, self.root(index.clone())?];
        if class == self.builtin_type(BuiltinType::Type)? {
            return Ok(Value::Object(self.generic_alias(
                Value::Object(class),
                index,
                false,
            )?));
        }
        let mut facade = self.clone();
        let method = match facade.get_attribute(Value::Object(class), "__class_getitem__") {
            Ok(method) => method,
            Err(error) if self.error_matches(&error, BuiltinType::AttributeError)? => {
                if let RuntimeError::Raised(exception) = error {
                    self.clear_exception(exception)?;
                }
                return Err(RuntimeError::TypeError(format!(
                    "type '{}' is not subscriptable",
                    self.type_metadata(class)?.name
                )));
            }
            Err(error) => return Err(error),
        };
        let value = method.get()?;
        if matches!(value, Value::None) {
            return Err(RuntimeError::TypeError(format!(
                "type '{}' is not subscriptable",
                self.type_metadata(class)?.name
            )));
        }
        let callable = value
            .object()
            .ok_or_else(|| RuntimeError::TypeError("__class_getitem__ is not callable".into()))?;
        facade
            .call(
                callable,
                CallArgs {
                    arguments: vec![Argument::Positional(index)],
                },
            )?
            .get()
    }
    pub(crate) fn initialize_generic_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        if kind == BuiltinType::GenericAliasIterator {
            for (name, code) in [
                ("__iter__", alias_iterator_self as NativeCode),
                ("__next__", alias_iterator_next),
            ] {
                let descriptor = self.slot_wrapper_descriptor(class, name, None, code)?;
                self.set_attr(class, name, Value::Object(descriptor))?;
            }
        }
        if matches!(
            kind,
            BuiltinType::List
                | BuiltinType::Tuple
                | BuiltinType::Dict
                | BuiltinType::Set
                | BuiltinType::FrozenSet
        ) {
            let descriptor = self.class_method_descriptor(
                class,
                "__class_getitem__",
                Some("See PEP 585"),
                class_getitem,
            )?;
            self.set_attr(class, "__class_getitem__", Value::Object(descriptor))?;
        }
        if kind == BuiltinType::GenericAlias {
            self.initialize_generic_alias_subclass_type(class)?;
            for (name, code) in [
                ("__repr__", alias_repr as NativeCode),
                ("__getitem__", alias_getitem),
                ("__iter__", alias_iter),
                ("__eq__", alias_eq),
                ("__ne__", alias_ne),
                ("__or__", alias_or),
                ("__ror__", alias_ror),
                ("__hash__", alias_hash),
            ] {
                let descriptor = self.slot_wrapper_descriptor(class, name, None, code)?;
                self.set_attr(class, name, Value::Object(descriptor))?;
            }
            for (name, code) in [
                ("__mro_entries__", alias_bases as NativeCode),
                ("__instancecheck__", alias_instancecheck),
                ("__subclasscheck__", alias_subclasscheck),
            ] {
                let descriptor = self.method_descriptor(class, name, None, code)?;
                self.set_attr(class, name, Value::Object(descriptor))?;
            }
        }
        Ok(())
    }
    pub(crate) fn generic_alias_attribute(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let info = self.generic_alias_info(handle)?;
        let _self = self.root(Value::Object(handle))?;
        // CPython looks up __bases__ on the actual alias, including subtype descriptors.
        if matches!(
            name,
            "__class__" | "__origin__" | "__args__" | "__unpacked__" | "__parameters__"
                | "__typing_unpacked_tuple_args__" | "__mro_entries__" | "__reduce__"
                | "__reduce_ex__" | "__bases__" | "__copy__" | "__deepcopy__" | "__dir__"
        ) {
            return self.generic_alias_object_attribute(handle, name);
        }
        self.get_attribute(info.origin, name)
    }
    pub fn generic_alias_parameters(&self, handle: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let _self = self.root(Value::Object(handle))?;
        let info = self.generic_alias_info(handle)?;
        if let Some(parameters) = info.parameters {
            return Ok(parameters);
        }
        let _depth = self.begin_type_expression()?;
        let parameters = self.collect_type_parameters(info.arguments)?;
        self.store_generic_alias_parameters(handle, parameters)?;
        Ok(parameters)
    }
    pub(crate) fn collect_type_parameters(
        &self,
        arguments: ObjectHandle,
    ) -> RuntimeResult<ObjectHandle> {
        let mut stack = self
            .tuple_items(arguments)?
            .into_iter()
            .rev()
            .map(|v| (v, 0usize))
            .collect::<Vec<_>>();
        let mut parameters = Vec::new();
        let mut roots = Vec::new();
        while let Some((value, depth)) = stack.pop() {
            if depth > 128 {
                return Err(RuntimeError::Unsupported(
                    "native type parameter traversal safety limit reached",
                ));
            }
            roots.push(self.root(value.clone())?);
            let Some(handle) = value.object() else {
                continue;
            };
            if self.kind(handle)? == ObjectKind::Type {
                continue;
            }
            if self
                .optional_type_attribute(value.clone(), "__typing_subst__")?
                .is_some()
            {
                if !parameters.contains(&value) {
                    parameters.push(value);
                }
                continue;
            }
            let subparams = match self.optional_type_attribute(value.clone(), "__parameters__")? {
                Some(value) => value
                    .object()
                    .filter(|h| self.kind(*h) == Ok(ObjectKind::Tuple)),
                None => {
                    match self.kind(handle)? {
                        ObjectKind::Tuple => {
                            let children = self.tuple_items(handle)?;
                            for child in &children {
                                roots.push(self.root(child.clone())?);
                            }
                            stack.extend(children.into_iter().rev().map(|v| (v, depth + 1)));
                        }
                        ObjectKind::List => {
                            let children = self.list_items(handle)?;
                            for child in &children {
                                roots.push(self.root(child.clone())?);
                            }
                            stack.extend(children.into_iter().rev().map(|v| (v, depth + 1)));
                        }
                        _ => {}
                    }
                    None
                }
            };
            if let Some(subparams) = subparams {
                for param in self.tuple_items(subparams)? {
                    if matches!(
                        param,
                        Value::Int(_) | Value::Float(_) | Value::Unicode(_) | Value::Bytes(_)
                    ) {
                        return Err(RuntimeError::Unsupported(
                            "scalar type-parameter identity needs boxed native scalar objects",
                        ));
                    }
                    roots.push(self.root(param.clone())?);
                    if !parameters.contains(&param) {
                        parameters.push(param);
                    }
                }
            }
        }
        self.tuple(parameters)
    }
    pub(crate) fn optional_type_attribute(
        &self,
        value: Value,
        name: &str,
    ) -> RuntimeResult<Option<Value>> {
        let mut heap = self.clone();
        match heap.get_attribute(value, name) {
            Ok(value) => Ok(Some(value.get()?)),
            Err(error) if self.error_matches(&error, BuiltinType::AttributeError)? => {
                if let RuntimeError::Raised(exception) = error {
                    self.clear_exception(exception)?;
                }
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
    pub fn generic_alias_subscript(
        &self,
        handle: ObjectHandle,
        index: Value,
    ) -> RuntimeResult<Value> {
        let alias = Value::Object(handle);
        let _roots = [self.root(alias.clone())?, self.root(index.clone())?];
        let info = self.generic_alias_info(handle)?;
        let parameters = self.generic_alias_parameters(handle)?;
        let arguments = self.substitute_type_arguments(
            &alias,
            self.tuple_items(info.arguments)?,
            parameters,
            index,
        )?;
        Ok(Value::Object(self.generic_alias(
            info.origin,
            Value::Object(arguments),
            info.unpacked,
        )?))
    }
    pub fn generic_alias_call(
        &mut self,
        handle: ObjectHandle,
        arguments: CallArgs,
    ) -> RuntimeResult<RootGuard> {
        let _self = self.root(Value::Object(handle))?;
        let info = self.generic_alias_info(handle)?;
        let callable = match info.origin.object() {
            Some(callable) => callable,
            None => {
                return Err(RuntimeError::TypeError(format!(
                    "'{}' object is not callable",
                    self.type_metadata(self.type_of(&info.origin)?)?.name
                )));
            }
        };
        let result = self.call(callable, arguments)?;
        let value = result.get()?;
        match self.set_attribute(value, "__orig_class__", Value::Object(handle)) {
            Ok(()) => {}
            Err(error)
                if self.error_matches(&error, BuiltinType::AttributeError)?
                    || self.error_matches(&error, BuiltinType::TypeError)? =>
            {
                if let RuntimeError::Raised(exception) = error {
                    self.clear_exception(exception)?;
                }
            }
            Err(error) => return Err(error),
        }
        Ok(result)
    }
    pub fn generic_alias_repr(&self, handle: ObjectHandle) -> RuntimeResult<String> {
        let _self = self.root(Value::Object(handle))?;
        let _depth = self.begin_type_expression()?;
        let info = self.generic_alias_info(handle)?;
        let mut parts = Vec::new();
        for value in self.tuple_items(info.arguments)? {
            parts.push(self.type_expression_repr(value)?);
        }
        let arguments = if parts.is_empty() {
            "()".into()
        } else {
            parts.join(", ")
        };
        Ok(format!(
            "{}{}[{arguments}]",
            if info.unpacked { "*" } else { "" },
            self.type_expression_repr(info.origin)?
        ))
    }
    pub(crate) fn type_expression_repr(&self, value: Value) -> RuntimeResult<String> {
        let _value = self.root(value.clone())?;
        if let Some(handle) = value.object() {
            match self.kind(handle)? {
                ObjectKind::GenericAlias => return self.generic_alias_repr(handle),
                ObjectKind::Union => return self.union_repr(handle),
                ObjectKind::List => {
                    let _depth = self.begin_type_expression()?;
                    let len = self.list_len(handle)?;
                    let mut result = Vec::new();
                    for index in 0..len {
                        let value =
                            self.list_item_at(handle, index)?
                                .ok_or_else(|| {
                                    RuntimeError::IndexError("list index out of range".into())
                                })?;
                        result.push(self.type_expression_repr(value)?);
                    }
                    return Ok(format!("[{}]", result.join(", ")));
                }
                _ => {}
            }
        }
        let mut heap = self.clone();
        heap.annotation_type_repr(value)
    }
    pub(crate) fn set_generic_alias_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<()> {
        if matches!(
            name,
            "__origin__" | "__args__" | "__unpacked__" | "__parameters__"
        ) {
            let exception = self.builtin_exception(
                BuiltinType::AttributeError,
                vec![Value::from(if name == "__parameters__" {
                    "attribute '__parameters__' of 'types.GenericAlias' objects is not writable"
                } else {
                    "readonly attribute"
                })],
                None,
            )?;
            return Err(self.raise(exception)?);
        }
        self.type_expression_missing_setter(handle, name, "types.GenericAlias")
    }
    pub(crate) fn type_expression_missing_setter(
        &self,
        handle: ObjectHandle,
        name: &str,
        label: &str,
    ) -> RuntimeResult<()> {
        let exception=self.builtin_exception(BuiltinType::AttributeError,vec![Value::from(format!("'{label}' object has no attribute '{name}' and no __dict__ for setting new attributes"))],None)?;
        self.exception_store_attribute_context(exception, "name", Some(Value::from(name)))?;
        self.exception_store_attribute_context(exception, "obj", Some(Value::Object(handle)))?;
        Err(self.raise(exception)?)
    }
}
fn alias_receiver(
    heap: &Heap,
    environment: Option<ObjectHandle>,
    call: &BoundCall,
    count: usize,
) -> RuntimeResult<ObjectHandle> {
    if !call.varkw.is_empty() || call.varargs.len() != count {
        return Err(RuntimeError::TypeError(
            "GenericAlias slot received incompatible arguments".into(),
        ));
    }
    let value = heap.native_method_receiver(environment)?;
    value
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::GenericAlias))
        .ok_or_else(|| RuntimeError::TypeError("descriptor requires GenericAlias".into()))
}
fn class_getitem(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() || call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "__class_getitem__() takes exactly one argument ({} given)",
            call.varargs.len()
        )));
    }
    Ok(Value::Object(heap.generic_alias(
        heap.native_method_receiver(environment)?,
        call.varargs[0].clone(),
        false,
    )?))
}
fn alias_repr(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(heap.generic_alias_repr(alias_receiver(
        heap, env, &call, 0,
    )?)?))
}
fn alias_getitem(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    heap.generic_alias_subscript(
        alias_receiver(heap, env, &call, 1)?,
        call.varargs[0].clone(),
    )
}
fn alias_iter(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.generic_alias_iterator(
        alias_receiver(heap, env, &call, 0)?,
    )?))
}
fn alias_eq(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let left = heap.generic_alias_info(alias_receiver(heap, env, &call, 1)?)?;
    let Some(right) = call.varargs[0]
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::GenericAlias))
    else {
        return Ok(Value::NotImplemented);
    };
    let right = heap.generic_alias_info(right)?;
    if left.unpacked != right.unpacked {
        return Ok(Value::Bool(false));
    }
    if !truthy(
        heap,
        &compare_values(heap, left.origin, right.origin, Comparison::Equal)?,
    )? {
        return Ok(Value::Bool(false));
    }
    compare_values(
        heap,
        Value::Object(left.arguments),
        Value::Object(right.arguments),
        Comparison::Equal,
    )
}
fn alias_ne(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = alias_eq(heap, env, call)?;
    if matches!(value, Value::NotImplemented) {
        Ok(value)
    } else {
        Ok(Value::Bool(!truthy(heap, &value)?))
    }
}
fn alias_or(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let left = Value::Object(alias_receiver(heap, env, &call, 1)?);
    heap.type_union_or(left, call.varargs[0].clone())
}
fn alias_ror(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let right = Value::Object(alias_receiver(heap, env, &call, 1)?);
    heap.type_union_or(call.varargs[0].clone(), right)
}
fn alias_hash(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let info = heap.generic_alias_info(alias_receiver(heap, env, &call, 0)?)?;
    let origin = crate::native_hash::native_hash_value(heap, info.origin)?;
    let arguments = crate::native_hash::native_hash_value(heap, Value::Object(info.arguments))?;
    let hash = origin ^ arguments;
    Ok(Value::from(if hash == -1 { -2 } else { hash }))
}
fn alias_bases(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let info = heap.generic_alias_info(alias_receiver(heap, env, &call, 1)?)?;
    Ok(Value::Object(heap.tuple(vec![info.origin])?))
}
fn alias_instancecheck(
    _: &mut Heap,
    _: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Err(RuntimeError::TypeError(
        "isinstance() argument 2 cannot be a parameterized generic".into(),
    ))
}
fn alias_subclasscheck(
    _: &mut Heap,
    _: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Err(RuntimeError::TypeError(
        "issubclass() argument 2 cannot be a parameterized generic".into(),
    ))
}
fn alias_iterator_self(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varargs.is_empty() || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "generic alias iterator slot takes no arguments".into(),
        ));
    }
    heap.native_method_receiver(env)
}
fn alias_iterator_next(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let receiver = alias_iterator_self(heap, env, call)?;
    crate::next_value(heap, &receiver)?.get()
}
