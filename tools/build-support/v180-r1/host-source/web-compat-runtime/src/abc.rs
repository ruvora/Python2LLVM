//! Native `_abc` operations over actual types and weak arena identities.
//! No Python source evaluator or alternate framework implementation is used.
use crate::heap::AbcSet;
use crate::*;

fn positional(values: impl IntoIterator<Item = Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn required_type(heap: &Heap, value: &Value, message: &str) -> RuntimeResult<ObjectHandle> {
    value
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Type))
        .ok_or_else(|| RuntimeError::TypeError(message.into()))
}
fn bound(call: &BoundCall, name: &str) -> RuntimeResult<Value> {
    call.get(name)
        .cloned()
        .ok_or_else(|| RuntimeError::TypeError(format!("missing {name}")))
}
impl Heap {
    pub fn abc_data_type(&self) -> RuntimeResult<ObjectHandle> {
        if let Some(class) = self.cached_native_class("_abc._abc_data")? {
            return Ok(class);
        }
        let class = self.type_object(TypeMetadata {
            name: "_abc_data".into(),
            module: "_abc".into(),
            bases: vec![self.builtin_type(BuiltinType::Object)?],
        })?;
        let _root = self.root(Value::Object(class))?;
        self.set_metaclass(class, Some(self.builtin_type(BuiltinType::Type)?))?;
        // CPython 3.14.8 Modules/_abc.c native helper-class documentation.
        self.set_attr(class, "__doc__", Value::from("Internal state held by ABC machinery."))?;
        let new = self.builtin_function(NativeFunction {
            code: data_new,
            environment: None,
            metadata: FunctionMetadata {
                name: "__new__".into(),
                qualname: "_abc_data.__new__".into(),
                module: "_abc".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.set_attr(class, "__new__", Value::Object(new))?;
        self.cache_native_class("_abc._abc_data", class)?;
        Ok(class)
    }
    fn abc_implementation(&mut self, class: ObjectHandle) -> RuntimeResult<RootGuard> {
        let data = self.get_attribute(Value::Object(class), "_abc_impl")?;
        if data
            .get()?
            .object()
            .is_some_and(|h| self.kind(h) == Ok(ObjectKind::AbcData))
        {
            Ok(data)
        } else {
            Err(RuntimeError::TypeError(
                "_abc_impl is set to a wrong type".into(),
            ))
        }
    }
    pub fn value_is_abstract(&self, value: Value) -> RuntimeResult<bool> {
        if value.object().is_none() {
            let class = self.type_of(&value)?;
            return match self.lookup_type_attr(class, "__isabstractmethod__")? {
                Some(descriptor) => {
                    let flag = self
                        .clone()
                        .descriptor_get(descriptor, Some(value), class)?;
                    truthy(self, &flag.get()?)
                }
                None => Ok(false),
            };
        }
        self.optional_type_attribute(value, "__isabstractmethod__")?
            .map(|v| truthy(self, &v))
            .transpose()
            .map(|v| v.unwrap_or(false))
    }
    pub(crate) fn type_abstractmethods(&self, class: ObjectHandle) -> RuntimeResult<RootGuard> {
        self.get_attr(class, "__abstractmethods__")?
            .map(|value| self.root(value))
            .unwrap_or_else(|| {
                Err(RuntimeError::AttributeMissing {
                    object: class,
                    name: "__abstractmethods__".into(),
                })
            })
    }
    pub(crate) fn set_type_abstractmethods(
        &self,
        class: ObjectHandle,
        value: Value,
    ) -> RuntimeResult<()> {
        let abstract_flag = truthy(self, &value)?;
        self.set_attr(class, "__abstractmethods__", value)?;
        self.set_type_abstract_flag(class, abstract_flag)
    }
    pub(crate) fn delete_type_abstractmethods(&self, class: ObjectHandle) -> RuntimeResult<()> {
        if self.remove_attr(class, "__abstractmethods__")?.is_none() {
            return Err(RuntimeError::AttributeMissing {
                object: class,
                name: "__abstractmethods__".into(),
            });
        }
        self.set_type_abstract_flag(class, false)
    }
    /// Called by the actual ordinary-object allocator, never before custom
    /// __new__ dispatch. A custom allocator may legally return another type.
    pub fn ensure_concrete_class(&self, class: ObjectHandle) -> RuntimeResult<()> {
        if !self.type_abstract_flag(class)? {
            return Ok(());
        }
        let names = self
            .get_attr(class, "__abstractmethods__")?
            .ok_or_else(|| RuntimeError::AttributeMissing {
                object: class,
                name: "__abstractmethods__".into(),
            })?;
        let iterator = get_iterator(self, names)?;
        let mut names = Vec::new();
        while let Some(name) = iterator_next(self, &iterator.get()?)? {
            match name.get()? {
                Value::Unicode(name) => names.push(name.to_string()),
                _ => {
                    return Err(RuntimeError::TypeError(
                        "abstract method names must be strings".into(),
                    ));
                }
            }
        }
        names.sort();
        let number = names.len();
        let joined = names
            .iter()
            .map(|name| format!("'{name}'"))
            .collect::<Vec<_>>()
            .join(", ");
        Err(RuntimeError::TypeError(format!(
            "Can't instantiate abstract class {} without an implementation for abstract method{} {}",
            self.type_metadata(class)?.name,
            if number == 1 { "" } else { "s" },
            joined
        )))
    }
    pub fn abc_initialize(&mut self, class: ObjectHandle) -> RuntimeResult<()> {
        let _class = self.root(Value::Object(class))?;
        if self.kind(class)? != ObjectKind::Type {
            return Err(RuntimeError::Unsupported(
                "_abc_init currently requires an actual native type",
            ));
        }
        let namespace = self.get_attribute(Value::Object(class), "__dict__")?;
        let namespace_value = namespace.get()?;
        let direct = match namespace_value.object() {
            Some(h) if self.kind(h)? == ObjectKind::MappingProxy => {
                Some(self.mapping_proxy_dictionary(h)?)
            }
            Some(h)
                if self.kind(h)? == ObjectKind::Dict
                    && self.dictionary_native_class(h)?.is_none() =>
            {
                Some(h)
            }
            _ => None,
        };
        let mut entries = Vec::new();
        if let Some(dictionary) = direct {
            // PyMapping_Items produces a snapshot, not a live view. The exact
            // native dict/mappingproxy path can snapshot its real storage.
            for (key, value) in self.dict_items(dictionary)? {
                entries.push((self.root(key)?, self.root(value)?));
            }
        } else {
            let items = self.get_attribute(namespace_value, "items")?;
            let items = self.call(
                items
                    .get()?
                    .object()
                    .ok_or_else(|| RuntimeError::TypeError("items must be callable".into()))?,
                CallArgs::default(),
            )?;
            let iterator = get_iterator(self, items.get()?)?;
            while let Some(pair) = iterator_next(self, &iterator.get()?)? {
                let pair = get_iterator(self, pair.get()?)?;
                let mut values = Vec::new();
                for _ in 0..3 {
                    match iterator_next(self, &pair.get()?)? {
                        Some(value) => values.push(value),
                        None => break,
                    }
                }
                if values.len() != 2 {
                    return Err(RuntimeError::TypeError(
                        "items() returned item which size is not 2".into(),
                    ));
                }
                entries.push((values.remove(0), values.remove(0)));
            }
        }
        let mut abstracts = Vec::new();
        for (name, value) in entries {
            if self.value_is_abstract(value.get()?)? {
                abstracts.push(name.get()?);
            }
        }
        let bases = self.get_attribute(Value::Object(class), "__bases__")?;
        let bases = bases
            .get()?
            .object()
            .filter(|h| self.kind(*h) == Ok(ObjectKind::Tuple))
            .ok_or_else(|| RuntimeError::TypeError("__bases__ is not tuple".into()))?;
        for base in self.tuple_items(bases)? {
            let Some(names) = self.optional_type_attribute(base, "__abstractmethods__")? else {
                continue;
            };
            let iterator = get_iterator(self, names)?;
            while let Some(name) = iterator_next(self, &iterator.get()?)? {
                let name = name.get()?;
                let Value::Unicode(text) = &name else {
                    return Err(RuntimeError::TypeError(
                        "attribute name must be string".into(),
                    ));
                };
                if let Some(value) = self.optional_type_attribute(Value::Object(class), text)? {
                    if self.value_is_abstract(value)? && !abstracts.contains(&name) {
                        abstracts.push(name);
                    }
                }
            }
        }
        let methods = self.frozenset_from_values(abstracts)?;
        self.set_attribute(
            Value::Object(class),
            "__abstractmethods__",
            Value::Object(methods),
        )?;
        let data = self.allocate_abc_data()?;
        let _data = self.root(Value::Object(data))?;
        self.set_attribute(Value::Object(class), "_abc_impl", Value::Object(data))?;
        self.initialize_abc_pattern_flags(class)?;
        Ok(())
    }
    fn abc_cache_contains(&self, values: ObjectHandle, class: ObjectHandle) -> RuntimeResult<bool> {
        if self.set_len(values)? == 0 {
            return Ok(false);
        }
        self.native_host_scope(|heap| {
            let reference = heap.weak_reference(class)?;
            heap.set_contains(values, &reference.get()?)
        })
    }
    fn abc_cache_add(
        &self,
        data: ObjectHandle,
        which: AbcSet,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        self.native_host_scope(|heap| {
            let info = heap.abc_snapshot(data)?;
            let set = match which {
                AbcSet::Registry => info.registry,
                AbcSet::Positive => info.positive,
                AbcSet::Negative => info.negative,
            };
            let set_reference = heap.weak_reference(set)?;
            let weak_set = set_reference.get()?.object().unwrap();
            let callback = heap.builtin_function(NativeFunction {
                code: destroy,
                environment: Some(weak_set),
                metadata: FunctionMetadata {
                    name: "_destroy".into(),
                    qualname: "ReferenceType._destroy".into(),
                    module: "_abc".into(),
                    signature: Signature {
                        parameters: vec![Parameter::required(
                            "reference",
                            ParameterKind::PositionalOnly,
                        )],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })?;
            heap.bind_builtin_receiver(callback, Value::Object(weak_set))?;
            heap.set_function_attribute(callback, "__module__", Value::None)?;
            let reference = heap.weak_reference_native_callback(class, callback)?;
            heap.set_add(set, reference.get()?)
        })
    }
    fn abc_dispatch_subclass(&mut self, subject: Value, target: Value) -> RuntimeResult<bool> {
        let result = crate::subclass_checks::builtin_issubclass(
            self,
            None,
            BoundCall {
                varargs: vec![subject, target],
                ..Default::default()
            },
        )?;
        truthy(self, &result)
    }
    fn abc_call_subclass_method(
        &mut self,
        class: ObjectHandle,
        subject: Value,
    ) -> RuntimeResult<RootGuard> {
        let method = self.get_attribute(Value::Object(class), "__subclasscheck__")?;
        self.call(
            method.get()?.object().ok_or_else(|| {
                RuntimeError::TypeError("__subclasscheck__ must be callable".into())
            })?,
            positional([subject]),
        )
    }
    pub fn abc_subclasscheck(
        &mut self,
        class: ObjectHandle,
        subject: Value,
    ) -> RuntimeResult<bool> {
        let subject = required_type(self, &subject, "issubclass() arg 1 must be a class")?;
        let _roots = [
            self.root(Value::Object(class))?,
            self.root(Value::Object(subject))?,
        ];
        let _depth = self.abc_begin_check()?;
        let implementation = self.abc_implementation(class)?;
        let data = implementation.get()?.object().unwrap();
        let snapshot = self.abc_snapshot(data)?;
        if self.abc_cache_contains(snapshot.positive, subject)? {
            return Ok(true);
        }
        let token = self.abc_cache_token()?;
        if snapshot.version < token {
            self.abc_clear_set(data, AbcSet::Negative, Some(token))?;
        } else if self.abc_cache_contains(snapshot.negative, subject)? {
            return Ok(false);
        }
        let hook = self.get_attribute(Value::Object(class), "__subclasshook__")?;
        let result = self.call(
            hook.get()?.object().ok_or_else(|| {
                RuntimeError::TypeError("__subclasshook__ must be callable".into())
            })?,
            positional([Value::Object(subject)]),
        )?;
        let result = result.get()?;
        if let Value::Bool(value) = result {
            self.abc_cache_add(
                data,
                if value {
                    AbcSet::Positive
                } else {
                    AbcSet::Negative
                },
                subject,
            )?;
            return Ok(value);
        }
        if result != Value::NotImplemented {
            let error = self.builtin_exception(
                BuiltinType::AssertionError,
                vec![Value::from(
                    "__subclasshook__ must return either False, True, or NotImplemented",
                )],
                None,
            )?;
            return Err(self.raise(error)?);
        }
        if self.is_subclass(subject, class)? {
            self.abc_cache_add(data, AbcSet::Positive, subject)?;
            return Ok(true);
        }
        let registry = self.abc_snapshot(data)?.registry;
        // Direct registry hits are not copied into the positive cache. A
        // registered class therefore stops matching after registry reset,
        // while a previously cached descendant still matches until cache reset.
        if self.abc_cache_contains(registry, subject)? {
            return Ok(true);
        }
        let registry = self
            .set_items(registry)?
            .into_iter()
            .map(|reference| self.root(reference))
            .collect::<RuntimeResult<Vec<_>>>()?;
        for registered in registry {
            let reference = self
                .native_host_scope(|_| registered.get())?
                .object()
                .ok_or(RuntimeError::Unsupported(
                    "ABC registry contains a non-reference value",
                ))?;
            let matched = self.native_host_scope(|heap| {
                let target = heap.weak_reference_target(reference)?;
                match target.get()? {
                    Value::None => Ok(false),
                    target => heap.abc_dispatch_subclass(Value::Object(subject), target),
                }
            })?;
            if matched {
                self.abc_cache_add(data, AbcSet::Positive, subject)?;
                return Ok(true);
            }
        }
        let children = self.get_attribute(Value::Object(class), "__subclasses__")?;
        let children = self.call(
            children
                .get()?
                .object()
                .ok_or_else(|| RuntimeError::TypeError("__subclasses__ must be callable".into()))?,
            CallArgs::default(),
        )?;
        let children = children
            .get()?
            .object()
            .filter(|h| self.kind(*h) == Ok(ObjectKind::List))
            .ok_or_else(|| RuntimeError::TypeError("__subclasses__() must return a list".into()))?;
        let children = self
            .list_items(children)?
            .into_iter()
            .map(|value| self.root(value))
            .collect::<RuntimeResult<Vec<_>>>()?;
        for child in children {
            if self.abc_dispatch_subclass(Value::Object(subject), child.get()?)? {
                self.abc_cache_add(data, AbcSet::Positive, subject)?;
                return Ok(true);
            }
        }
        self.abc_cache_add(data, AbcSet::Negative, subject)?;
        Ok(false)
    }
    pub fn abc_register(&mut self, class: ObjectHandle, subject: Value) -> RuntimeResult<Value> {
        let registered = required_type(self, &subject, "Can only register classes")?;
        let _roots = [
            self.root(Value::Object(class))?,
            self.root(subject.clone())?,
        ];
        if self.abc_dispatch_subclass(subject.clone(), Value::Object(class))? {
            return Ok(subject);
        }
        if self.abc_dispatch_subclass(Value::Object(class), subject.clone())? {
            return Err(RuntimeError::RuntimeError(
                "Refusing to create an inheritance cycle".into(),
            ));
        }
        let data = self.abc_implementation(class)?;
        let data = data.get()?.object().unwrap();
        self.abc_cache_add(data, AbcSet::Registry, registered)?;
        self.abc_increment_token()?;
        self.propagate_abc_pattern_flags(class, registered)?;
        Ok(subject)
    }
    pub fn abc_instancecheck(
        &mut self,
        class: ObjectHandle,
        instance: Value,
    ) -> RuntimeResult<Value> {
        let _roots = [
            self.root(Value::Object(class))?,
            self.root(instance.clone())?,
        ];
        let implementation = self.abc_implementation(class)?;
        let data = implementation.get()?.object().unwrap();
        let apparent = if instance.object().is_some() {
            self.optional_type_attribute(instance.clone(), "__class__")?
        } else {
            None
        };
        let actual = self.type_of(&instance)?;
        let _actual = self.root(Value::Object(actual))?;
        let apparent = apparent.unwrap_or(Value::Object(actual));
        let _apparent = self.root(apparent.clone())?;
        let snapshot = self.abc_snapshot(data)?;
        if let Some(apparent_class) = apparent
            .object()
            .filter(|h| self.kind(*h) == Ok(ObjectKind::Type))
        {
            if self.abc_cache_contains(snapshot.positive, apparent_class)? {
                return Ok(Value::Bool(true));
            }
            if apparent_class == actual {
                if snapshot.version == self.abc_cache_token()?
                    && self.abc_cache_contains(snapshot.negative, actual)?
                {
                    return Ok(Value::Bool(false));
                }
                return self.abc_call_subclass_method(class, apparent)?.get();
            }
        }
        let first = self.abc_call_subclass_method(class, apparent)?;
        if truthy(self, &first.get()?)? {
            return first.get();
        }
        self.abc_call_subclass_method(class, Value::Object(actual))?
            .get()
    }
    pub fn abc_reset_registry(&mut self, class: ObjectHandle) -> RuntimeResult<()> {
        let data = self.abc_implementation(class)?;
        self.abc_clear_set(data.get()?.object().unwrap(), AbcSet::Registry, None)
    }
    pub fn abc_reset_caches(&mut self, class: ObjectHandle) -> RuntimeResult<()> {
        let data = self.abc_implementation(class)?;
        let data = data.get()?.object().unwrap();
        self.abc_clear_set(data, AbcSet::Positive, None)?;
        self.abc_clear_set(data, AbcSet::Negative, None)
    }
    pub(crate) fn install_abc_type_slots(
        &self,
        object: ObjectHandle,
        typ: ObjectHandle,
    ) -> RuntimeResult<()> {
        let hook = self.class_method_descriptor(object, "__subclasshook__", None, subclass_hook)?;
        self.set_attr(object, "__subclasshook__", Value::Object(hook))?;
        let subclasses = self.method_descriptor(typ, "__subclasses__", None, subclasses)?;
        self.set_attr(typ, "__subclasses__", Value::Object(subclasses))
    }
}
fn data_new(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.allocate_abc_data()?))
}
fn destroy(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let owner = heap.weak_reference_target(
        environment
            .ok_or_else(|| RuntimeError::TypeError("ABC callback has no weak set".into()))?,
    )?;
    let owner = owner.get()?;
    if let Some(set) = owner.object() {
        heap.set_discard(set, &bound(&call, "reference")?)?;
    }
    Ok(Value::None)
}
fn subclass_hook(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::NotImplemented)
}
fn subclasses(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varargs.is_empty() || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "type.__subclasses__() takes no arguments".into(),
        ));
    }
    let receiver = heap.native_method_receiver(env)?;
    let class = required_type(heap, &receiver, "expected type")?;
    let values = heap
        .type_direct_subclasses(class)?
        .into_iter()
        .map(Value::Object)
        .collect();
    Ok(Value::Object(heap.list(values)?))
}

pub fn initialize_abc(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment
        .ok_or_else(|| RuntimeError::TypeError("_abc initializer has no module".into()))?;
    for (name, code, names) in [
        ("get_cache_token", token as NativeCode, vec![]),
        ("_abc_init", init as NativeCode, vec!["self"]),
        (
            "_abc_register",
            register as NativeCode,
            vec!["self", "subclass"],
        ),
        (
            "_abc_subclasscheck",
            subclass_check as NativeCode,
            vec!["self", "subclass"],
        ),
        (
            "_abc_instancecheck",
            instance_check as NativeCode,
            vec!["self", "instance"],
        ),
        (
            "_reset_registry",
            reset_registry as NativeCode,
            vec!["self"],
        ),
        ("_reset_caches", reset_caches as NativeCode, vec!["self"]),
        ("_get_dump", dump as NativeCode, vec!["self"]),
    ] {
        let function = heap.builtin_function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: name.into(),
                module: "_abc".into(),
                signature: Signature {
                    parameters: names
                        .into_iter()
                        .map(|name| Parameter::required(name, ParameterKind::PositionalOnly))
                        .collect(),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    Ok(Value::None)
}
fn token(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Int(heap.abc_cache_token()?.into()))
}
fn owner(call: &BoundCall) -> RuntimeResult<ObjectHandle> {
    bound(call, "self")?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected class".into()))
}
fn init(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    heap.abc_initialize(owner(&call)?)?;
    Ok(Value::None)
}
fn register(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    heap.abc_register(owner(&call)?, bound(&call, "subclass")?)
}
fn subclass_check(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::Bool(heap.abc_subclasscheck(
        owner(&call)?,
        bound(&call, "subclass")?,
    )?))
}
fn instance_check(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    heap.abc_instancecheck(owner(&call)?, bound(&call, "instance")?)
}
fn reset_registry(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    heap.abc_reset_registry(owner(&call)?)?;
    Ok(Value::None)
}
fn reset_caches(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    heap.abc_reset_caches(owner(&call)?)?;
    Ok(Value::None)
}
fn dump(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    heap.abc_dump_snapshot(owner(&call)?)?.get()
}
impl Heap {
    /// Shallow copies of the three real weaksets and the negative cache version.
    pub fn abc_dump_snapshot(&mut self, class: ObjectHandle) -> RuntimeResult<RootGuard> {
        let heap = self;
        let data = heap.abc_implementation(class)?;
        let info = heap.abc_snapshot(data.get()?.object().unwrap())?;
        let mut sets = Vec::new();
        let mut roots = Vec::new();
        for values in [info.registry, info.positive, info.negative] {
            let references = heap.set_items(values)?;
            for reference in &references {
                roots.push(heap.root(reference.clone())?);
            }
            let set = heap.set_from_values(references)?;
            roots.push(heap.root(Value::Object(set))?);
            sets.push(Value::Object(set));
        }
        sets.push(Value::Int(info.version.into()));
        let tuple = heap.tuple(sets)?;
        heap.root(Value::Object(tuple))
    }
}
pub(crate) fn abc_definition() -> crate::modules::RegisteredModule {
    crate::modules::RegisteredModule::Native {
        spec: ModuleSpec {
            name: "_abc".into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize_abc,
        provenance: ModuleProvenance::default(),
    }
}
