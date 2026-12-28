//! Actual dynamic type allocation and winning-metaclass dispatch.
use crate::*;

fn type_name(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    Ok(heap.type_metadata(heap.type_of(value)?)?.name)
}
fn arguments(values: Vec<Value>, keywords: Vec<(String, Value)>) -> CallArgs {
    CallArgs {
        arguments: values
            .into_iter()
            .map(Argument::Positional)
            .chain(keywords.into_iter().map(|(n, v)| Argument::Keyword(n, v)))
            .collect(),
    }
}
fn split(call: &CallArgs) -> (Vec<Value>, Vec<(String, Value)>) {
    let mut values = Vec::new();
    let mut keywords = Vec::new();
    for argument in &call.arguments {
        match argument {
            Argument::Positional(value) => values.push(value.clone()),
            Argument::Keyword(name, value) => keywords.push((name.clone(), value.clone())),
        }
    }
    (values, keywords)
}

impl Heap {
    pub(crate) fn initialize_type_call_slot(&self, class: ObjectHandle) -> RuntimeResult<()> {
        let descriptor = self.slot_wrapper_descriptor(
            class,
            "__call__",
            Some("Call self as a function."),
            type_call,
        )?;
        self.set_attr(class, "__call__", Value::Object(descriptor))?;
        let mro = self.method_descriptor(
            class,
            "mro",
            Some("Return a type's method resolution order."),
            type_mro,
        )?;
        self.set_attr(class, "mro", Value::Object(mro))?;
        for (name, doc, code) in [
            ("__instancecheck__", "Check if an object is an instance.", type_instancecheck as NativeCode),
            ("__subclasscheck__", "Check if a class is a subclass.", type_subclasscheck),
        ] {
            let check = self.method_descriptor(class, name, Some(doc), code)?;
            self.set_attr(class, name, Value::Object(check))?;
        }
        Ok(())
    }

    pub(crate) fn uses_default_type_check(&self, class: ObjectHandle, name: &str) -> RuntimeResult<bool> {
        let Some(metaclass) = self.metaclass(class)? else {
            return Ok(true);
        };
        let Some(method) = self.lookup_type_attr(metaclass, name)? else {
            return Ok(true);
        };
        let canonical = self.builtin_type(BuiltinType::Type)?;
        Ok(self.get_attr(canonical, name)?.as_ref() == Some(&method))
    }

    pub(crate) fn type_instance_matches(&self, class: ObjectHandle, value: &Value) -> RuntimeResult<bool> {
        if class == self.builtin_type(BuiltinType::Object)? || self.is_subclass(self.type_of(value)?, class)? {
            return Ok(true);
        }
        if let Some(proxy) = value.object().filter(|object| self.kind(*object) == Ok(ObjectKind::WeakProxy)) {
            let target = self.weak_proxy_target(proxy)?;
            if self.is_subclass(self.type_of(&target.get()?)?, class)? {
                return Ok(true);
            }
        }
        if let Some(reported_class) = self.optional_type_attribute(value.clone(), "__class__")?
            && let Some(reported_class) = reported_class.object()
            && self.kind(reported_class)? == ObjectKind::Type
        {
            return self.is_subclass(reported_class, class);
        }
        Ok(false)
    }

    pub(crate) fn type_subclass_matches(&self, class: ObjectHandle, subject: &Value) -> RuntimeResult<bool> {
        crate::subclass_checks::subclass_matches(self, subject, &Value::Object(class))
    }
    pub(crate) fn construct_dynamic_type(&mut self, call: &CallArgs) -> RuntimeResult<RootGuard> {
        let (values, keywords) = split(call);
        if values.len() == 1 {
            if !keywords.is_empty() {
                return Err(RuntimeError::TypeError(
                    "type() takes no keyword arguments".into(),
                ));
            }
            return self.root(Value::Object(self.type_of(&values[0])?));
        }
        if values.len() != 3 {
            return Err(RuntimeError::TypeError(
                "type() takes 1 or 3 arguments".into(),
            ));
        }
        let class = self.builtin_type(BuiltinType::Type)?;
        let created = self.dynamic_type_new(class, values, keywords.clone())?;
        let value = created.get()?;
        let actual = self.type_of(&value)?;
        if self.is_subclass(actual, class)? {
            if let Some(init) = self.lookup_type_attr(actual, "__init__")? {
                let init = self.descriptor_get(init, Some(value), actual)?;
                let result = self.call_value(init.get()?, call.clone())?;
                let result = result.get()?;
                if !matches!(result, Value::None) {
                    return Err(RuntimeError::TypeError(format!(
                        "__init__() should return None, not '{}'",
                        type_name(self, &result)?
                    )));
                }
            }
        }
        Ok(created)
    }
    pub(crate) fn dynamic_type_new(
        &mut self,
        metaclass: ObjectHandle,
        values: Vec<Value>,
        keywords: Vec<(String, Value)>,
    ) -> RuntimeResult<RootGuard> {
        let mut roots = vec![self.root(Value::Object(metaclass))?];
        for value in values.iter().chain(keywords.iter().map(|(_, v)| v)) {
            roots.push(self.root(value.clone())?);
        }
        let Value::Unicode(name) = &values[0] else {
            if self.native_unicode(&values[0])?.is_some() {
                return Err(RuntimeError::Unsupported(
                    "Unicode subtype identities in managed type names are not implemented",
                ));
            }
            return Err(RuntimeError::TypeError(format!(
                "type.__new__() argument 1 must be str, not {}",
                type_name(self, &values[0])?
            )));
        };
        let bases = values[1]
            .object()
            .filter(|h| {
                matches!(
                    self.kind(*h),
                    Ok(ObjectKind::Tuple
                        | ObjectKind::StatResult
                        | ObjectKind::SysFlags
                        | ObjectKind::TimeStruct)
                )
            })
            .ok_or_else(|| {
                RuntimeError::TypeError(format!(
                    "type.__new__() argument 2 must be tuple, not {}",
                    type_name(self, &values[1]).unwrap_or_else(|_| values[1].kind().into())
                ))
            })?;
        let namespace = values[2]
            .object()
            .filter(|h| self.kind(*h) == Ok(ObjectKind::Dict))
            .ok_or_else(|| {
                RuntimeError::TypeError(format!(
                    "type.__new__() argument 3 must be dict, not {}",
                    type_name(self, &values[2]).unwrap_or_else(|_| values[2].kind().into())
                ))
            })?;
        let base_values = self.tuple_items(bases)?;
        let mut actual_bases = Vec::new();
        for base in &base_values {
            let actual_type = base
                .object()
                .filter(|h| self.kind(*h) == Ok(ObjectKind::Type));
            if actual_type.is_none() {
                if base.object().is_some() {
                    match self.get_attribute(base.clone(), "__mro_entries__") {
                        Ok(_) => return Err(RuntimeError::TypeError(
                            "type() doesn't support MRO entry resolution; use types.new_class()"
                                .into(),
                        )),
                        Err(error)
                            if self.error_matches(&error, BuiltinType::AttributeError)? =>
                        {
                            if let RuntimeError::Raised(h) = error {
                                self.clear_exception(h)?;
                            }
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
            actual_bases.push(actual_type);
        }
        // CPython checks every potential __mro_entries__ before calculating
        // the winning metaclass; a later entry error outranks an earlier
        // metaclass conflict.
        let mut winner = metaclass;
        for (base, actual_type) in base_values.iter().zip(&actual_bases) {
            let base_meta = match *actual_type {
                Some(base) => self
                    .metaclass(base)?
                    .unwrap_or(self.builtin_type(BuiltinType::Type)?),
                None => self.type_of(base)?,
            };
            if self.is_subclass(winner, base_meta)? {
            } else if self.is_subclass(base_meta, winner)? {
                winner = base_meta;
            } else {
                return Err(RuntimeError::TypeError("metaclass conflict: the metaclass of a derived class must be a (non-strict) subclass of the metaclasses of all its bases".into()));
            }
        }
        if winner != metaclass {
            let canonical = self.get_attr(self.builtin_type(BuiltinType::Type)?, "__new__")?;
            if self.lookup_type_attr(winner, "__new__")? != canonical {
                let new = self.get_attribute(Value::Object(winner), "__new__")?;
                let mut args = vec![Value::Object(winner)];
                args.extend(values);
                return self.call_value(new.get()?, arguments(args, keywords));
            }
        }
        let bases = actual_bases
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| RuntimeError::TypeError("bases must be types".into()))?;
        if name.contains('\0') {
            return Err(RuntimeError::ValueError(
                "type name must not contain null characters".into(),
            ));
        }
        let copy = self.dict()?;
        let _copy = self.root(Value::Object(copy))?;
        for (key, value) in self.dict_items(namespace)? {
            if !matches!(key, Value::Unicode(_)) {
                return Err(RuntimeError::Unsupported(
                    "non-exact-string keys in dynamic type namespaces are not implemented",
                ));
            }
            self.dict_set(copy, key, value)?;
        }
        if self.dict_get(copy, &Value::from("__module__"))?.is_none() {
            let module=match self.type_construction_globals()? {
                Some(globals)=>self.dict_get(globals,&Value::from("__name__"))?.ok_or(RuntimeError::Unsupported("dynamic type creation without a globals __name__ requires an unset module slot"))?,
                None=>Value::from("__main__"),
            };
            self.dict_set(copy, Value::from("__module__"), module)?;
        }
        let module = match self.dict_get(copy, &Value::from("__module__"))? {
            Some(Value::Unicode(module)) => module.to_string(),
            _ => "__main__".into(),
        };
        self.type_new(
            name.to_string(),
            module,
            bases,
            copy,
            Some(winner),
            keywords,
        )
    }
}

pub(crate) fn type_new(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let Some(first) = call.varargs.first() else {
        return Err(RuntimeError::TypeError(
            "type.__new__(): not enough arguments".into(),
        ));
    };
    heap.validate(first)?;
    let metaclass = first
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Type))
        .ok_or_else(|| {
            RuntimeError::TypeError(format!(
                "type.__new__(X): X is not a type object ({})",
                type_name(heap, first).unwrap_or_else(|_| first.kind().into())
            ))
        })?;
    if !heap.is_subclass(metaclass, heap.builtin_type(BuiltinType::Type)?)? {
        let name = heap.type_metadata(metaclass)?.name;
        return Err(RuntimeError::TypeError(format!(
            "type.__new__({name}): {name} is not a subtype of type"
        )));
    }
    if call.varargs.len() != 4 {
        return Err(RuntimeError::TypeError(format!(
            "type.__new__() takes exactly 3 arguments ({} given)",
            call.varargs.len() - 1
        )));
    }
    heap.dynamic_type_new(
        metaclass,
        call.varargs.into_iter().skip(1).collect(),
        call.varkw,
    )?
    .get()
}
fn type_call(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let receiver = heap.native_method_receiver(env)?;
    let class = receiver
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Type))
        .ok_or_else(|| RuntimeError::TypeError("type.__call__ receiver must be a type".into()))?;
    heap.call_type_default(class, arguments(call.varargs, call.varkw))?
        .get()
}

fn type_mro(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let receiver = heap.native_method_receiver(env)?;
    let class = receiver
        .object()
        .ok_or_else(|| RuntimeError::TypeError("mro requires a type".into()))?;
    let metadata = heap.type_metadata(class)?;
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{}.mro() takes no keyword arguments",
            metadata.name
        )));
    }
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{}.mro() takes no arguments ({} given)",
            metadata.name,
            call.varargs.len(),
        )));
    }
    let order = std::iter::once(class)
        .chain(heap.c3_bases(&metadata.bases)?)
        .map(Value::Object)
        .collect();
    heap.list(order).map(Value::Object)
}

fn type_check_argument(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    name: &str,
) -> RuntimeResult<(ObjectHandle, Value)> {
    let class = heap.native_method_receiver(env)?.object().ok_or_else(|| {
        RuntimeError::TypeError(format!("{name} requires a type"))
    })?;
    if !call.varkw.is_empty() {
        let class_name = heap.type_metadata(class)?.name;
        return Err(RuntimeError::TypeError(format!(
            "{class_name}.{name}() takes no keyword arguments",
        )));
    }
    let [value] = call.varargs.as_slice() else {
        let class_name = heap.type_metadata(class)?.name;
        return Err(RuntimeError::TypeError(format!(
            "{class_name}.{name}() takes exactly one argument ({} given)",
            call.varargs.len(),
        )));
    };
    Ok((class, value.clone()))
}

fn type_instancecheck(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (class, value) = type_check_argument(heap, env, call, "__instancecheck__")?;
    heap.type_instance_matches(class, &value).map(Value::Bool)
}

fn type_subclasscheck(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (class, value) = type_check_argument(heap, env, call, "__subclasscheck__")?;
    heap.type_subclass_matches(class, &value).map(Value::Bool)
}
