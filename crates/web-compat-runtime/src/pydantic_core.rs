//! Native entry point for the pinned pydantic-core ABI. The surrounding
//! `pydantic_core` package remains original Python compiled ahead of time.
mod errors;
mod json;
mod model;
mod model_collections;
mod model_decimal;
mod model_graph;
mod schema;
mod schema_gather;
mod schema_serialization;
mod timezone;
mod url;
mod validator_callbacks;

use crate::*;
use std::rc::Rc;

const MODULE: &str = "pydantic_core._pydantic_core";

#[derive(Debug)]
pub(crate) enum PydanticObject {
    Schema(Rc<schema::CompiledSchema>),
    Some(Value),
    ArgsKwargs {
        args: Value,
        kwargs: Value,
    },
    Url(Rc<url::UrlValue>),
    TzInfo(i32),
    ValidationInfo(validator_callbacks::ValidationInfo),
    ValidatorCallable(Rc<validator_callbacks::WrapHandler>),
    SerializationInfo {
        options: schema::SerializationOptions,
        field_name: Option<String>,
    },
}

impl PydanticObject {
    pub(crate) fn edges(&self) -> Vec<Value> {
        match self {
            Self::Schema(schema) => schema.edges(),
            Self::Some(value) => vec![value.clone()],
            Self::ArgsKwargs { args, kwargs } => vec![args.clone(), kwargs.clone()],
            Self::ValidationInfo(info) => info.scope.edges().into(),
            Self::ValidatorCallable(handler) => handler.edges(),
            Self::Url(_) | Self::TzInfo(_) | Self::SerializationInfo { .. } => Vec::new(),
        }
    }
}

fn native_function(
    heap: &Heap,
    environment: ObjectHandle,
    name: &str,
    code: NativeCode,
) -> RuntimeResult<ObjectHandle> {
    heap.builtin_function(NativeFunction {
        code,
        environment: Some(environment),
        metadata: FunctionMetadata {
            name: name.into(),
            qualname: name.into(),
            module: heap.module_name(environment)?,
            signature: Signature {
                varargs: Some("args".into()),
                varkw: Some("kwargs".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })
}

fn class(
    heap: &Heap,
    module: ObjectHandle,
    name: &str,
    base: BuiltinType,
    constructor: Option<NativeCode>,
) -> RuntimeResult<ObjectHandle> {
    let base_type = heap.builtin_type(base)?;
    let module_name = heap.module_name(module)?;
    let type_module = if module_name == "_pydantic_core._schema_gather" {
        format!("pydantic_core.{module_name}")
    } else {
        module_name
    };
    let class = heap.type_object(TypeMetadata {
        name: name.into(),
        module: type_module.clone(),
        bases: vec![base_type],
    })?;
    let _class = heap.root(Value::Object(class))?;
    heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type)?))?;
    heap.set_attr(class, "__module__", Value::from(type_module))?;
    if base == BuiltinType::Object {
        let slots = heap.tuple(Vec::new())?;
        let namespace = heap.dict()?;
        heap.dict_set(namespace, Value::from("__slots__"), Value::Object(slots))?;
        heap.configure_type_slots(class, namespace)?;
    }
    if let Some(code) = constructor {
        let function = native_function(heap, module, "__new__", code)?;
        let static_method = heap.static_method(function)?;
        heap.set_attr(class, "__new__", Value::Object(static_method))?;
    }
    heap.set_attr(module, name, Value::Object(class))?;
    Ok(class)
}

fn install_methods(
    heap: &Heap,
    class: ObjectHandle,
    methods: &[(&str, NativeCode)],
) -> RuntimeResult<()> {
    for (name, code) in methods {
        let method = if name.starts_with("__") && name.ends_with("__") {
            heap.slot_wrapper_descriptor(class, name, None, *code)?
        } else {
            heap.method_descriptor(class, name, None, *code)?
        };
        heap.set_attr(class, *name, Value::Object(method))?;
    }
    Ok(())
}

fn install_getter(
    heap: &Heap,
    class: ObjectHandle,
    name: &str,
    code: NativeCode,
) -> RuntimeResult<()> {
    let descriptor = heap.getset_descriptor(class, name, None, Some(code), None)?;
    heap.set_attr(class, name, Value::Object(descriptor))
}

fn parse_arguments(
    call: &BoundCall,
    function: &str,
    names: &[&str],
    positional: usize,
    required: usize,
) -> RuntimeResult<Vec<Option<Value>>> {
    if call.varargs.len() > positional {
        return Err(RuntimeError::TypeError(format!(
            "{function}() accepts at most {positional} positional arguments"
        )));
    }
    let mut values = vec![None; names.len()];
    for (slot, value) in values.iter_mut().zip(&call.varargs) {
        *slot = Some(value.clone());
    }
    for (name, value) in &call.varkw {
        let index = names.iter().position(|key| key == name).ok_or_else(|| {
            RuntimeError::TypeError(format!(
                "{function}() got an unexpected keyword argument '{name}'"
            ))
        })?;
        if values[index].replace(value.clone()).is_some() {
            return Err(RuntimeError::TypeError(format!(
                "{function}() got multiple values for argument '{name}'"
            )));
        }
    }
    for (index, name) in names.iter().take(required).enumerate() {
        if values[index].is_none() {
            return Err(RuntimeError::TypeError(format!(
                "{function}() missing required argument '{name}'"
            )));
        }
    }
    Ok(values)
}

fn reject_options(
    values: &[Option<Value>],
    supported: fn(usize, &Value) -> bool,
) -> RuntimeResult<()> {
    for (index, value) in values.iter().enumerate() {
        if let Some(value) = value {
            if !supported(index, value) {
                return Err(RuntimeError::Unsupported(
                    "pydantic-core option is not implemented",
                ));
            }
        }
    }
    Ok(())
}

fn constructor_arguments(mut call: BoundCall) -> RuntimeResult<(ObjectHandle, BoundCall)> {
    let class = call
        .varargs
        .first()
        .and_then(Value::object)
        .ok_or_else(|| RuntimeError::TypeError("native __new__ requires a class".into()))?;
    call.varargs.remove(0);
    Ok((class, call))
}

fn allocate(heap: &Heap, class: ObjectHandle, data: PydanticObject) -> RuntimeResult<Value> {
    let object = heap.instance(class)?;
    heap.set_native_instance_payload(object, NativeInstancePayload::Pydantic(Rc::new(data)))?;
    Ok(Value::Object(object))
}

fn receiver(heap: &Heap, environment: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(environment)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("missing pydantic-core receiver".into()))
}

fn payload(heap: &Heap, environment: Option<ObjectHandle>) -> RuntimeResult<Rc<PydanticObject>> {
    let Some(NativeInstancePayload::Pydantic(data)) =
        heap.native_instance_payload(receiver(heap, environment)?)?
    else {
        return Err(RuntimeError::TypeError(
            "expected pydantic-core instance".into(),
        ));
    };
    Ok(data)
}

fn module_export(heap: &Heap, module: ObjectHandle, name: &str) -> RuntimeResult<ObjectHandle> {
    heap.get_attr(module, name)?
        .and_then(|value| value.object())
        .ok_or_else(|| RuntimeError::AttributeMissing {
            object: module,
            name: name.into(),
        })
}

fn new_some(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (class, call) = constructor_arguments(call)?;
    let mut args = parse_arguments(&call, "Some", &["value"], 1, 1)?;
    allocate(
        heap,
        class,
        PydanticObject::Some(args[0].take().expect("required value")),
    )
}

fn some_value(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    match &*payload(heap, env)? {
        PydanticObject::Some(value) => Ok(value.clone()),
        _ => Err(RuntimeError::TypeError("expected Some".into())),
    }
}

fn some_repr(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = some_value(heap, env, call)?;
    let repr = representation_value(heap, &value)?;
    Ok(Value::from(format!("Some({repr})")))
}

fn new_args_kwargs(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let (class, call) = constructor_arguments(call)?;
    let mut values = parse_arguments(&call, "ArgsKwargs", &["args", "kwargs"], 2, 1)?;
    let args = values[0].take().expect("required args");
    if args.object().map(|object| heap.kind(object)).transpose()? != Some(ObjectKind::Tuple) {
        return Err(RuntimeError::TypeError(
            "ArgsKwargs args must be a tuple".into(),
        ));
    }
    let kwargs = match values[1].take().unwrap_or(Value::None) {
        Value::None => Value::None,
        Value::Object(object) if heap.kind(object)? == ObjectKind::Dict => {
            if heap.dict_items(object)?.is_empty() {
                Value::None
            } else {
                Value::Object(object)
            }
        }
        _ => {
            return Err(RuntimeError::TypeError(
                "ArgsKwargs kwargs must be a dictionary or None".into(),
            ));
        }
    };
    allocate(heap, class, PydanticObject::ArgsKwargs { args, kwargs })
}

fn args_value(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    match &*payload(heap, env)? {
        PydanticObject::ArgsKwargs { args, .. } => Ok(args.clone()),
        _ => Err(RuntimeError::TypeError("expected ArgsKwargs".into())),
    }
}

fn kwargs_value(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    match &*payload(heap, env)? {
        PydanticObject::ArgsKwargs { kwargs, .. } => Ok(kwargs.clone()),
        _ => Err(RuntimeError::TypeError("expected ArgsKwargs".into())),
    }
}

fn args_kwargs_repr(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let data = payload(heap, env)?;
    let PydanticObject::ArgsKwargs { args, kwargs } = &*data else {
        return Err(RuntimeError::TypeError("expected ArgsKwargs".into()));
    };
    let args = representation_value(heap, args)?;
    let result = if *kwargs == Value::None {
        format!("ArgsKwargs({args})")
    } else {
        format!(
            "ArgsKwargs({args}, {})",
            representation_value(heap, kwargs)?
        )
    };
    Ok(Value::from(result))
}

fn undefined_new(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let error = heap.builtin_exception(
        BuiltinType::NotImplementedError,
        vec![Value::from(
            "Creating instances of \"UndefinedType\" is not supported",
        )],
        None,
    )?;
    Err(heap.raise(error)?)
}

fn undefined_repr(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from("PydanticUndefined"))
}

fn undefined_copy(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    heap.native_method_receiver(env)
}

fn marker_new(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (class, call) = constructor_arguments(call)?;
    parse_arguments(&call, "exception marker", &[], 0, 0)?;
    Ok(Value::Object(heap.exception_of(class, Vec::new(), None)?))
}

fn marker_str(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let receiver = receiver(heap, env)?;
    let meta = heap.type_metadata(heap.instance_class(receiver)?)?;
    Ok(Value::from(format!("{}()", meta.name)))
}

fn initialize(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment
        .ok_or_else(|| RuntimeError::TypeError("missing pydantic-core module".into()))?;
    heap.set_attr(module, "__version__", Value::from("2.50.5"))?;
    let some = class(heap, module, "Some", BuiltinType::Object, Some(new_some))?;
    install_getter(heap, some, "value", some_value)?;
    install_methods(heap, some, &[("__repr__", some_repr)])?;
    let args = class(
        heap,
        module,
        "ArgsKwargs",
        BuiltinType::Object,
        Some(new_args_kwargs),
    )?;
    install_getter(heap, args, "args", args_value)?;
    install_getter(heap, args, "kwargs", kwargs_value)?;
    install_methods(heap, args, &[("__repr__", args_kwargs_repr)])?;
    let undefined = class(
        heap,
        module,
        "PydanticUndefinedType",
        BuiltinType::Object,
        Some(undefined_new),
    )?;
    let singleton = heap.instance(undefined)?;
    heap.set_attr(module, "PydanticUndefined", Value::Object(singleton))?;
    install_methods(
        heap,
        undefined,
        &[
            ("__repr__", undefined_repr),
            ("__reduce__", undefined_repr),
            ("__copy__", undefined_copy),
            ("__deepcopy__", undefined_copy),
        ],
    )?;
    for name in ["PydanticOmit", "PydanticUseDefault"] {
        let marker = class(heap, module, name, BuiltinType::Exception, Some(marker_new))?;
        install_methods(
            heap,
            marker,
            &[("__str__", marker_str), ("__repr__", marker_str)],
        )?;
    }
    schema::initialize(heap, module)?;
    schema_serialization::initialize(heap, module)?;
    validator_callbacks::initialize(heap, module)?;
    errors::initialize(heap, module)?;
    url::initialize(heap, module)?;
    timezone::initialize(heap, module)?;
    schema_gather::initialize(heap, module)?;
    for (name, code) in [
        ("from_json", json::from_json as NativeCode),
        ("to_json", json::to_json),
        ("to_jsonable_python", json::to_jsonable_python),
    ] {
        let function = native_function(heap, module, name, code)?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    Ok(Value::None)
}

impl Heap {
    /// Registered by AOT code only when the matching extension is selected in
    /// the pinned package inventory. No shared-library loader is involved.
    pub fn register_pydantic_core_module(&self) -> RuntimeResult<()> {
        self.register_module(
            ModuleSpec {
                name: MODULE.into(),
                filename: None,
                package: "pydantic_core".into(),
                search_paths: None,
            },
            initialize,
        )
    }
}
