use crate::{
    Argument, BuiltinType, CallArgs, Heap, ObjectHandle, ObjectKind, RootGuard, RuntimeError,
    RuntimeResult, TypeMetadata, Value,
};

#[derive(Clone, Debug)]
pub struct ClassSpec {
    pub name: String,
    pub module: String,
    pub bases: Vec<ObjectHandle>,
    pub metaclass: Option<ObjectHandle>,
    pub keywords: Vec<(String, Value)>,
}

fn numeric_attribute_is_absent(value: &Value, name: &str) -> bool {
    // Instance attribute inventories from CPython 3.14.8. These names must
    // retain the Unsupported boundary when their descriptors are absent here.
    const OBJECT_AND_NUMERIC: &[&str] = &[
        "__abs__", "__add__", "__bool__", "__ceil__", "__class__", "__delattr__",
        "__dir__", "__divmod__", "__doc__", "__eq__", "__float__", "__floor__",
        "__floordiv__", "__format__", "__ge__", "__getattribute__", "__getnewargs__",
        "__getstate__", "__gt__", "__hash__", "__init__", "__init_subclass__", "__int__",
        "__le__", "__lt__", "__mod__", "__mul__", "__ne__", "__neg__", "__new__",
        "__pos__", "__pow__", "__radd__", "__rdivmod__", "__reduce__", "__reduce_ex__",
        "__repr__", "__rfloordiv__", "__rmod__", "__rmul__", "__round__", "__rpow__",
        "__rsub__", "__rtruediv__", "__setattr__", "__sizeof__", "__str__", "__sub__",
        "__subclasshook__", "__truediv__", "__trunc__", "as_integer_ratio", "conjugate",
        "imag", "is_integer", "real",
    ];
    const INTEGER: &[&str] = &[
        "__and__", "__index__", "__invert__", "__lshift__", "__or__", "__rand__",
        "__rlshift__", "__ror__", "__rrshift__", "__rshift__", "__rxor__", "__xor__",
        "bit_count", "bit_length", "denominator", "from_bytes", "numerator", "to_bytes",
    ];
    const FLOAT: &[&str] = &["__getformat__", "from_number", "fromhex", "hex"];

    let own = match value {
        Value::Bool(_) | Value::Int(_) => INTEGER,
        Value::Float(_) => FLOAT,
        _ => return false,
    };
    !OBJECT_AND_NUMERIC.contains(&name) && !own.contains(&name)
}

fn args(values: impl IntoIterator<Item = Value>, keywords: &[(String, Value)]) -> CallArgs {
    CallArgs {
        arguments: values
            .into_iter()
            .map(Argument::Positional)
            .chain(
                keywords
                    .iter()
                    .map(|(k, v)| Argument::Keyword(k.clone(), v.clone())),
            )
            .collect(),
    }
}
fn prefix(value: Value, arguments: CallArgs) -> CallArgs {
    CallArgs {
        arguments: std::iter::once(Argument::Positional(value))
            .chain(arguments.arguments)
            .collect(),
    }
}
fn classcell_repr(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    if let Some(class) = value
        .object()
        .filter(|handle| heap.kind(*handle) == Ok(ObjectKind::Type))
    {
        if let Some(meta) = heap.metaclass(class)? {
            if heap.lookup_type_attr(meta, "__repr__")?.is_some() {
                return crate::representation_value(heap, value);
            }
        }
        let metadata = heap.type_metadata(class)?;
        let module = match heap.get_attr(class, "__module__")? {
            Some(Value::Unicode(module)) => module.to_string(),
            _ => metadata.module,
        };
        let name = heap.type_qualname(class)?;
        return Ok(format!(
            "<class '{}{}{}'>",
            if module == "builtins" { "" } else { &module },
            if module == "builtins" || module.is_empty() {
                ""
            } else {
                "."
            },
            name
        ));
    }
    crate::representation_value(heap, value)
}

impl Heap {
    pub(crate) fn c3_bases(&self, bases: &[ObjectHandle]) -> RuntimeResult<Vec<ObjectHandle>> {
        let mut sequences = Vec::new();
        for (index, base) in bases.iter().enumerate() {
            if bases[..index].contains(base) {
                return Err(RuntimeError::TypeError("duplicate base class".into()));
            }
            sequences.push(self.type_mro(*base)?);
        }
        sequences.push(bases.to_vec());
        let mut result = Vec::new();
        while sequences.iter().any(|s| !s.is_empty()) {
            let candidate = sequences
                .iter()
                .filter_map(|s| s.first())
                .copied()
                .find(|head| {
                    !sequences
                        .iter()
                        .any(|s| s.iter().skip(1).any(|item| item == head))
                })
                .ok_or_else(|| {
                    RuntimeError::TypeError(
                        "cannot create a consistent C3 method resolution order".into(),
                    )
                })?;
            result.push(candidate);
            for sequence in &mut sequences {
                if sequence.first() == Some(&candidate) {
                    sequence.remove(0);
                }
            }
        }
        Ok(result)
    }
    pub fn is_subclass(&self, class: ObjectHandle, base: ObjectHandle) -> RuntimeResult<bool> {
        Ok(self.type_mro(class)?.contains(&base))
    }
    pub fn lookup_type_attr(
        &self,
        class: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<Option<Value>> {
        for base in self.type_mro(class)? {
            if let Some(value) = self.get_attr(base, name)? {
                return Ok(Some(value));
            }
            if self.cached_builtin_type(BuiltinType::Str)?==Some(base) && crate::native_unicode::intrinsic_unicode_attribute(name){return Err(RuntimeError::Unsupported("this canonical str attribute is not implemented"));}
        }
        Ok(None)
    }
    /// Class used for special-method lookup; instance dictionaries are bypassed.
    pub(crate) fn special_class(&self, value: &Value) -> RuntimeResult<Option<ObjectHandle>> {
        let Some(handle) = value.object() else {
            return Ok(None);
        };
        match self.kind(handle)? {
            ObjectKind::MemoryView | ObjectKind::ByteArray | ObjectKind::Deque => Ok(Some(self.type_of(value)?)),
            ObjectKind::Range|ObjectKind::RangeIterator=>Ok(Some(self.type_of(value)?)),
            ObjectKind::ThreadLock|ObjectKind::ThreadRLock=>Ok(Some(self.type_of(value)?)),
            ObjectKind::Enumerate|ObjectKind::Map|ObjectKind::Zip|ObjectKind::Filter=>Ok(Some(self.type_of(value)?)),
            ObjectKind::RegexPattern|ObjectKind::RegexMatch=>Ok(Some(self.type_of(value)?)),
            ObjectKind::GetSetDescriptor=>Ok(Some(self.builtin_type(BuiltinType::GetSetDescriptor)?)),
            ObjectKind::MemberDescriptor=>Ok(Some(self.builtin_type(BuiltinType::MemberDescriptor)?)),
            ObjectKind::DictKeys | ObjectKind::DictValues | ObjectKind::DictItems=>Ok(Some(self.type_of(value)?)),
            ObjectKind::Iterator if self.dictionary_iterator_builtin(handle)?.is_some()=>Ok(Some(self.type_of(value)?)),
            ObjectKind::Iterator if self.concrete_iterator_builtin(handle)?.is_some()=>Ok(Some(self.type_of(value)?)),
            ObjectKind::ContextVar | ObjectKind::ContextToken | ObjectKind::Context | ObjectKind::ContextMissing | ObjectKind::ContextIterator => Ok(Some(self.type_of(value)?)),
            ObjectKind::ItertoolsIterator => Ok(Some(self.builtin_type(self.itertools_kind(handle)?.builtin())?)),
            ObjectKind::AbcData => Ok(Some(self.abc_data_type()?)),
            ObjectKind::TypeParameter => Ok(Some(
                self.builtin_type(self.type_parameter_info(handle)?.kind.builtin())?,
            )),
            ObjectKind::ParamSpecProjection | ObjectKind::TypeAlias => Ok(Some(self.type_of(value)?)),
            ObjectKind::Instance => Ok(Some(self.instance_class(handle)?)),
            ObjectKind::ClassMethod|ObjectKind::StaticMethod|ObjectKind::Property=>Ok(Some(self.descriptor_layout_class(handle)?)),
            ObjectKind::Exception => Ok(self.exception_info(handle)?.class),
            ObjectKind::Type => self.metaclass(handle),
            ObjectKind::AnnotationSymbol => Ok(Some(self.annotation_symbol_info(handle)?.class)),
            ObjectKind::IntEnumMember => Ok(Some(self.int_enum_info(handle)?.class)),
            ObjectKind::IntSubclass => Ok(Some(self.integer_subclass_info(handle)?.class)),
            ObjectKind::UnicodeSubclass => Ok(Some(self.instance_class(handle)?)),
            ObjectKind::ForwardRef => Ok(Some(self.forward_ref_info(handle)?.class)),
            ObjectKind::WeakReference => Ok(Some(self.weak_reference_class(handle)?)),
            ObjectKind::WeakProxy => Ok(Some(self.type_of(value)?)), 
            ObjectKind::GenericAlias => Ok(Some(self.generic_alias_actual_class(handle)?)),
            ObjectKind::Union => Ok(Some(self.builtin_type(BuiltinType::Union)?)),
            ObjectKind::Iterator
                if matches!(
                    self.iterator_state(handle)?.kind,
                    crate::iterators::IteratorKind::GenericAlias
                ) =>
            {
                Ok(Some(self.builtin_type(BuiltinType::GenericAliasIterator)?))
            }
            ObjectKind::Dict => self.dictionary_native_class(handle),
            ObjectKind::Tuple => self.tuple_native_class(handle),
            ObjectKind::List => self.list_native_class(handle),
            ObjectKind::Set | ObjectKind::FrozenSet => Ok(Some(self.type_of(value)?)),
            _ => Ok(None),
        }
    }
    fn special(&self, value: &Value, name: &str) -> RuntimeResult<Option<Value>> {
        self.special_class(value)?
            .map(|class| self.lookup_type_attr(class, name))
            .transpose()
            .map(Option::flatten)
    }
    pub(crate) fn has_get(&self, value: &Value) -> RuntimeResult<bool> {
        if let Some(handle) = value.object() {
            if matches!(
                self.kind(handle)?,
                ObjectKind::Function
                    | ObjectKind::StaticMethod
                    | ObjectKind::ClassMethod
                    | ObjectKind::Super
                    | ObjectKind::Property
                    | ObjectKind::MethodDescriptor
                    | ObjectKind::GetSetDescriptor
                    | ObjectKind::MemberDescriptor
                    | ObjectKind::ClassMethodDescriptor
                    | ObjectKind::WrapperDescriptor
            ) {
                return Ok(true);
            }
        }
        Ok(self.special(value, "__get__")?.is_some())
    }
    pub(crate) fn is_data(&self, value: &Value) -> RuntimeResult<bool> {
        if value
            .object()
            .is_some_and(|handle| matches!(self.kind(handle),Ok(ObjectKind::Property|ObjectKind::GetSetDescriptor|ObjectKind::MemberDescriptor)))
        {
            return Ok(true);
        }
        Ok(self.special(value, "__set__")?.is_some()
            || self.special(value, "__delete__")?.is_some())
    }
    pub fn descriptor_get(
        &mut self,
        descriptor: Value,
        instance: Option<Value>,
        owner: ObjectHandle,
    ) -> RuntimeResult<RootGuard> {
        let mut roots = vec![
            self.root(descriptor.clone())?,
            self.root(Value::Object(owner))?,
        ];
        if let Some(value) = &instance {
            roots.push(self.root(value.clone())?);
        }
        if let Some(handle) = descriptor.object() {
            match self.kind(handle)? {
                ObjectKind::GetSetDescriptor=>return self.getset_descriptor_get(handle,instance),
                ObjectKind::MemberDescriptor=>return self.member_descriptor_get(handle,instance),
                ObjectKind::MethodDescriptor | ObjectKind::WrapperDescriptor => {
                    return match instance {
                        Some(receiver) if !matches!(receiver, Value::None) => {
                            self.bind_method_descriptor(handle, receiver)
                        }
                        _ => self.root(descriptor),
                    };
                }
                ObjectKind::ClassMethodDescriptor => {
                    return self.bind_method_descriptor(handle, Value::Object(owner));
                }
                ObjectKind::Property if self.native_layout_override(handle,"__get__")?.is_none()=>return self.property_get(handle,instance,owner),
                ObjectKind::Function => {
                    if self.function_is_builtin(handle)? {
                        return self.root(descriptor);
                    }
                    return match instance {
                        Some(receiver) if !matches!(receiver, Value::None) => {
                            let bound = self.bound_method(handle, receiver)?;
                            self.root(Value::Object(bound))
                        }
                        _ => self.root(descriptor),
                    };
                }
                ObjectKind::StaticMethod if self.native_layout_override(handle,"__get__")?.is_none()=> {
                    return self.root(self.decorator_value(handle)?);
                }
                ObjectKind::ClassMethod if self.native_layout_override(handle,"__get__")?.is_none()=> {
                    let bound =
                        self.bound_method(self.wrapper_function(handle)?, Value::Object(owner))?;
                    return self.root(Value::Object(bound));
                }
                ObjectKind::Super => return self.super_bind(handle, instance),
                _ => {}
            }
        }
        if let Some(getter) = self.special(&descriptor, "__get__")? {
            let class = self.type_of(&descriptor)?;
            let bound = self.descriptor_get(getter, Some(descriptor), class)?;
            return self.call(
                bound
                    .get()?
                    .object()
                    .ok_or_else(|| RuntimeError::TypeError("__get__ is not callable".into()))?,
                args([instance.unwrap_or(Value::None), Value::Object(owner)], &[]),
            );
        }
        self.root(descriptor)
    }
    pub(crate) fn default_get_attribute(
        &mut self,
        receiver: Value,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let result = self.default_get_attribute_unchecked(receiver.clone(), name)?;
        if name=="__eq__" && self.inherited_object_eq_is_unported_native(&receiver, &result.get()?)? {
            return Err(match receiver.object() {
                Some(object) => RuntimeError::AttributeMissing { object, name:name.into() },
                None => RuntimeError::Unsupported("this canonical primitive equality descriptor is not implemented"),
            });
        }
        Ok(result)
    }
    fn default_get_attribute_unchecked(
        &mut self,
        receiver: Value,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        if let Some(handle) = receiver.object() {
            if self.kind(handle)? == ObjectKind::Dict
                && self.dictionary_native_class(handle)?.is_some()
            {
                return self.native_dictionary_attribute(handle, name);
            }
        }
        if let Some(h)=receiver.object().filter(|h| self.kind(*h)==Ok(ObjectKind::Tuple)) {return self.tuple_attribute(h,name);}
        if let Some(h)=receiver.object().filter(|h| self.kind(*h)==Ok(ObjectKind::List)) {return self.list_attribute(h,name);}
        if let Some(value) = crate::builtin_container_attribute(self, &receiver, name)? {
            return Ok(value);
        }
        if let Some(value) = crate::strings::unicode_attribute(self, &receiver, name)? {
            return Ok(value);
        }
        let _receiver = self.root(receiver.clone())?;
        if matches!(receiver,Value::None) {
            let class=self.builtin_type(BuiltinType::NoneType)?;
            if name=="__class__" {return self.root(Value::Object(class));}
            if name=="__repr__" && self.get_attr(class,name)?.is_none() {
                return Err(RuntimeError::Unsupported("the canonical NoneType.__repr__ descriptor is not implemented"));
            }
            if let Some(value)=self.lookup_type_attr(class,name)? {
                return self.descriptor_get(value,Some(Value::None),class);
            }
            // Exact CPython 3.14 NoneType/object attribute inventory. An
            // unported real slot must not look absent to getattr(default).
            if ["__bool__","__class__","__delattr__","__dir__","__doc__","__eq__","__format__","__ge__","__getattribute__","__getstate__","__gt__","__hash__","__init__","__init_subclass__","__le__","__lt__","__ne__","__new__","__reduce__","__reduce_ex__","__repr__","__setattr__","__sizeof__","__str__","__subclasshook__"].contains(&name) {
                return Err(RuntimeError::Unsupported("this canonical NoneType attribute is not implemented"));
            }
            let exception=self.builtin_exception(BuiltinType::AttributeError,vec![Value::from(format!("'NoneType' object has no attribute '{name}'"))],None)?;
            let error=self.raise(exception)?;
            return Err(self.property_access_error(error,Value::None,name)?);
        }
        if receiver.object().is_none() {
            let class = self.type_of(&receiver)?;
            if name == "__class__" {
                return self.root(Value::Object(class));
            }
            if let Some(value) = self.lookup_type_attr(class,name)? {
                return self.descriptor_get(value,Some(receiver.clone()),class);
            }
            if numeric_attribute_is_absent(&receiver, name)
                || matches!(name, "__dict__" | "__isabstractmethod__" | "__get__" | "__set__" | "__delete__")
            {
                let exception=self.builtin_exception(BuiltinType::AttributeError,vec![Value::from(format!(
                    "'{}' object has no attribute '{name}'",self.type_metadata(class)?.name
                ))],None)?;
                let error=self.raise(exception)?;
                return Err(self.property_access_error(error,receiver,name)?);
            }
        }
        let handle = receiver.object().ok_or(RuntimeError::Unsupported(
            "primitive attribute dispatch is not implemented",
        ))?;
        if self.kind(handle)? == ObjectKind::Super {
            return self.super_attribute(handle, name);
        }
        match self.kind(handle)? {
            ObjectKind::Type => self.default_get_type_attribute(receiver, handle, name),
            ObjectKind::Module => self.default_get_module_attribute(handle, name),
            _ => self.default_get_other_attribute(receiver, handle, name),
        }
    }
    #[inline(never)]
    fn default_get_type_attribute(
        &mut self,
        receiver: Value,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        if name=="__repr__" && self.cached_builtin_kind(handle)?.is_some_and(|kind|matches!(kind,
            BuiltinType::NoneType|BuiltinType::NotImplementedType|BuiltinType::Bool|BuiltinType::Int|BuiltinType::Float|BuiltinType::Str|BuiltinType::Bytes|BuiltinType::ByteArray|BuiltinType::List|BuiltinType::Tuple|BuiltinType::Dict|BuiltinType::Set|BuiltinType::FrozenSet|BuiltinType::BaseException|BuiltinType::Function|BuiltinType::BuiltinFunctionOrMethod
        )) && self.get_attr(handle,name)?.is_none() {
            return Err(RuntimeError::Unsupported("this canonical builtin __repr__ descriptor is not implemented"));
        }
        let meta = self.metaclass(handle)?;
        let meta_value = meta
            .map(|meta| self.lookup_type_attr(meta, name))
            .transpose()?
            .flatten();
        if let (Some(meta), Some(value)) = (meta, &meta_value) {
            if self.has_get(value)? && self.is_data(value)? {
                return self.descriptor_get(value.clone(), Some(receiver.clone()), meta);
            }
        }
        match name {
            "__dict__" => {
                let proxy = self.type_dictionary_proxy(handle)?;
                return self.root(Value::Object(proxy));
            }
            "__annotate__" | "__annotations__" => {
                return self.owner_annotation_attribute(handle, name);
            }
            "__name__" => return self.root(Value::from(self.type_metadata(handle)?.name)),
            "__abstractmethods__" => return self.type_abstractmethods(handle),
            "__qualname__" => return self.root(Value::from(self.type_qualname(handle)?)),
            "__module__" => {
                return self.root(
                    self.get_attr(handle, "__module__")?
                        .unwrap_or(Value::from(self.type_metadata(handle)?.module)),
                );
            }
            "__bases__" => {
                let values = self
                    .type_metadata(handle)?
                    .bases
                    .into_iter()
                    .map(Value::Object)
                    .collect();
                let tuple = self.tuple(values)?;
                return self.root(Value::Object(tuple));
            }
            "__mro__" => {
                let tuple = self.type_mro_tuple(handle)?;
                return self.root(Value::Object(tuple));
            }
            "__class__" if meta.is_some() => {
                return self.root(Value::Object(meta.unwrap()));
            }
            _ => {}
        }
        if let Some(value) = self.lookup_type_attr(handle, name)? {
            return self.descriptor_get(value, None, handle);
        }
        if let (Some(meta), Some(value)) = (meta, meta_value) {
            return self.descriptor_get(value, Some(receiver), meta);
        }
        Err(RuntimeError::AttributeMissing {
            object: handle,
            name: name.into(),
        })
    }
    #[inline(never)]
    fn default_get_module_attribute(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        if matches!(name, "__annotate__" | "__annotations__") {
            return self.owner_annotation_attribute(handle, name);
        }
        if name == "__dict__" {
            let dictionary = self.module_namespace(handle)?;
            return self.root(Value::Object(dictionary));
        }
        if let Some(value) = self.get_attr(handle, name)? {
            return self.root(value);
        }
        if let Some(getattr) = self.get_attr(handle, "__getattr__")? {
            let callable = getattr.object().ok_or_else(|| {
                RuntimeError::TypeError("module __getattr__ is not callable".into())
            })?;
            let mut arguments = CallArgs::default();
            arguments.positional(Value::from(name));
            return self.call(callable, arguments);
        }
        Err(RuntimeError::AttributeMissing {
            object: handle,
            name: name.into(),
        })
    }
    #[inline(never)]
    fn default_get_other_attribute(
        &mut self,
        receiver: Value,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        match self.kind(handle)? {
            ObjectKind::MethodDescriptor
            | ObjectKind::WrapperDescriptor
            | ObjectKind::ClassMethodDescriptor => {
                return self.method_descriptor_attribute(handle, name);
            }
            ObjectKind::AnnotationSymbol => return self.annotation_symbol_attribute(handle, name),
            ObjectKind::Ellipsis => return self.ellipsis_attribute(handle, name),
            ObjectKind::IntEnumMember => return self.int_enum_attribute(handle, name),
            ObjectKind::ForwardRef => return self.forward_ref_attribute(handle, name),
            ObjectKind::ContextVar | ObjectKind::ContextToken | ObjectKind::Context | ObjectKind::ContextMissing | ObjectKind::ContextIterator => return self.context_attribute(handle,name),
            ObjectKind::ItertoolsIterator => return self.itertools_attribute(handle,name),
            ObjectKind::WeakReference => return self.weak_reference_attribute(handle,name),
            ObjectKind::GenericAlias => return self.generic_alias_attribute(handle, name),
            ObjectKind::Union => return self.union_attribute(handle, name),
            ObjectKind::Iterator
                if matches!(
                    self.iterator_state(handle)?.kind,
                    crate::iterators::IteratorKind::GenericAlias
                ) =>
            {
                let class = self.builtin_type(BuiltinType::GenericAliasIterator)?;
                if name == "__class__" {
                    return self.root(Value::Object(class));
                }
                if let Some(method) = self.lookup_type_attr(class, name)? {
                    return self.descriptor_get(method, Some(receiver), class);
                }
                return Err(RuntimeError::AttributeMissing {
                    object: handle,
                    name: name.into(),
                });
            }
            ObjectKind::MethodWrapper => return self.method_wrapper_attribute(handle, name),
            ObjectKind::TypeParameter => return self.type_parameter_attribute(handle, name),
            ObjectKind::TypeAlias => return self.type_alias_attribute(handle, name),
            ObjectKind::NoDefault
            | ObjectKind::ConstEvaluator
            | ObjectKind::ParamSpecProjection => {
                return self.type_parameter_aux_attribute(handle, name);
            }
            ObjectKind::StatResult => return self.stat_attribute(handle, name),
            ObjectKind::Range|ObjectKind::RangeIterator=>return self.range_attribute(handle,name),
            ObjectKind::SysFlags => return self.sys_flags_attribute(handle, name),
            ObjectKind::Slice => return self.slice_attribute(handle, name),
            ObjectKind::MemoryView => return self.memory_view_attribute(handle, name),
            ObjectKind::Deque => return self.deque_attribute(handle, name),
            ObjectKind::ByteArray => {
                let class = self.builtin_type(BuiltinType::ByteArray)?;
                if name == "__class__" {
                    return self.root(Value::Object(class));
                }
                if let Some(value) = self.lookup_type_attr(class, name)? {
                    return self.descriptor_get(value, Some(Value::Object(handle)), class);
                }
                return Err(RuntimeError::AttributeMissing { object: handle, name: name.into() });
            }
            ObjectKind::TimeStruct => return self.time_struct_attribute(handle, name),
            ObjectKind::ThreadLock|ObjectKind::ThreadRLock=>return self.thread_lock_attribute(handle,name),
            ObjectKind::Enumerate|ObjectKind::Map|ObjectKind::Zip|ObjectKind::Filter=>return self.native_iterator_attribute(handle,name),
            ObjectKind::RegexPattern|ObjectKind::RegexMatch=>return self.regex_attribute(handle,name),
            ObjectKind::GetSetDescriptor=>return self.getset_descriptor_attribute(handle,name),
            ObjectKind::MemberDescriptor=>return self.member_descriptor_attribute(handle,name),
            ObjectKind::DictKeys | ObjectKind::DictValues | ObjectKind::DictItems=>return self.dictionary_view_attribute(handle,name),
            ObjectKind::Iterator if self.dictionary_iterator_builtin(handle)?.is_some()=>return self.dictionary_iterator_attribute(handle,name),
            ObjectKind::Iterator if self.concrete_iterator_builtin(handle)?.is_some()=>return self.concrete_iterator_attribute(handle,name),
            ObjectKind::MappingProxy => return self.mapping_proxy_attribute(handle, name),
            ObjectKind::Property => return self.property_attribute(handle, name),
            ObjectKind::AbcData => {
                if name=="__class__" {return self.root(Value::Object(self.abc_data_type()?));}
                if name=="__doc__" {
                    let class=self.abc_data_type()?;
                    if let Some(value)=self.lookup_type_attr(class,name)? {
                        return self.descriptor_get(value,Some(receiver.clone()),class);
                    }
                }
                return Err(RuntimeError::AttributeMissing{object:handle,name:name.into()});
            }
            ObjectKind::Generator => return self.generator_attribute(handle, name),
            ObjectKind::AnextAwaitable => return self.anext_awaitable_attribute(handle, name),
            ObjectKind::AsyncGenerator
            | ObjectKind::AsyncGeneratorASend
            | ObjectKind::AsyncGeneratorAThrow => {
                return self.async_generator_attribute(handle, name);
            }
            ObjectKind::Coroutine | ObjectKind::CoroutineWrapper => {
                return self.coroutine_attribute(handle, name);
            }
            ObjectKind::Set | ObjectKind::FrozenSet => {
                return self.set_attribute_value(handle, name);
            }
            ObjectKind::StaticMethod | ObjectKind::ClassMethod => {
                return self.method_decorator_attribute(handle,name);
            }
            ObjectKind::Template | ObjectKind::Interpolation => {
                return self.template_attribute(handle, name);
            }
            ObjectKind::Cell => {
                if name == "__class__" {
                    return self.root(Value::Object(self.type_of(&receiver)?));
                }
                if name == "cell_contents" {
                    let value = self
                        .cell_get(handle)?
                        .ok_or_else(|| RuntimeError::ValueError("Cell is empty".into()))?;
                    return self.root(value);
                }
            }
            ObjectKind::Frame
            | ObjectKind::Code
            | ObjectKind::Traceback
            | ObjectKind::FrameLocalsProxy => {
                return self.native_debug_attribute(handle, name);
            }
            ObjectKind::Instance | ObjectKind::Exception | ObjectKind::IntSubclass | ObjectKind::UnicodeSubclass => {
                let class = self.instance_class(handle)?;
                let candidate = self.lookup_type_attr(class, name)?;
                if let Some(value) = &candidate {
                    if self.has_get(value)? && self.is_data(value)? {
                        if value
                            .object()
                            .is_some_and(|handle| self.kind(handle) == Ok(ObjectKind::Property))
                        {
                            return self.descriptor_get(
                                value.clone(),
                                Some(receiver.clone()),
                                class,
                            );
                        }
                        return self.descriptor_get(value.clone(), Some(receiver), class);
                    }
                }
                if name == "__class__" && candidate.is_none() {
                    return self.root(Value::Object(class));
                }
                if name == "__dict__"
                    && candidate.is_none()
                    && !self.has_cleared_instance_dict_descriptor(class)?
                {
                    let dictionary = self.instance_dictionary(handle)?;
                    return self.root(Value::Object(dictionary));
                }
                if candidate.is_none() && self.kind(handle)? == ObjectKind::Exception {
                    if let Some(value) = self.os_error_attribute(handle, name)? {
                        return self.root(value);
                    }
                    let info = self.exception_info(handle)?;
                    match name {
                        "name" | "obj"
                            if self.exception_matches(
                                handle,
                                self.builtin_type(BuiltinType::AttributeError)?,
                            )? =>
                        {
                            return self.root(
                                if name == "name" {
                                    info.attribute_name
                                } else {
                                    info.attribute_obj
                                }
                                .unwrap_or(Value::None),
                            );
                        }
                        "args" => {
                            let tuple = self.exception_arguments_tuple(handle)?;
                            return self.root(Value::Object(tuple));
                        }
                        "__cause__" => {
                            return self.root(info.cause.map(Value::Object).unwrap_or(Value::None));
                        }
                        "__context__" => {
                            return self
                                .root(info.context.map(Value::Object).unwrap_or(Value::None));
                        }
                        "__suppress_context__" => {
                            return self.root(Value::Bool(info.suppress_context));
                        }
                        "__traceback__" => {
                            return self
                                .root(info.traceback.map(Value::Object).unwrap_or(Value::None));
                        }
                        "value"
                            if self.exception_matches(
                                handle,
                                self.builtin_type(BuiltinType::StopIteration)?,
                            )? =>
                        {
                            return self.root(info.value);
                        }
                        _ => {}
                    }
                }
                if let Some(value) = self.get_raw_attr(handle, name)? {
                    return self.root(value);
                }
                if let Some(value) = candidate {
                    return self.descriptor_get(value, Some(receiver), class);
                }
                if self.kind(handle)?==ObjectKind::UnicodeSubclass {
                    if let Some(value)=crate::strings::unicode_subclass_attribute(self,&receiver,name)?{return Ok(value);}
                }
            }
            ObjectKind::Function => {
                if let Some(value) = self.function_attribute(handle, name)? {
                    return self.root(value);
                }
            }
            ObjectKind::BoundMethod => {
                let (function, receiver) = self.bound_parts(handle)?;
                match name {
                    "__func__" => return self.root(Value::Object(function)),
                    "__self__" => return self.root(receiver),
                    "__class__" => {
                        return self.root(Value::Object(self.type_of(&Value::Object(handle))?));
                    }
                    _ if self.kind(function)? != ObjectKind::Function => {
                        return self.get_attribute(Value::Object(function), name);
                    }
                    _ => {
                        if let Some(value) = self.function_attribute(function, name)? {
                            return self.root(value);
                        }
                    }
                }
            }
            _ => {}
        }
        Err(RuntimeError::AttributeMissing {
            object: handle,
            name: name.into(),
        })
    }
    pub(crate) fn default_set_attribute(
        &mut self,
        receiver: Value,
        name: &str,
        value: Value,
    ) -> RuntimeResult<()> {
        let _roots = [self.root(receiver.clone())?, self.root(value.clone())?];
        let handle = receiver.object().ok_or(RuntimeError::Unsupported(
            "primitive attribute mutation is not implemented",
        ))?;
        if matches!(self.kind(handle)?,ObjectKind::DictKeys|ObjectKind::DictValues|ObjectKind::DictItems) {return self.readonly_dictionary_view(handle,name);}
        if self.kind(handle)?==ObjectKind::Iterator && self.concrete_iterator_builtin(handle)?.is_some() {return self.readonly_concrete_iterator_attribute(handle,name,Some(value));}
        if self.kind(handle)?==ObjectKind::GetSetDescriptor {return self.mutate_getset_descriptor_attribute(handle,name,Some(value));}
        if matches!(self.kind(handle)?,ObjectKind::Enumerate|ObjectKind::Map|ObjectKind::Zip|ObjectKind::Filter){return self.readonly_native_iterator_attribute(handle,name,Some(value));}
        if matches!(self.kind(handle)?,ObjectKind::RegexPattern|ObjectKind::RegexMatch){return self.readonly_regex_attribute(handle,name,Some(value));}
        if self.kind(handle)?==ObjectKind::MemberDescriptor {return self.mutate_member_descriptor_attribute(handle,name,Some(value));}
        if self.kind(handle)? == ObjectKind::Type && self.cached_builtin_kind(handle)?.is_some() {
            return Err(RuntimeError::TypeError(format!(
                "cannot set '{name}' attribute of immutable type '{}'",
                self.defaultdict_type_name(handle)?.unwrap_or(self.type_metadata(handle)?.name)
            )));
        }
        if self.kind(handle)? == ObjectKind::Type
            && let Some(class) = self.immutable_sys_tuple_info(handle)?
        {
            return Err(RuntimeError::TypeError(format!(
                "cannot set '{name}' attribute of immutable type '{class}'"
            )));
        }
        if self.cached_native_class(crate::type_module::simple_namespace::CLASS)? == Some(handle) {
            return Err(RuntimeError::TypeError(format!(
                "cannot set '{name}' attribute of immutable type 'types.SimpleNamespace'"
            )));
        }
        if self.kind(handle)? == ObjectKind::Instance
            && self.instance_class(handle)? == self.builtin_type(BuiltinType::Object)?
        {
            return self.reject_object_attribute_mutation(handle, name);
        }
        if self.kind(handle)? == ObjectKind::Type
            && [BuiltinType::Object, BuiltinType::Type]
                .into_iter()
                .any(|kind| self.cached_builtin_type(kind).ok().flatten() == Some(handle))
        {
            return Err(RuntimeError::TypeError(format!(
                "cannot set '{name}' attribute of immutable type '{}'",
                self.type_metadata(handle)?.name
            )));
        }
        if self.kind(handle)? == ObjectKind::Type
            && [
                BuiltinType::List,
                BuiltinType::Dict,
                BuiltinType::Tuple,
                BuiltinType::MethodDescriptor,
            ]
            .into_iter()
            .any(|kind| self.cached_builtin_type(kind).ok().flatten() == Some(handle))
        {
            return Err(RuntimeError::TypeError(format!(
                "cannot set '{name}' attribute of immutable type '{}'",
                self.type_metadata(handle)?.name
            )));
        }
        if matches!(self.kind(handle)?,ObjectKind::ClassMethod|ObjectKind::StaticMethod){return self.mutate_method_decorator(handle,name,Some(value));}
        if self.kind(handle)?==ObjectKind::Tuple{return self.mutate_tuple_attribute(handle,name,Some(value));}
        if self.kind(handle)?==ObjectKind::List{return self.mutate_list_attribute(handle,name,Some(value));}
        if self.kind(handle)? == ObjectKind::Property {
            return self.mutate_property_attribute(handle, name, Some(value));
        }
        if self.kind(handle)? == ObjectKind::Generator {
            return self.set_generator_attribute(handle, name, value);
        }
        if self.kind(handle)? == ObjectKind::AnextAwaitable {
            return self.mutate_anext_attribute(handle, name, value);
        }
        if matches!(
            self.kind(handle)?,
            ObjectKind::AsyncGenerator
                | ObjectKind::AsyncGeneratorASend
                | ObjectKind::AsyncGeneratorAThrow
        ) {
            return self.mutate_async_generator_attribute(handle, name, value);
        }
        if matches!(
            self.kind(handle)?,
            ObjectKind::Coroutine | ObjectKind::CoroutineWrapper
        ) {
            return self.mutate_coroutine_attribute(handle, name, value);
        }
        for kind in [
            BuiltinType::Coroutine,
            BuiltinType::CoroutineWrapper,
            BuiltinType::AsyncGenerator,
            BuiltinType::AsyncGeneratorASend,
            BuiltinType::AsyncGeneratorAThrow,
            BuiltinType::AnextAwaitable,
        ] {
            if self.cached_builtin_type(kind)? == Some(handle) {
                return Err(RuntimeError::TypeError(format!(
                    "cannot set '{name}' attribute of immutable type '{}'",
                    kind.name()
                )));
            }
        }
        if matches!(self.kind(handle)?, ObjectKind::Set | ObjectKind::FrozenSet) {
            return self.mutate_set_attribute(handle, name, value);
        }
        for kind in [
            BuiltinType::Set,
            BuiltinType::FrozenSet,
            BuiltinType::SetIterator,
        ] {
            if self.cached_builtin_type(kind)? == Some(handle) {
                return Err(RuntimeError::TypeError(format!(
                    "cannot set '{name}' attribute of immutable type '{}'",
                    kind.name()
                )));
            }
        }
        if self.cached_builtin_type(BuiltinType::Generator)? == Some(handle) {
            return Err(RuntimeError::TypeError(format!(
                "cannot set '{name}' attribute of immutable type 'generator'"
            )));
        }
        if self.cached_builtin_type(BuiltinType::Property)? == Some(handle) {
            return Err(RuntimeError::TypeError(format!(
                "cannot set '{name}' attribute of immutable type 'property'"
            )));
        }
        if self.kind(handle)? == ObjectKind::Super {
            return self.set_super_attribute(handle, name, value);
        }
        if self.kind(handle)? == ObjectKind::Type
            && self.cached_builtin_type(BuiltinType::Super)? == Some(handle)
        {
            return Err(RuntimeError::TypeError(format!(
                "cannot set '{name}' attribute of immutable type 'super'"
            )));
        }
        if matches!(
            self.kind(handle)?,
            ObjectKind::Template | ObjectKind::Interpolation
        ) {
            return self.set_template_attribute(handle, name);
        }
        if self.kind(handle)? == ObjectKind::Type
            && [
                BuiltinType::Template,
                BuiltinType::Interpolation,
                BuiltinType::TemplateIter,
            ]
            .into_iter()
            .any(|kind| self.cached_builtin_type(kind).ok().flatten() == Some(handle))
        {
            return Err(RuntimeError::TypeError(format!(
                "cannot set '{name}' attribute of immutable type 'string.templatelib.{}'",
                self.type_metadata(handle)?.name
            )));
        }
        if self.kind(handle)? == ObjectKind::Function {
            return self.set_function_attribute(handle, name, value);
        }
        if self.kind(handle)? == ObjectKind::Ellipsis {
            return self.set_ellipsis_attribute(handle, name);
        }
        if self.kind(handle)? == ObjectKind::ForwardRef {
            return self.set_forward_ref_attribute(handle, name, value);
        }
        if matches!(self.kind(handle)?,ObjectKind::ContextVar|ObjectKind::ContextToken|ObjectKind::Context|ObjectKind::ContextMissing|ObjectKind::ContextIterator){return self.readonly_context_attribute(handle,name);}
        if self.kind(handle)?==ObjectKind::ItertoolsIterator{return self.itertools_missing_attribute(handle,name).map(|_|());}
        if self.kind(handle)? == ObjectKind::WeakReference { return self.mutate_weak_reference_attribute(handle,name,Some(value)); }
        if self.kind(handle)? == ObjectKind::TypeParameter {
            return self.type_parameter_set_attribute(handle, name, Some(value));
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
        if matches!(self.kind(handle)?, ObjectKind::ByteArray | ObjectKind::MemoryView | ObjectKind::Deque) {
            return Err(RuntimeError::AttributeMissing { object: handle, name: name.into() });
        }
        if self.kind(handle)? == ObjectKind::Slice {
            return self.readonly_slice_attribute(name, true);
        }
        if self.kind(handle)? == ObjectKind::GenericAlias {
            return self.mutate_generic_alias_attribute(handle, name,Some(value));
        }
        if self.kind(handle)? == ObjectKind::Union {
            return self.set_union_attribute(handle, name);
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
        if self.kind(handle)? == ObjectKind::MappingProxy {
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: name.into(),
            });
        }
        if self.kind(handle)? == ObjectKind::Cell {
            if name == "cell_contents" {
                return self.cell_set(handle, Some(value));
            }
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: name.into(),
            });
        }
        if self.kind(handle)? == ObjectKind::BoundMethod {
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: name.into(),
            });
        }
        let class = match self.kind(handle)? {
            ObjectKind::Frame
            | ObjectKind::Code
            | ObjectKind::Traceback
            | ObjectKind::FrameLocalsProxy => {
                return self.set_native_debug_attribute(handle, name, value);
            }
            ObjectKind::Instance | ObjectKind::Exception | ObjectKind::IntSubclass | ObjectKind::UnicodeSubclass => Some(self.instance_class(handle)?),
            ObjectKind::IntEnumMember => {
                if matches!(name, "__dict__" | "__class__") {
                    return Err(RuntimeError::Unsupported(
                        "IntEnum class and dictionary replacement are not implemented",
                    ));
                }
                if matches!(name, "name" | "value")
                    && self
                        .lookup_type_attr(self.instance_class(handle)?, name)?
                        .is_none()
                {
                    let error = self.builtin_exception(
                        BuiltinType::AttributeError,
                        vec![Value::from(format!(
                            "<enum 'Enum'> cannot set attribute '{name}'"
                        ))],
                        None,
                    )?;
                    return Err(self.raise(error)?);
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
            ObjectKind::Module => {
                if name == "__dict__" {
                    return Err(RuntimeError::AttributeMissing {
                        object: handle,
                        name: name.into(),
                    });
                }
                None
            }
            _ => {
                return Err(RuntimeError::TypeError(
                    "attribute storage is unavailable".into(),
                ));
            }
        };
        let mut class_attribute = false;
        if let Some(class) = class {
            if let Some(descriptor) = self.lookup_type_attr(class, name)? {
                class_attribute = true;
                if let Some(property) = descriptor
                    .object()
                    .filter(|handle| self.kind(*handle) == Ok(ObjectKind::Property))
                {
                    return self.assign_native_descriptor(Value::Object(property),receiver,Some(value));
                }
                if let Some(getset)=descriptor.object().filter(|handle|self.kind(*handle)==Ok(ObjectKind::GetSetDescriptor)) {
                    return self.assign_getset_descriptor(getset,receiver,Some(value));
                }
                if let Some(member)=descriptor.object().filter(|handle|self.kind(*handle)==Ok(ObjectKind::MemberDescriptor)){return self.assign_member_descriptor(member,receiver,Some(value));}
                if let Some(setter) = self.special(&descriptor, "__set__")? {
                    let descriptor_class =
                        self.instance_class(descriptor.object().ok_or_else(|| {
                            RuntimeError::TypeError("descriptor must be instance".into())
                        })?)?;
                    let bound = self.descriptor_get(setter, Some(descriptor), descriptor_class)?;
                    self.call(
                        bound.get()?.object().ok_or_else(|| {
                            RuntimeError::TypeError("__set__ must be callable".into())
                        })?,
                        args([receiver, value], &[]),
                    )?;
                    return Ok(());
                }
                if self.is_data(&descriptor)? {
                    return Err(RuntimeError::AttributeMissing {
                        object: handle,
                        name: name.into(),
                    });
                }
            }
        }
        if self.kind(handle)? == ObjectKind::Type && name == "__dict__" {
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: name.into(),
            });
        }
        if !class_attribute
            && matches!(
                self.kind(handle)?,
                ObjectKind::Instance | ObjectKind::Exception
            )
            && name == "__dict__"
            && !self.has_cleared_instance_dict_descriptor(self.instance_class(handle)?)?
        {
            let Some(dictionary) = value
                .object()
                .filter(|handle| self.kind(*handle) == Ok(ObjectKind::Dict))
            else {
                return Err(RuntimeError::TypeError(format!(
                    "__dict__ must be set to a dictionary, not a '{}'",
                    self.type_metadata(self.type_of(&value)?)?.name
                )));
            };
            return self.replace_instance_dictionary(handle, dictionary);
        }
        if self.kind(handle)? == ObjectKind::Type && matches!(name, "__name__" | "__qualname__") {
            return self.set_type_name(handle, name, value);
        }
        if self.kind(handle)?==ObjectKind::Type && name=="__abstractmethods__" {return self.set_type_abstractmethods(handle,value);}
        if matches!(self.kind(handle)?, ObjectKind::Type | ObjectKind::Module)
            && matches!(name, "__annotate__" | "__annotations__")
        {
            return self.set_owner_annotation_attribute(handle, name, value);
        }
        if self.kind(handle)? == ObjectKind::Exception && !class_attribute {
            if self.set_os_error_attribute(handle, name, Some(value.clone()))? {
                return Ok(());
            }
            match name {
                "name" | "obj"
                    if self.exception_matches(
                        handle,
                        self.builtin_type(BuiltinType::AttributeError)?,
                    )? =>
                {
                    return self.exception_store_attribute_context(handle, name, Some(value));
                }
                "args" => {
                    if let Some(tuple) = value.object() {
                        if self.kind(tuple)? == ObjectKind::Tuple {
                            return self.set_exception_arguments_tuple(handle, tuple);
                        }
                    }
                    let iterator = crate::get_iterator(self, value)?;
                    let mut values = Vec::new();
                    // Each yielded object remains a strong native local across
                    // subsequent next() callbacks and explicit collection.
                    while let Some(value) = crate::iterator_next(self, &iterator.get()?)? {
                        values.push(value);
                    }
                    let arguments = values
                        .iter()
                        .map(RootGuard::get)
                        .collect::<RuntimeResult<Vec<_>>>()?;
                    let tuple = self.tuple(arguments)?;
                    return self.set_exception_arguments_tuple(handle, tuple);
                }
                "__cause__" | "__context__" => {
                    let linked = match value {
                        Value::None => None,
                        Value::Object(linked) if self.kind(linked)? == ObjectKind::Exception => {
                            Some(linked)
                        }
                        _ => {
                            return Err(RuntimeError::TypeError(
                                "exception cause/context must be an exception or None".into(),
                            ));
                        }
                    };
                    let info = self.exception_info(handle)?;
                    return if name == "__cause__" {
                        self.set_exception_links(handle, linked, info.context, true)
                    } else {
                        self.set_exception_links(handle, info.cause, linked, info.suppress_context)
                    };
                }
                "__suppress_context__" => {
                    let Value::Bool(suppress) = value else {
                        return Err(RuntimeError::TypeError(
                            "attribute value type must be bool".into(),
                        ));
                    };
                    let info = self.exception_info(handle)?;
                    return self.set_exception_links(handle, info.cause, info.context, suppress);
                }
                "value"
                    if self.exception_matches(
                        handle,
                        self.builtin_type(BuiltinType::StopIteration)?,
                    )? =>
                {
                    return self.set_stop_iteration_value(handle, value);
                }
                "__traceback__" => {
                    let traceback = match value {
                        Value::None => None,
                        Value::Object(traceback) if self.is_traceback(traceback)? => {
                            Some(traceback)
                        }
                        _ => {
                            return Err(RuntimeError::TypeError(
                                "__traceback__ must be a traceback or None".into(),
                            ));
                        }
                    };
                    // Replacing/clearing a traceback does not create a new
                    // propagation step. Finally/bare re-raise must not restore
                    // the removed current frame at another generated guard.
                    return self.set_exception_traceback(handle, traceback);
                }
                "__class__" => {
                    return Err(RuntimeError::Unsupported(
                        "exception class/traceback mutation is not implemented",
                    ));
                }
                _ => {}
            }
        }
        if self.kind(handle)?==ObjectKind::IntSubclass && name=="__class__" {
            let class=value.object().filter(|h|self.kind(*h)==Ok(ObjectKind::Type)).ok_or_else(||RuntimeError::TypeError("__class__ must be set to a class".into()))?;
            return self.set_integer_class(handle,class);
        }
        if self.kind(handle)?==ObjectKind::UnicodeSubclass && name=="__class__" {
            let class=value.object().filter(|h|self.kind(*h)==Ok(ObjectKind::Type)).ok_or_else(||RuntimeError::TypeError("__class__ must be set to a class".into()))?;
            return self.set_unicode_class(handle,class);
        }
        if name == "__class__" && self.native_bytes(&receiver)?.is_some() {
            let class = value.object().filter(|h| self.kind(*h) == Ok(ObjectKind::Type)).ok_or_else(|| RuntimeError::TypeError("__class__ must be set to a class".into()))?;
            return self.set_bytes_class(handle, class);
        }
        if name == "__class__" && !class_attribute && self.kind(handle)? == ObjectKind::Instance {
            return self.set_ordinary_instance_class(handle, value);
        }
        if matches!(self.kind(handle)?,ObjectKind::Instance|ObjectKind::IntSubclass|ObjectKind::UnicodeSubclass) && !self.type_has_instance_dictionary(self.instance_class(handle)?)? && self.has_source_execution_frame()? {
            let class_name=self.type_metadata(self.instance_class(handle)?)?.name;
            let message=if class_attribute{format!("'{class_name}' object attribute '{name}' is read-only")}else{format!("'{class_name}' object has no attribute '{name}' and no __dict__ for setting new attributes")};
            let error=self.builtin_exception(BuiltinType::AttributeError,vec![Value::from(message)],None)?;let error=self.raise(error)?;return Err(self.property_access_error(error,receiver,name)?);
        }
        self.set_attr(handle, name, value)
    }
    pub fn call_value(&mut self, callable: Value, arguments: CallArgs) -> RuntimeResult<RootGuard> {
        let Some(handle) = callable.object() else {
            let name = self.type_metadata(self.type_of(&callable)?)?.name;
            return Err(RuntimeError::TypeError(format!("'{name}' object is not callable")));
        };
        self.call(handle, arguments)
    }

    pub fn call(&mut self, handle: ObjectHandle, arguments: CallArgs) -> RuntimeResult<RootGuard> {
        let (roots, kind) = {
            let _phase = self.request_phase(crate::RequestPhase::CompatibilityCall);
            let protected = self.protect_call(handle, arguments.values())?;
            self.record_request_profile(|m| m.dynamic_calls += 1);
            protected
        };
        match kind {
            ObjectKind::MethodDescriptor
            | ObjectKind::WrapperDescriptor
            | ObjectKind::ClassMethodDescriptor => self.call_method_descriptor(handle, arguments),
            ObjectKind::MethodWrapper => self.call_method_wrapper(handle, arguments),
            ObjectKind::AnnotationSymbol => {
                let method = self.annotation_symbol_attribute(handle, "__call__")?;
                self.call_value(method.get()?, arguments)
            }
            ObjectKind::Function => self.call_native(handle, arguments, &roots),
            ObjectKind::BoundMethod => {
                let (function, receiver) = self.bound_parts(handle)?;
                self.call(function, prefix(receiver, arguments))
            }
            ObjectKind::StaticMethod => self.call_static_decorator(handle, arguments),
            ObjectKind::GenericAlias => self.call_generic_alias_value(handle, arguments),
            ObjectKind::ConstEvaluator => self.call_const_evaluator(handle, arguments),
            ObjectKind::WeakReference => self.call_weak_reference(handle,arguments),
            ObjectKind::WeakProxy => self.call_weak_proxy(handle,arguments),
            ObjectKind::Type => {
                if let Some(meta) = self.metaclass(handle)? {
                    if let Some(method) = self.lookup_type_attr(meta, "__call__")? {
                        // The canonical C slot has no Python hook effects.
                        // Keep its existing direct native dispatch while the
                        // public wrapper remains available to super().__call__.
                        if self.get_attr(self.builtin_type(BuiltinType::Type)?, "__call__")?.as_ref() == Some(&method) {
                            return self.call_type_default(handle, arguments);
                        }
                        let bound =
                            self.descriptor_get(method, Some(Value::Object(handle)), meta)?;
                        return self.call(
                            bound.get()?.object().ok_or_else(|| {
                                RuntimeError::TypeError(
                                    "metaclass __call__ must be callable".into(),
                                )
                            })?,
                            arguments,
                        );
                    }
                }
                self.call_type_default(handle, arguments)
            }
            ObjectKind::Instance | ObjectKind::Exception | ObjectKind::IntSubclass | ObjectKind::UnicodeSubclass => {
                let class = self.instance_class(handle)?;
                let method = self
                    .lookup_type_attr(class, "__call__")?
                    .ok_or_else(|| RuntimeError::TypeError("object is not callable".into()))?;
                let bound = self.descriptor_get(method, Some(Value::Object(handle)), class)?;
                self.call(
                    bound.get()?.object().ok_or_else(|| {
                        RuntimeError::TypeError("__call__ result is not callable".into())
                    })?,
                    arguments,
                )
            }
            _ => Err(RuntimeError::TypeError("object is not callable".into())),
        }
    }
    pub fn call_type_default(
        &mut self,
        class: ObjectHandle,
        arguments: CallArgs,
    ) -> RuntimeResult<RootGuard> {
        let mut roots = vec![self.root(Value::Object(class))?];
        for value in arguments.values() {
            roots.push(self.root(value.clone())?);
        }
        if let Some(result) = self.construct_builtin(class, &arguments)? {
            return Ok(result);
        }
        let exception_class =
            self.is_subclass(class, self.builtin_type(BuiltinType::BaseException)?)?;
        let new = self.lookup_type_attr(class, "__new__")?;
        let custom_new = new
            .as_ref()
            .map(|value| self.is_default_object_new(value).map(|default| !default))
            .transpose()?
            .unwrap_or(false);
        let created = if let Some(new) = new {
            let new = self.descriptor_get(new, None, class)?;
            self.call(
                new.get()?
                    .object()
                    .ok_or_else(|| RuntimeError::TypeError("__new__ must be callable".into()))?,
                prefix(Value::Object(class), arguments.clone()),
            )?
        } else if exception_class {
            if arguments
                .arguments
                .iter()
                .any(|arg| matches!(arg, Argument::Keyword(_, _)))
                && self.lookup_type_attr(class, "__init__")?.is_none()
            {
                return Err(RuntimeError::TypeError(
                    "exception constructor does not accept keyword arguments".into(),
                ));
            }
            let positional = arguments
                .arguments
                .iter()
                .filter_map(|arg| match arg {
                    Argument::Positional(value) => Some(value.clone()),
                    _ => None,
                })
                .collect();
            let instance = self.exception_of(class, positional, None)?;
            self.root(Value::Object(instance))?
        } else {
            let instance = self.instance(class)?;
            self.root(Value::Object(instance))?
        };
        let value = created.get()?;
        if let Some(instance) = value.object() {
            let actual = match self.kind(instance)? {
                ObjectKind::Instance | ObjectKind::Exception => {
                    Some(self.instance_class(instance)?)
                }
                ObjectKind::Type => Some(self.type_of(&value)?),
                ObjectKind::Set | ObjectKind::FrozenSet => Some(self.type_of(&value)?),
                ObjectKind::ClassMethod|ObjectKind::StaticMethod|ObjectKind::Property|ObjectKind::Dict|ObjectKind::IntSubclass|ObjectKind::UnicodeSubclass|ObjectKind::Tuple|ObjectKind::List|ObjectKind::GenericAlias|ObjectKind::WeakReference=>Some(self.type_of(&value)?),
                _ => None,
            };
            let initialize = actual
                .map(|actual| self.is_subclass(actual, class))
                .transpose()?
                .unwrap_or(false);
            if initialize {
                let actual = actual.unwrap();
                if let Some(init) = self.lookup_type_attr(actual, "__init__")? {
                    let init = self.descriptor_get(init, Some(value), actual)?;
                    let result = self.call(
                        init.get()?.object().ok_or_else(|| {
                            RuntimeError::TypeError("__init__ must be callable".into())
                        })?,
                        arguments,
                    )?;
                    if result.get()? != Value::None {
                        return Err(RuntimeError::TypeError(format!(
                            "__init__() should return None, not '{}'",
                            self.type_metadata(self.type_of(&result.get()?)?)?.name
                        )));
                    }
                } else if !arguments.arguments.is_empty() && !custom_new && !exception_class {
                    return Err(RuntimeError::TypeError("class takes no arguments".into()));
                }
            }
        }
        Ok(created)
    }
    fn choose_metaclass(&self, spec: &ClassSpec) -> RuntimeResult<Option<ObjectHandle>> {
        let mut candidate = spec.metaclass;
        if let Some(meta) = candidate {
            if self.kind(meta)? != ObjectKind::Type {
                return Err(RuntimeError::Unsupported(
                    "callable non-type metaclasses are not implemented",
                ));
            }
        }
        for base in &spec.bases {
            if let Some(base_meta) = self.metaclass(*base)? {
                candidate = match candidate {
                    None => Some(base_meta),
                    Some(current) if self.is_subclass(current, base_meta)? => Some(current),
                    Some(current) if self.is_subclass(base_meta, current)? => Some(base_meta),
                    _ => return Err(RuntimeError::TypeError("metaclass conflict".into())),
                };
            }
        }
        Ok(Some(match candidate {
            Some(candidate) => candidate,
            None => self.builtin_type(BuiltinType::Type)?,
        }))
    }
    pub fn build_class(
        &mut self,
        spec: ClassSpec,
        body: ObjectHandle,
    ) -> RuntimeResult<RootGuard> {
        self.build_class_impl(spec,body,false)
    }
    /// Source body callbacks emit Python's own namespace setup operations.
    /// Keep the host ClassSpec API's historical raw prelude separate.
    pub fn build_source_class(
        &mut self,
        spec: ClassSpec,
        body: ObjectHandle,
    ) -> RuntimeResult<RootGuard> {
        self.build_class_impl(spec,body,true)
    }
    fn build_class_impl(
        &mut self,
        mut spec:ClassSpec,
        body:ObjectHandle,
        source_body:bool,
    )->RuntimeResult<RootGuard>{
        let mut roots = vec![self.root(Value::Object(body))?];
        for base in &spec.bases {
            roots.push(self.root(Value::Object(*base))?);
        }
        for (_, value) in &spec.keywords {
            roots.push(self.root(value.clone())?);
        }
        // __mro_entries__ runs against the original complete tuple, before
        // metaclass selection and __prepare__. Keep both tuples alive through
        // callbacks; __orig_bases__ is installed after the body, as in Python.
        let original = self.tuple(spec.bases.iter().copied().map(Value::Object).collect())?;
        roots.push(self.root(Value::Object(original))?);
        let resolved = self.resolve_type_bases(Value::Object(original))?;
        roots.push(self.root(resolved.clone())?);
        let resolved = resolved.object().expect("resolved bases tuple");
        if resolved != original {
            spec.bases = self
                .tuple_items(resolved)?
                .into_iter()
                .map(|value| {
                    value
                        .object()
                        .ok_or_else(|| RuntimeError::TypeError("class base must be a type".into()))
                })
                .collect::<RuntimeResult<Vec<_>>>()?;
        }
        let meta = self.choose_metaclass(&spec)?;
        if let Some(meta) = meta {
            roots.push(self.root(Value::Object(meta))?);
        }
        let bases = self.tuple(spec.bases.iter().copied().map(Value::Object).collect())?;
        let _bases = self.root(Value::Object(bases))?;
        let namespace = if let Some(meta) = meta {
            if self.lookup_type_attr(meta, "__prepare__")?.is_some() {
                let prepare = self.get_attribute(Value::Object(meta), "__prepare__")?;
                self.call(
                    prepare.get()?.object().ok_or_else(|| {
                        RuntimeError::TypeError("__prepare__ must be callable".into())
                    })?,
                    args(
                        [Value::from(spec.name.clone()), Value::Object(bases)],
                        &spec.keywords,
                    ),
                )?
            } else {
                let namespace = self.dict()?;
                self.root(Value::Object(namespace))?
            }
        } else {
            let namespace = self.dict()?;
            self.root(Value::Object(namespace))?
        };
        let ns = namespace
            .get()?
            .object()
            .ok_or_else(|| RuntimeError::TypeError("__prepare__ must return a mapping".into()))?;
        if self.kind(ns)? != ObjectKind::Dict {
            return Err(RuntimeError::Unsupported(
                "custom prepared mapping objects are not implemented",
            ));
        }
        if !source_body {
            self.dict_set(ns,Value::from("__module__"),Value::from(spec.module.clone()))?;
            self.dict_set(ns,Value::from("__qualname__"),Value::from(spec.name.clone()))?;
        }
        let body_result = self.call(body, args([Value::Object(ns)], &[]))?;
        if resolved != original {
            if source_body {self.class_namespace_store(ns,"__orig_bases__",Value::Object(original))?;}
            else {self.dict_set(ns, Value::from("__orig_bases__"), Value::Object(original))?;}
        }
        let classcell = body_result
            .get()?
            .object()
            .filter(|cell| self.kind(*cell) == Ok(ObjectKind::Cell));
        let created = if let Some(meta) = meta {
            if let Some(new) = self.lookup_type_attr(meta, "__new__")? {
                let new = self.descriptor_get(new, None, meta)?;
                self.call(
                    new.get()?.object().ok_or_else(|| {
                        RuntimeError::TypeError("metaclass __new__ must be callable".into())
                    })?,
                    args(
                        [
                            Value::Object(meta),
                            Value::from(spec.name.clone()),
                            Value::Object(bases),
                            Value::Object(ns),
                        ],
                        &spec.keywords,
                    ),
                )?
            } else {
                self.type_new(
                    spec.name.clone(),
                    spec.module.clone(),
                    spec.bases.clone(),
                    ns,
                    Some(meta),
                    spec.keywords.clone(),
                )?
            }
        } else {
            self.type_new(
                spec.name.clone(),
                spec.module.clone(),
                spec.bases.clone(),
                ns,
                None,
                spec.keywords.clone(),
            )?
        };
        if let Some(cell) = classcell {
            let actual = created.get()?;
            if matches!(&actual,Value::Object(class) if self.kind(*class)?==ObjectKind::Type) {
                match self.cell_get(cell)? {
                    Some(value) if value == actual => {}
                    None => {
                        return Err(RuntimeError::RuntimeError(format!(
                            "__class__ not set defining '{}' as {}. Was __classcell__ propagated to type.__new__?",
                            spec.name,
                            classcell_repr(self, &actual)?
                        )));
                    }
                    Some(value) => {
                        return Err(RuntimeError::TypeError(format!(
                            "__class__ set to {} defining '{}' as {}",
                            classcell_repr(self, &value)?,
                            spec.name,
                            classcell_repr(self, &actual)?
                        )));
                    }
                }
            }
        }
        if let (Some(meta), Some(class)) = (meta, created.get()?.object()) {
            let initialize = if self.kind(class)? == ObjectKind::Type {
                if let Some(actual) = self.metaclass(class)? {
                    self.is_subclass(actual, meta)?
                } else {
                    false
                }
            } else {
                false
            };
            if initialize {
                if let Some(init) = self.lookup_type_attr(meta, "__init__")? {
                    let init = self.descriptor_get(init, Some(Value::Object(class)), meta)?;
                    let initialized = self.call(
                        init.get()?.object().ok_or_else(|| {
                            RuntimeError::TypeError("metaclass __init__ must be callable".into())
                        })?,
                        args(
                            [
                                Value::from(spec.name),
                                Value::Object(bases),
                                Value::Object(ns),
                            ],
                            &spec.keywords,
                        ),
                    )?;
                    if initialized.get()? != Value::None {
                        return Err(RuntimeError::TypeError(
                            "metaclass __init__ must return None".into(),
                        ));
                    }
                }
            }
        }
        Ok(created)
    }
    pub fn type_new(
        &mut self,
        name: String,
        module: String,
        bases: Vec<ObjectHandle>,
        namespace: ObjectHandle,
        metaclass: Option<ObjectHandle>,
        keywords: Vec<(String, Value)>,
    ) -> RuntimeResult<RootGuard> {
        let bases = if bases.is_empty() {
            vec![self.builtin_type(BuiltinType::Object)?]
        } else {
            bases
        };
        let metaclass = Some(match metaclass {
            Some(meta) => meta,
            None => self.builtin_type(BuiltinType::Type)?,
        });
        for base in &bases {
            if let Some(kind) = self.cached_builtin_kind(*base)? {
                if crate::iterator_types::concrete_iterator_type(kind) {
                    if kind==BuiltinType::Reversed{return Err(RuntimeError::Unsupported("native reversed subtype allocation is not implemented"));}
                    return Err(RuntimeError::TypeError(format!("type '{}' is not an acceptable base type",kind.name())));
                }
            }
            for kind in [BuiltinType::ContextVar,BuiltinType::ContextToken,BuiltinType::Context,BuiltinType::TokenMissing,BuiltinType::ContextKeysIterator,BuiltinType::ContextValuesIterator,BuiltinType::ContextItemsIterator] {
                if self.cached_builtin_type(kind)?==Some(*base){return Err(RuntimeError::TypeError(format!("type '{}' is not an acceptable base type",kind.name())));}
            }
            if self.cached_builtin_type(BuiltinType::Cell)? == Some(*base) {
                return Err(RuntimeError::TypeError(
                    "type 'cell' is not an acceptable base type".into(),
                ));
            }
            for kind in [
                BuiltinType::Bool,
                BuiltinType::ByteArray,
            ] {
                if self.cached_builtin_type(kind)? == Some(*base) {
                    return Err(RuntimeError::Unsupported(
                        "builtin value layout subclassing is not implemented",
                    ));
                }
            }
        }
        let mut roots = vec![self.root(Value::Object(namespace))?];
        for base in &bases {
            roots.push(self.root(Value::Object(*base))?);
        }
        if let Some(meta) = metaclass {
            roots.push(self.root(Value::Object(meta))?);
        }
        for (_, value) in &keywords {
            roots.push(self.root(value.clone())?);
        }
        let attributes = self.dict_items(namespace)?;
        let classdictcell = attributes
            .iter()
            .find(|(key, _)| key == &Value::from("__classdictcell__"))
            .map(|(_, value)| value.clone());
        if let Some(value) = &classdictcell {
            if !matches!(value,Value::Object(cell) if self.kind(*cell)?==ObjectKind::Cell) {
                return Err(RuntimeError::TypeError(format!(
                    "__classdictcell__ must be a nonlocal cell, not {}",
                    classcell_repr(self, &Value::Object(self.type_of(value)?))?
                )));
            }
        }
        let classcell = attributes
            .iter()
            .find(|(key, _)| key == &Value::from("__classcell__"))
            .map(|(_, value)| value.clone());
        if let Some(value) = &classcell {
            if !matches!(value,Value::Object(cell) if self.kind(*cell)?==ObjectKind::Cell) {
                return Err(RuntimeError::TypeError(format!(
                    "__classcell__ must be a nonlocal cell, not {}",
                    classcell_repr(self, &Value::Object(self.type_of(value)?))?
                )));
            }
        }
        let class = self.type_object(TypeMetadata {
            name: name.clone(),
            module,
            bases,
        })?;
        let created = self.root(Value::Object(class))?;
        self.configure_type_slots(class,namespace)?;
        if let Some((_, qualname)) = attributes
            .iter()
            .find(|(key, _)| key == &Value::from("__qualname__"))
        {
            if !matches!(qualname, Value::Unicode(_)) {
                return Err(RuntimeError::TypeError(format!(
                    "type __qualname__ must be a str, not {}",
                    self.type_metadata(self.type_of(qualname)?)?.name
                )));
            }
            self.set_type_name(class, "__qualname__", qualname.clone())?;
        }
        self.set_metaclass(class, metaclass)?;
        if let Some(Value::Object(cell)) = classcell {
            self.cell_set(cell, Some(Value::Object(class)))?;
        }
        if !attributes
            .iter()
            .any(|(key, _)| key == &Value::from("__doc__"))
        {
            self.set_attr(class, "__doc__", Value::None)?;
        }
        for (key, value) in attributes {
            let Value::Unicode(key) = key else {
                return Err(RuntimeError::TypeError(
                    "type namespace keys must be strings".into(),
                ));
            };
            if matches!(
                key.as_ref(),
                "__classcell__" | "__classdictcell__" | "__qualname__"
            ) {
                continue;
            }
            let value = if value
                .object()
                .is_some_and(|h| self.kind(h) == Ok(ObjectKind::Function))
            {
                match key.as_ref() {
                    "__new__" => Value::Object(self.static_method(value.object().unwrap())?),
                    "__init_subclass__" | "__class_getitem__" => {
                        Value::Object(self.class_method(value.object().unwrap())?)
                    }
                    _ => value,
                }
            } else {
                value
            };
            self.set_attr(class, key.to_string(), value)?;
        }
        self.install_type_slot_descriptors(class,namespace)?;
        if let Some(Value::Object(cell)) = classdictcell {
            let dictionary = self.type_dictionary(class)?;
            self.cell_set(cell, Some(Value::Object(dictionary)))?;
        }
        for (key, descriptor) in self.dict_items(namespace)? {
            if let Some(property) = descriptor
                .object()
                .filter(|handle| self.kind(*handle) == Ok(ObjectKind::Property))
            {
                if self.native_layout_override(property,"__set_name__")?.is_none(){self.property_set_name(property,Value::Object(class),key)?;continue;}
            }
            if let Some(set_name) = self.special(&descriptor, "__set_name__")? {
                let descriptor_class = self.instance_class(descriptor.object().unwrap())?;
                let descriptor_name = self.type_metadata(descriptor_class)?.name;
                let field_name = match &key {
                    Value::Unicode(name) => name.to_string(),
                    _ => {
                        return Err(RuntimeError::TypeError(
                            "type namespace keys must be strings".into(),
                        ));
                    }
                };
                let bound = self.descriptor_get(set_name, Some(descriptor), descriptor_class)?;
                if let Err(error) = self.call(
                    bound.get()?.object().ok_or_else(|| {
                        RuntimeError::TypeError("__set_name__ must be callable".into())
                    })?,
                    args([Value::Object(class), key], &[]),
                ) {
                    if let RuntimeError::Raised(cause) = error {
                        // CPython 3.14 preserves the original exception and adds
                        // a note; older versions wrapped it in RuntimeError.
                        self.add_exception_note(cause,format!("Error calling __set_name__ on '{descriptor_name}' instance '{field_name}' in '{name}'"))?;
                        return Err(self.raise(cause)?);
                    }
                    return Err(error);
                }
            }
        }
        let parent_method = self
            .type_mro(class)?
            .into_iter()
            .skip(1)
            .find_map(|base| self.get_attr(base, "__init_subclass__").transpose())
            .transpose()?;
        if let Some(method) = parent_method {
            let method = self.descriptor_get(method, None, class)?;
            self.call(
                method.get()?.object().ok_or_else(|| {
                    RuntimeError::TypeError("__init_subclass__ must be callable".into())
                })?,
                args([], &keywords),
            )?;
        } else if !keywords.is_empty() {
            return Err(RuntimeError::TypeError(
                "unexpected class keyword arguments".into(),
            ));
        }
        Ok(created)
    }
}
