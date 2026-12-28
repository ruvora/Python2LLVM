//! User attribute hooks over native raw lookup. Explicit base-method calls
//! bypass hook dispatch and never turn missing lookup into a false success.
use crate::*;
impl Heap {
    fn attribute_hook_class(&self, value: &Value) -> RuntimeResult<Option<ObjectHandle>> {
        match value.object() {
            Some(handle) => match self.kind(handle)? {
                ObjectKind::Instance | ObjectKind::Exception => {
                    Ok(Some(self.instance_class(handle)?))
                }
                ObjectKind::Type => self.metaclass(handle),
                ObjectKind::Dict => self.dictionary_native_class(handle),
                ObjectKind::Tuple => self.tuple_native_class(handle),
                ObjectKind::List => self.list_native_class(handle),
                ObjectKind::GenericAlias => Ok(Some(self.generic_alias_actual_class(handle)?)),
                ObjectKind::IntEnumMember | ObjectKind::IntSubclass | ObjectKind::UnicodeSubclass => Ok(Some(self.instance_class(handle)?)),
                ObjectKind::ForwardRef => Ok(Some(self.instance_class(handle)?)),
                ObjectKind::WeakReference => Ok(Some(self.weak_reference_class(handle)?)),
                ObjectKind::ClassMethod|ObjectKind::StaticMethod|ObjectKind::Property=>Ok(Some(self.descriptor_layout_class(handle)?)),
                _ => Ok(None),
            },
            _ => Ok(None),
        }
    }
    fn default_attribute_hook(
        &self,
        receiver: &Value,
        name: &str,
        hook: &Value,
    ) -> RuntimeResult<bool> {
        let owner = if receiver
            .object()
            .is_some_and(|handle| self.kind(handle) == Ok(ObjectKind::Type))
        {
            BuiltinType::Type
        } else {
            BuiltinType::Object
        };
        Ok(self.get_attr(self.builtin_type(owner)?, name)?.as_ref() == Some(hook))
    }
    fn call_attribute_hook(
        &mut self,
        class: ObjectHandle,
        hook: Value,
        receiver: Value,
        values: Vec<Value>,
    ) -> RuntimeResult<RootGuard> {
        let hook = self.descriptor_get(hook, Some(receiver), class)?;
        let value = hook.get()?;
        let Some(callable) = value.object() else {
            return Err(RuntimeError::TypeError(format!(
                "'{}' object is not callable",
                self.type_metadata(self.type_of(&value)?)?.name
            )));
        };
        self.call(
            callable,
            CallArgs {
                arguments: values.into_iter().map(Argument::Positional).collect(),
            },
        )
    }
    pub fn get_attribute(&mut self, receiver: Value, name: &str) -> RuntimeResult<RootGuard> {
        let _access = self.begin_attribute_access()?;
        let _receiver = self.root(receiver.clone())?;
        if let Some(proxy)=receiver.object().filter(|h|self.kind(*h)==Ok(ObjectKind::WeakProxy)) {let target=self.weak_proxy_target(proxy)?;return self.get_attribute(target.get()?,name);}
        let Some(class) = self.attribute_hook_class(&receiver)? else {
            return self.default_get_attribute(receiver, name);
        };
        let result = match self.lookup_type_attr(class, "__getattribute__")? {
            Some(hook) if !self.default_attribute_hook(&receiver, "__getattribute__", &hook)? => {
                self.call_attribute_hook(class, hook, receiver.clone(), vec![Value::from(name)])
            }
            _ => self.default_get_attribute(receiver.clone(), name),
        };
        let result = match result {
            Err(error) if self.error_matches(&error, BuiltinType::AttributeError)? => {
                if let Some(hook) = self.lookup_type_attr(class, "__getattr__")? {
                    if let RuntimeError::Raised(exception) = error {
                        self.clear_exception(exception)?;
                    }
                    self.call_attribute_hook(class, hook, receiver.clone(), vec![Value::from(name)])
                } else {
                    Err(error)
                }
            }
            result => result,
        };
        match result {
            Err(error @ RuntimeError::Raised(_))
                if self.error_matches(&error, BuiltinType::AttributeError)? =>
            {
                Err(self.property_access_error(error, receiver, name)?)
            }
            result => result,
        }
    }
    pub fn set_attribute(
        &mut self,
        receiver: Value,
        name: &str,
        value: Value,
    ) -> RuntimeResult<()> {
        let _access = self.begin_attribute_access()?;
        let _roots = [self.root(receiver.clone())?, self.root(value.clone())?];
        if let Some(proxy)=receiver.object().filter(|h|self.kind(*h)==Ok(ObjectKind::WeakProxy)) {let target=self.weak_proxy_target(proxy)?;return self.set_attribute(target.get()?,name,value);}
        if let Some(class) = self.attribute_hook_class(&receiver)? {
            if let Some(hook) = self.lookup_type_attr(class, "__setattr__")? {
                if !self.default_attribute_hook(&receiver, "__setattr__", &hook)? {
                    self.call_attribute_hook(
                        class,
                        hook,
                        receiver,
                        vec![Value::from(name), value],
                    )?;
                    return Ok(());
                }
            }
        }
        self.default_set_attribute(receiver, name, value)
    }
    pub fn delete_attribute(&mut self, receiver: Value, name: &str) -> RuntimeResult<()> {
        let _receiver=self.root(receiver.clone())?;
        if let Some(proxy)=receiver.object().filter(|h|self.kind(*h)==Ok(ObjectKind::WeakProxy)) {let target=self.weak_proxy_target(proxy)?;return self.delete_attribute(target.get()?,name);}
        let _access = self.begin_attribute_access()?;
        let _receiver = self.root(receiver.clone())?;
        if let Some(class) = self.attribute_hook_class(&receiver)? {
            if let Some(hook) = self.lookup_type_attr(class, "__delattr__")? {
                if !self.default_attribute_hook(&receiver, "__delattr__", &hook)? {
                    self.call_attribute_hook(class, hook, receiver, vec![Value::from(name)])?;
                    return Ok(());
                }
            }
        }
        self.default_delete_attribute(receiver, name)
    }
    /// Ordinary instance/exception raw lookup; no __getattr__ fallback.
    pub fn object_getattribute(&mut self, receiver: Value, name: &str) -> RuntimeResult<RootGuard> {
        let _access = self.begin_attribute_access()?;
        let Some(handle) = receiver.object() else {
            return Err(RuntimeError::Unsupported(
                "object.__getattribute__ on primitive native layouts is not implemented",
            ));
        };
        match self.kind(handle)? {
            ObjectKind::GenericAlias => self.generic_alias_object_attribute(handle,name),
            ObjectKind::Instance | ObjectKind::Exception => {
                self.default_get_attribute(receiver, name)
            }
            ObjectKind::Dict if self.dictionary_native_class(handle)?.is_some() => {
                self.default_get_attribute(receiver, name)
            }
            ObjectKind::IntEnumMember | ObjectKind::IntSubclass | ObjectKind::UnicodeSubclass | ObjectKind::List => self.default_get_attribute(receiver, name),
            ObjectKind::ForwardRef | ObjectKind::WeakReference => self.default_get_attribute(receiver, name),
            ObjectKind::Type => {
                let _receiver = self.root(receiver.clone())?;
                let meta = self.type_of(&receiver)?;
                let candidate = self.lookup_type_attr(meta, name)?;
                if let Some(value) = &candidate {
                    if self.has_get(value)? && self.is_data(value)? {
                        return self.descriptor_get(value.clone(), Some(receiver), meta);
                    }
                }
                if matches!(
                    name,
                    "__dict__"
                        | "__name__"
                        | "__qualname__"
                        | "__module__"
                        | "__bases__"
                        | "__mro__"
                        | "__class__"
                        | "__annotate__"
                        | "__annotations__"
                ) {
                    return self.default_get_attribute(receiver, name);
                }
                if let Some(value) = self.get_attr(handle, name)? {
                    return self.root(value);
                }
                if let Some(value) = candidate {
                    return self.descriptor_get(value, Some(receiver), meta);
                }
                Err(RuntimeError::AttributeMissing {
                    object: handle,
                    name: name.into(),
                })
            }
            _ => Err(RuntimeError::Unsupported(
                "object.__getattribute__ on this native builtin layout is not implemented",
            )),
        }
    }
    pub fn type_getattribute(&mut self, receiver: Value, name: &str) -> RuntimeResult<RootGuard> {
        let _access = self.begin_attribute_access()?;
        self.default_get_attribute(receiver, name)
    }
    pub fn type_setattr(&mut self, receiver: Value, name: &str, value: Value) -> RuntimeResult<()> {
        let _access = self.begin_attribute_access()?;
        self.default_set_attribute(receiver, name, value)
    }
    pub fn type_delattr(&mut self, receiver: Value, name: &str) -> RuntimeResult<()> {
        let _access = self.begin_attribute_access()?;
        self.default_delete_attribute(receiver, name)
    }
    pub fn object_setattr(
        &mut self,
        receiver: Value,
        name: &str,
        value: Value,
    ) -> RuntimeResult<()> {
        let _access = self.begin_attribute_access()?;
        match receiver
            .object()
            .map(|handle| self.kind(handle))
            .transpose()?
        {
            Some(ObjectKind::Instance | ObjectKind::Exception) => {
                self.default_set_attribute(receiver, name, value)
            }
            Some(ObjectKind::Dict)
                if self
                    .dictionary_native_class(receiver.object().unwrap())?
                    .is_some() =>
            {
                self.default_set_attribute(receiver, name, value)
            }
            Some(ObjectKind::IntEnumMember) | Some(ObjectKind::IntSubclass) | Some(ObjectKind::UnicodeSubclass) | Some(ObjectKind::List) | Some(ObjectKind::GenericAlias) => self.default_set_attribute(receiver, name, value),
            Some(ObjectKind::ForwardRef | ObjectKind::WeakReference) => self.default_set_attribute(receiver, name, value),
            Some(ObjectKind::Type) => Err(RuntimeError::TypeError(
                "can't apply this __setattr__ to type object".into(),
            )),
            _ => Err(RuntimeError::Unsupported(
                "object.__setattr__ on this native builtin layout is not implemented",
            )),
        }
    }
    pub fn object_delattr(&mut self, receiver: Value, name: &str) -> RuntimeResult<()> {
        let _access = self.begin_attribute_access()?;
        match receiver
            .object()
            .map(|handle| self.kind(handle))
            .transpose()?
        {
            Some(ObjectKind::Instance | ObjectKind::Exception | ObjectKind::ForwardRef | ObjectKind::WeakReference) => {
                self.default_delete_attribute(receiver, name)
            }
            Some(ObjectKind::Dict)
                if self
                    .dictionary_native_class(receiver.object().unwrap())?
                    .is_some() =>
            {
                self.default_delete_attribute(receiver, name)
            }
            Some(ObjectKind::IntEnumMember) | Some(ObjectKind::IntSubclass) | Some(ObjectKind::UnicodeSubclass) | Some(ObjectKind::List) | Some(ObjectKind::GenericAlias) => self.default_delete_attribute(receiver, name),
            Some(ObjectKind::Type) => Err(RuntimeError::TypeError(
                "can't apply this __delattr__ to type object".into(),
            )),
            _ => Err(RuntimeError::Unsupported(
                "object.__delattr__ on this native builtin layout is not implemented",
            )),
        }
    }
    pub(crate) fn install_attribute_bootstrap(
        &self,
        object: ObjectHandle,
        typ: ObjectHandle,
    ) -> RuntimeResult<()> {
        for (owner, rows) in [
            (
                object,
                [
                    ("__getattribute__", object_get as NativeCode),
                    ("__setattr__", object_set),
                    ("__delattr__", object_delete),
                ],
            ),
            (
                typ,
                [
                    ("__getattribute__", type_get as NativeCode),
                    ("__setattr__", type_set),
                    ("__delattr__", type_delete),
                ],
            ),
        ] {
            for (name, code) in rows {
                let doc = match name {
                    "__getattribute__" => "Return getattr(self, name).",
                    "__setattr__" => "Implement setattr(self, name, value).",
                    _ => "Implement delattr(self, name).",
                };
                let descriptor = self.slot_wrapper_descriptor(owner, name, Some(doc), code)?;
                self.set_attr(owner, name, Value::Object(descriptor))?;
            }
        }
        for (name, getter) in [
            ("__mro__", type_mro_getter as NativeCode),
            ("__dict__", type_dictionary_getter),
        ] {
            let descriptor = self.getset_descriptor(typ, name, None, Some(getter), None)?;
            self.set_attr(typ, name, Value::Object(descriptor))?;
        }
        let base = self.allocate_member_descriptor(crate::member_descriptors::MemberDescriptorInfo {
            owner: typ,
            name: "__base__".into(),
            name_value: Value::from("__base__"),
            storage: crate::member_descriptors::MemberStorage::TypeBase,
            qualname: None,
        })?;
        self.set_attr(typ, "__base__", Value::Object(base))?;
        Ok(())
    }
}

fn type_receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("type descriptor requires a type object".into()))
}

fn type_mro_getter(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.type_mro_tuple(type_receiver(heap, env)?)?))
}

fn type_dictionary_getter(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.type_dictionary_proxy(type_receiver(heap, env)?)?))
}

fn arguments(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: &BoundCall,
    name: &str,
    count: usize,
) -> RuntimeResult<(Value, String)> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "wrapper {}() takes no keyword arguments",
            name.rsplit('.').next().unwrap_or(name)
        )));
    }
    if call.varargs.len() != count {
        if count == 2 {
            return Err(RuntimeError::TypeError(format!(
                "__setattr__ expected 2 arguments, got {}",
                call.varargs.len()
            )));
        }
        return Err(RuntimeError::TypeError(format!(
            "expected {count} argument, got {}",
            call.varargs.len()
        )));
    }
    let Value::Unicode(name) = &call.varargs[0] else {
        return Err(RuntimeError::TypeError(format!(
            "attribute name must be string, not '{}'",
            heap.type_metadata(heap.type_of(&call.varargs[0])?)?.name
        )));
    };
    Ok((heap.native_method_receiver(env)?, name.to_string()))
}
fn object_get(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (receiver, name) = arguments(heap, env, &call, "object.__getattribute__", 1)?;
    heap.object_getattribute(receiver, &name)?.get()
}
fn type_get(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (receiver, name) = arguments(heap, env, &call, "type.__getattribute__", 1)?;
    heap.type_getattribute(receiver, &name)?.get()
}
fn object_set(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (receiver, name) = arguments(heap, env, &call, "object.__setattr__", 2)?;
    heap.object_setattr(receiver, &name, call.varargs[1].clone())?;
    Ok(Value::None)
}
fn type_set(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (receiver, name) = arguments(heap, env, &call, "type.__setattr__", 2)?;
    heap.default_set_attribute(receiver, &name, call.varargs[1].clone())?;
    Ok(Value::None)
}
fn object_delete(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let (receiver, name) = arguments(heap, env, &call, "object.__delattr__", 1)?;
    heap.object_delattr(receiver, &name)?;
    Ok(Value::None)
}
fn type_delete(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let (receiver, name) = arguments(heap, env, &call, "type.__delattr__", 1)?;
    heap.default_delete_attribute(receiver, &name)?;
    Ok(Value::None)
}
