//! Actual native get/set descriptors with checked receivers and traced owners.
use crate::*;

/// Native callbacks receive an environment tuple whose first item is the
/// receiver. A getter takes no arguments. A setter takes the assigned value;
/// deletion invokes the same setter with no arguments, preserving None values.
#[derive(Clone, Debug)]
pub struct GetSetDescriptorInfo {
    pub owner: ObjectHandle,
    pub name: String,
    pub doc: Option<String>,
    pub getter: Option<NativeCode>,
    pub setter: Option<NativeCode>,
    pub(crate) qualname_cache: Option<String>,
}

impl Heap {
    pub fn getset_descriptor(
        &self,
        owner: ObjectHandle,
        name: &str,
        doc: Option<&str>,
        getter: Option<NativeCode>,
        setter: Option<NativeCode>,
    ) -> RuntimeResult<ObjectHandle> {
        if self.kind(owner)? != ObjectKind::Type {
            return Err(RuntimeError::TypeError(
                "descriptor owner must be type".into(),
            ));
        }
        self.allocate_getset_descriptor(GetSetDescriptorInfo {
            owner,
            name: name.into(),
            doc: doc.map(str::to_owned),
            getter,
            setter,
            qualname_cache: None,
        })
    }

    fn check_getset_receiver(
        &self,
        info: &GetSetDescriptorInfo,
        receiver: &Value,
    ) -> RuntimeResult<()> {
        let actual = self.type_of(receiver)?;
        if !self.is_subclass(actual, info.owner)? {
            return Err(RuntimeError::TypeError(format!(
                "descriptor '{}' for '{}' objects doesn't apply to a '{}' object",
                info.name,
                self.type_metadata(info.owner)?.name,
                self.type_metadata(actual)?.name,
            )));
        }
        Ok(())
    }

    fn getset_access_error(
        &self,
        info: &GetSetDescriptorInfo,
        access: &str,
    ) -> RuntimeResult<RuntimeError> {
        let exception = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(format!(
                "attribute '{}' of '{}' objects is not {access}",
                info.name,
                self.type_metadata(info.owner)?.name,
            ))],
            None,
        )?;
        self.raise(exception)
    }

    fn call_getset_callback(
        &mut self,
        info: &GetSetDescriptorInfo,
        code: NativeCode,
        receiver: Value,
        value: Option<Value>,
    ) -> RuntimeResult<RootGuard> {
        let _receiver = self.root(receiver.clone())?;
        let _value = value
            .as_ref()
            .map(|value| self.root(value.clone()))
            .transpose()?;
        let environment = self.tuple(vec![receiver])?;
        let _environment = self.root(Value::Object(environment))?;
        let function = self.builtin_function(NativeFunction {
            code,
            environment: Some(environment),
            metadata: FunctionMetadata {
                name: info.name.clone(),
                qualname: format!("{}.{}", self.type_qualname(info.owner)?, info.name),
                module: "builtins".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.call(
            function,
            CallArgs {
                arguments: value.into_iter().map(Argument::Positional).collect(),
            },
        )
    }

    /// Class access returns the descriptor. The public __get__ wrapper handles
    /// its owner argument separately because getset getters ignore that value.
    pub fn getset_descriptor_get(
        &mut self,
        descriptor: ObjectHandle,
        instance: Option<Value>,
    ) -> RuntimeResult<RootGuard> {
        let _descriptor = self.root(Value::Object(descriptor))?;
        let info = self.getset_descriptor_info(descriptor)?;
        let Some(instance) = instance.filter(|value| !matches!(value, Value::None)) else {
            return self.root(Value::Object(descriptor));
        };
        let _instance = self.root(instance.clone())?;
        self.check_getset_receiver(&info, &instance)?;
        let Some(getter) = info.getter else {
            return Err(self.getset_access_error(&info, "readable")?);
        };
        self.call_getset_callback(&info, getter, instance, None)
    }

    pub fn assign_getset_descriptor(
        &mut self,
        descriptor: ObjectHandle,
        instance: Value,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        let _roots = [
            self.root(Value::Object(descriptor))?,
            self.root(instance.clone())?,
        ];
        let _value = value
            .as_ref()
            .map(|value| self.root(value.clone()))
            .transpose()?;
        let info = self.getset_descriptor_info(descriptor)?;
        self.check_getset_receiver(&info, &instance)?;
        let Some(setter) = info.setter else {
            return Err(self.getset_access_error(&info, "writable")?);
        };
        self.call_getset_callback(&info, setter, instance, value)?;
        Ok(())
    }

    /// Raw rendering shared by ops and the canonical __repr__ wrapper. It does
    /// not invoke the descriptor's own repr protocol.
    pub fn getset_descriptor_representation(
        &self,
        descriptor: ObjectHandle,
    ) -> RuntimeResult<String> {
        let _descriptor = self.root(Value::Object(descriptor))?;
        let info = self.getset_descriptor_info(descriptor)?;
        Ok(format!(
            "<attribute '{}' of '{}' objects>",
            info.name,
            self.type_metadata(info.owner)?.name,
        ))
    }

    pub(crate) fn initialize_getset_descriptor_type(
        &self,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        for (name, doc, code) in [
            (
                "__get__",
                "Return an attribute of instance, which is of type owner.",
                descriptor_get as NativeCode,
            ),
            (
                "__set__",
                "Set an attribute of instance to value.",
                descriptor_set,
            ),
            (
                "__delete__",
                "Delete an attribute of instance.",
                descriptor_delete,
            ),
            ("__repr__", "Return repr(self).", descriptor_repr),
        ] {
            let method = self.slot_wrapper_descriptor(class, name, Some(doc), code)?;
            self.set_attr(class, name, Value::Object(method))?;
        }
        Ok(())
    }

    pub(crate) fn getset_descriptor_attribute(
        &mut self,
        descriptor: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let _descriptor = self.root(Value::Object(descriptor))?;
        let info = self.getset_descriptor_info(descriptor)?;
        let class = self.builtin_type(BuiltinType::GetSetDescriptor)?;
        let value = match name {
            "__name__" => Some(Value::from(info.name.clone())),
            "__objclass__" => Some(Value::Object(info.owner)),
            "__doc__" => Some(info.doc.map(Value::from).unwrap_or(Value::None)),
            "__qualname__" => Some(Value::from(self.getset_descriptor_qualname(descriptor)?)),
            "__class__" => Some(Value::Object(class)),
            _ => None,
        };
        if let Some(value) = value {
            return self.root(value);
        }
        if let Some(value) = self.lookup_type_attr(class, name)? {
            return self.descriptor_get(value, Some(Value::Object(descriptor)), class);
        }
        Err(RuntimeError::AttributeMissing {
            object: descriptor,
            name: name.into(),
        })
    }

    pub(crate) fn mutate_getset_descriptor_attribute(
        &self,
        descriptor: ObjectHandle,
        name: &str,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        let _descriptor = self.root(Value::Object(descriptor))?;
        let _value = value
            .as_ref()
            .map(|value| self.root(value.clone()))
            .transpose()?;
        self.getset_descriptor_info(descriptor)?;
        if name == "__class__" {
            let Some(value) = value else {
                return Err(RuntimeError::TypeError(
                    "can't delete __class__ attribute".into(),
                ));
            };
            let is_type = match value.object() {
                Some(handle) => self.kind(handle)? == ObjectKind::Type,
                None => false,
            };
            if !is_type {
                return Err(RuntimeError::TypeError(format!(
                    "__class__ must be set to a class, not '{}' object",
                    self.type_metadata(self.type_of(&value)?)?.name,
                )));
            }
            return Err(RuntimeError::TypeError(
                "__class__ assignment only supported for mutable types or ModuleType subclasses"
                    .into(),
            ));
        }
        let class = self.builtin_type(BuiltinType::GetSetDescriptor)?;
        let known = self.lookup_type_attr(class, name)?.is_some();
        let message = match name {
            "__name__" | "__objclass__" => "readonly attribute".into(),
            "__doc__" | "__qualname__" => {
                format!("attribute '{name}' of 'getset_descriptor' objects is not writable")
            }
            _ if known => format!("'getset_descriptor' object attribute '{name}' is read-only"),
            _ => format!(
                "'getset_descriptor' object has no attribute '{name}' and no __dict__ for setting new attributes"
            ),
        };
        let error = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(message)],
            None,
        )?;
        if !known
            && !matches!(
                name,
                "__name__" | "__objclass__" | "__doc__" | "__qualname__"
            )
        {
            self.exception_store_attribute_context(error, "name", Some(Value::from(name)))?;
            self.exception_store_attribute_context(error, "obj", Some(Value::Object(descriptor)))?;
        }
        Err(self.raise(error)?)
    }
}

fn slot_receiver(
    heap: &Heap,
    environment: Option<ObjectHandle>,
    name: &str,
) -> RuntimeResult<ObjectHandle> {
    let receiver = heap.native_method_receiver(environment)?;
    if let Some(descriptor) = receiver
        .object()
        .filter(|handle| heap.kind(*handle) == Ok(ObjectKind::GetSetDescriptor))
    {
        return Ok(descriptor);
    }
    Err(RuntimeError::TypeError(format!(
        "descriptor '{name}' requires a 'getset_descriptor' object but received a '{}'",
        heap.type_metadata(heap.type_of(&receiver)?)?.name,
    )))
}

fn reject_keywords(call: &BoundCall, name: &str) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "wrapper {name}() takes no keyword arguments"
        )));
    }
    Ok(())
}

fn descriptor_get(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let descriptor = slot_receiver(heap, environment, "__get__")?;
    reject_keywords(&call, "__get__")?;
    let count = call.varargs.len();
    if !(1..=2).contains(&count) {
        return Err(RuntimeError::TypeError(format!(
            "__get__ expected at {} {} argument{}, got {count}",
            if count == 0 { "least" } else { "most" },
            if count == 0 { 1 } else { 2 },
            if count == 0 { "" } else { "s" },
        )));
    }
    let instance = call.varargs[0].clone();
    if matches!(instance, Value::None)
        && call
            .varargs
            .get(1)
            .is_none_or(|owner| matches!(owner, Value::None))
    {
        return Err(RuntimeError::TypeError(
            "__get__(None, None) is invalid".into(),
        ));
    }
    heap.getset_descriptor_get(descriptor, Some(instance))?
        .get()
}

fn descriptor_set(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let descriptor = slot_receiver(heap, environment, "__set__")?;
    reject_keywords(&call, "__set__")?;
    if call.varargs.len() != 2 {
        return Err(RuntimeError::TypeError(format!(
            "__set__ expected 2 arguments, got {}",
            call.varargs.len(),
        )));
    }
    heap.assign_getset_descriptor(
        descriptor,
        call.varargs[0].clone(),
        Some(call.varargs[1].clone()),
    )?;
    Ok(Value::None)
}

fn descriptor_delete(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let descriptor = slot_receiver(heap, environment, "__delete__")?;
    reject_keywords(&call, "__delete__")?;
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "expected 1 argument, got {}",
            call.varargs.len(),
        )));
    }
    heap.assign_getset_descriptor(descriptor, call.varargs[0].clone(), None)?;
    Ok(Value::None)
}

fn descriptor_repr(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let descriptor = slot_receiver(heap, environment, "__repr__")?;
    reject_keywords(&call, "__repr__")?;
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "expected 0 arguments, got {}",
            call.varargs.len(),
        )));
    }
    heap.getset_descriptor_representation(descriptor)
        .map(Value::from)
}
