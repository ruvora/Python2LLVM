//! Rooted Python call argument expansion. Values remain native runtime objects;
//! no Python frame, source evaluator or bytecode is used to assemble a call.
use crate::{
    Argument, BuiltinType, CallArgs, Heap, ObjectHandle, ObjectKind, RootGuard, RuntimeError,
    RuntimeResult, Value, get_item, get_iterator, iterable_length_hint, iterator_next,
};

pub struct ExpandedCall {
    heap: Heap,
    callable: Value,
    arguments: CallArgs,
    keywords: ObjectHandle,
    roots: Vec<RootGuard>,
}

/// The exact-list fast path is live. Other arbitrary iterables are fully
/// consumed before mapping item access, with rooted elements throughout.
struct MappingKeys {
    _source: RootGuard,
    storage: MappingKeyStorage,
}
enum MappingKeyStorage {
    List(ObjectHandle, usize),
    Tuple(ObjectHandle, usize),
    Collected(Vec<RootGuard>, usize),
}
impl MappingKeys {
    fn next(&mut self, heap: &Heap) -> RuntimeResult<Option<RootGuard>> {
        let (value, index) = match &mut self.storage {
            MappingKeyStorage::List(handle, index) => {
                (heap.list_item_at(*handle, *index)?, index)
            }
            MappingKeyStorage::Tuple(handle, index) => {
                (heap.tuple_item_at(*handle, *index)?, index)
            }
            MappingKeyStorage::Collected(values, index) => {
                (values.get(*index).map(RootGuard::get).transpose()?, index)
            }
        };
        *index += 1;
        value.map(|value| heap.root(value)).transpose()
    }
}
fn runtime_type_name(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    Ok(heap.type_metadata(heap.type_of(value)?)?.name)
}
fn mapping_keys(heap: &mut Heap, mapping: Value) -> RuntimeResult<MappingKeys> {
    let keys_method = heap.get_attribute(mapping.clone(), "keys")?;
    mapping_keys_from_method(heap, mapping, keys_method)
}
fn mapping_keys_from_method(
    heap: &mut Heap,
    mapping: Value,
    keys_method: RootGuard,
) -> RuntimeResult<MappingKeys> {
    let keys_value = keys_method.get()?;
    let callable = match keys_value.object() {
        Some(handle) => match heap.kind(handle)? {
            ObjectKind::Function
            | ObjectKind::ConstEvaluator
            | ObjectKind::WeakReference
            | ObjectKind::GenericAlias
            | ObjectKind::BoundMethod
            | ObjectKind::StaticMethod
            | ObjectKind::MethodDescriptor
            | ObjectKind::ClassMethodDescriptor
            | ObjectKind::WrapperDescriptor
            | ObjectKind::MethodWrapper
            | ObjectKind::Type => true,
            ObjectKind::WeakProxy => heap.weak_proxy_info(handle)?.callable,
            ObjectKind::Instance | ObjectKind::Exception => heap
                .lookup_type_attr(heap.instance_class(handle)?, "__call__")?
                .is_some(),
            _ => false,
        },
        _ => false,
    };
    if !callable {
        return Err(RuntimeError::TypeError(format!(
            "'{}' object is not callable",
            runtime_type_name(heap, &keys_value)?
        )));
    }
    let keys = heap.call(keys_value.object().unwrap(), CallArgs::default())?;
    let source = keys.get()?;
    if let Some(handle) = source.object() {
        let storage = match heap.kind(handle)? {
            ObjectKind::List => Some(MappingKeyStorage::List(handle, 0)),
            ObjectKind::Tuple => Some(MappingKeyStorage::Tuple(handle, 0)),
            _ => None,
        };
        if let Some(storage) = storage {
            return Ok(MappingKeys {
                _source: keys,
                storage,
            });
        }
    }
    let initial = match get_iterator(heap, source.clone()) {
        Err(error) if heap.error_matches(&error, BuiltinType::TypeError)? => {
            if let RuntimeError::Raised(exception) = error {
                heap.clear_exception(exception)?;
            }
            return Err(RuntimeError::TypeError(format!(
                "{}.keys() returned a non-iterable (type {})",
                runtime_type_name(heap, &mapping)?,
                runtime_type_name(heap, &source)?
            )));
        }
        result => result?,
    };
    let iterator = get_iterator(heap, initial.get()?)?;
    iterable_length_hint(heap, &initial.get()?)?;
    let mut values = Vec::new();
    while let Some(value) = iterator_next(heap, &iterator.get()?)? {
        values.push(value);
    }
    Ok(MappingKeys {
        _source: keys,
        storage: MappingKeyStorage::Collected(values, 0),
    })
}

impl Heap {
    /// dict.update's mapping-or-pairs protocol differs from display unpacking:
    /// a missing keys attribute selects pairs and method-body errors propagate.
    pub fn dictionary_update_into(
        &self,
        destination: ObjectHandle,
        source: Value,
    ) -> RuntimeResult<()> {
        if self.kind(destination)? != ObjectKind::Dict {
            return Err(RuntimeError::TypeError(
                "dictionary update destination must be dict".into(),
            ));
        }
        let _roots = [
            self.root(Value::Object(destination))?,
            self.root(source.clone())?,
        ];
        if let Some(handle) = source.object() {
            let direct_dict = if self.kind(handle)? == ObjectKind::Dict {
                match self.dictionary_native_class(handle)? {
                    None => true,
                    Some(class) => {
                        let canonical = self.builtin_type(BuiltinType::Dict)?;
                        self.lookup_type_attr(class, "__iter__")?
                            == self.lookup_type_attr(canonical, "__iter__")?
                    }
                }
            } else {
                false
            };
            // CPython bypasses dict-subclass keys/getitem only while tp_iter
            // remains the canonical dictionary iterator. An overridden iter
            // selects the real mapping protocol even though iter is not called.
            if direct_dict || self.kind(handle)? == ObjectKind::MappingProxy {
                return self.dictionary_merge_into(destination, source);
            }
        }
        let mut facade = self.clone();
        let keys_method = if source.object().is_some() {
            match facade.get_attribute(source.clone(), "keys") {
                Ok(value) => Some(value),
                Err(error) if self.error_matches(&error, BuiltinType::AttributeError)? => {
                    if let RuntimeError::Raised(exception) = error {
                        self.clear_exception(exception)?;
                    }
                    None
                }
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        if let Some(keys_method) = keys_method {
            let mut keys = mapping_keys_from_method(&mut facade, source.clone(), keys_method)?;
            while let Some(key) = keys.next(self)? {
                let key = key.get()?;
                let value = get_item(self, source.clone(), key.clone())?;
                self.dict_set(destination, key, value)?;
            }
            return Ok(());
        }
        let iterator = get_iterator(self, source)?;
        let mut index = 0usize;
        while let Some(pair) = iterator_next(self, &iterator.get()?)? {
            let value = pair.get()?;
            let native = match value.object() {
                Some(handle) => match self.kind(handle)? {
                    ObjectKind::List => Some(self.list_items(handle)?),
                    ObjectKind::Tuple => Some(self.tuple_items(handle)?),
                    _ => None,
                },
                _ => None,
            };
            let values = if let Some(values) = native {
                values
                    .into_iter()
                    .map(|value| self.root(value))
                    .collect::<RuntimeResult<Vec<_>>>()?
            } else {
                let initial = match get_iterator(self, value) {
                    Err(error) if self.error_matches(&error, BuiltinType::TypeError)? => {
                        if let RuntimeError::Raised(exception) = error {
                            self.clear_exception(exception)?;
                        }
                        return Err(RuntimeError::TypeError("object is not iterable".into()));
                    }
                    result => result?,
                };
                let iterator = get_iterator(self, initial.get()?)?;
                iterable_length_hint(self, &initial.get()?)?;
                let mut values = Vec::new();
                while let Some(value) = iterator_next(self, &iterator.get()?)? {
                    values.push(value);
                }
                values
            };
            if values.len() != 2 {
                return Err(RuntimeError::ValueError(format!(
                    "dictionary update sequence element #{index} has length {}; 2 is required",
                    values.len()
                )));
            }
            self.dict_set(destination, values[0].get()?, values[1].get()?)?;
            index += 1;
        }
        Ok(())
    }
    /// Dictionary-display ** unpacking: overwrite duplicate keys, retain
    /// arbitrary supported key types and keep partial insertion on errors.
    /// This is distinct from call-keyword expansion and its error wrapping.
    pub fn dictionary_merge_into(
        &self,
        destination: ObjectHandle,
        mapping: Value,
    ) -> RuntimeResult<()> {
        if self.kind(destination)? != ObjectKind::Dict {
            return Err(RuntimeError::TypeError(
                "dictionary merge destination must be dict".into(),
            ));
        }
        let _roots = [
            self.root(Value::Object(destination))?,
            self.root(mapping.clone())?,
        ];
        let missing = |heap: &Heap| -> RuntimeResult<RuntimeError> {
            Ok(RuntimeError::TypeError(format!(
                "'{}' object is not a mapping",
                runtime_type_name(heap, &mapping)?
            )))
        };
        if mapping.object().is_none() {
            return Err(missing(self)?);
        }
        let result = (|| {
            if let Some(handle) = mapping.object() {
                let dictionary = match self.kind(handle)? {
                    ObjectKind::Dict => Some(handle),
                    ObjectKind::MappingProxy => Some(self.mapping_proxy_dictionary(handle)?),
                    _ => None,
                };
                if let Some(dictionary) = dictionary {
                    for (key, value) in self.dict_items(dictionary)? {
                        self.dict_set(destination, key, value)?;
                    }
                    return Ok(());
                }
            }
            let mut facade = self.clone();
            let mut keys = mapping_keys(&mut facade, mapping.clone())?;
            while let Some(key) = keys.next(self)? {
                let key = key.get()?;
                let value = get_item(self, mapping.clone(), key.clone())?;
                self.dict_set(destination, key, value)?;
            }
            Ok(())
        })();
        match result {
            Err(error) if self.error_matches(&error, BuiltinType::AttributeError)? => {
                if let RuntimeError::Raised(exception) = error {
                    self.clear_exception(exception)?;
                }
                Err(missing(self)?)
            }
            result => result,
        }
    }
}
impl ExpandedCall {
    pub fn new(heap: &Heap, callable: Value) -> RuntimeResult<Self> {
        let callable_root = heap.root(callable.clone())?;
        let keywords = heap.dict()?;
        let keyword_root = heap.root(Value::Object(keywords))?;
        Ok(Self {
            heap: heap.clone(),
            callable,
            arguments: CallArgs::default(),
            keywords,
            roots: vec![callable_root, keyword_root],
        })
    }
    pub fn positional(&mut self, value: Value) -> RuntimeResult<()> {
        self.roots.push(self.heap.root(value.clone())?);
        self.arguments.positional(value);
        Ok(())
    }
    fn type_name(&self, value: &Value) -> RuntimeResult<String> {
        Ok(self.heap.type_metadata(self.heap.type_of(value)?)?.name)
    }
    fn callable_name(&self) -> RuntimeResult<String> {
        if let Some(mut handle) = self.callable.object() {
            if self.heap.kind(handle)? == ObjectKind::GenericAlias {
                let origin = self.heap.generic_alias_info(handle)?.origin;
                if origin.object().is_some_and(|h| {
                    matches!(
                        self.heap.kind(h),
                        Ok(ObjectKind::Type | ObjectKind::Function | ObjectKind::BoundMethod)
                    )
                }) {
                    return ExpandedCall::new(&self.heap, origin)?.callable_name();
                }
            }
            if matches!(
                self.heap.kind(handle)?,
                ObjectKind::MethodDescriptor
                    | ObjectKind::WrapperDescriptor
                    | ObjectKind::ClassMethodDescriptor
            ) {
                return Ok(format!(
                    "{}()",
                    self.heap.method_descriptor_info(handle)?.qualname
                ));
            }
            if self.heap.kind(handle)? == ObjectKind::MethodWrapper {
                let wrapper = self.heap.method_wrapper_info(handle)?;
                return Ok(format!(
                    "{}()",
                    self.heap
                        .method_descriptor_info(wrapper.descriptor)?
                        .qualname
                ));
            }
            if self.heap.kind(handle)? == ObjectKind::BoundMethod {
                handle = self.heap.bound_parts(handle)?.0;
            }
            if self.heap.kind(handle)? == ObjectKind::Function {
                let metadata = self.heap.function_metadata(handle)?;
                let name = if metadata.qualname.is_empty() {
                    metadata.name
                } else {
                    metadata.qualname
                };
                let module = self.heap.function_attribute(handle, "__module__")?;
                return Ok(if !self.heap.function_is_builtin(handle)? {
                    match module {
                        Some(module)
                            if !matches!(module, Value::None)
                                && !matches!(&module,Value::Unicode(module) if module.as_ref()=="builtins") =>
                        {
                            let _module = self.heap.root(module.clone())?;
                            format!("{}.{name}()", crate::ops::printable(&self.heap, &module)?)
                        }
                        _ => format!("{name}()"),
                    }
                } else {
                    format!("{name}()")
                });
            }
            if self.heap.kind(handle)? == ObjectKind::Type {
                let metadata = self.heap.type_metadata(handle)?;
                let name = self.heap.type_qualname(handle)?;
                let module = self
                    .heap
                    .get_attr(handle, "__module__")?
                    .unwrap_or(Value::from(metadata.module));
                return Ok(
                    if matches!(&module, Value::None)
                        || matches!(&module,Value::Unicode(module) if module.as_ref()=="builtins")
                    {
                        format!("{name}()")
                    } else {
                        let _module = self.heap.root(module.clone())?;
                        format!("{}.{name}()", crate::ops::printable(&self.heap, &module)?)
                    },
                );
            }
        }
        crate::ops::printable(&self.heap, &self.callable)
    }
    fn duplicate(&self, key: &Value) -> RuntimeResult<RuntimeError> {
        let _key = self.heap.root(key.clone())?;
        Ok(RuntimeError::TypeError(format!(
            "{} got multiple values for keyword argument '{}'",
            self.callable_name()?,
            crate::ops::printable(&self.heap, key)?
        )))
    }
    pub fn keyword(&mut self, name: &str, value: Value) -> RuntimeResult<()> {
        let key = Value::from(name);
        if self.heap.dict_get(self.keywords, &key)?.is_some() {
            return Err(self.duplicate(&key)?);
        }
        self.heap.dict_set(self.keywords, key, value)
    }
    pub fn star(&mut self, value: Value, single: bool) -> RuntimeResult<()> {
        let _source = self.heap.root(value.clone())?;
        if let Some(class) = self.heap.special_class(&value)? {
            if self.heap.lookup_type_attr(class, "__iter__")? == Some(Value::None) {
                return Err(RuntimeError::TypeError(format!(
                    "'{}' object is not iterable",
                    self.type_name(&value)?
                )));
            }
        }
        if let Some(handle) = value.object() {
            let values = match self.heap.kind(handle)? {
                ObjectKind::List => Some(self.heap.list_items(handle)?),
                ObjectKind::Tuple => Some(self.heap.tuple_items(handle)?),
                _ => None,
            };
            if let Some(values) = values {
                for value in values {
                    self.positional(value)?;
                }
                return Ok(());
            }
        }
        let has_protocol = match &value {
            Value::Unicode(_) | Value::Bytes(_) => true,
            Value::Object(handle)
                if matches!(
                    self.heap.kind(*handle)?,
                    ObjectKind::Dict
                        | ObjectKind::MappingProxy
                        | ObjectKind::FrameLocalsProxy
                        | ObjectKind::Iterator
                        | ObjectKind::Generator
                        | ObjectKind::CoroutineWrapper
                        | ObjectKind::AsyncGeneratorASend
                        | ObjectKind::AsyncGeneratorAThrow
                        | ObjectKind::AnextAwaitable
                        | ObjectKind::Template
                        | ObjectKind::Set
                        | ObjectKind::FrozenSet
                ) =>
            {
                true
            }
            _ => match self.heap.special_class(&value)? {
                Some(class) => match self.heap.lookup_type_attr(class, "__iter__")? {
                    Some(Value::None) => false,
                    Some(_) => true,
                    None => self.heap.lookup_type_attr(class, "__getitem__")?.is_some(),
                },
                None => false,
            },
        };
        let iterator = match get_iterator(&self.heap, value.clone()) {
            Err(error)
                if !has_protocol && self.heap.error_matches(&error, BuiltinType::TypeError)? =>
            {
                if let RuntimeError::Raised(exception) = error {
                    self.heap.clear_exception(exception)?;
                }
                return Err(RuntimeError::TypeError(if single {
                    format!(
                        "{} argument after * must be an iterable, not {}",
                        self.callable_name()?,
                        self.type_name(&value)?
                    )
                } else {
                    format!(
                        "Value after * must be an iterable, not {}",
                        self.type_name(&value)?
                    )
                }));
            }
            result => result?,
        };
        // CPython 3.14's sole-star tuple conversion does not consult either
        // the source or returned iterator's user-visible length-hint hooks.
        // Mixed/multiple stars use list extension and do consult the source.
        if !single {
            iterable_length_hint(&self.heap, &value)?;
        }
        while let Some(value) = iterator_next(&self.heap, &iterator.get()?)? {
            self.positional(value.get()?)?;
        }
        Ok(())
    }
    fn insert_mapping_key(&mut self, mapping: &Value, key: Value) -> RuntimeResult<()> {
        let _key = self.heap.root(key.clone())?;
        if self.heap.dict_get(self.keywords, &key)?.is_some() {
            return Err(self.duplicate(&key)?);
        }
        let value = get_item(&self.heap, mapping.clone(), key.clone())?;
        self.heap.dict_set(self.keywords, key, value)
    }
    fn merge_mapping(&mut self, mapping: &Value) -> RuntimeResult<()> {
        if let Some(handle) = mapping.object() {
            let dictionary = match self.heap.kind(handle)? {
                ObjectKind::Dict => Some(handle),
                ObjectKind::MappingProxy => Some(self.heap.mapping_proxy_dictionary(handle)?),
                _ => None,
            };
            if let Some(dictionary) = dictionary {
                // The backing dictionary stays rooted during duplicate checks.
                for (key, value) in self.heap.dict_items(dictionary)? {
                    if self.heap.dict_get(self.keywords, &key)?.is_some() {
                        return Err(self.duplicate(&key)?);
                    }
                    self.heap.dict_set(self.keywords, key, value)?;
                }
                return Ok(());
            }
        }
        let mut keys = mapping_keys(&mut self.heap, mapping.clone())?;
        while let Some(key) = keys.next(&self.heap)? {
            self.insert_mapping_key(mapping, key.get()?)?;
        }
        Ok(())
    }
    pub fn mapping(&mut self, mapping: Value) -> RuntimeResult<()> {
        let _mapping = self.heap.root(mapping.clone())?;
        if mapping.object().is_none() {
            return Err(RuntimeError::TypeError(format!(
                "{} argument after ** must be a mapping, not {}",
                self.callable_name()?,
                self.type_name(&mapping)?
            )));
        }
        match self.merge_mapping(&mapping) {
            Err(error)
                if self
                    .heap
                    .error_matches(&error, BuiltinType::AttributeError)? =>
            {
                if let RuntimeError::Raised(exception) = error {
                    self.heap.clear_exception(exception)?;
                }
                Err(RuntimeError::TypeError(format!(
                    "{} argument after ** must be a mapping, not {}",
                    self.callable_name()?,
                    self.type_name(&mapping)?
                )))
            }
            Err(RuntimeError::Raised(exception))
                if self
                    .heap
                    .error_matches(&RuntimeError::Raised(exception), BuiltinType::KeyError)? =>
            {
                let info = self.heap.exception_info(exception)?;
                if info.arguments.len() != 1 {
                    return Err(RuntimeError::Raised(exception));
                }
                let key = &info.arguments[0];
                let error = self.duplicate(key)?;
                self.heap.clear_exception(exception)?;
                Err(error)
            }
            Err(RuntimeError::KeyError(message)) => Err(self.duplicate(&Value::from(message))?),
            result => result,
        }
    }
    pub fn invoke(mut self) -> RuntimeResult<RootGuard> {
        for (key, value) in self.heap.dict_items(self.keywords)? {
            let Value::Unicode(key) = key else {
                return Err(RuntimeError::TypeError("keywords must be strings".into()));
            };
            self.arguments
                .arguments
                .push(Argument::Keyword(key.to_string(), value));
        }
        self.heap.call_value(self.callable, self.arguments)
    }
}
