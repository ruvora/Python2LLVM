use crate::*;

/// A real native method descriptor. The callback receives an environment tuple
/// whose first element is the actual bound receiver, including primitive str.
#[derive(Clone, Debug)]
pub struct MethodDescriptorInfo {
    pub slot_wrapper: bool,
    pub owner: ObjectHandle,
    pub name: String,
    pub qualname: String,
    pub doc: Option<String>,
    pub code: NativeCode,
}
#[derive(Clone, Debug)]
pub struct MethodWrapperInfo {
    pub descriptor: ObjectHandle,
    pub receiver: Value,
}
impl Heap {
    pub fn class_method_descriptor(
        &self,
        owner: ObjectHandle,
        name: &str,
        doc: Option<&str>,
        code: NativeCode,
    ) -> RuntimeResult<ObjectHandle> {
        if self.kind(owner)? != ObjectKind::Type {
            return Err(RuntimeError::TypeError(
                "descriptor owner must be type".into(),
            ));
        }
        self.allocate_class_method_descriptor(MethodDescriptorInfo {
            slot_wrapper: false,
            owner,
            name: name.into(),
            qualname: format!("{}.{name}", self.type_qualname(owner)?),
            doc: doc.map(str::to_owned),
            code,
        })
    }
    pub fn native_method_receiver(
        &self,
        environment: Option<ObjectHandle>,
    ) -> RuntimeResult<Value> {
        let environment = environment
            .ok_or_else(|| RuntimeError::TypeError("missing native method receiver".into()))?;
        self.tuple_items(environment)?
            .into_iter()
            .next()
            .ok_or_else(|| RuntimeError::TypeError("missing native method receiver".into()))
    }
    pub fn method_descriptor(
        &self,
        owner: ObjectHandle,
        name: &str,
        doc: Option<&str>,
        code: NativeCode,
    ) -> RuntimeResult<ObjectHandle> {
        if self.kind(owner)? != ObjectKind::Type {
            return Err(RuntimeError::TypeError(
                "descriptor owner must be type".into(),
            ));
        }
        self.allocate_method_descriptor(MethodDescriptorInfo {
            slot_wrapper: false,
            owner,
            name: name.into(),
            qualname: format!("{}.{name}", self.type_qualname(owner)?),
            doc: doc.map(str::to_owned),
            code,
        })
    }
    pub fn slot_wrapper_descriptor(
        &self,
        owner: ObjectHandle,
        name: &str,
        doc: Option<&str>,
        code: NativeCode,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate_method_descriptor(MethodDescriptorInfo {
            slot_wrapper: true,
            owner,
            name: name.into(),
            qualname: format!("{}.{name}", self.type_qualname(owner)?),
            doc: doc.map(str::to_owned),
            code,
        })
    }
    fn check_method_receiver(
        &self,
        info: &MethodDescriptorInfo,
        receiver: &Value,
        class_bound: bool,
    ) -> RuntimeResult<()> {
        if class_bound {
            let owner = self.type_metadata(info.owner)?.name;
            let Some(class) = receiver
                .object()
                .filter(|h| self.kind(*h) == Ok(ObjectKind::Type))
            else {
                return Err(RuntimeError::TypeError(format!(
                    "descriptor '{}' for type '{owner}' needs a type, not a '{}' as arg 2",
                    info.name,
                    self.type_metadata(self.type_of(receiver)?)?.name
                )));
            };
            if !self.is_subclass(class, info.owner)? {
                return Err(RuntimeError::TypeError(format!(
                    "descriptor '{}' requires a subtype of '{owner}' but received '{}'",
                    info.name,
                    self.type_metadata(class)?.name
                )));
            }
            return Ok(());
        }
        if !self.is_subclass(self.type_of(receiver)?, info.owner)? {
            if info.slot_wrapper {
                return Err(RuntimeError::TypeError(format!(
                    "descriptor '{}' requires a '{}' object but received a '{}'",
                    info.name,
                    self.type_metadata(info.owner)?.name,
                    self.type_metadata(self.type_of(receiver)?)?.name
                )));
            }
            return Err(RuntimeError::TypeError(format!(
                "descriptor '{}' for '{}' objects doesn't apply to a '{}' object",
                info.name,
                self.type_metadata(info.owner)?.name,
                self.type_metadata(self.type_of(receiver)?)?.name
            )));
        }
        Ok(())
    }
    pub fn bind_method_descriptor(
        &self,
        descriptor: ObjectHandle,
        receiver: Value,
    ) -> RuntimeResult<RootGuard> {
        let _roots = [
            self.root(Value::Object(descriptor))?,
            self.root(receiver.clone())?,
        ];
        let info = self.method_descriptor_info(descriptor)?;
        let class_bound = self.kind(descriptor)? == ObjectKind::ClassMethodDescriptor;
        self.check_method_receiver(&info, &receiver, class_bound)?;
        if info.slot_wrapper {
            return self.root(Value::Object(self.allocate_method_wrapper(
                MethodWrapperInfo {
                    descriptor,
                    receiver,
                },
            )?));
        }
        let environment = self.tuple(vec![receiver.clone()])?;
        let _environment = self.root(Value::Object(environment))?;
        let qualname = if class_bound {
            let class = receiver.object().expect("validated class method receiver");
            format!("{}.{}", self.type_qualname(class)?, info.name)
        } else {
            info.qualname
        };
        let function = self.builtin_function(NativeFunction {
            code: info.code,
            environment: Some(environment),
            metadata: FunctionMetadata {
                name: info.name,
                qualname,
                module: "builtins".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.bind_builtin_descriptor_receiver(function, receiver)?;
        self.set_function_attribute(function, "__module__", Value::None)?;
        self.store_native_method_doc(function, info.doc)?;
        self.root(Value::Object(function))
    }
    pub(crate) fn call_method_wrapper(
        &mut self,
        wrapper: ObjectHandle,
        arguments: CallArgs,
    ) -> RuntimeResult<RootGuard> {
        let info = self.method_wrapper_info(wrapper)?;
        let descriptor = self.method_descriptor_info(info.descriptor)?;
        let environment = self.tuple(vec![info.receiver])?;
        let _environment = self.root(Value::Object(environment))?;
        let function = self.builtin_function(NativeFunction {
            code: descriptor.code,
            environment: Some(environment),
            metadata: FunctionMetadata {
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.call(function, arguments)
    }
    pub(crate) fn method_wrapper_attribute(
        &self,
        wrapper: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let info = self.method_wrapper_info(wrapper)?;
        if name == "__self__" {
            return self.root(info.receiver);
        }
        if name == "__class__" {
            return self.root(Value::Object(
                self.builtin_type(BuiltinType::MethodWrapper)?,
            ));
        }
        if name == "__get__" {
            return Err(RuntimeError::AttributeMissing {
                object: wrapper,
                name: name.into(),
            });
        }
        match self.method_descriptor_attribute(info.descriptor, name) {
            Err(RuntimeError::AttributeMissing { .. }) => Err(RuntimeError::AttributeMissing {
                object: wrapper,
                name: name.into(),
            }),
            result => result,
        }
    }
    pub(crate) fn call_method_descriptor(
        &mut self,
        descriptor: ObjectHandle,
        mut arguments: CallArgs,
    ) -> RuntimeResult<RootGuard> {
        let info = self.method_descriptor_info(descriptor)?;
        let Some(Argument::Positional(receiver)) = arguments.arguments.first() else {
            if info.slot_wrapper || self.kind(descriptor)? == ObjectKind::ClassMethodDescriptor {
                return Err(RuntimeError::TypeError(format!(
                    "descriptor '{}' of '{}' object needs an argument",
                    info.name,
                    self.type_metadata(info.owner)?.name
                )));
            }
            return Err(RuntimeError::TypeError(format!(
                "unbound method {}() needs an argument",
                info.qualname
            )));
        };
        let receiver = receiver.clone();
        self.check_method_receiver(
            &info,
            &receiver,
            self.kind(descriptor)? == ObjectKind::ClassMethodDescriptor,
        )?;
        arguments.arguments.remove(0);
        let method = self.bind_method_descriptor(descriptor, receiver)?;
        self.call(method.get()?.object().unwrap(), arguments)
    }
    pub(crate) fn method_descriptor_attribute(
        &self,
        descriptor: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let info = self.method_descriptor_info(descriptor)?;
        let value = match name {
            "__name__" => Value::from(info.name),
            "__qualname__" => Value::from(info.qualname),
            "__doc__" => info.doc.map(Value::from).unwrap_or(Value::None),
            "__objclass__" => Value::Object(info.owner),
            "__class__" => Value::Object(self.builtin_type(
                if self.kind(descriptor)? == ObjectKind::ClassMethodDescriptor {
                    BuiltinType::ClassMethodDescriptor
                } else if info.slot_wrapper {
                    BuiltinType::WrapperDescriptor
                } else {
                    BuiltinType::MethodDescriptor
                },
            )?),
            "__get__" | "__call__" => {
                return Err(RuntimeError::Unsupported(
                    "method-descriptor wrapper-slot objects are not implemented; native descriptor binding and direct invocation are supported",
                ));
            }
            _ => {
                return Err(RuntimeError::AttributeMissing {
                    object: descriptor,
                    name: name.into(),
                });
            }
        };
        self.root(value)
    }
}
