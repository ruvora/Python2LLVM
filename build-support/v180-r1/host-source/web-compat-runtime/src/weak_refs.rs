//! Owner-thread weak references. Targets never become tracing edges.
use crate::*;
#[derive(Clone, Debug)]
pub struct NativeWeakReference {
    pub target: ObjectHandle,
    pub hash: Option<i64>,
    pub callback: Option<Value>,
    pub cleared: bool,
    pub(crate) order: u64,
}

impl Heap {
    pub(crate) fn construct_weak_reference(&self, call: &CallArgs) -> RuntimeResult<RootGuard> {
        let values = call
            .arguments
            .iter()
            .filter_map(|arg| {
                if let Argument::Positional(v) = arg {
                    Some(v)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        if values.is_empty() {
            return Err(RuntimeError::TypeError(
                "__new__ expected at least 1 argument, got 0".into(),
            ));
        }
        if values.len() > 2 {
            return Err(RuntimeError::TypeError(format!(
                "__new__ expected at most 2 arguments, got {}",
                values.len()
            )));
        }
        let Some(target) = values[0].object() else {
            return Err(RuntimeError::TypeError(format!(
                "cannot create weak reference to '{}' object",
                crate::async_protocol::type_name(self, values[0])?
            )));
        };
        if call
            .arguments
            .iter()
            .any(|arg| matches!(arg, Argument::Keyword(_, _)))
        {
            self.check_weak_reference_target(target)?;
            return Err(RuntimeError::TypeError(
                "ref() takes no keyword arguments".into(),
            ));
        }
        self.weak_reference_with_callback(target, values.get(1).map(|v| (*v).clone()))
    }
    /// Callback-bearing references are always distinct. CPython accepts any
    /// callback value here; callability is observed only when it is invoked.
    pub(crate) fn weak_reference_with_callback(
        &self,
        target: ObjectHandle,
        callback: Option<Value>,
    ) -> RuntimeResult<RootGuard> {
        let callback = callback.filter(|value| *value != Value::None);
        let Some(callback) = callback else {
            return self.weak_reference(target);
        };
        let _roots = [
            self.root(Value::Object(target))?,
            self.root(callback.clone())?,
        ];
        self.check_weak_reference_target(target)?;
        self.builtin_type(BuiltinType::ReferenceType)?;
        self.root(Value::Object(
            self.allocate_native_weak_reference(target, Some(callback))?,
        ))
    }
    pub(crate) fn initialize_weak_reference_type(&self, class: ObjectHandle) -> RuntimeResult<()> {
        let new = self.builtin_function(NativeFunction {
            code: reference_new,
            environment: Some(class),
            metadata: FunctionMetadata {
                name: "__new__".into(),
                qualname: "ReferenceType.__new__".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.bind_builtin_receiver(new, Value::Object(class))?;
        self.clone()
            .set_attribute(Value::Object(new), "__module__", Value::None)?;
        self.set_attr(class, "__new__", Value::Object(new))?;
        let callback =
            self.allocate_member_descriptor(crate::member_descriptors::MemberDescriptorInfo {
                owner: class,
                name: "__callback__".into(),
                name_value: Value::from("__callback__"),
                storage: crate::member_descriptors::MemberStorage::WeakReferenceCallback,
                qualname: None,
            })?;
        self.set_attr(class, "__callback__", Value::Object(callback))?;
        for (name, code) in [
            ("__init__", reference_init as NativeCode),
            ("__call__", reference_call as NativeCode),
            ("__eq__", reference_eq),
            ("__ne__", reference_ne),
            ("__hash__", reference_hash),
        ] {
            let descriptor = self.slot_wrapper_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        Ok(())
    }
    pub(crate) fn call_weak_reference(
        &self,
        reference: ObjectHandle,
        call: CallArgs,
    ) -> RuntimeResult<RootGuard> {
        let class = self.weak_reference_class(reference)?;
        let canonical = self.builtin_type(BuiltinType::ReferenceType)?;
        if let Some(method) = self.lookup_type_attr(class, "__call__")? {
            if self.get_attr(canonical, "__call__")?.as_ref() != Some(&method) {
                let mut facade = self.clone();
                let method =
                    facade.descriptor_get(method, Some(Value::Object(reference)), class)?;
                return facade.call_value(method.get()?, call);
            }
        }
        if call
            .arguments
            .iter()
            .any(|arg| matches!(arg, Argument::Keyword(_, _)))
        {
            return Err(RuntimeError::TypeError(
                "weakref() takes no keyword arguments".into(),
            ));
        }
        if !call.arguments.is_empty() {
            return Err(RuntimeError::TypeError(format!(
                "weakref expected 0 arguments, got {}",
                call.arguments.len()
            )));
        }
        self.weak_reference_target(reference)
    }
    pub(crate) fn weak_reference_attribute(
        &mut self,
        reference: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let class = self.weak_reference_class(reference)?;
        let candidate = self.lookup_type_attr(class, name)?;
        if let Some(descriptor) = &candidate {
            if self.has_get(descriptor)? && self.is_data(descriptor)? {
                return self.descriptor_get(
                    descriptor.clone(),
                    Some(Value::Object(reference)),
                    class,
                );
            }
        }
        if name == "__class__" && candidate.is_none() {
            return self.root(Value::Object(class));
        }
        if let Some(dictionary) = self.weak_reference_dictionary(reference)? {
            if let Some(value) = self.dict_get(dictionary, &Value::from(name))? {
                return self.root(value);
            }
        }
        if let Some(method) = candidate {
            return self.descriptor_get(method, Some(Value::Object(reference)), class);
        }
        Err(RuntimeError::AttributeMissing {
            object: reference,
            name: name.into(),
        })
    }
    pub(crate) fn readonly_weak_reference(
        &self,
        reference: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<()> {
        self.weak_reference_info(reference)?;
        if name == "__callback__" {
            let error = self.builtin_exception(
                BuiltinType::AttributeError,
                vec![Value::from("readonly attribute")],
                None,
            )?;
            return Err(self.raise(error)?);
        }
        Err(RuntimeError::AttributeMissing {
            object: reference,
            name: name.into(),
        })
    }
    pub(crate) fn mutate_weak_reference_attribute(
        &mut self,
        reference: ObjectHandle,
        name: &str,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        let receiver = Value::Object(reference);
        let _receiver = self.root(receiver.clone())?;
        let _value = value
            .as_ref()
            .map(|value| self.root(value.clone()))
            .transpose()?;
        let class = self.weak_reference_class(reference)?;
        if let Some(descriptor) = self.lookup_type_attr(class, name)? {
            if self.is_data(&descriptor)? {
                if let Some(handle) = descriptor.object() {
                    match self.kind(handle)? {
                        ObjectKind::MemberDescriptor => {
                            return self.assign_member_descriptor(handle, receiver, value);
                        }
                        ObjectKind::GetSetDescriptor => {
                            return self.assign_getset_descriptor(handle, receiver, value);
                        }
                        ObjectKind::Property => {
                            return self.assign_native_descriptor(descriptor, receiver, value);
                        }
                        _ => {}
                    }
                }
                let (slot, arguments) = match value {
                    Some(value) => ("__set__", vec![receiver, value]),
                    None => ("__delete__", vec![receiver]),
                };
                if invoke_special(self, &descriptor, slot, &arguments)?.is_some() {
                    return Ok(());
                }
                return Err(RuntimeError::AttributeMissing {
                    object: reference,
                    name: name.into(),
                });
            }
        }
        if name == "__class__" {
            return Err(RuntimeError::Unsupported(
                "weakref subtype __class__ reassignment is not implemented",
            ));
        }
        if let Some(dictionary) = self.weak_reference_dictionary(reference)? {
            return match value {
                Some(value) => self.dict_set(dictionary, Value::from(name), value),
                None if self.dict_remove(dictionary, &Value::from(name))?.is_some() => Ok(()),
                None => Err(RuntimeError::AttributeMissing {
                    object: reference,
                    name: name.into(),
                }),
            };
        }
        self.readonly_weak_reference(reference, name)
    }
    pub(crate) fn check_weak_reference_target(&self, target: ObjectHandle) -> RuntimeResult<()> {
        let allowed = match self.kind(target)? {
            ObjectKind::Instance | ObjectKind::UnicodeSubclass => {
                self.type_has_weakrefs(self.instance_class(target)?)?
            }
            ObjectKind::GenericAlias => {
                self.type_has_weakrefs(self.generic_alias_actual_class(target)?)?
            }
            ObjectKind::List => match self.list_native_class(target)? {
                Some(class) => self.type_has_weakrefs(class)?,
                None => false,
            },
            ObjectKind::ForwardRef => {
                self.type_has_weakrefs(self.forward_ref_info(target)?.class)?
            }
            ObjectKind::WeakReference => {
                self.type_has_weakrefs(self.weak_reference_class(target)?)?
            }
            ObjectKind::Context
            | ObjectKind::MemoryView
            | ObjectKind::Deque
            | ObjectKind::Type
            | ObjectKind::Function
            | ObjectKind::Module
            | ObjectKind::Set
            | ObjectKind::ThreadLock
            | ObjectKind::ThreadRLock
            | ObjectKind::RegexPattern
            | ObjectKind::FrozenSet
            | ObjectKind::Code
            | ObjectKind::BoundMethod
            | ObjectKind::Generator
            | ObjectKind::Coroutine
            | ObjectKind::AsyncGenerator
            | ObjectKind::TypeParameter
            | ObjectKind::ParamSpecProjection => true,
            ObjectKind::Exception => self
                .exception_info(target)?
                .class
                .map(|class| self.type_has_weakrefs(class))
                .transpose()?
                .unwrap_or(false),
            ObjectKind::Property | ObjectKind::StaticMethod | ObjectKind::ClassMethod => {
                self.type_has_weakrefs(self.type_of(&Value::Object(target))?)?
            }
            ObjectKind::Dict if self.dictionary_native_class(target)?.is_some() => {
                self.type_has_weakrefs(self.type_of(&Value::Object(target))?)?
            }
            _ => false,
        };
        if !allowed {
            return Err(RuntimeError::TypeError(format!(
                "cannot create weak reference to '{}' object",
                crate::async_protocol::type_name(self, &Value::Object(target))?
            )));
        }
        Ok(())
    }
    pub(crate) fn weak_reference_native_callback(
        &self,
        target: ObjectHandle,
        callback: ObjectHandle,
    ) -> RuntimeResult<RootGuard> {
        let _roots = [
            self.root(Value::Object(target))?,
            self.root(Value::Object(callback))?,
        ];
        self.check_weak_reference_target(target)?;
        if self.kind(callback)? != ObjectKind::Function || !self.function_is_builtin(callback)? {
            return Err(RuntimeError::Unsupported(
                "weakref callbacks currently require a trusted native builtin function",
            ));
        }
        self.builtin_type(BuiltinType::ReferenceType)?;
        let reference =
            self.allocate_native_weak_reference(target, Some(Value::Object(callback)))?;
        self.root(Value::Object(reference))
    }
    pub fn weak_reference(&self, target: ObjectHandle) -> RuntimeResult<RootGuard> {
        let _target = self.root(Value::Object(target))?;
        self.check_weak_reference_target(target)?;
        if let Some(reference) = self.cached_weak_reference(target)? {
            return self.root(Value::Object(reference));
        }
        self.builtin_type(BuiltinType::ReferenceType)?;
        let reference = self.allocate_weak_reference(target)?;
        let root = self.root(Value::Object(reference))?;
        self.cache_weak_reference(target, reference)?;
        Ok(root)
    }
    pub fn weak_reference_target(&self, reference: ObjectHandle) -> RuntimeResult<RootGuard> {
        let info = self.weak_reference_info(reference)?;
        if info.cleared {
            return self.root(Value::None);
        }
        let target = info.target;
        match self.validate(&Value::Object(target)) {
            Ok(()) => self.root(Value::Object(target)),
            Err(RuntimeError::StaleHandle(_)) => self.root(Value::None),
            Err(error) => Err(error),
        }
    }
    pub fn weak_reference_hash(&self, reference: ObjectHandle) -> RuntimeResult<i64> {
        let _reference = self.root(Value::Object(reference))?;
        let info = self.weak_reference_info(reference)?;
        if let Some(hash) = info.hash {
            return Ok(hash);
        }
        let target = self.weak_reference_target(reference)?;
        let Some(target) = target.get()?.object() else {
            return Err(RuntimeError::TypeError("weak object has gone away".into()));
        };
        if matches!(
            self.kind(target)?,
            ObjectKind::Set | ObjectKind::ParamSpecProjection
        ) {
            return Err(RuntimeError::TypeError(format!(
                "unhashable type: '{}'",
                crate::async_protocol::type_name(self, &Value::Object(target))?
            )));
        }
        if let Some(class) = self.special_class(&Value::Object(target))? {
            if self.lookup_type_attr(class, "__hash__")? == Some(Value::None) {
                return Err(RuntimeError::TypeError(format!(
                    "unhashable type: '{}'",
                    crate::async_protocol::type_name(self, &Value::Object(target))?
                )));
            }
            if !self.uses_object_identity_slots(class)? {
                return Err(RuntimeError::Unsupported(
                    "weakref hashing for custom hash/equality targets is not implemented",
                ));
            }
        }
        if matches!(
            self.kind(target)?,
            ObjectKind::FrozenSet | ObjectKind::Code | ObjectKind::BoundMethod
        ) {
            return Err(RuntimeError::Unsupported(
                "weakref hashing for structural targets is not implemented",
            ));
        }
        let hash = crate::native_hash::identity_hash(self, target)?;
        self.weak_reference_hash_cache(reference, hash)?;
        Ok(hash)
    }
    pub(crate) fn weak_reference_dictionary_hash(
        &self,
        reference: ObjectHandle,
    ) -> RuntimeResult<i64> {
        let class = self.weak_reference_class(reference)?;
        let canonical = self.builtin_type(BuiltinType::ReferenceType)?;
        if self.lookup_type_attr(class, "__hash__")? == Some(Value::None) {
            return Err(RuntimeError::TypeError(format!(
                "unhashable type: '{}'",
                self.type_metadata(class)?.name
            )));
        }
        for slot in ["__hash__", "__eq__"] {
            if self.lookup_type_attr(class, slot)? != self.get_attr(canonical, slot)? {
                return Err(RuntimeError::Unsupported(
                    "dictionary keys with weakref-subclass hash/equality overrides are not implemented",
                ));
            }
        }
        self.weak_reference_hash(reference)
    }
    pub fn weak_reference_compare(
        &self,
        left: ObjectHandle,
        right: Value,
        operation: Comparison,
    ) -> RuntimeResult<Value> {
        let _left = self.root(Value::Object(left))?;
        let _right = self.root(right.clone())?;
        let Some(right) = right
            .object()
            .filter(|h| self.kind(*h) == Ok(ObjectKind::WeakReference))
        else {
            return Ok(Value::NotImplemented);
        };
        let lhs = self.weak_reference_target(left)?;
        let rhs = self.weak_reference_target(right)?;
        if lhs.get()? == Value::None || rhs.get()? == Value::None {
            return Ok(Value::Bool(
                (left == right) == (operation == Comparison::Equal),
            ));
        }
        compare_values(self, lhs.get()?, rhs.get()?, operation)
    }
}

fn reference_new(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let Some(class_value) = call.varargs.first() else {
        return Err(RuntimeError::TypeError(
            "weakref.ReferenceType.__new__(): not enough arguments".into(),
        ));
    };
    let Some(class) = class_value
        .object()
        .filter(|class| heap.kind(*class) == Ok(ObjectKind::Type))
    else {
        return Err(RuntimeError::TypeError(format!(
            "weakref.ReferenceType.__new__(X): X is not a type object ({})",
            crate::async_protocol::type_name(heap, class_value)?
        )));
    };
    let canonical = heap.builtin_type(BuiltinType::ReferenceType)?;
    if !heap.is_subclass(class, canonical)? {
        let name = heap.type_metadata(class)?.name;
        return Err(RuntimeError::TypeError(format!(
            "weakref.ReferenceType.__new__({name}): {name} is not a subtype of weakref.ReferenceType"
        )));
    }
    let values = &call.varargs[1..];
    if values.is_empty() {
        return Err(RuntimeError::TypeError(
            "__new__ expected at least 1 argument, got 0".into(),
        ));
    }
    if values.len() > 2 {
        return Err(RuntimeError::TypeError(format!(
            "__new__ expected at most 2 arguments, got {}",
            values.len()
        )));
    }
    // tp_new accepts subtype-specific keyword arguments. The inherited init
    // rejects them, while a real overriding init may intentionally accept them.
    if class == canonical {
        return heap
            .construct_weak_reference(&CallArgs {
                arguments: values.iter().cloned().map(Argument::Positional).collect(),
            })?
            .get();
    }
    let Some(target) = values[0].object() else {
        return Err(RuntimeError::TypeError(format!(
            "cannot create weak reference to '{}' object",
            crate::async_protocol::type_name(heap, &values[0])?
        )));
    };
    heap.check_weak_reference_target(target)?;
    let callback = values.get(1).cloned().filter(|value| *value != Value::None);
    let reference = heap.allocate_weak_reference_subtype(class, target, callback)?;
    Ok(Value::Object(reference))
}

fn reference_init(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let reference = heap
        .native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("weakref init requires a weak reference".into()))?;
    heap.weak_reference_info(reference)?;
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "ref() takes no keyword arguments".into(),
        ));
    }
    if call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(
            "__init__ expected at least 1 argument, got 0".into(),
        ));
    }
    if call.varargs.len() > 2 {
        return Err(RuntimeError::TypeError(format!(
            "__init__ expected at most 2 arguments, got {}",
            call.varargs.len()
        )));
    }
    // Reinitialization validates only the signature; it cannot retarget a ref.
    Ok(Value::None)
}

fn receiver(
    heap: &Heap,
    environment: Option<ObjectHandle>,
    call: &BoundCall,
    count: usize,
) -> RuntimeResult<ObjectHandle> {
    if !call.varkw.is_empty() || call.varargs.len() != count {
        return Err(RuntimeError::TypeError(
            "invalid weakref slot arguments".into(),
        ));
    }
    let reference = heap
        .native_method_receiver(environment)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("weakref slot requires a weak reference".into()))?;
    heap.weak_reference_info(reference)?;
    Ok(reference)
}
fn reference_call(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 0)?;
    heap.weak_reference_target(h)?.get()
}
fn reference_hash(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 0)?;
    Ok(Value::from(heap.weak_reference_hash(h)?))
}
fn reference_eq(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    heap.weak_reference_compare(h, call.varargs[0].clone(), Comparison::Equal)
}
fn reference_ne(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    heap.weak_reference_compare(h, call.varargs[0].clone(), Comparison::NotEqual)
}

#[cfg(test)]
mod callback_tests {
    use super::*;
    #[test]
    fn nested_tuple_weak_keys_stop_equating_distinct_references_after_death() {
        let heap = Heap::new();
        let target = heap.module("target").unwrap();
        let log = heap.list(vec![]).unwrap();
        let function = callback(&heap, log, "tuple");
        let plain = heap.weak_reference(target).unwrap();
        let notified = heap
            .weak_reference_native_callback(target, function)
            .unwrap();
        let a = heap.tuple(vec![plain.get().unwrap()]).unwrap();
        let b = heap.tuple(vec![notified.get().unwrap()]).unwrap();
        let _a = heap.root(Value::Object(a)).unwrap();
        let _b = heap.root(Value::Object(b)).unwrap();
        let dict = heap.dict().unwrap();
        let _dict = heap.root(Value::Object(dict)).unwrap();
        heap.dict_set(dict, Value::Object(a), Value::from(1i64))
            .unwrap();
        assert_eq!(
            heap.dict_get(dict, &Value::Object(b)).unwrap(),
            Some(Value::from(1i64))
        );
        heap.collect().unwrap();
        assert_eq!(
            heap.dict_get(dict, &Value::Object(a)).unwrap(),
            Some(Value::from(1i64))
        );
        assert_eq!(heap.dict_get(dict, &Value::Object(b)).unwrap(), None);
        heap.dict_set(dict, Value::Object(b), Value::from(2i64))
            .unwrap();
        assert_eq!(heap.dict_items(dict).unwrap().len(), 2);
    }
    fn record(
        heap: &mut Heap,
        environment: Option<ObjectHandle>,
        call: BoundCall,
    ) -> RuntimeResult<Value> {
        let reference = call.varargs[0].object().unwrap();
        assert_eq!(heap.weak_reference_target(reference)?.get()?, Value::None);
        assert_eq!(heap.weak_reference_info(reference)?.callback, None);
        heap.collect()?;
        let environment = environment.unwrap();
        let log = heap
            .get_attr(environment, "log")?
            .unwrap()
            .object()
            .unwrap();
        let tag = heap.get_attr(environment, "tag")?.unwrap();
        heap.list_append(log, tag)?;
        Ok(Value::None)
    }
    fn callback(heap: &Heap, log: ObjectHandle, tag: &str) -> ObjectHandle {
        let environment = heap.module(tag).unwrap();
        heap.set_attr(environment, "log", Value::Object(log))
            .unwrap();
        heap.set_attr(environment, "tag", Value::from(tag)).unwrap();
        heap.builtin_function(NativeFunction {
            code: record,
            environment: Some(environment),
            metadata: FunctionMetadata {
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap()
    }
    #[test]
    fn native_weak_callbacks_clear_first_reverse_order_and_root_the_whole_reentrant_queue() {
        let heap = Heap::new();
        let class = heap
            .type_object(TypeMetadata {
                name: "Target".into(),
                module: "test".into(),
                bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
            })
            .unwrap();
        let _class = heap.root(Value::Object(class)).unwrap();
        let target = heap.instance(class).unwrap();
        let strong = heap.root(Value::Object(target)).unwrap();
        let log = heap.list(vec![]).unwrap();
        let _log = heap.root(Value::Object(log)).unwrap();
        let a = heap
            .weak_reference_native_callback(target, callback(&heap, log, "first"))
            .unwrap();
        let b = heap
            .weak_reference_native_callback(target, callback(&heap, log, "second"))
            .unwrap();
        let canonical = heap.weak_reference(target).unwrap();
        assert_ne!(a.get().unwrap(), b.get().unwrap());
        assert_ne!(a.get().unwrap(), canonical.get().unwrap());
        let set = heap
            .set_from_values(vec![
                a.get().unwrap(),
                b.get().unwrap(),
                canonical.get().unwrap(),
            ])
            .unwrap();
        let _set = heap.root(Value::Object(set)).unwrap();
        assert_eq!(heap.set_len(set).unwrap(), 1);
        assert!(heap.set_contains(set, &canonical.get().unwrap()).unwrap());
        drop(strong);
        heap.collect().unwrap();
        assert_eq!(
            heap.list_items(log).unwrap(),
            vec![Value::from("second"), Value::from("first")]
        );
        assert!(heap.set_contains(set, &a.get().unwrap()).unwrap());
        assert!(!heap.set_contains(set, &b.get().unwrap()).unwrap());
        assert!(!heap.set_contains(set, &canonical.get().unwrap()).unwrap());
        heap.collect().unwrap();
        assert_eq!(heap.list_items(log).unwrap().len(), 2);
    }
    #[test]
    fn native_callback_is_not_called_when_its_reference_is_also_unreachable() {
        let heap = Heap::new();
        let target = heap.module("target").unwrap();
        let strong = heap.root(Value::Object(target)).unwrap();
        let log = heap.list(vec![]).unwrap();
        let _log = heap.root(Value::Object(log)).unwrap();
        let reference = heap
            .weak_reference_native_callback(target, callback(&heap, log, "unexpected"))
            .unwrap();
        drop(reference);
        heap.collect().unwrap();
        drop(strong);
        heap.collect().unwrap();
        assert!(heap.list_items(log).unwrap().is_empty());
    }
}

impl Heap {
    /// The collector has already cleared every dying referent and released its
    /// State borrow. Keep the complete queue alive across arbitrary callbacks,
    /// including a callback that drops another wr and reenters collection.
    pub(crate) fn dispatch_weakref_callbacks(
        &self,
        callbacks: Vec<(ObjectHandle, Value)>,
    ) -> RuntimeResult<()> {
        let callbacks = callbacks
            .into_iter()
            .map(|(reference, callback)| {
                Ok((self.root(Value::Object(reference))?, self.root(callback)?))
            })
            .collect::<RuntimeResult<Vec<_>>>()?;
        let mut unsupported = None;
        for (reference, callback) in callbacks {
            let _exception_state = self.preserve_weak_callback_exception_state()?;
            let outcome = self.native_host_scope(|heap| {
                let callback = callback.get()?;
                let arguments = CallArgs {
                    arguments: vec![Argument::Positional(reference.get()?)],
                };
                match heap.call_value(callback.clone(), arguments) {
                    Ok(_) => Ok(None),
                    Err(error) => report_weak_callback_failure(heap, callback, error),
                }
            });
            match outcome {
                Ok(Some(error)) | Err(error) => {
                    if unsupported.is_none() {
                        unsupported = Some(error);
                    }
                }
                Ok(None) => {}
            }
            // Restore pending caller roots before the next notification. The
            // active handled-exception stack is preserved by normal call guards.
        }
        match unsupported {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

/// Until an actual native UnraisableHookArgs/sys.unraisablehook protocol exists,
/// default reporting uses the real native exception renderer and stderr. A user
/// hook is an explicit capability boundary; it is never called with a fake tuple.
fn report_weak_callback_failure(
    heap: &mut Heap,
    callback: Value,
    error: RuntimeError,
) -> RuntimeResult<Option<RuntimeError>> {
    let prepared = match heap.prepare_error(error.clone()) {
        Ok(error) => error,
        Err(error) => error,
    };
    let _exception = match &prepared {
        RuntimeError::Raised(handle) => Some(heap.root(Value::Object(*handle))?),
        _ => None,
    };
    let _reporter_exception_state = heap.preserve_weak_callback_exception_state()?;
    let mut capability = if matches!(prepared, RuntimeError::Raised(_)) {
        None
    } else {
        Some(prepared.clone())
    };
    let callback_name = representation_value(heap, &callback)
        .unwrap_or_else(|_| "<callback repr unavailable>".into());
    let prefix = format!("Exception ignored while calling weakref callback {callback_name}:\n");
    let rendered = heap
        .format_exception(&prepared)
        .unwrap_or_else(|_| format!("{prepared}\n"));
    let text = format!("{prefix}{rendered}");
    let reporting = (|| -> RuntimeResult<()> {
        let sys = heap.ensure_sys_module()?;
        let module = sys
            .get()?
            .object()
            .filter(|h| heap.kind(*h) == Ok(ObjectKind::Module))
            .ok_or(RuntimeError::Unsupported(
                "weakref callback reporting requires the actual sys module",
            ))?;
        if heap.get_attr(module, "unraisablehook")?.is_some() {
            capability = Some(RuntimeError::Unsupported(
                "dynamic sys.unraisablehook dispatch requires native UnraisableHookArgs support",
            ));
        }
        match heap.get_attr(module, "stderr")? {
            Some(Value::None) => Ok(()),
            Some(stream) => write_weak_callback_report(heap, stream, &text),
            // The portable native host may not have initialized stdio. Use the
            // real process stream, without inventing a sys.stderr object.
            None => {
                native_weak_callback_stderr(&text);
                Ok(())
            }
        }
    })();
    if let Err(report_error) = reporting {
        // Reporting failure is itself unraisable. It must neither leak a
        // pending exception nor prevent the remainder of the queue from running.
        let detail = heap
            .format_exception(&report_error)
            .unwrap_or_else(|_| format!("{report_error}\n"));
        native_weak_callback_stderr(&format!(
            "{text}Native weakref callback reporting failed:\n{detail}"
        ));
        if matches!(report_error, RuntimeError::Unsupported(_)) && capability.is_none() {
            capability = Some(report_error);
        }
    }
    Ok(capability)
}
fn write_weak_callback_report(heap: &mut Heap, stream: Value, text: &str) -> RuntimeResult<()> {
    let _stream = heap.root(stream.clone())?;
    let write = heap.get_attribute(stream.clone(), "write")?;
    let mut arguments = CallArgs::default();
    arguments.positional(Value::from(text));
    heap.call_value(write.get()?, arguments)?;
    match heap.get_attribute(stream, "flush") {
        Ok(flush) => {
            heap.call_value(flush.get()?, CallArgs::default())?;
            Ok(())
        }
        Err(error) if heap.import_attribute_missing(&error)? => Ok(()),
        Err(error) => Err(error),
    }
}
fn native_weak_callback_stderr(text: &str) {
    use std::io::Write;
    let mut stderr = std::io::stderr();
    let _ = stderr.write_all(text.as_bytes());
    let _ = stderr.flush();
}

#[cfg(test)]
mod source_callback_tests {
    use super::*;
    fn positional(values: Vec<Value>) -> CallArgs {
        CallArgs {
            arguments: values.into_iter().map(Argument::Positional).collect(),
        }
    }
    fn record(
        heap: &mut Heap,
        environment: Option<ObjectHandle>,
        call: BoundCall,
    ) -> RuntimeResult<Value> {
        let environment = environment.unwrap();
        let reference = call.varargs[0].object().unwrap();
        assert_eq!(heap.weak_reference_target(reference)?.get()?, Value::None);
        assert_eq!(heap.weak_reference_info(reference)?.callback, None);
        if let Some(Value::Object(active)) = heap.get_attr(environment, "active")? {
            assert_eq!(heap.active_exception()?, Some(active));
        }
        heap.collect()?;
        let log = heap
            .get_attr(environment, "log")?
            .unwrap()
            .object()
            .unwrap();
        heap.list_append(log, heap.get_attr(environment, "tag")?.unwrap())?;
        Ok(Value::None)
    }
    fn function(
        heap: &Heap,
        log: ObjectHandle,
        tag: &str,
        active: Option<ObjectHandle>,
    ) -> RuntimeResult<ObjectHandle> {
        let environment = heap.module(tag)?;
        heap.set_attr(environment, "log", Value::Object(log))?;
        heap.set_attr(environment, "tag", Value::from(tag))?;
        if let Some(active) = active {
            heap.set_attr(environment, "active", Value::Object(active))?;
        }
        heap.function(NativeFunction {
            code: record,
            environment: Some(environment),
            metadata: FunctionMetadata {
                name: tag.into(),
                qualname: tag.into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
    }
    fn write_report(
        heap: &mut Heap,
        environment: Option<ObjectHandle>,
        call: BoundCall,
    ) -> RuntimeResult<Value> {
        let lines = heap
            .get_attr(environment.unwrap(), "lines")?
            .unwrap()
            .object()
            .unwrap();
        heap.list_append(lines, call.varargs[1].clone())?;
        heap.collect()?;
        Ok(Value::None)
    }
    #[test]
    fn compiled_style_callbacks_defer_false_callability_clear_first_and_continue_after_failure() {
        let heap = Heap::new();
        let active = heap
            .builtin_exception(
                BuiltinType::IndexError,
                vec![Value::from("handled caller")],
                None,
            )
            .unwrap();
        let active_guard = heap.enter_exception(active).unwrap();
        let pending = heap
            .builtin_exception(
                BuiltinType::ValueError,
                vec![Value::from("pending caller")],
                None,
            )
            .unwrap();
        heap.raise_preserved(pending).unwrap();
        let (strong, references, log, lines) = heap
            .native_host_scope(|heap| {
                let target = heap.module("source_callback_target")?;
                let strong = heap.root(Value::Object(target))?;
                let log = heap.list(vec![])?;
                let lines = heap.list(vec![])?;
                let writer_env = heap.module("weak_callback_writer")?;
                heap.set_attr(writer_env, "lines", Value::Object(lines))?;
                let writer_class = heap.type_object(TypeMetadata {
                    name: "Writer".into(),
                    module: "fixture".into(),
                    bases: vec![heap.builtin_type(BuiltinType::Object)?],
                })?;
                let write = heap.function(NativeFunction {
                    code: write_report,
                    environment: Some(writer_env),
                    metadata: FunctionMetadata {
                        signature: Signature {
                            varargs: Some("args".into()),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                })?;
                heap.set_attr(writer_class, "write", Value::Object(write))?;
                let writer = heap.instance(writer_class)?;
                let sys = heap.ensure_sys_module()?;
                heap.set_attr(
                    sys.get()?.object().unwrap(),
                    "stderr",
                    Value::Object(writer),
                )?;
                let first = function(heap, log, "old", Some(active))?;
                assert!(!heap.function_is_builtin(first)?);
                let old = heap.construct_weak_reference(&positional(vec![
                    Value::Object(target),
                    Value::Object(first),
                ]))?;
                let noncallable = heap.construct_weak_reference(&positional(vec![
                    Value::Object(target),
                    Value::Bool(false),
                ]))?;
                assert_eq!(
                    heap.weak_reference_info(noncallable.get()?.object().unwrap())?
                        .callback,
                    Some(Value::Bool(false))
                );
                let newest = function(heap, log, "new", Some(active))?;
                let new = heap.construct_weak_reference(&positional(vec![
                    Value::Object(target),
                    Value::Object(newest),
                ]))?;
                assert_ne!(old.get()?, new.get()?);
                let canonical = heap.weak_reference(target)?;
                let explicit_none = heap.construct_weak_reference(&positional(vec![
                    Value::Object(target),
                    Value::None,
                ]))?;
                assert_eq!(canonical.get()?, explicit_none.get()?);
                Ok((
                    strong,
                    vec![old, noncallable, new],
                    heap.root(Value::Object(log))?,
                    heap.root(Value::Object(lines))?,
                ))
            })
            .unwrap();
        drop(strong);
        heap.collect().unwrap();
        assert_eq!(
            heap.list_items(log.get().unwrap().object().unwrap())
                .unwrap(),
            vec![Value::from("new"), Value::from("old")]
        );
        assert!(heap.list_items(lines.get().unwrap().object().unwrap()).unwrap().iter().any(|line| {
            matches!(line, Value::Unicode(text) if text.contains("TypeError: 'bool' object is not callable"))
        }));
        assert_eq!(heap.active_exception().unwrap(), Some(active));
        assert_eq!(heap.collect().unwrap().pending_errors, 1);
        for reference in &references {
            let handle = reference.get().unwrap().object().unwrap();
            assert_eq!(
                heap.weak_reference_target(handle).unwrap().get().unwrap(),
                Value::None
            );
            assert_eq!(heap.weak_reference_info(handle).unwrap().callback, None);
        }
        heap.clear_exception(pending).unwrap();
        drop(active_guard);
    }
    #[test]
    fn callback_is_strong_only_through_live_wr_and_no_callback_runs_for_unreachable_wr() {
        let heap = Heap::new();
        let (target, reference, callback, log) = heap
            .native_host_scope(|heap| {
                let target = heap.module("no_notification_target")?;
                let log = heap.list(vec![])?;
                let callback = function(heap, log, "unused", None)?;
                let reference = heap.construct_weak_reference(&positional(vec![
                    Value::Object(target),
                    Value::Object(callback),
                ]))?;
                Ok((
                    heap.root(Value::Object(target))?,
                    reference,
                    callback,
                    heap.root(Value::Object(log))?,
                ))
            })
            .unwrap();
        heap.collect().unwrap();
        heap.validate(&Value::Object(callback)).unwrap();
        drop(reference);
        heap.collect().unwrap();
        assert!(matches!(
            heap.validate(&Value::Object(callback)),
            Err(RuntimeError::StaleHandle(_))
        ));
        drop(target);
        heap.collect().unwrap();
        assert!(
            heap.list_items(log.get().unwrap().object().unwrap())
                .unwrap()
                .is_empty()
        );
    }
}
