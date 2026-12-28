//! Physical GenericAlias subtypes. Attribute forwarding is deliberately distinct
//! from the object's own dictionary/slots, matching the native alias protocol.
use crate::*;

impl Heap {
    pub(crate) fn generic_alias_actual_class(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<ObjectHandle> {
        match self.generic_alias_native_class(handle)? {
            Some(class) => Ok(class),
            None => self.builtin_type(BuiltinType::GenericAlias),
        }
    }
    pub fn generic_alias_subtype(
        &self,
        class: ObjectHandle,
        origin: Value,
        arguments: Value,
        unpacked: bool,
    ) -> RuntimeResult<ObjectHandle> {
        let base = self.builtin_type(BuiltinType::GenericAlias)?;
        if !self.is_subclass(class, base)? {
            return Err(RuntimeError::TypeError(format!(
                "types.GenericAlias.__new__({0}): {0} is not a subtype of types.GenericAlias",
                self.type_metadata(class)?.name
            )));
        }
        let _roots = [
            self.root(Value::Object(class))?,
            self.root(origin.clone())?,
            self.root(arguments.clone())?,
        ];
        let arguments = match arguments
            .object()
            .filter(|h| self.kind(*h) == Ok(ObjectKind::Tuple))
        {
            Some(value) => value,
            None => self.tuple(vec![arguments])?,
        };
        self.allocate_native_generic_alias(
            NativeGenericAliasInfo {
                origin,
                arguments,
                parameters: None,
                unpacked,
            },
            (class != base).then_some(class),
        )
    }
    pub(crate) fn generic_alias_object_attribute(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let _self = self.root(Value::Object(handle))?;
        let class = self.generic_alias_actual_class(handle)?;
        let candidate = self.lookup_type_attr(class, name)?;
        let _candidate = candidate
            .as_ref()
            .map(|value| self.root(value.clone()))
            .transpose()?;
        if let Some(value) = &candidate {
            if self.has_get(value)? && self.is_data(value)? {
                return self.descriptor_get(value.clone(), Some(Value::Object(handle)), class);
            }
        }
        if name == "__class__" && candidate.is_none() {
            return self.root(Value::Object(class));
        }
        if let Some(dictionary) = self.generic_alias_dictionary(handle)? {
            if let Some(value) = self.dict_get(dictionary, &Value::from(name))? {
                return self.root(value);
            }
        }
        if let Some(value) = candidate {
            return self.descriptor_get(value, Some(Value::Object(handle)), class);
        }
        if matches!(
            name,
            "__reduce__" | "__reduce_ex__" | "__copy__" | "__deepcopy__" | "__dir__"
        ) {
            return Err(RuntimeError::Unsupported(
                "native GenericAlias reduction/copy/directory protocols are not implemented",
            ));
        }
        self.generic_alias_missing_attribute(handle, name, false)?;
        unreachable!()
    }
    fn generic_alias_missing_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
        setting: bool,
    ) -> RuntimeResult<()> {
        let label = match self.generic_alias_native_class(handle)? {
            Some(class) => self.type_metadata(class)?.name,
            None => "types.GenericAlias".into(),
        };
        let message = if setting {
            format!(
                "'{label}' object has no attribute '{name}' and no __dict__ for setting new attributes"
            )
        } else {
            format!("'{label}' object has no attribute '{name}'")
        };
        let exception = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(message)],
            None,
        )?;
        self.exception_store_attribute_context(exception, "name", Some(Value::from(name)))?;
        self.exception_store_attribute_context(exception, "obj", Some(Value::Object(handle)))?;
        Err(self.raise(exception)?)
    }
    pub(crate) fn mutate_generic_alias_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        let _self = self.root(Value::Object(handle))?;
        let _value = value
            .as_ref()
            .map(|value| self.root(value.clone()))
            .transpose()?;
        let class = self.generic_alias_actual_class(handle)?;
        let candidate = self.lookup_type_attr(class, name)?;
        let _candidate = candidate
            .as_ref()
            .map(|value| self.root(value.clone()))
            .transpose()?;
        if let Some(descriptor) = &candidate {
            if self.is_data(descriptor)? {
                if name == "__parameters__"
                    && Some(descriptor.clone())
                        == self.get_attr(self.builtin_type(BuiltinType::GenericAlias)?, name)?
                {
                    return self.set_generic_alias_attribute(handle, name);
                }
                return self.assign_native_descriptor(
                    descriptor.clone(),
                    Value::Object(handle),
                    value,
                );
            }
        }
        if name == "__class__" {
            return Err(RuntimeError::Unsupported(
                "GenericAlias subtype class reassignment is not implemented",
            ));
        }
        if let Some(dictionary) = self.generic_alias_dictionary(handle)? {
            if let Some(value) = value {
                return self.dict_set(dictionary, Value::from(name), value);
            }
            if self.dict_remove(dictionary, &Value::from(name))?.is_some() {
                return Ok(());
            }
            return self.generic_alias_missing_attribute(handle, name, false);
        }
        if candidate.is_some() {
            let label = self.type_metadata(class)?.name;
            let exception = self.builtin_exception(
                BuiltinType::AttributeError,
                vec![Value::from(format!(
                    "'{label}' object attribute '{name}' is read-only"
                ))],
                None,
            )?;
            return Err(self.raise(exception)?);
        }
        self.generic_alias_missing_attribute(handle, name, value.is_some())
    }
    pub(crate) fn call_generic_alias_value(
        &mut self,
        handle: ObjectHandle,
        arguments: CallArgs,
    ) -> RuntimeResult<RootGuard> {
        let _self = self.root(Value::Object(handle))?;
        let class = self.generic_alias_actual_class(handle)?;
        let base = self.builtin_type(BuiltinType::GenericAlias)?;
        if let Some(method) = self.lookup_type_attr(class, "__call__")? {
            if Some(method.clone()) != self.get_attr(base, "__call__")? {
                let method = self.descriptor_get(method, Some(Value::Object(handle)), class)?;
                return self.call_value(method.get()?, arguments);
            }
        }
        self.generic_alias_call(handle, arguments)
    }
    pub(crate) fn initialize_generic_alias_subclass_type(
        &self,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        for (name, storage) in [
            (
                "__origin__",
                crate::member_descriptors::MemberStorage::GenericAliasOrigin,
            ),
            (
                "__args__",
                crate::member_descriptors::MemberStorage::GenericAliasArgs,
            ),
            (
                "__unpacked__",
                crate::member_descriptors::MemberStorage::GenericAliasUnpacked,
            ),
        ] {
            let descriptor =
                self.allocate_member_descriptor(crate::member_descriptors::MemberDescriptorInfo {
                    owner: class,
                    name: name.into(),
                    name_value: Value::from(name),
                    storage,
                    qualname: None,
                })?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        for (name, getter) in [
            ("__parameters__", alias_parameters as NativeCode),
            ("__typing_unpacked_tuple_args__", alias_unpacked_arguments),
        ] {
            let descriptor = self.getset_descriptor(class, name, None, Some(getter), None)?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        for (name, code) in [
            ("__getattribute__", alias_getattribute as NativeCode),
            ("__call__", alias_call),
        ] {
            let descriptor = self.slot_wrapper_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        let new = self.builtin_function(NativeFunction {
            code: alias_new,
            environment: None,
            metadata: FunctionMetadata {
                name: "__new__".into(),
                qualname: "GenericAlias.__new__".into(),
                module: "types".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.bind_builtin_receiver(new, Value::Object(class))?;
        self.set_attr(class, "__new__", Value::Object(new))
    }
}
fn receiver(heap: &Heap, environment: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(environment)?
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::GenericAlias))
        .ok_or_else(|| RuntimeError::TypeError("expected GenericAlias receiver".into()))
}
fn alias_parameters(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::Object(
        heap.generic_alias_parameters(receiver(heap, environment)?)?,
    ))
}
fn alias_unpacked_arguments(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let info = heap.generic_alias_info(receiver(heap, environment)?)?;
    Ok(
        if info.unpacked && info.origin == Value::Object(heap.builtin_type(BuiltinType::Tuple)?) {
            Value::Object(info.arguments)
        } else {
            Value::None
        },
    )
}
fn alias_getattribute(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if call.varargs.len() != 1 || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "expected one attribute name".into(),
        ));
    }
    let Value::Unicode(name) = &call.varargs[0] else {
        return Err(RuntimeError::TypeError(
            "attribute name must be string".into(),
        ));
    };
    heap.generic_alias_attribute(receiver(heap, environment)?, name)?
        .get()
}
fn alias_call(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let arguments = CallArgs {
        arguments: call
            .varargs
            .into_iter()
            .map(Argument::Positional)
            .chain(
                call.varkw
                    .into_iter()
                    .map(|(name, value)| Argument::Keyword(name, value)),
            )
            .collect(),
    };
    heap.generic_alias_call(receiver(heap, environment)?, arguments)?
        .get()
}
fn alias_new(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let Some(class) = call
        .varargs
        .first()
        .and_then(Value::object)
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Type))
    else {
        return Err(RuntimeError::TypeError(
            "types.GenericAlias.__new__(X): X is not a type object".into(),
        ));
    };
    let base = heap.builtin_type(BuiltinType::GenericAlias)?;
    if !heap.is_subclass(class, base)? {
        return Err(RuntimeError::TypeError(format!(
            "types.GenericAlias.__new__({0}): {0} is not a subtype of types.GenericAlias",
            heap.type_metadata(class)?.name
        )));
    }
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "GenericAlias() takes no keyword arguments".into(),
        ));
    }
    if call.varargs.len() != 3 {
        return Err(RuntimeError::TypeError(format!(
            "GenericAlias expected 2 arguments, got {}",
            call.varargs.len() - 1
        )));
    }
    heap.generic_alias_subtype(
        class,
        call.varargs[1].clone(),
        call.varargs[2].clone(),
        false,
    )
    .map(Value::Object)
}
