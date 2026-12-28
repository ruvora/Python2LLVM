//! Canonical native base allocation/initialization slots. Builtin layouts use
//! their own constructors and can never be allocated as an ordinary Instance.
use crate::{
    BoundCall, BuiltinType, FunctionMetadata, Heap, NativeCode, NativeFunction, ObjectHandle,
    ObjectKind, RuntimeError, RuntimeResult, Signature, Value,
};

fn native_slot(
    heap: &Heap,
    owner: &str,
    name: &str,
    code: NativeCode,
    builtin: bool,
) -> RuntimeResult<ObjectHandle> {
    let function = NativeFunction {
        code,
        environment: None,
        metadata: FunctionMetadata {
            name: name.into(),
            qualname: format!("{owner}.{name}"),
            module: "builtins".into(),
            signature: Signature {
                varargs: Some("args".into()),
                varkw: Some("kwargs".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    };
    if builtin {
        heap.builtin_function(function)
    } else {
        heap.function(function)
    }
}
fn name(heap: &Heap, class: ObjectHandle) -> RuntimeResult<String> {
    let metadata = heap.type_metadata(class)?;
    Ok(
        if heap.cached_builtin_kind(class)?.is_some() && metadata.module != "builtins" {
            format!("{}.{}", metadata.module, metadata.name)
        } else {
            metadata.name
        },
    )
}
fn first_type(heap: &Heap, args: &BoundCall, owner: &str) -> RuntimeResult<ObjectHandle> {
    let Some(value) = args.varargs.first() else {
        return Err(RuntimeError::TypeError(format!(
            "{owner}.__new__(): not enough arguments"
        )));
    };
    match value.object() {
        Some(class) if heap.kind(class)? == ObjectKind::Type => Ok(class),
        _ => Err(RuntimeError::TypeError(format!(
            "{owner}.__new__(X): X is not a type object ({})",
            name(heap, heap.type_of(value)?)?
        ))),
    }
}
fn default_object_slot(heap: &Heap, class: ObjectHandle, slot: &str) -> RuntimeResult<bool> {
    let object = heap.builtin_type(BuiltinType::Object)?;
    let canonical = heap.get_attr(object, slot)?;
    let mro = heap.type_mro(class)?;
    for owner in &mro {
        if let Some(value) = heap.get_attr(*owner, slot)? {
            if Some(value) != canonical {
                return Ok(false);
            }
            // Some intrinsic builtin constructors are not yet exposed as all
            // their Python slot descriptors. Their allocation/initialization
            // still differs from the ordinary object slots.
            if *owner == object {
                for base in &mro {
                    if let Some(kind) = heap.cached_builtin_kind(*base)? {
                        // Generic is a typing base with the ordinary object allocator.
                        if slot == "__new__"
                            && !matches!(kind, BuiltinType::Object | BuiltinType::Generic)
                        {
                            return Ok(false);
                        }
                        if slot == "__init__"
                            && matches!(
                                kind,
                                BuiltinType::List
                                    | BuiltinType::Set
                                    | BuiltinType::Dict
                                    | BuiltinType::Module
                                    | BuiltinType::ClassMethod
                                    | BuiltinType::StaticMethod
                                    | BuiltinType::Property
                                    | BuiltinType::Super
                                    | BuiltinType::Type
                                    | BuiltinType::BaseException
                            )
                        {
                            return Ok(false);
                        }
                    }
                }
            }
            return Ok(true);
        }
    }
    Ok(false)
}

impl Heap {
    pub(crate) fn reject_object_attribute_mutation(
        &self,
        _handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<()> {
        if name == "__class__" {
            return Err(RuntimeError::TypeError(
                "__class__ assignment only supported for mutable types or ModuleType subclasses"
                    .into(),
            ));
        }
        let object = self.builtin_type(BuiltinType::Object)?;
        if self.lookup_type_attr(object, name)?.is_some() {
            let error = self.builtin_exception(
                BuiltinType::AttributeError,
                vec![Value::from(format!(
                    "'object' object attribute '{name}' is read-only"
                ))],
                None,
            )?;
            return Err(self.raise(error)?);
        }
        let error = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(format!("'object' object has no attribute '{name}' and no __dict__ for setting new attributes"))],
            None,
        )?;
        Err(self.raise(error)?)
    }
    pub(crate) fn install_object_bootstrap(
        &self,
        object: ObjectHandle,
        typ: ObjectHandle,
    ) -> RuntimeResult<()> {
        let new = native_slot(self, "object", "__new__", object_new, true)?;
        let init = native_slot(self, "object", "__init__", object_init, false)?;
        let subclass = native_slot(
            self,
            "object",
            "__init_subclass__",
            object_init_subclass,
            false,
        )?;
        let subclass = self.class_method(subclass)?;
        self.set_attr(object, "__new__", Value::Object(new))?;
        self.set_attr(object, "__init__", Value::Object(init))?;
        self.set_attr(object, "__init_subclass__", Value::Object(subclass))?;
        let init = native_slot(self, "type", "__init__", type_init, false)?;
        self.set_attr(typ, "__init__", Value::Object(init))?;
        self.install_attribute_bootstrap(object, typ)?;
        self.install_object_representation_slots(object,typ)?;
        self.install_abc_type_slots(object,typ)?;
        Ok(())
    }
    pub(crate) fn install_base_exception_bootstrap(
        &self,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        let new = native_slot(self, "BaseException", "__new__", base_exception_new, true)?;
        let init = native_slot(
            self,
            "BaseException",
            "__init__",
            base_exception_init,
            false,
        )?;
        self.set_attr(class, "__new__", Value::Object(new))?;
        self.set_attr(class, "__init__", Value::Object(init))?;
        self.install_base_exception_representation_slots(class)?;
        self.install_base_exception_note_method(class)?;
        Ok(())
    }
    pub(crate) fn install_stop_iteration_bootstrap(
        &self,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        let init = native_slot(
            self,
            "StopIteration",
            "__init__",
            stop_iteration_init,
            false,
        )?;
        self.set_attr(class, "__init__", Value::Object(init))
    }
    pub(crate) fn is_default_object_new(&self, value: &Value) -> RuntimeResult<bool> {
        Ok(self
            .get_attr(self.builtin_type(BuiltinType::Object)?, "__new__")?
            .as_ref()
            == Some(value))
    }
}

fn object_new(
    heap: &mut Heap,
    _env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let class = first_type(heap, &args, "object")?;
    let _class = heap.root(Value::Object(class))?;
    // Test actual cached identities, never spelling. Every native layout,
    // including a user subtype of one, requires that layout's allocator.
    for base in heap.type_mro(class)? {
        if let Some(kind) = heap.cached_builtin_kind(base)? {
            if kind != BuiltinType::Object && kind != BuiltinType::Generic {
                let class_name = name(heap, class)?;
                return Err(RuntimeError::TypeError(format!(
                    "object.__new__({class_name}) is not safe, use {class_name}.__new__()"
                )));
            }
        }
    }
    let excess = args.varargs.len() > 1 || !args.varkw.is_empty();
    if excess {
        if !default_object_slot(heap, class, "__new__")? {
            return Err(RuntimeError::TypeError(
                "object.__new__() takes exactly one argument (the type to instantiate)".into(),
            ));
        }
        if default_object_slot(heap, class, "__init__")? {
            return Err(RuntimeError::TypeError(format!(
                "{}() takes no arguments",
                name(heap, class)?
            )));
        }
    }
    heap.ensure_concrete_class(class)?;
    Ok(Value::Object(heap.instance(class)?))
}
fn object_init(
    heap: &mut Heap,
    _env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let Some(value) = args.varargs.first() else {
        return Err(RuntimeError::TypeError(
            "descriptor '__init__' of 'object' object needs an argument".into(),
        ));
    };
    if args.varargs.len() > 1 || !args.varkw.is_empty() {
        let class = heap.type_of(value)?;
        if !default_object_slot(heap, class, "__init__")? {
            return Err(RuntimeError::TypeError(
                "object.__init__() takes exactly one argument (the instance to initialize)".into(),
            ));
        }
        if default_object_slot(heap, class, "__new__")? {
            return Err(RuntimeError::TypeError(format!(
                "{}.__init__() takes exactly one argument (the instance to initialize)",
                name(heap, class)?
            )));
        }
    }
    Ok(Value::None)
}
fn object_init_subclass(
    heap: &mut Heap,
    _env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let class = args
        .varargs
        .first()
        .and_then(Value::object)
        .ok_or_else(|| RuntimeError::TypeError("__init_subclass__ requires a type".into()))?;
    if heap.kind(class)? != ObjectKind::Type {
        return Err(RuntimeError::TypeError(
            "__init_subclass__ requires a type".into(),
        ));
    }
    let class_name = name(heap, class)?;
    if !args.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{class_name}.__init_subclass__() takes no keyword arguments"
        )));
    }
    if args.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "{class_name}.__init_subclass__() takes no arguments ({} given)",
            args.varargs.len() - 1
        )));
    }
    Ok(Value::None)
}
fn type_init(heap: &mut Heap, _env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    let value = args.varargs.first().ok_or_else(|| {
        RuntimeError::TypeError("descriptor '__init__' of 'type' object needs an argument".into())
    })?;
    if !matches!(value,Value::Object(class)if heap.kind(*class)?==ObjectKind::Type) {
        return Err(RuntimeError::TypeError(format!(
            "descriptor '__init__' requires a 'type' object but received a '{}'",
            name(heap, heap.type_of(value)?)?
        )));
    }
    let count = args.varargs.len() - 1;
    if count != 1 && count != 3 {
        return Err(RuntimeError::TypeError(
            "type.__init__() takes 1 or 3 arguments".into(),
        ));
    }
    if count == 1 && !args.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "type.__init__() takes no keyword arguments".into(),
        ));
    }
    Ok(Value::None)
}
fn base_exception_new(
    heap: &mut Heap,
    _env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let class = first_type(heap, &args, "BaseException")?;
    if !heap.is_subclass(class, heap.builtin_type(BuiltinType::BaseException)?)? {
        let class_name = name(heap, class)?;
        return Err(RuntimeError::TypeError(format!(
            "BaseException.__new__({class_name}): {class_name} is not a subtype of BaseException"
        )));
    }
    if let Some(os_error) = heap.cached_builtin_type(BuiltinType::OSError)? {
        if heap.is_subclass(class, os_error)? {
            return Err(RuntimeError::TypeError(format!(
                "BaseException.__new__({}) is not safe, use {}.__new__()",
                name(heap, class)?,
                name(heap, class)?
            )));
        }
    }
    if let Some(group)=heap.cached_builtin_type(BuiltinType::BaseExceptionGroup)?{if heap.is_subclass(class,group)?{return Err(RuntimeError::TypeError(format!("BaseException.__new__({0}) is not safe, use {0}.__new__()",name(heap,class)?)));}}
    let arguments = args.varargs.into_iter().skip(1).collect();
    let handle = if heap.is_import_error_class(class)? {
        heap.typed_exception(class, arguments, None)?
    } else {
        heap.exception_of(class, arguments, None)?
    };
    if let Some(stop) = heap.cached_builtin_type(BuiltinType::StopIteration)? {
        if heap.is_subclass(class, stop)? {
            heap.set_stop_iteration_value(handle, Value::None)?;
        }
    }
    Ok(Value::Object(handle))
}
fn base_exception_initialize(heap: &Heap, args: BoundCall, stop: bool) -> RuntimeResult<Value> {
    let value = args.varargs.first().ok_or_else(|| {
        RuntimeError::TypeError(
            "descriptor '__init__' of 'BaseException' object needs an argument".into(),
        )
    })?;
    let exception = match value.object() {
        Some(handle) if heap.kind(handle)? == ObjectKind::Exception => handle,
        _ => {
            return Err(RuntimeError::TypeError(format!(
                "descriptor '__init__' requires a 'BaseException' object but received a '{}'",
                name(heap, heap.type_of(value)?)?
            )));
        }
    };
    let class = heap
        .exception_info(exception)?
        .class
        .ok_or(RuntimeError::Unsupported(
            "unclassified host exceptions have no Python initializer",
        ))?;
    if stop && !heap.is_subclass(class, heap.builtin_type(BuiltinType::StopIteration)?)? {
        return Err(RuntimeError::TypeError(
            "descriptor '__init__' requires a 'StopIteration' object".into(),
        ));
    }
    if !args.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{}() takes no keyword arguments",
            name(heap, class)?
        )));
    }
    let arguments = args.varargs.into_iter().skip(1).collect::<Vec<_>>();
    let value = arguments.first().cloned().unwrap_or(Value::None);
    let tuple = heap.tuple(arguments)?;
    heap.set_exception_arguments_tuple(exception, tuple)?;
    if stop {
        heap.set_stop_iteration_value(exception, value)?;
    }
    Ok(Value::None)
}
fn base_exception_init(
    heap: &mut Heap,
    _env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    base_exception_initialize(heap, args, false)
}
fn stop_iteration_init(
    heap: &mut Heap,
    _env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    base_exception_initialize(heap, args, true)
}
