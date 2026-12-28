//! Actual base object representation/format descriptors over native objects.
use crate::*;
use num_traits::ToPrimitive;
mod reduction;

impl Heap {
    pub(crate) fn initialize_builtin_representation_slot(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        let code = match kind {
            BuiltinType::Dict | BuiltinType::Set | BuiltinType::FrozenSet | BuiltinType::ByteArray | BuiltinType::MappingProxy => container_repr as NativeCode,
            BuiltinType::Int => integer_repr,
            BuiltinType::Bool => boolean_repr,
            BuiltinType::Float => float_repr,
            _ => return Ok(()),
        };
        let descriptor = self.slot_wrapper_descriptor(class, "__repr__", Some("Return repr(self)."), code)?;
        self.set_attr(class, "__repr__", Value::Object(descriptor))
    }

    pub(crate) fn container_repr_is_canonical(&self, value: &Value, kind: ObjectKind) -> RuntimeResult<bool> {
        let builtin = match kind {
            ObjectKind::Dict => BuiltinType::Dict,
            ObjectKind::Set => BuiltinType::Set,
            ObjectKind::FrozenSet => BuiltinType::FrozenSet,
            ObjectKind::MappingProxy => BuiltinType::MappingProxy,
            _ => return Ok(false),
        };
        let Some(canonical) = self.get_attr(self.builtin_type(builtin)?, "__repr__")? else {
            return Ok(false);
        };
        Ok(self.lookup_type_attr(self.type_of(value)?, "__repr__")? == Some(canonical))
    }

    pub(crate) fn install_base_exception_representation_slots(
        &self,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        for (name, code) in [
            ("__str__", base_exception_str as NativeCode),
            ("__repr__", base_exception_repr),
        ] {
            let descriptor = self.slot_wrapper_descriptor(
                class,
                name,
                Some(if name == "__str__" {
                    "Return str(self)."
                } else {
                    "Return repr(self)."
                }),
                code,
            )?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        Ok(())
    }
    pub(crate) fn install_key_error_str_slot(&self, class: ObjectHandle) -> RuntimeResult<()> {
        let descriptor = self.slot_wrapper_descriptor(
            class,
            "__str__",
            Some("Return str(self)."),
            key_error_str,
        )?;
        self.set_attr(class, "__str__", Value::Object(descriptor))
    }
    pub(crate) fn install_object_representation_slots(
        &self,
        object: ObjectHandle,
        typ: ObjectHandle,
    ) -> RuntimeResult<()> {
        for (name, code, doc) in [
            ("__repr__", object_repr as NativeCode, "Return repr(self)."),
            ("__str__", object_str, "Return str(self)."),
        ] {
            let descriptor = self.slot_wrapper_descriptor(object, name, Some(doc), code)?;
            self.set_attr(object, name, Value::Object(descriptor))?;
        }
        let descriptor = self.slot_wrapper_descriptor(object, "__eq__", Some("Return self==value."), object_eq)?;
        self.set_attr(object, "__eq__", Value::Object(descriptor))?;
        let descriptor =
            self.slot_wrapper_descriptor(object, "__ne__", Some("Return self!=value."), object_ne)?;
        self.set_attr(object, "__ne__", Value::Object(descriptor))?;
        let descriptor = self.method_descriptor(
            object,
            "__format__",
            Some("Default object formatter."),
            object_format,
        )?;
        self.set_attr(object, "__format__", Value::Object(descriptor))?;
        let descriptor = self.method_descriptor(
            object,
            "__reduce_ex__",
            Some("Helper for pickle."),
            object_reduce_ex,
        )?;
        self.set_attr(object, "__reduce_ex__", Value::Object(descriptor))?;
        for (name, code) in [("__reduce__", reduction::reduce as NativeCode), ("__getstate__", reduction::getstate)] {
            let descriptor = self.method_descriptor(object, name, Some("Helper for pickle."), code)?;
            self.set_attr(object, name, Value::Object(descriptor))?;
        }
        let descriptor =
            self.slot_wrapper_descriptor(typ, "__repr__", Some("Return repr(self)."), type_repr)?;
        self.set_attr(typ, "__repr__", Value::Object(descriptor))?;
        Ok(())
    }
    pub(crate) fn object_slot_is_canonical(
        &self,
        value: &Value,
        name: &str,
    ) -> RuntimeResult<bool> {
        let Some(class) = self.special_class(value)? else {
            return Ok(false);
        };
        let Some(canonical) = self.get_attr(self.builtin_type(BuiltinType::Object)?, name)? else {
            return Ok(false);
        };
        Ok(self.lookup_type_attr(class, name)? == Some(canonical))
    }
    pub(crate) fn native_comparison_shadows_object_ne(&self, value: &Value) -> RuntimeResult<bool> {
        let Some(class) = self.special_class(value)? else {
            return Ok(false);
        };
        for owner in self.type_mro(class)? {
            // An explicit alias such as OrderedDict.__ne__ = object.__ne__
            // before the native base is a genuine override, not a fallback.
            if self.get_attr(owner, "__ne__")?.is_some() {
                return Ok(false);
            }
            if self.get_attr(owner, "__eq__")?.is_none()
                && self.native_intrinsic_equality_owner(owner)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub(crate) fn native_comparison_shadows_object_eq(&self, value: &Value) -> RuntimeResult<bool> {
        let Some(class) = self.special_class(value)? else { return Ok(false) };
        self.native_equality_before_object(class)
    }
    fn native_equality_before_object(&self, class: ObjectHandle) -> RuntimeResult<bool> {
        for owner in self.type_mro(class)? {
            if self.get_attr(owner, "__eq__")?.is_some() { return Ok(false); }
            if self.native_intrinsic_equality_owner(owner)? { return Ok(true); }
        }
        Ok(false)
    }
    /// Do not turn a formerly absent native value-equality descriptor into
    /// Object's identity descriptor merely because Object now owns that slot.
    pub(crate) fn inherited_object_eq_is_unported_native(
        &self, receiver: &Value, result: &Value,
    ) -> RuntimeResult<bool> {
        let Some(canonical) = self.get_attr(self.builtin_type(BuiltinType::Object)?, "__eq__")? else { return Ok(false) };
        let type_receiver = receiver.object().is_some_and(|h| self.kind(h)==Ok(ObjectKind::Type));
        let canonical_result = if type_receiver {
            *result == canonical
        } else if let Some(h) = result.object().filter(|h| self.kind(*h)==Ok(ObjectKind::MethodWrapper)) {
            Some(self.method_wrapper_info(h)?.descriptor) == canonical.object()
        } else { false };
        if !canonical_result { return Ok(false); }
        let class = if type_receiver { receiver.object().unwrap() } else { self.type_of(receiver)? };
        self.native_equality_before_object(class)
    }
    fn native_intrinsic_equality_owner(&self, class: ObjectHandle) -> RuntimeResult<bool> {
        Ok(self.cached_builtin_kind(class)?.is_some_and(|kind| {
            matches!(
                kind,
                BuiltinType::Bool
                    | BuiltinType::Int
                    | BuiltinType::Float
                    | BuiltinType::Str
                    | BuiltinType::Bytes
                    | BuiltinType::ByteArray
                    | BuiltinType::List
                    | BuiltinType::Tuple
                    | BuiltinType::Dict
                    | BuiltinType::Set
                    | BuiltinType::FrozenSet
                    | BuiltinType::Cell
                    | BuiltinType::Slice
                    | BuiltinType::Range
                    | BuiltinType::GenericAlias
                    | BuiltinType::Union
                    | BuiltinType::StatResult
                    | BuiltinType::SysFlags
                    | BuiltinType::TimeStruct
                    | BuiltinType::Context
                    | BuiltinType::ReferenceType
                    | BuiltinType::MemoryView
            )
        }))
    }
    pub(crate) fn default_object_representation(&self, value: &Value) -> RuntimeResult<String> {
        let Some(handle) = value.object() else {
            return Err(RuntimeError::Unsupported(
                "object.__repr__ of unboxed primitive identities is not implemented",
            ));
        };
        let class = self.type_of(value)?;
        let metadata = self.type_metadata(class)?;
        let module = self
            .get_attr(class, "__module__")?
            .unwrap_or_else(|| Value::from(metadata.module));
        let qualified = self.type_qualname(class)?;
        let prefix = match module {
            Value::Unicode(module) if module.as_ref() != "builtins" => format!("{module}."),
            _ => String::new(),
        };
        let address = self.object_address(handle)?;
        Ok(format!("<{prefix}{qualified} object at 0x{address:x}>"))
    }
    pub(crate) fn native_type_representation(&self, handle: ObjectHandle) -> RuntimeResult<String> {
        if self.kind(handle)? != ObjectKind::Type {
            return Err(RuntimeError::TypeError("expected type".into()));
        }
        let metadata = self.type_metadata(handle)?;
        let module = self
            .get_attr(handle, "__module__")?
            .unwrap_or_else(|| Value::from(metadata.module));
        let qualified = self.type_qualname(handle)?;
        let prefix = match module {
            Value::Unicode(module) if module.as_ref() != "builtins" => format!("{module}."),
            _ => String::new(),
        };
        Ok(format!("<class '{prefix}{qualified}'>"))
    }
}

fn repr_receiver(heap: &Heap, environment: Option<ObjectHandle>, call: &BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError("wrapper __repr__() takes no keyword arguments".into()));
    }
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(format!("expected 0 arguments, got {}", call.varargs.len())));
    }
    heap.native_method_receiver(environment)
}

fn container_repr(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let receiver = repr_receiver(heap, environment, &call)?;
    let handle = receiver.object().ok_or_else(|| RuntimeError::TypeError("expected a native container".into()))?;
    let representation = if heap.kind(handle)? == ObjectKind::Dict {
        crate::ops::dictionary_representation(heap, handle)?
    } else {
        crate::ops::representation(heap, &receiver)?
    };
    Ok(Value::from(representation))
}

fn float_repr(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(&call, "__repr__")?;
    let receiver = heap.native_method_receiver(environment)?;
    let value = heap.native_float(&receiver)?
        .ok_or_else(|| RuntimeError::TypeError("expected a float".into()))?;
    Ok(Value::from(crate::ops::format_float(value)))
}
fn integer_repr(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let receiver = repr_receiver(heap, environment, &call)?;
    let number = heap.native_integer(&receiver)?
        .ok_or_else(|| RuntimeError::TypeError("expected an integer".into()))?;
    Ok(Value::from(number.to_string()))
}

fn boolean_repr(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let Value::Bool(value) = repr_receiver(heap, environment, &call)? else {
        return Err(RuntimeError::TypeError("expected a boolean".into()));
    };
    Ok(Value::from(if value { "True" } else { "False" }))
}
fn no_arguments(call: &BoundCall, name: &str) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "wrapper {name}() takes no keyword arguments"
        )));
    }
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "expected 0 arguments, got {}",
            call.varargs.len()
        )));
    }
    Ok(())
}
fn object_repr(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    no_arguments(&call, "__repr__")?;
    let receiver = heap.native_method_receiver(env)?;
    Ok(Value::from(heap.default_object_representation(&receiver)?))
}
fn object_str(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(&call, "__str__")?;
    let receiver = heap.native_method_receiver(env)?;
    if !heap.object_slot_is_canonical(&receiver, "__repr__")? {
        if let Some(result) = invoke_special(heap, &receiver, "__repr__", &[])? {
            return result.get();
        }
    }
    Ok(Value::from(crate::ops::representation(heap, &receiver)?))
}
fn object_format(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "object.__format__() takes no keyword arguments".into(),
        ));
    }
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "object.__format__() takes exactly one argument ({} given)",
            call.varargs.len()
        )));
    }
    let receiver = heap.native_method_receiver(env)?;
    let Value::Unicode(spec) = &call.varargs[0] else {
        return Err(RuntimeError::TypeError(format!(
            "__format__() argument must be str, not {}",
            heap.type_metadata(heap.type_of(&call.varargs[0])?)?.name
        )));
    };
    if !spec.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "unsupported format string passed to {}.__format__",
            heap.type_metadata(heap.type_of(&receiver)?)?.name
        )));
    }
    crate::formatting::string_result(heap, &receiver)
}
fn type_repr(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(&call, "__repr__")?;
    let receiver = heap.native_method_receiver(env)?;
    Ok(Value::from(
        heap.native_type_representation(
            receiver
                .object()
                .ok_or_else(|| RuntimeError::TypeError("expected type".into()))?,
        )?,
    ))
}
fn base_exception_receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    let receiver = heap.native_method_receiver(env)?;
    let handle = receiver
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected exception".into()))?;
    if heap.kind(handle)? != ObjectKind::Exception {
        return Err(RuntimeError::TypeError("expected exception".into()));
    }
    Ok(handle)
}
fn base_exception_str(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    no_arguments(&call, "__str__")?;
    let receiver = base_exception_receiver(heap, env)?;
    Ok(Value::from(crate::ops::base_exception_representation(
        heap, receiver, false,
    )?))
}
fn base_exception_repr(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    no_arguments(&call, "__repr__")?;
    let receiver = base_exception_receiver(heap, env)?;
    Ok(Value::from(crate::ops::base_exception_representation(
        heap, receiver, true,
    )?))
}
fn key_error_str(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    no_arguments(&call, "__str__")?;
    let receiver = base_exception_receiver(heap, env)?;
    let info = heap.exception_info(receiver)?;
    if info.arguments.len() == 1 {
        return Ok(Value::from(representation_value(heap, &info.arguments[0])?));
    }
    Ok(Value::from(crate::ops::base_exception_representation(
        heap, receiver, false,
    )?))
}

fn object_reduce_ex(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "object.__reduce_ex__() takes no keyword arguments".into(),
        ));
    }
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "object.__reduce_ex__() takes exactly one argument ({} given)",
            call.varargs.len()
        )));
    }
    let receiver = heap.native_method_receiver(env)?;
    let Value::Int(protocol) = native_operator_index(heap, &call.varargs[0])? else {
        unreachable!()
    };
    let protocol = protocol.to_i32().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C int".into())
    })?;
    reduction::reduce_ex(heap, receiver, protocol)
}

fn object_eq(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError("wrapper __eq__() takes no keyword arguments".into()));
    }
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!("expected 1 argument, got {}", call.varargs.len())));
    }
    let receiver = heap.native_method_receiver(env)?;
    let same = crate::compare_values(heap, receiver, call.varargs[0].clone(), Comparison::Is)?;
    Ok(if matches!(same, Value::Bool(true)) { Value::Bool(true) } else { Value::NotImplemented })
}

fn object_ne(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "wrapper __ne__() takes no keyword arguments".into(),
        ));
    }
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "expected 1 argument, got {}",
            call.varargs.len()
        )));
    }
    let receiver = heap.native_method_receiver(env)?;
    let Some(handle) = receiver.object() else {
        return Err(RuntimeError::Unsupported(
            "explicit object.__ne__ on unboxed primitive comparisons is not implemented",
        ));
    };
    let class = heap.special_class(&receiver)?;
    if let Some(class) = class {
        for owner in heap.type_mro(class)? {
            if heap.get_attr(owner, "__eq__")?.is_some() {
                let result = invoke_special(heap, &receiver, "__eq__", &call.varargs)?
                    .expect("checked equality slot")
                    .get()?;
                return if matches!(result, Value::NotImplemented) {
                    Ok(result)
                } else {
                    Ok(Value::Bool(!truthy(heap, &result)?))
                };
            }
            if heap.native_intrinsic_equality_owner(owner)? {
                return Err(RuntimeError::Unsupported(
                    "explicit object.__ne__ for this unported native equality slot is not implemented",
                ));
            }
        }
    }
    Ok(if call.varargs[0].object() == Some(handle) {
        Value::Bool(false)
    } else {
        Value::NotImplemented
    })
}
