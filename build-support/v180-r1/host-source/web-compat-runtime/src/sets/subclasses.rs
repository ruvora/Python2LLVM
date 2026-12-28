use crate::*;

impl Heap {
    pub(crate) fn initialize_set_subclass_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        let frozen = match kind {
            BuiltinType::Set => false,
            BuiltinType::FrozenSet => true,
            _ => return Ok(()),
        };
        let new = self.builtin_function(NativeFunction {
            code: if frozen { frozen_new } else { set_new },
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
        for &(name, code) in COMMON.iter().chain(if frozen { &[] } else { MUTABLE }) {
            let descriptor = if name.starts_with("__") && name != "__contains__" {
                self.slot_wrapper_descriptor(class, name, None, code)?
            } else {
                self.method_descriptor(class, name, None, code)?
            };
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        Ok(())
    }

    pub(crate) fn set_subtype_attribute(
        &mut self,
        handle: ObjectHandle,
        class: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let instance = Value::Object(handle);
        let _instance = self.root(instance.clone())?;
        let candidate = self.lookup_type_attr(class, name)?;
        if let Some(descriptor) = &candidate {
            if self.has_get(descriptor)? && self.is_data(descriptor)? {
                return self.descriptor_get(descriptor.clone(), Some(instance), class);
            }
        }
        if let Some(dictionary) = self.set_instance_dictionary(handle)? {
            if let Some(value) = self.dict_get(dictionary, &Value::from(name))? {
                return self.root(value);
            }
        }
        if name == "__class__" && candidate.is_none() {
            return self.root(Value::Object(class));
        }
        match candidate {
            Some(descriptor) => self.descriptor_get(descriptor, Some(instance), class),
            None => Err(RuntimeError::AttributeMissing {
                object: handle,
                name: name.into(),
            }),
        }
    }

    pub(crate) fn mutate_set_subtype_attribute(
        &self,
        handle: ObjectHandle,
        class: ObjectHandle,
        name: &str,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        let _instance = self.root(Value::Object(handle))?;
        let _value = value
            .as_ref()
            .map(|value| self.root(value.clone()))
            .transpose()?;
        let candidate = self.lookup_type_attr(class, name)?;
        if let Some(descriptor) = &candidate {
            if self.is_data(descriptor)? {
                return self.assign_native_descriptor(
                    descriptor.clone(),
                    Value::Object(handle),
                    value,
                );
            }
        }
        if let Some(dictionary) = self.set_instance_dictionary(handle)? {
            let key = Value::from(name);
            if let Some(value) = value {
                return self.dict_set(dictionary, key, value);
            }
            if self.dict_remove(dictionary, &key)?.is_some() {
                return Ok(());
            }
        }
        if candidate.is_some() {
            let class = self.type_metadata(class)?.name;
            let error = self.builtin_exception(
                BuiltinType::AttributeError,
                vec![Value::from(format!(
                    "'{class}' object attribute '{name}' is read-only"
                ))],
                None,
            )?;
            return Err(self.raise(error)?);
        }
        Err(RuntimeError::AttributeMissing {
            object: handle,
            name: name.into(),
        })
    }
}

fn subtype_argument(heap: &Heap, call: &BoundCall, name: &str) -> RuntimeResult<ObjectHandle> {
    call.varargs
        .first()
        .and_then(Value::object)
        .filter(|handle| heap.kind(*handle) == Ok(ObjectKind::Type))
        .ok_or_else(|| {
            RuntimeError::TypeError(format!("{name}.__new__() requires a type argument"))
        })
}

fn set_new(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let class = subtype_argument(heap, &call, "set")?;
    Ok(Value::Object(heap.allocate_set_subtype(class, false)?))
}

fn frozen_new(
    heap: &mut Heap,
    base: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let class = subtype_argument(heap, &call, "frozenset")?;
    let base = base.expect("frozenset constructor class");
    if (class == base
        || heap.lookup_type_attr(class, "__init__")? == heap.lookup_type_attr(base, "__init__")?)
        && !call.varkw.is_empty()
    {
        return Err(RuntimeError::TypeError(
            "frozenset() takes no keyword arguments".into(),
        ));
    }
    let values = &call.varargs[1..];
    if values.len() > 1 {
        let name = heap.type_metadata(class)?.name;
        return Err(RuntimeError::TypeError(format!(
            "{name} expected at most 1 argument, got {}",
            values.len()
        )));
    }
    if class == base {
        let mut arguments = CallArgs::default();
        if let Some(source) = values.first() {
            arguments.positional(source.clone());
        }
        return heap.construct_set(true, &arguments)?.get();
    }
    let handle = heap.allocate_set_subtype(class, true)?;
    let _value = heap.root(Value::Object(handle))?;
    if let Some(source) = values.first() {
        heap.consume_set_source(handle, source.clone())?;
    }
    Ok(Value::Object(handle))
}

fn receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected set or frozenset".into()))
}

fn set_init(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "set() takes no keyword arguments".into(),
        ));
    }
    let set = receiver(heap, env)?;
    if call.varargs.len() > 1 {
        let name = heap.type_metadata(heap.type_of(&Value::Object(set))?)?.name;
        return Err(RuntimeError::TypeError(format!(
            "{name} expected at most 1 argument, got {}",
            call.varargs.len()
        )));
    }
    heap.set_clear(set)?;
    if let Some(source) = call.varargs.first() {
        heap.set_update(set, source.clone())?;
    }
    Ok(Value::None)
}

fn one_argument<'a>(call: &'a BoundCall, name: &str) -> RuntimeResult<&'a Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{name} takes no keyword arguments"
        )));
    }
    match call.varargs.as_slice() {
        [value] => Ok(value),
        values => Err(RuntimeError::TypeError(format!(
            "{name} expected one argument, got {}",
            values.len()
        ))),
    }
}

macro_rules! set_methods {
    ($($function:ident $name:literal),* $(,)?) => {$(
        fn $function(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
            let set = receiver(heap, env)?;
            super::run_set_method(heap, set, $name, call)
        }
    )*};
}

set_methods!(
    copy "copy", iter "__iter__", len "__len__", contains "__contains__",
    isdisjoint "isdisjoint", issubset "issubset", issuperset "issuperset",
    union "union", intersection "intersection", difference "difference",
    symmetric_difference "symmetric_difference", add "add", discard "discard",
    remove "remove", pop "pop", clear "clear", update "update",
    difference_update "difference_update", intersection_update "intersection_update",
    symmetric_difference_update "symmetric_difference_update",
);

macro_rules! comparison_methods {
    ($($function:ident $name:literal $operation:ident),* $(,)?) => {$(
        fn $function(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
            let set = receiver(heap, env)?;
            let other = one_argument(&call, $name)?;
            heap.compare_set_members(set, other, Comparison::$operation)
        }
    )*};
}

comparison_methods!(
    equal "__eq__" Equal, not_equal "__ne__" NotEqual,
    less "__lt__" Less, less_equal "__le__" LessEqual,
    greater "__gt__" Greater, greater_equal "__ge__" GreaterEqual,
);

fn operation(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: &BoundCall,
    slot: &str,
    method: &str,
    reflected: bool,
    inplace: bool,
) -> RuntimeResult<Value> {
    let set = receiver(heap, env)?;
    let other = one_argument(call, slot)?;
    let Some(other_handle) = heap.set_operand(other)? else {
        return Ok(Value::NotImplemented);
    };
    if inplace {
        return heap.set_inplace_members(set, method, other.clone());
    }
    if reflected {
        heap.set_operation_in_family(
            other_handle,
            method,
            &[Value::Object(set)],
            heap.set_is_frozen(set)?,
        )
    } else {
        heap.set_operation(set, method, std::slice::from_ref(other))
    }
}

macro_rules! operation_methods {
    ($($function:ident $name:literal $operation:literal $reflected:literal $inplace:literal),* $(,)?) => {$(
        fn $function(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
            operation(heap, env, &call, $name, $operation, $reflected, $inplace)
        }
    )*};
}

operation_methods!(
    or "__or__" "union" false false, ror "__ror__" "union" true false,
    and "__and__" "intersection" false false, rand "__rand__" "intersection" true false,
    sub "__sub__" "difference" false false, rsub "__rsub__" "difference" true false,
    xor "__xor__" "symmetric_difference" false false, rxor "__rxor__" "symmetric_difference" true false,
    ior "__ior__" "union" false true, iand "__iand__" "intersection" false true,
    isub "__isub__" "difference" false true, ixor "__ixor__" "symmetric_difference" false true,
);

const COMMON: &[(&str, NativeCode)] = &[
    ("copy", copy),
    ("__iter__", iter),
    ("__len__", len),
    ("__contains__", contains),
    ("isdisjoint", isdisjoint),
    ("issubset", issubset),
    ("issuperset", issuperset),
    ("union", union),
    ("intersection", intersection),
    ("difference", difference),
    ("symmetric_difference", symmetric_difference),
    ("__eq__", equal),
    ("__ne__", not_equal),
    ("__lt__", less),
    ("__le__", less_equal),
    ("__gt__", greater),
    ("__ge__", greater_equal),
    ("__or__", or),
    ("__ror__", ror),
    ("__and__", and),
    ("__rand__", rand),
    ("__sub__", sub),
    ("__rsub__", rsub),
    ("__xor__", xor),
    ("__rxor__", rxor),
];

const MUTABLE: &[(&str, NativeCode)] = &[
    ("__init__", set_init),
    ("add", add),
    ("discard", discard),
    ("remove", remove),
    ("pop", pop),
    ("clear", clear),
    ("update", update),
    ("difference_update", difference_update),
    ("intersection_update", intersection_update),
    ("symmetric_difference_update", symmetric_difference_update),
    ("__ior__", ior),
    ("__iand__", iand),
    ("__isub__", isub),
    ("__ixor__", ixor),
];
