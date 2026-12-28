//! Actual native property descriptors. No Python interpreter or proxy instance.
use crate::{
    Argument, BoundCall, BuiltinType, CallArgs, FunctionMetadata, Heap, NativeFunction,
    ObjectHandle, ObjectKind, Parameter, ParameterKind, RootGuard, RuntimeError, RuntimeResult,
    Signature, Value,
};

#[derive(Clone, Debug)]
pub struct PropertyInfo {
    pub fget: Value,
    pub fset: Value,
    pub fdel: Value,
    pub doc: Value,
    pub name: Option<Value>,
    pub getter_doc: bool,
}

impl Heap {
    pub fn property(
        &mut self,
        fget: Value,
        fset: Value,
        fdel: Value,
        doc: Value,
    ) -> RuntimeResult<ObjectHandle> {
        let roots = [
            self.root(fget.clone())?,
            self.root(fset.clone())?,
            self.root(fdel.clone())?,
            self.root(doc.clone())?,
        ];
        let handle=self.allocate_property(PropertyInfo{fget:Value::None,fset:Value::None,fdel:Value::None,doc:Value::None,name:None,getter_doc:false})?;
        let _root=self.root(Value::Object(handle))?;
        self.property_initialize_values(handle,fget,fset,fdel,doc)?;
        drop(roots);Ok(handle)
    }
    pub(crate) fn property_initialize_values(&mut self,handle:ObjectHandle,fget:Value,fset:Value,fdel:Value,doc:Value)->RuntimeResult<()> {
        let _root=self.root(Value::Object(handle))?;
        let mut info=PropertyInfo{fget,fset,fdel,doc:Value::None,name:None,getter_doc:false};
        self.store_property_info(handle,info.clone())?;
        info.doc=doc;
        if matches!(info.doc, Value::None) && !matches!(info.fget, Value::None) {
            if info.fget.object().is_none() {
                return Err(RuntimeError::Unsupported(
                    "primitive getter __doc__ inference is not implemented",
                ));
            }
            if let Some(doc) = self.property_optional_attribute(info.fget.clone(), "__doc__")? {
                if !matches!(doc, Value::None) {
                    info.doc = doc;
                    info.getter_doc = true;
                }
            }
        }
        if self.descriptor_layout_class(handle)?==self.builtin_type(BuiltinType::Property)?{self.store_property_info(handle,info)?;}else{
            let doc=info.doc.clone();info.doc=Value::None;let getter_doc=info.getter_doc;self.store_property_info(handle,info)?;
            if let Err(error)=self.set_attribute(Value::Object(handle),"__doc__",doc){
                if !getter_doc&&self.error_matches(&error,BuiltinType::AttributeError)?{if let RuntimeError::Raised(h)=error{self.clear_exception(h)?;}}else{return Err(error);}
            }
        }
        Ok(())
    }
    fn property_optional_attribute(
        &mut self,
        value: Value,
        name: &str,
    ) -> RuntimeResult<Option<Value>> {
        if value.object().is_none() {
            return Ok(None);
        }
        match self.get_attribute(value, name) {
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
    fn property_name(&mut self, property: ObjectHandle) -> RuntimeResult<Option<Value>> {
        let info = self.property_info(property)?;
        if let Some(name) = info.name {
            return Ok(Some(name));
        }
        if matches!(info.fget, Value::None) {
            return Ok(None);
        }
        self.property_optional_attribute(info.fget, "__name__")
    }
    fn property_call(&mut self, callable: Value, values: Vec<Value>) -> RuntimeResult<RootGuard> {
        let handle = callable.object().ok_or_else(|| {
            RuntimeError::TypeError(format!("'{}' object is not callable", callable.kind()))
        })?;
        self.call(
            handle,
            CallArgs {
                arguments: values.into_iter().map(Argument::Positional).collect(),
            },
        )
    }
    fn property_missing(
        &mut self,
        property: ObjectHandle,
        instance: &Value,
        operation: &str,
    ) -> RuntimeResult<RuntimeError> {
        let name = self.property_name(property)?;
        let class = self.type_of(instance)?;
        let owner = self.type_qualname(class)?;
        let message = if let Some(name) = name {
            format!(
                "property {} of {} object has no {operation}",
                crate::representation_value(self, &name)?,
                crate::ops::unicode_repr(&owner)
            )
        } else {
            format!(
                "property of {} object has no {operation}",
                crate::ops::unicode_repr(&owner)
            )
        };
        let error = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(message)],
            None,
        )?;
        self.raise(error)
    }
    pub fn property_get(
        &mut self,
        property: ObjectHandle,
        instance: Option<Value>,
        _owner: ObjectHandle,
    ) -> RuntimeResult<RootGuard> {
        let _property = self.root(Value::Object(property))?;
        let Some(instance) = instance.filter(|value| !matches!(value, Value::None)) else {
            return self.root(Value::Object(property));
        };
        let _instance = self.root(instance.clone())?;
        let getter = self.property_info(property)?.fget;
        if matches!(getter, Value::None) {
            return Err(self.property_missing(property, &instance, "getter")?);
        }
        self.property_call(getter, vec![instance])
    }
    pub fn property_set(
        &mut self,
        property: ObjectHandle,
        instance: Value,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        let _property = self.root(Value::Object(property))?;
        let _instance = self.root(instance.clone())?;
        let _value = value
            .as_ref()
            .map(|value| self.root(value.clone()))
            .transpose()?;
        let info = self.property_info(property)?;
        let (callable, operation) = if value.is_some() {
            (info.fset, "setter")
        } else {
            (info.fdel, "deleter")
        };
        if matches!(callable, Value::None) {
            return Err(self.property_missing(property, &instance, operation)?);
        }
        let mut arguments = vec![instance];
        if let Some(value) = value {
            arguments.push(value);
        }
        self.property_call(callable, arguments)?;
        Ok(())
    }
    pub fn property_set_name(
        &self,
        property: ObjectHandle,
        owner: Value,
        name: Value,
    ) -> RuntimeResult<()> {
        self.validate(&owner)?;
        self.validate(&name)?;
        self.property_store_name(property, Some(name))
    }
    pub fn property_copy(
        &mut self,
        property: ObjectHandle,
        getter: Option<Value>,
        setter: Option<Value>,
        deleter: Option<Value>,
    ) -> RuntimeResult<ObjectHandle> {
        self.property_copy_value(property,getter,setter,deleter)?.object().ok_or(RuntimeError::Unsupported("host property_copy cannot return a primitive result; source getter/setter/deleter preserves it"))
    }
    fn property_copy_value(&mut self,property:ObjectHandle,getter:Option<Value>,setter:Option<Value>,deleter:Option<Value>)->RuntimeResult<Value>{
        let _property = self.root(Value::Object(property))?;
        let old = self.property_info(property)?;
        let _name = old
            .name
            .as_ref()
            .map(|value| self.root(value.clone()))
            .transpose()?;
        let replace = |value: Option<Value>, old: Value| {
            value
                .filter(|value| !matches!(value, Value::None))
                .unwrap_or(old)
        };
        let fget = replace(getter, old.fget);
        let fset = replace(setter, old.fset);
        let fdel = replace(deleter, old.fdel);
        let doc = if old.getter_doc && !matches!(fget, Value::None) {
            Value::None
        } else {
            old.doc
        };
        let class=self.descriptor_layout_class(property)?;
        let result=self.call(class,CallArgs{arguments:vec![fget,fset,fdel,doc].into_iter().map(Argument::Positional).collect()})?;
        let value=result.get()?;
        if let Some(result)=value.object().filter(|h|self.kind(*h)==Ok(ObjectKind::Property)){self.property_store_name(result, old.name)?;}
        Ok(value)
    }
    pub(crate) fn property_attribute(
        &mut self,
        property: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let _root = self.root(Value::Object(property))?;
        if let Some(value)=self.native_layout_attribute_override(property,name)?{return Ok(value);}
        let info = self.property_info(property)?;
        let value = match name {
            "fget" => info.fget,
            "fset" => info.fset,
            "fdel" => info.fdel,
            "__doc__" => info.doc,
            "__name__" => {
                return match self.property_name(property)? {
                    Some(value) => self.root(value),
                    None => Err(self.property_missing_attribute(property, name)?),
                };
            }
            "__class__" => Value::Object(self.descriptor_layout_class(property)?),
            "__dict__"=>Value::Object(self.descriptor_layout_dictionary(property)?.ok_or(RuntimeError::AttributeMissing{object:property,name:name.into()})?),
            "__isabstractmethod__" => Value::Bool(self.property_is_abstract(property)?),
            "getter" | "setter" | "deleter" | "__get__" | "__set__" | "__delete__"
            | "__set_name__" => {
                let class=self.descriptor_layout_class(property)?;
                let method=self.lookup_type_attr(class,name)?.ok_or(RuntimeError::Unsupported("native property method descriptor is missing"))?;
                return self.descriptor_get(method,Some(Value::Object(property)),class);
            }
            _=>{let class=self.descriptor_layout_class(property)?;if let Some(value)=self.lookup_type_attr(class,name)?{return self.descriptor_get(value,Some(Value::Object(property)),class);}return Err(self.property_missing_attribute(property,name)?);}
        };
        self.root(value)
    }
    fn property_is_abstract(&mut self, property: ObjectHandle) -> RuntimeResult<bool> {
        let mut pending = vec![(Value::Object(property),false)];
        let mut visited=std::collections::HashSet::new();
        while let Some((callable,exit)) = pending.pop() {
            if exit {if let Some(h)=callable.object(){visited.remove(&h);}continue;}
            if matches!(callable, Value::None) {
                continue;
            }
            if let Some(handle) = callable
                .object()
                .filter(|handle| self.kind(*handle) == Ok(ObjectKind::Property))
            {
                if self.native_layout_override(handle,"__isabstractmethod__")?.is_none(){
                    if !visited.insert(handle){return Err(RuntimeError::Unsupported("recursive property abstract-flag evaluation requires RecursionError support"));}
                    let info = self.property_info(handle)?;
                    pending.push((Value::Object(handle),true));
                    pending.extend([info.fdel, info.fset, info.fget].into_iter().map(|value|(value,false)));
                    continue;
                }
            }
            if let Some(flag) =
                self.property_optional_attribute(callable, "__isabstractmethod__")?
            {
                let _flag = self.root(flag.clone())?;
                if crate::truthy(self, &flag)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
    pub(crate) fn mutate_property_attribute(
        &self,
        property: ObjectHandle,
        name: &str,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        if self.native_layout_mutation(property,name,value.clone())?{return Ok(());}
        match name {
            "__class__"=>self.reject_object_attribute_mutation(property,name),
            "__dict__"=>self.replace_descriptor_dictionary(property,value.and_then(|v|v.object()).ok_or_else(||RuntimeError::TypeError("__dict__ must be set to a dictionary".into()))?),
            "__doc__" => self.property_store_doc(property, value.unwrap_or(Value::None)),
            "__name__" => self.property_store_name(property, value),
            "fget" | "fset" | "fdel" => self.property_attribute_error("readonly attribute"),
            "__isabstractmethod__" => self.property_attribute_error(
                "attribute '__isabstractmethod__' of 'property' objects is not writable",
            ),
            _ => Err(RuntimeError::AttributeMissing {
                object: property,
                name: name.into(),
            }),
        }
    }
    fn property_attribute_error(&self, message: &str) -> RuntimeResult<()> {
        let exception = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(message)],
            None,
        )?;
        Err(self.raise(exception)?)
    }
    pub(crate) fn property_access_error(
        &self,
        error: RuntimeError,
        instance: Value,
        name: &str,
    ) -> RuntimeResult<RuntimeError> {
        let error = self.prepare_error(error)?;
        if let RuntimeError::Raised(exception) = &error {
            let info = self.exception_info(*exception)?;
            if self
                .exception_matches(*exception, self.builtin_type(BuiltinType::AttributeError)?)?
                && info.attribute_name.is_none()
                && info.attribute_obj.is_none()
            {
                self.exception_store_attribute_context(
                    *exception,
                    "name",
                    Some(Value::from(name)),
                )?;
                self.exception_store_attribute_context(*exception, "obj", Some(instance))?;
            }
        }
        Ok(error)
    }
    fn property_missing_attribute(
        &self,
        property: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RuntimeError> {
        let exception = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(format!(
                "'{}' object has no attribute '{name}'",self.type_metadata(self.descriptor_layout_class(property)?)?.name
            ))],
            None,
        )?;
        self.exception_store_attribute_context(exception, "name", Some(Value::from(name)))?;
        self.exception_store_attribute_context(exception, "obj", Some(Value::Object(property)))?;
        self.raise(exception)
    }
    pub(crate) fn construct_property(&mut self, arguments: &CallArgs) -> RuntimeResult<RootGuard> {
        let signature = Signature {
            parameters: ["fget", "fset", "fdel", "doc"]
                .into_iter()
                .map(|name| {
                    Parameter::defaulted(name, ParameterKind::PositionalOrKeyword, Value::None)
                })
                .collect(),
            ..Default::default()
        };
        let bound = signature.bind(arguments).map_err(RuntimeError::Binding)?;
        let result = self.property(
            bound.get("fget").unwrap().clone(),
            bound.get("fset").unwrap().clone(),
            bound.get("fdel").unwrap().clone(),
            bound.get("doc").unwrap().clone(),
        )?;
        self.root(Value::Object(result))
    }
    pub(crate) fn property_initialize_arguments(&mut self,handle:ObjectHandle,arguments:&CallArgs)->RuntimeResult<()> {
        let signature=Signature{parameters:["fget","fset","fdel","doc"].into_iter().map(|name|Parameter::defaulted(name,ParameterKind::PositionalOrKeyword,Value::None)).collect(),..Default::default()};
        let bound=signature.bind(arguments).map_err(RuntimeError::Binding)?;
        self.property_initialize_values(handle,bound.get("fget").unwrap().clone(),bound.get("fset").unwrap().clone(),bound.get("fdel").unwrap().clone(),bound.get("doc").unwrap().clone())
    }
    fn property_method(&self, property: ObjectHandle, name: &str) -> RuntimeResult<RootGuard> {
        self.property_method_value(Some(property), name)
    }
    pub(crate) fn initialize_property_type(&self, class: ObjectHandle) -> RuntimeResult<()> {
        for (name,code) in [("getter",descriptor_getter as crate::NativeCode),("setter",descriptor_setter),("deleter",descriptor_deleter),("__get__",descriptor_get),("__set__",descriptor_set),("__delete__",descriptor_delete),("__set_name__",descriptor_set_name)] {
            let method=if matches!(name,"__get__"|"__set__"|"__delete__"){self.slot_wrapper_descriptor(class,name,None,code)?}else{self.method_descriptor(class,name,None,code)?};
            self.set_attr(class,name,Value::Object(method))?;
        }
        Ok(())
    }
    fn property_method_value(
        &self,
        property: Option<ObjectHandle>,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let mut parameters = match name {
            "getter" | "setter" | "deleter" => vec![Parameter::required(
                "function",
                ParameterKind::PositionalOnly,
            )],
            "__get__" => vec![
                Parameter::required("instance", ParameterKind::PositionalOnly),
                Parameter::defaulted("owner", ParameterKind::PositionalOnly, Value::None),
            ],
            "__set__" => vec![
                Parameter::required("instance", ParameterKind::PositionalOnly),
                Parameter::required("value", ParameterKind::PositionalOnly),
            ],
            "__delete__" => vec![Parameter::required(
                "instance",
                ParameterKind::PositionalOnly,
            )],
            "__set_name__" => vec![
                Parameter::required("owner", ParameterKind::PositionalOnly),
                Parameter::required("name", ParameterKind::PositionalOnly),
            ],
            _ => unreachable!(),
        };
        if property.is_none() {
            parameters.insert(
                0,
                Parameter::required("self", ParameterKind::PositionalOnly),
            );
        }
        let code = match name {
            "getter" => getter,
            "setter" => setter,
            "deleter" => deleter,
            "__get__" => get,
            "__set__" => set,
            "__delete__" => delete,
            "__set_name__" => set_name,
            _ => unreachable!(),
        };
        let method = self.builtin_function(NativeFunction {
            code,
            environment: property,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: format!("property.{name}"),
                module: "builtins".into(),
                signature: Signature {
                    parameters,
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.root(Value::Object(method))
    }
    /// Delete via a real class descriptor before falling back to supported raw
    /// native attribute storage. Function/debug-object deletion is explicit.
    pub(crate) fn default_delete_attribute(
        &mut self,
        receiver: Value,
        name: &str,
    ) -> RuntimeResult<()> {
        let _receiver = self.root(receiver.clone())?;
        let handle = receiver.object().ok_or(RuntimeError::Unsupported(
            "primitive attribute deletion is not implemented",
        ))?;
        if self.kind(handle)? == ObjectKind::WeakReference { return self.mutate_weak_reference_attribute(handle,name,None); }
        if matches!(self.kind(handle)?,ObjectKind::DictKeys|ObjectKind::DictValues|ObjectKind::DictItems) {return self.readonly_dictionary_view(handle,name);}
        if self.kind(handle)?==ObjectKind::Iterator && self.concrete_iterator_builtin(handle)?.is_some() {return self.readonly_concrete_iterator_attribute(handle,name,None);}
        if self.kind(handle)?==ObjectKind::GetSetDescriptor {return self.mutate_getset_descriptor_attribute(handle,name,None);}
        if matches!(self.kind(handle)?,ObjectKind::Enumerate|ObjectKind::Map|ObjectKind::Zip|ObjectKind::Filter){return self.readonly_native_iterator_attribute(handle,name,None);}
        if matches!(self.kind(handle)?,ObjectKind::RegexPattern|ObjectKind::RegexMatch){return self.readonly_regex_attribute(handle,name,None);}
        if self.kind(handle)?==ObjectKind::MemberDescriptor{return self.mutate_member_descriptor_attribute(handle,name,None);}
        if self.kind(handle)? == ObjectKind::Function
            && !self.function_is_builtin(handle)?
            && name == "__type_params__"
        {
            return Err(RuntimeError::TypeError(
                "__type_params__ must be set to a tuple".into(),
            ));
        }
        if self.kind(handle)?==ObjectKind::Tuple{return self.mutate_tuple_attribute(handle,name,None);}
        if self.kind(handle)?==ObjectKind::List{return self.mutate_list_attribute(handle,name,None);}
        if matches!(self.kind(handle)?, ObjectKind::Set | ObjectKind::FrozenSet) {
            if let Some(class) = self.set_native_class(handle)? {
                return self.mutate_set_subtype_attribute(handle, class, name, None);
            }
        }
        if self.kind(handle)? == ObjectKind::Property {
            return self.mutate_property_attribute(handle, name, None);
        }
        if matches!(self.kind(handle)?,ObjectKind::ClassMethod|ObjectKind::StaticMethod){return self.mutate_method_decorator(handle,name,None);}
        if matches!(self.kind(handle)?,ObjectKind::ContextVar|ObjectKind::ContextToken|ObjectKind::Context|ObjectKind::ContextMissing|ObjectKind::ContextIterator){return self.readonly_context_attribute(handle,name);}
        if self.kind(handle)?==ObjectKind::ItertoolsIterator{return self.itertools_missing_attribute(handle,name).map(|_|());}
        if self.kind(handle)? == ObjectKind::TypeParameter {
            return self.type_parameter_set_attribute(handle, name, None);
        }
        if self.kind(handle)? == ObjectKind::TypeAlias {
            return self.readonly_type_alias(handle, name);
        }
        if matches!(
            self.kind(handle)?,
            ObjectKind::NoDefault | ObjectKind::ConstEvaluator | ObjectKind::ParamSpecProjection
        ) {
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: name.into(),
            });
        }
        if self.kind(handle)? == ObjectKind::StatResult {
            return self.readonly_stat_attribute(handle, name);
        }
        if matches!(self.kind(handle)?,ObjectKind::Range|ObjectKind::RangeIterator){return self.readonly_range(handle,name);}
        if self.kind(handle)? == ObjectKind::TimeStruct {
            return self.readonly_time_struct(handle, name);
        }
        if self.kind(handle)? == ObjectKind::SysFlags {
            return self.readonly_sys_flags_attribute(handle, name);
        }
        if self.kind(handle)? == ObjectKind::Slice {
            return self.readonly_slice_attribute(name, false);
        }
        if self.kind(handle)? == ObjectKind::GenericAlias {
            return self.mutate_generic_alias_attribute(handle, name,None);
        }
        if self.kind(handle)? == ObjectKind::Union {
            return self.set_union_attribute(handle, name);
        }
        if self.kind(handle)? == ObjectKind::Ellipsis {
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: name.into(),
            });
        }
        if matches!(
            self.kind(handle)?,
            ObjectKind::MethodDescriptor
                | ObjectKind::ClassMethodDescriptor
                | ObjectKind::WrapperDescriptor
                | ObjectKind::MethodWrapper
        ) {
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: name.into(),
            });
        }
        if let Some(kind) = self.builtin_class_identity(handle)? {
            return Err(RuntimeError::TypeError(format!(
                "cannot set '{name}' attribute of immutable type '{}'",
                kind.name()
            )));
        }
        let class = match self.kind(handle)? {
            ObjectKind::Instance | ObjectKind::Exception | ObjectKind::IntSubclass | ObjectKind::UnicodeSubclass | ObjectKind::ForwardRef => Some(self.instance_class(handle)?),
            ObjectKind::IntEnumMember => {
                if matches!(name, "__dict__" | "__class__" | "name" | "value") {
                    return Err(RuntimeError::Unsupported(
                        "managed IntEnum attribute deletion is not implemented",
                    ));
                }
                Some(self.instance_class(handle)?)
            }
            ObjectKind::Dict if self.dictionary_native_class(handle)?.is_some() => {
                if name == "__class__" {
                    return Err(RuntimeError::Unsupported(
                        "native annotation dictionary class and __dict__ replacement are not implemented",
                    ));
                }
                Some(self.instance_class(handle)?)
            }
            ObjectKind::Type => self.metaclass(handle)?,
            ObjectKind::Module => None,
            _ => {
                return Err(RuntimeError::Unsupported(
                    "attribute deletion for this native layout is not implemented",
                ));
            }
        };
        let mut class_attribute = false;
        if let Some(class) = class {
            if let Some(descriptor) = self.lookup_type_attr(class, name)? {
                class_attribute = true;
                let _descriptor = self.root(descriptor.clone())?;
                if let Some(getset)=descriptor.object().filter(|handle|self.kind(*handle)==Ok(ObjectKind::GetSetDescriptor)) {
                    return self.assign_getset_descriptor(getset,receiver,None);
                }
                if let Some(member)=descriptor.object().filter(|handle|self.kind(*handle)==Ok(ObjectKind::MemberDescriptor)){return self.assign_member_descriptor(member,receiver,None);}
                if let Some(property) = descriptor
                    .object()
                    .filter(|handle| self.kind(*handle) == Ok(ObjectKind::Property))
                {
                    return self.assign_native_descriptor(Value::Object(property),receiver,None);
                }
                if let Some(kind) = self.special_class(&descriptor)? {
                    if let Some(method) = self.lookup_type_attr(kind, "__delete__")? {
                        let method = self.descriptor_get(method, Some(descriptor), kind)?;
                        self.call(
                            method.get()?.object().ok_or_else(|| {
                                RuntimeError::TypeError("__delete__ must be callable".into())
                            })?,
                            CallArgs {
                                arguments: vec![Argument::Positional(receiver)],
                            },
                        )?;
                        return Ok(());
                    }
                    if self.lookup_type_attr(kind, "__set__")?.is_some() {
                        return Err(RuntimeError::AttributeMissing {
                            object: descriptor.object().unwrap(),
                            name: "__delete__".into(),
                        });
                    }
                }
            }
        }
        if !class_attribute
            && self.kind(handle)? == ObjectKind::Exception
            && matches!(name, "name" | "obj")
            && self.exception_matches(handle, self.builtin_type(BuiltinType::AttributeError)?)?
        {
            return self.exception_store_attribute_context(handle, name, None);
        }
        if !class_attribute
            && self.kind(handle)? == ObjectKind::Exception
            && self.set_os_error_attribute(handle, name, None)?
        {
            return Ok(());
        }
        if !class_attribute && name == "__dict__" {
            match self.kind(handle)? {
                ObjectKind::Exception => {
                    return Err(RuntimeError::TypeError("cannot delete __dict__".into()));
                }
                ObjectKind::Instance => {
                    if self.instance_class(handle)? == self.builtin_type(BuiltinType::Object)? {
                        return Err(RuntimeError::AttributeMissing {
                            object: handle,
                            name: name.into(),
                        });
                    }
                    let dictionary = self.dict()?;
                    return self.replace_instance_dictionary(handle, dictionary);
                }
                _ => {}
            }
        }
        if self.kind(handle)? == ObjectKind::Type
            && let Some(class) = self.immutable_sys_tuple_info(handle)?
        {
            let operation = if class == crate::native_sys_hash_info::CLASS { "delete" } else { "set" };
            return Err(RuntimeError::TypeError(format!(
                "cannot {operation} '{name}' attribute of immutable type '{class}'"
            )));
        }
        if self.cached_native_class(crate::type_module::simple_namespace::CLASS)? == Some(handle) {
            return Err(RuntimeError::TypeError(format!(
                "cannot set '{name}' attribute of immutable type 'types.SimpleNamespace'"
            )));
        }
        if self.kind(handle)? == ObjectKind::Type && name == "__dict__" {
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: name.into(),
            });
        }
        if self.kind(handle)?==ObjectKind::Type && name=="__abstractmethods__" {return self.delete_type_abstractmethods(handle);}
        if self.kind(handle)? == ObjectKind::Type && matches!(name, "__name__" | "__qualname__") {
            return Err(RuntimeError::TypeError(format!(
                "cannot delete '{name}' attribute of immutable type '{}'",
                self.type_metadata(handle)?.name
            )));
        }
        if matches!(self.kind(handle)?, ObjectKind::Type | ObjectKind::Module)
            && matches!(name, "__annotate__" | "__annotations__")
        {
            return self.delete_owner_annotation_attribute(handle, name);
        }
        if self.remove_attr(handle, name)?.is_none() {
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: name.into(),
            });
        }
        Ok(())
    }
}

fn property_descriptor_call(heap:&mut Heap,environment:Option<ObjectHandle>,call:BoundCall,name:&str)->RuntimeResult<Value>{
    let receiver=heap.native_method_receiver(environment)?.object().ok_or_else(||RuntimeError::TypeError("expected native property receiver".into()))?;
    let method=heap.property_method(receiver,name)?;
    let arguments=CallArgs{arguments:call.varargs.into_iter().map(Argument::Positional).chain(call.varkw.into_iter().map(|(k,v)|Argument::Keyword(k,v))).collect()};
    heap.call(method.get()?.object().unwrap(),arguments)?.get()
}
fn descriptor_getter(h:&mut Heap,e:Option<ObjectHandle>,c:BoundCall)->RuntimeResult<Value>{property_descriptor_call(h,e,c,"getter")}
fn descriptor_setter(h:&mut Heap,e:Option<ObjectHandle>,c:BoundCall)->RuntimeResult<Value>{property_descriptor_call(h,e,c,"setter")}
fn descriptor_deleter(h:&mut Heap,e:Option<ObjectHandle>,c:BoundCall)->RuntimeResult<Value>{property_descriptor_call(h,e,c,"deleter")}
fn descriptor_get(h:&mut Heap,e:Option<ObjectHandle>,c:BoundCall)->RuntimeResult<Value>{property_descriptor_call(h,e,c,"__get__")}
fn descriptor_set(h:&mut Heap,e:Option<ObjectHandle>,c:BoundCall)->RuntimeResult<Value>{property_descriptor_call(h,e,c,"__set__")}
fn descriptor_delete(h:&mut Heap,e:Option<ObjectHandle>,c:BoundCall)->RuntimeResult<Value>{property_descriptor_call(h,e,c,"__delete__")}
fn descriptor_set_name(h:&mut Heap,e:Option<ObjectHandle>,c:BoundCall)->RuntimeResult<Value>{property_descriptor_call(h,e,c,"__set_name__")}
fn env(
    heap: &Heap,
    environment: Option<ObjectHandle>,
    call: &BoundCall,
    name: &str,
) -> RuntimeResult<ObjectHandle> {
    let receiver = environment
        .map(Value::Object)
        .or_else(|| call.get("self").cloned())
        .unwrap_or(Value::None);
    if let Some(handle) = receiver
        .object()
        .filter(|handle| heap.kind(*handle) == Ok(ObjectKind::Property))
    {
        return Ok(handle);
    }
    Err(RuntimeError::TypeError(format!(
        "descriptor '{name}' for 'property' objects doesn't apply to a '{}' object",
        crate::templates::qualified_type_name(heap, &receiver)?
    )))
}
fn value(call: &BoundCall, name: &str) -> Value {
    call.get(name).unwrap().clone()
}
fn getter(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let receiver = env(heap, environment, &call, "getter")?;
    heap.property_copy_value(receiver, Some(value(&call, "function")), None, None)
}
fn setter(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let receiver = env(heap, environment, &call, "setter")?;
    heap.property_copy_value(receiver, None, Some(value(&call, "function")), None)
}
fn deleter(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let receiver = env(heap, environment, &call, "deleter")?;
    heap.property_copy_value(receiver, None, None, Some(value(&call, "function")))
}
fn get(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let receiver = env(heap, environment, &call, "__get__")?;
    let instance = value(&call, "instance");
    let owner = value(&call, "owner");
    if matches!(instance, Value::None) && matches!(owner, Value::None) {
        return Err(RuntimeError::TypeError(
            "__get__(None, None) is invalid".into(),
        ));
    }
    if !matches!(owner, Value::None)
        && !owner
            .object()
            .is_some_and(|handle| heap.kind(handle) == Ok(ObjectKind::Type))
    {
        return Err(RuntimeError::TypeError(format!(
            "__get__() argument 2 must be type, not {}",
            crate::templates::qualified_type_name(heap, &owner)?
        )));
    }
    let class = owner.object().unwrap_or(heap.type_of(&instance)?);
    heap.property_get(receiver, Some(instance), class)?.get()
}
fn set(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let receiver = env(heap, environment, &call, "__set__")?;
    heap.property_set(
        receiver,
        value(&call, "instance"),
        Some(value(&call, "value")),
    )?;
    Ok(Value::None)
}
fn delete(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let receiver = env(heap, environment, &call, "__delete__")?;
    heap.property_set(receiver, value(&call, "instance"), None)?;
    Ok(Value::None)
}
fn set_name(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let receiver = env(heap, environment, &call, "__set_name__")?;
    heap.property_set_name(receiver, value(&call, "owner"), value(&call, "name"))?;
    Ok(Value::None)
}
