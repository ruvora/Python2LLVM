//! Native cooperative MRO lookup. No fixed parent or copied receiver state.
use crate::{
    Argument, BoundCall, BuiltinType, CallArgs, FunctionMetadata, Heap, NativeCode, NativeFunction,
    ObjectHandle, ObjectKind, RootGuard, RuntimeError, RuntimeResult, Signature, Value,
};

#[derive(Clone, Debug)]
pub struct SuperInfo {
    pub thisclass: ObjectHandle,
    pub receiver: Option<Value>,
    pub selfclass: Option<ObjectHandle>,
}
impl SuperInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        std::iter::once(Value::Object(self.thisclass))
            .chain(self.receiver.iter().cloned())
            .chain(self.selfclass.map(Value::Object))
            .collect()
    }
}

fn type_name(heap: &Heap, class: ObjectHandle) -> RuntimeResult<String> {
    // super's C-level diagnostics/repr use tp_name, not qualified Python repr.
    Ok(heap.type_metadata(class)?.name)
}
fn zero_arguments(heap: &Heap) -> RuntimeResult<(ObjectHandle, Value)> {
    let frame = match heap.get_frame(0) {
        Ok(frame) => frame,
        Err(RuntimeError::ValueError(_)) => {
            return Err(RuntimeError::RuntimeError(
                "super(): no current frame".into(),
            ));
        }
        Err(error) => return Err(error),
    };
    let info = heap.frame_info(frame.get()?.object().unwrap())?;
    let code = heap.code_info(info.code)?;
    if code.argcount == 0 {
        return Err(RuntimeError::RuntimeError("super(): no arguments".into()));
    }
    let first = code.varnames.first().ok_or(RuntimeError::Unsupported(
        "source frame has no first argument metadata",
    ))?;
    let key = Value::from(first.clone());
    let receiver = match heap.kind(info.locals)? {
        ObjectKind::LocalsStorage => heap.locals_get(info.locals, &key)?,
        ObjectKind::Dict => heap.dict_get(info.locals, &key)?,
        _ => {
            return Err(RuntimeError::Unsupported(
                "this super frame locals backend is not implemented",
            ));
        }
    }
    .ok_or_else(|| RuntimeError::RuntimeError("super(): arg[0] deleted".into()))?;
    if !code.freevars.iter().any(|name| name == "__class__") {
        return Err(RuntimeError::RuntimeError(
            "super(): __class__ cell not found".into(),
        ));
    }
    if heap.kind(info.locals)? != ObjectKind::LocalsStorage {
        return Err(RuntimeError::RuntimeError(
            "super(): bad __class__ cell".into(),
        ));
    }
    let cell = match heap.locals_free_cell(info.locals, "__class__") {
        Ok(cell) => cell,
        Err(RuntimeError::NameError(_)) => {
            return Err(RuntimeError::RuntimeError(
                "super(): bad __class__ cell".into(),
            ));
        }
        Err(error) => return Err(error),
    };
    let class = heap
        .cell_get(cell)?
        .ok_or_else(|| RuntimeError::RuntimeError("super(): empty __class__ cell".into()))?;
    let handle = match class.object() {
        Some(handle) if heap.kind(handle)? == ObjectKind::Type => handle,
        _ => {
            return Err(RuntimeError::RuntimeError(format!(
                "super(): __class__ is not a type ({})",
                type_name(heap, heap.type_of(&class)?)?
            )));
        }
    };
    Ok((handle, receiver))
}

fn checked_receiver(
    heap: &Heap,
    class: ObjectHandle,
    receiver: &Value,
) -> RuntimeResult<ObjectHandle> {
    let _roots = [
        heap.root(Value::Object(class))?,
        heap.root(receiver.clone())?,
    ];
    if let Some(handle) = receiver.object() {
        if heap.kind(handle)? == ObjectKind::Type && heap.is_subclass(handle, class)? {
            return Ok(handle);
        }
    }
    let actual = heap.type_of(receiver)?;
    if heap.is_subclass(actual, class)? {
        return Ok(actual);
    }
    // A proxy can expose a different __class__ through a data descriptor.
    // Descriptor execution occurs after all arena borrows have been released.
    if matches!(receiver,Value::Object(handle)if matches!(heap.kind(*handle)?,ObjectKind::Instance|ObjectKind::Exception|ObjectKind::Type))
    {
        let mut facade = heap.clone();
        let alternate = match facade.get_attribute(receiver.clone(), "__class__") {
            Ok(value) => Some(value),
            Err(error) if heap.error_matches(&error, BuiltinType::AttributeError)? => {
                if let RuntimeError::Raised(error) = error {
                    heap.clear_exception(error)?;
                }
                None
            }
            Err(error) => return Err(error),
        };
        if let Some(alternate) = alternate {
            if let Some(alternate) = alternate.get()?.object() {
                if heap.kind(alternate)? == ObjectKind::Type
                    && alternate != actual
                    && heap.is_subclass(alternate, class)?
                {
                    return Ok(alternate);
                }
            }
        }
    }
    let is_type = matches!(receiver,Value::Object(handle)if heap.kind(*handle)?==ObjectKind::Type);
    let receiver_name = if is_type {
        type_name(heap, receiver.object().unwrap())?
    } else {
        type_name(heap, actual)?
    };
    Err(RuntimeError::TypeError(format!(
        "super(type, obj): obj ({} {}) is not an instance or subtype of type ({}).",
        if is_type { "type" } else { "instance of" },
        receiver_name,
        type_name(heap, class)?
    )))
}

fn parse_arguments(
    heap: &Heap,
    arguments: &CallArgs,
    initializing: bool,
) -> RuntimeResult<SuperInfo> {
    let _roots = arguments
        .values()
        .map(|value| heap.root(value.clone()))
        .collect::<RuntimeResult<Vec<_>>>()?;
    if arguments
        .arguments
        .iter()
        .any(|value| matches!(value, Argument::Keyword(..)))
    {
        return Err(RuntimeError::TypeError(
            "super() takes no keyword arguments".into(),
        ));
    }
    if arguments.arguments.len() > 2 {
        let count = arguments.arguments.len();
        return Err(RuntimeError::TypeError(if initializing {
            format!("super() takes at most 2 arguments ({count} given)")
        } else {
            format!("super() expected at most 2 arguments, got {count}")
        }));
    }
    let values = arguments
        .arguments
        .iter()
        .map(|value| match value {
            Argument::Positional(value) => value.clone(),
            _ => unreachable!(),
        })
        .collect::<Vec<_>>();
    let (class, receiver) = if values.is_empty() {
        let (class, receiver) = zero_arguments(heap)?;
        (class, Some(receiver))
    } else {
        let class = match values[0].object() {
            Some(class) if heap.kind(class)? == ObjectKind::Type => class,
            _ => {
                return Err(RuntimeError::TypeError(format!(
                    "super() argument 1 must be {}type, not {}",
                    if initializing { "" } else { "a " },
                    type_name(heap, heap.type_of(&values[0])?)?
                )));
            }
        };
        (class, values.get(1).cloned())
    };
    let receiver = receiver.filter(|value| !matches!(value, Value::None));
    let selfclass = receiver
        .as_ref()
        .map(|receiver| checked_receiver(heap, class, receiver))
        .transpose()?;
    Ok(SuperInfo {
        thisclass: class,
        receiver,
        selfclass,
    })
}
fn missing_attribute(heap: &Heap, handle: ObjectHandle, name: &str) -> RuntimeResult<RuntimeError> {
    let error = heap.builtin_exception(
        BuiltinType::AttributeError,
        vec![Value::from(format!(
            "'super' object has no attribute '{name}'"
        ))],
        None,
    )?;
    let _root = heap.root(Value::Object(error))?;
    heap.set_attr(error, "obj", Value::Object(handle))?;
    heap.set_attr(error, "name", Value::from(name))?;
    heap.raise(error)
}

impl Heap {
    pub fn super_representation(&self, handle: ObjectHandle) -> RuntimeResult<String> {
        let info = self.super_info(handle)?;
        let name = type_name(self, info.thisclass)?;
        Ok(match info.selfclass {
            Some(class) => format!(
                "<super: <class '{name}'>, <{} object>>",
                type_name(self, class)?
            ),
            None => format!("<super: <class '{name}'>, NULL>"),
        })
    }
    pub fn construct_super(&self, arguments: &CallArgs) -> RuntimeResult<RootGuard> {
        let info = parse_arguments(self, arguments, false)?;
        let handle = self.allocate_super(info)?;
        self.root(Value::Object(handle))
    }
    pub fn super_bind(
        &self,
        handle: ObjectHandle,
        instance: Option<Value>,
    ) -> RuntimeResult<RootGuard> {
        let _root = self.root(Value::Object(handle))?;
        let info = self.super_info(handle)?;
        let Some(instance) = instance.filter(|value| !matches!(value, Value::None)) else {
            return self.root(Value::Object(handle));
        };
        let _instance = self.root(instance.clone())?;
        if info.receiver.is_some() {
            return self.root(Value::Object(handle));
        }
        let selfclass = checked_receiver(self, info.thisclass, &instance)?;
        let handle = self.allocate_super(SuperInfo {
            thisclass: info.thisclass,
            receiver: Some(instance),
            selfclass: Some(selfclass),
        })?;
        self.root(Value::Object(handle))
    }
    pub fn super_attribute(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let _root = self.root(Value::Object(handle))?;
        let info = self.super_info(handle)?;
        let class = self.builtin_type(BuiltinType::Super)?;
        if name == "__class__" {
            return self.root(Value::Object(class));
        }
        if let Some(selfclass) = info.selfclass {
            let mro = self.type_mro(selfclass)?;
            if let Some(index) = mro.iter().position(|class| *class == info.thisclass) {
                for base in &mro[index + 1..] {
                    if let Some(value) = self.get_attr(*base, name)? {
                        let receiver = info
                            .receiver
                            .clone()
                            .filter(|value| *value != Value::Object(selfclass));
                        return self.descriptor_get(value, receiver, selfclass);
                    }
                }
            }
        }
        let value = match name {
            "__thisclass__" => Some(Value::Object(info.thisclass)),
            "__self__" => Some(info.receiver.unwrap_or(Value::None)),
            "__self_class__" => Some(info.selfclass.map(Value::Object).unwrap_or(Value::None)),
            _ => None,
        };
        if let Some(value) = value {
            return self.root(value);
        }
        if let Some(value) = self.lookup_type_attr(class, name)? {
            return self.descriptor_get(value, Some(Value::Object(handle)), class);
        }
        Err(missing_attribute(self, handle, name)?)
    }
    pub(crate) fn set_super_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
        _value: Value,
    ) -> RuntimeResult<()> {
        self.super_info(handle)?;
        if matches!(name, "__thisclass__" | "__self__" | "__self_class__") {
            let error = self.builtin_exception(
                BuiltinType::AttributeError,
                vec![Value::from("readonly attribute")],
                None,
            )?;
            return Err(self.raise(error)?);
        }
        if name == "__class__" {
            return Err(RuntimeError::Unsupported(
                "super class/layout mutation is not implemented",
            ));
        }
        Err(missing_attribute(self, handle, name)?)
    }
    pub(crate) fn install_super_protocol(&self, class: ObjectHandle) -> RuntimeResult<()> {
        for (name, code) in [
            ("__get__", super_get as NativeCode),
            ("__init__", super_init),
        ] {
            let function = self.function(NativeFunction {
                code,
                environment: None,
                metadata: FunctionMetadata {
                    name: name.into(),
                    qualname: format!("super.{name}"),
                    module: "builtins".into(),
                    signature: Signature {
                        varargs: Some("args".into()),
                        varkw: Some("kwargs".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })?;
            self.set_attr(class, name, Value::Object(function))?;
        }
        Ok(())
    }
}
fn super_get(
    heap: &mut Heap,
    _env: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    if !arguments.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "super.__get__() takes no keyword arguments".into(),
        ));
    }
    if arguments.varargs.len() < 2 {
        return Err(RuntimeError::TypeError(format!(
            "__get__ expected at least 1 argument, got {}",
            arguments.varargs.len().saturating_sub(1)
        )));
    }
    if arguments.varargs.len() > 3 {
        return Err(RuntimeError::TypeError(format!(
            "__get__ expected at most 2 arguments, got {}",
            arguments.varargs.len() - 1
        )));
    }
    let handle = arguments.varargs[0].object().ok_or_else(|| {
        RuntimeError::TypeError("super descriptor requires a super object".into())
    })?;
    heap.super_bind(handle, Some(arguments.varargs[1].clone()))?
        .get()
}
fn super_init(
    heap: &mut Heap,
    _env: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    let Some(handle) = arguments.varargs.first().and_then(Value::object) else {
        return Err(RuntimeError::TypeError(
            "super.__init__ requires a super object".into(),
        ));
    };
    let args = CallArgs {
        arguments: arguments
            .varargs
            .iter()
            .skip(1)
            .cloned()
            .map(Argument::Positional)
            .chain(
                arguments
                    .varkw
                    .into_iter()
                    .map(|(name, value)| Argument::Keyword(name, value)),
            )
            .collect(),
    };
    let info = parse_arguments(heap, &args, true)?;
    heap.replace_super_info(handle, info)?;
    Ok(Value::None)
}
