//! Real native descriptor layouts with subtype identity and traced dictionaries.
use crate::*;
impl Heap {
    pub(crate) fn descriptor_layout_base(&self, h: ObjectHandle) -> RuntimeResult<BuiltinType> {
        Ok(match self.kind(h)? {
            ObjectKind::ClassMethod => BuiltinType::ClassMethod,
            ObjectKind::StaticMethod => BuiltinType::StaticMethod,
            ObjectKind::Property => BuiltinType::Property,
            _ => {
                return Err(RuntimeError::TypeError(
                    "expected native descriptor layout".into(),
                ))
            }
        })
    }
    pub(crate) fn native_layout_override(
        &self,
        h: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<Option<Value>> {
        let class = self.descriptor_layout_class(h)?;
        let base = self.builtin_type(self.descriptor_layout_base(h)?)?;
        for owner in self.type_mro(class)? {
            if owner == base {
                break;
            }
            if let Some(value) = self.get_attr(owner, name)? {
                return Ok(Some(value));
            }
        }
        Ok(None)
    }
    fn layout_slot(&self, value: &Value, name: &str) -> RuntimeResult<bool> {
        if let Some(h) = value.object() {
            if self.kind(h)? == ObjectKind::Property {
                return Ok(matches!(name, "__get__" | "__set__" | "__delete__"));
            }
        }
        Ok(match self.special_class(value)? {
            Some(c) => self.lookup_type_attr(c, name)?.is_some(),
            None => false,
        })
    }
    fn layout_managed_field(&self, h: ObjectHandle, name: &str) -> RuntimeResult<bool> {
        Ok(if self.kind(h)? == ObjectKind::Property {
            matches!(
                name,
                "fget"
                    | "fset"
                    | "fdel"
                    | "__doc__"
                    | "__name__"
                    | "__isabstractmethod__"
                    | "__class__"
                    | "__dict__"
            )
        } else {
            matches!(
                name,
                "__func__"
                    | "__wrapped__"
                    | "__isabstractmethod__"
                    | "__class__"
                    | "__dict__"
                    | "__annotations__"
                    | "__annotate__"
            )
        })
    }
    pub(crate) fn native_layout_attribute_override(
        &mut self,
        h: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<Option<RootGuard>> {
        let class = self.descriptor_layout_class(h)?;
        let candidate = self.native_layout_override(h, name)?;
        if let Some(value) = &candidate {
            if self.layout_slot(value, "__get__")?
                && (self.layout_slot(value, "__set__")? || self.layout_slot(value, "__delete__")?)
            {
                return self
                    .descriptor_get(value.clone(), Some(Value::Object(h)), class)
                    .map(Some);
            }
        }
        if candidate.is_some() || !self.layout_managed_field(h, name)? {
            if let Some(dict) = self.descriptor_layout_dictionary(h)? {
                if let Some(v) = self.dict_get(dict, &Value::from(name))? {
                    return self.root(v).map(Some);
                }
            }
        }
        match candidate {
            Some(value) => self
                .descriptor_get(value, Some(Value::Object(h)), class)
                .map(Some),
            None => Ok(None),
        }
    }
    pub(crate) fn native_layout_mutation(
        &self,
        h: ObjectHandle,
        name: &str,
        value: Option<Value>,
    ) -> RuntimeResult<bool> {
        let candidate = self.native_layout_override(h, name)?;
        if let Some(descriptor) = &candidate {
            if self.layout_slot(descriptor, "__set__")?
                || self.layout_slot(descriptor, "__delete__")?
            {
                self.assign_native_descriptor(descriptor.clone(), Value::Object(h), value)?;
                return Ok(true);
            }
        }
        if candidate.is_none() && self.layout_managed_field(h, name)? {
            return Ok(false);
        }
        if let Some(dict) = self.descriptor_layout_dictionary(h)? {
            if let Some(v) = value {
                self.dict_set(dict, Value::from(name), v)?;
            } else if self.dict_remove(dict, &Value::from(name))?.is_none() {
                return Err(RuntimeError::AttributeMissing {
                    object: h,
                    name: name.into(),
                });
            }
            return Ok(true);
        }
        let class = self.descriptor_layout_class(h)?;
        let message = if candidate.is_some() {
            format!(
                "'{}' object attribute '{name}' is read-only",
                self.type_metadata(class)?.name
            )
        } else {
            format!(
                "'{}' object has no attribute '{name}'",
                self.type_metadata(class)?.name
            )
        };
        Err(self.raise(self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(message)],
            None,
        )?)?)
    }
    pub(crate) fn assign_native_descriptor(
        &self,
        descriptor: Value,
        instance: Value,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        let _roots = [self.root(descriptor.clone())?, self.root(instance.clone())?];
        let name = if value.is_some() {
            "__set__"
        } else {
            "__delete__"
        };
        if let Some(h) = descriptor
            .object()
            .filter(|h| self.kind(*h) == Ok(ObjectKind::Property))
        {
            if self.native_layout_override(h, name)?.is_none() {
                return self.clone().property_set(h, instance, value);
            }
        }
        let mut args = vec![instance];
        if let Some(v) = value {
            args.push(v);
        }
        invoke_special(self, &descriptor, name, &args)?
            .ok_or_else(|| RuntimeError::TypeError(format!("descriptor has no {name}")))?;
        Ok(())
    }
    pub(crate) fn descriptor_subtype_dictionary(
        &self,
        class: ObjectHandle,
        base: BuiltinType,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        if base != BuiltinType::Property {
            return self.dict().map(Some);
        }
        if self.type_has_instance_dictionary(class)?{self.dict().map(Some)}else{Ok(None)}
    }
    pub(crate) fn initialize_method_decorator(
        &self,
        h: ObjectHandle,
        wrapped: Value,
    ) -> RuntimeResult<()> {
        let _roots = [self.root(Value::Object(h))?, self.root(wrapped.clone())?];
        self.store_decorator_value(h, wrapped.clone())?;
        for name in ["__module__", "__name__", "__qualname__", "__doc__"] {
            if wrapped.object().is_none() {
                continue;
            }
            let value = match self.clone().get_attribute(wrapped.clone(), name) {
                Ok(v) => v,
                Err(e) if self.error_matches(&e, BuiltinType::AttributeError)? => {
                    if let RuntimeError::Raised(h) = e {
                        self.clear_exception(h)?;
                    }
                    continue;
                }
                Err(e) => return Err(e),
            };
            self.clone()
                .set_attribute(Value::Object(h), name, value.get()?)?;
        }
        Ok(())
    }
    pub(crate) fn method_decorator_attribute(
        &mut self,
        h: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let _root = self.root(Value::Object(h))?;
        if let Some(value) = self.native_layout_attribute_override(h, name)? {
            return Ok(value);
        }
        let value = match name {
            "__class__" => Value::Object(self.descriptor_layout_class(h)?),
            "__dict__" => Value::Object(self.descriptor_layout_dictionary(h)?.unwrap()),
            "__func__" | "__wrapped__" => self.decorator_value(h)?,
            "__isabstractmethod__" => {
                Value::Bool(self.value_is_abstract(self.decorator_value(h)?)?)
            }
            "__annotations__" | "__annotate__" => {
                let dict = self.descriptor_layout_dictionary(h)?.unwrap();
                if let Some(v) = self.dict_get(dict, &Value::from(name))? {
                    v
                } else {
                    let v = self.get_attribute(self.decorator_value(h)?, name)?;
                    self.dict_set(dict, Value::from(name), v.get()?)?;
                    v.get()?
                }
            }
            _ => {
                let class = self.descriptor_layout_class(h)?;
                if let Some(v) = self.lookup_type_attr(class, name)? {
                    return self.descriptor_get(v, Some(Value::Object(h)), class);
                }
                return Err(RuntimeError::AttributeMissing {
                    object: h,
                    name: name.into(),
                });
            }
        };
        self.root(value)
    }
    pub(crate) fn mutate_method_decorator(
        &self,
        h: ObjectHandle,
        name: &str,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        if self.native_layout_mutation(h, name, value.clone())? {
            return Ok(());
        }
        if name == "__dict__" {
            return self.replace_descriptor_dictionary(
                h,
                value.and_then(|v| v.object()).ok_or_else(|| {
                    RuntimeError::TypeError(
                        "__dict__ must be set to a dictionary, not deleted".into(),
                    )
                })?,
            );
        }
        if name == "__class__" {
            return self.reject_object_attribute_mutation(h, name);
        }
        if matches!(name, "__annotations__" | "__annotate__") {
            let dict = self.descriptor_layout_dictionary(h)?.unwrap();
            if let Some(v) = value {
                return self.dict_set(dict, Value::from(name), v);
            }
            if self.dict_remove(dict, &Value::from(name))?.is_none() {
                return Err(RuntimeError::AttributeMissing {
                    object: h,
                    name: name.into(),
                });
            }
            return Ok(());
        }
        let text = if matches!(name, "__func__" | "__wrapped__") {
            "readonly attribute".into()
        } else {
            format!(
                "attribute '{name}' of '{}' objects is not writable",
                self.descriptor_layout_base(h)?.name()
            )
        };
        Err(self.raise(self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(text)],
            None,
        )?)?)
    }
    pub(crate) fn initialize_descriptor_layout_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        if !matches!(
            kind,
            BuiltinType::ClassMethod | BuiltinType::StaticMethod | BuiltinType::Property
        ) {
            return Ok(());
        }
        let new = self.builtin_function(NativeFunction {
            code: layout_new,
            environment: Some(class),
            metadata: FunctionMetadata {
                name: "__new__".into(),
                qualname: format!("{}.__new__", kind.name()),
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
        let init = self.slot_wrapper_descriptor(class, "__init__", None, layout_init)?;
        self.set_attr(class, "__init__", Value::Object(init))?;
        if kind != BuiltinType::Property {
            let get = self.slot_wrapper_descriptor(class, "__get__", None, decorator_get)?;
            self.set_attr(class, "__get__", Value::Object(get))?;
        }
        if kind == BuiltinType::StaticMethod {
            let call = self.slot_wrapper_descriptor(class, "__call__", None, decorator_call)?;
            self.set_attr(class, "__call__", Value::Object(call))?;
        }
        Ok(())
    }
    pub(crate) fn call_static_decorator(
        &mut self,
        h: ObjectHandle,
        arguments: CallArgs,
    ) -> RuntimeResult<RootGuard> {
        if let Some(custom) = self.native_layout_override(h, "__call__")? {
            let class = self.descriptor_layout_class(h)?;
            let bound = self.descriptor_get(custom, Some(Value::Object(h)), class)?;
            let bound = bound.get()?;
            let target = bound
                .object()
                .ok_or_else(|| RuntimeError::TypeError("__call__ is not callable".into()))?;
            return self.call(target, arguments);
        }
        let value = self.decorator_value(h)?;
        let target = match value.object() {
            Some(h) => h,
            None => {
                return Err(RuntimeError::TypeError(format!(
                    "'{}' object is not callable",
                    self.type_metadata(self.type_of(&value)?)?.name
                )))
            }
        };
        self.call(target, arguments)
    }
}
fn layout_new(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let base = env.unwrap();
    let cls = call
        .varargs
        .first()
        .and_then(Value::object)
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Type))
        .ok_or_else(|| RuntimeError::TypeError("__new__ requires a type argument".into()))?;
    if !heap.is_subclass(cls, base)? {
        return Err(RuntimeError::TypeError(format!(
            "{}.__new__({}): {} is not a subtype of {}",
            heap.type_metadata(base)?.name,
            heap.type_metadata(cls)?.name,
            heap.type_metadata(cls)?.name,
            heap.type_metadata(base)?.name
        )));
    }
    let kind = heap.builtin_class_identity(base)?.unwrap();
    let h = if kind == BuiltinType::Property {
        let dict = heap.descriptor_subtype_dictionary(cls, kind)?;
        heap.allocate_property_of(
            cls,
            PropertyInfo {
                fget: Value::None,
                fset: Value::None,
                fdel: Value::None,
                doc: Value::None,
                name: None,
                getter_doc: false,
            },
            dict,
        )?
    } else {
        heap.allocate_method_decorator(cls, Value::None)?
    };
    Ok(Value::Object(h))
}
fn layout_init(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = heap.native_method_receiver(env)?.object().unwrap();
    if heap.kind(h)? == ObjectKind::Property {
        let args = CallArgs {
            arguments: call
                .varargs
                .into_iter()
                .map(Argument::Positional)
                .chain(call.varkw.into_iter().map(|(k, v)| Argument::Keyword(k, v)))
                .collect(),
        };
        heap.property_initialize_arguments(h, &args)?;
        return Ok(Value::None);
    }
    let name = heap.descriptor_layout_base(h)?.name();
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes no keyword arguments"
        )));
    }
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "{name} expected 1 argument, got {}",
            call.varargs.len()
        )));
    }
    heap.initialize_method_decorator(h, call.varargs[0].clone())?;
    Ok(Value::None)
}
fn decorator_get(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if call.varargs.is_empty() || call.varargs.len() > 2 || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "__get__ requires 1 or 2 arguments".into(),
        ));
    }
    let h = heap.native_method_receiver(env)?.object().unwrap();
    if call.varargs[0] == Value::None && call.varargs.get(1).is_none_or(|v| *v == Value::None) {
        return Err(RuntimeError::TypeError(
            "__get__(None, None) is invalid".into(),
        ));
    }
    if heap.kind(h)? == ObjectKind::StaticMethod {
        return heap.decorator_value(h);
    }
    let owner = match call.varargs.get(1) {
        Some(v) if *v != Value::None => v.clone(),
        _ => Value::Object(heap.type_of(&call.varargs[0])?),
    };
    Ok(Value::Object(
        heap.bound_method(heap.wrapper_function(h)?, owner)?,
    ))
}
fn decorator_call(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = heap.native_method_receiver(env)?.object().unwrap();
    let args = CallArgs {
        arguments: call
            .varargs
            .into_iter()
            .map(Argument::Positional)
            .chain(call.varkw.into_iter().map(|(k, v)| Argument::Keyword(k, v)))
            .collect(),
    };
    let value = heap.decorator_value(h)?;
    let target = value.object().ok_or_else(|| {
        RuntimeError::TypeError(format!("'{}' object is not callable", value.kind()))
    })?;
    heap.call(target, args)?.get()
}
