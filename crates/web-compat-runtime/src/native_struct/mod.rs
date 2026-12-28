//! Native `_struct` imports and compiled Struct objects on Linux and Windows.
#![cfg(any(target_os = "linux", windows))]

use crate::{
    Argument, BoundCall, BuiltinType, CallArgs, FunctionMetadata, Heap, ModuleSpec, NativeCode,
    NativeFunction, ObjectHandle, ObjectKind, Parameter, ParameterKind, RuntimeError,
    RuntimeResult, Signature, TypeMetadata, Value, heap::slots::NativeSlotLayout, invoke_special,
    modules::RegisteredModule, platform::fds::readable_bytes, representation_value, truthy,
};
use num_bigint::BigInt;
use std::rc::Rc;

#[path = "engine.rs"]
mod engine;

const MODULE: &str = "_struct";
const ERROR_TYPE: &str = "struct.error";
const STORAGE_SLOT: usize = 0;
const CACHE_CAPACITY: usize = 100;

pub(crate) fn definition() -> RegisteredModule {
    RegisteredModule::Native {
        spec: ModuleSpec {
            name: MODULE.into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize,
        provenance: Default::default(),
    }
}

fn struct_error(heap: &Heap, message: String) -> RuntimeResult<RuntimeError> {
    let class = heap.cached_native_class(ERROR_TYPE)?
        .ok_or_else(|| RuntimeError::RuntimeError("struct.error is unavailable".into()))?;
    let error = heap.exception_of(class, vec![Value::from(message)], None)?;
    heap.raise(error)
}

fn engine_error(heap: &Heap, error: engine::Error) -> RuntimeError {
    match error {
        engine::Error::UnsupportedCode(_) => RuntimeError::Unsupported(
            "struct half and complex floating-point formats are unavailable",
        ),
        engine::Error::Allocation => RuntimeError::Unsupported("struct allocation exceeds native memory"),
        engine::Error::InvalidLayout => RuntimeError::RuntimeError(error.to_string()),
        engine::Error::FloatOverflow => RuntimeError::OverflowError(error.to_string()),
        _ => struct_error(heap, error.to_string()).unwrap_or_else(|error| error),
    }
}

fn argument<'a>(call: &'a BoundCall, name: &str) -> &'a Value {
    call.get(name).expect("bound struct parameter")
}

fn ascii_error(heap: &mut Heap, text: Rc<str>, start: usize, end: usize) -> RuntimeResult<RuntimeError> {
    if heap.cached_native_class("UnicodeEncodeError")?.is_none() {
        heap.import_module("_codecs")?;
    }
    let class = heap.cached_native_class("UnicodeEncodeError")?
        .ok_or_else(|| RuntimeError::Unsupported("UnicodeEncodeError is unavailable"))?;
    let args = CallArgs {
        arguments: [
            Value::from("ascii"),
            Value::Unicode(text),
            Value::Int(BigInt::from(start)),
            Value::Int(BigInt::from(end)),
            Value::from("ordinal not in range(128)"),
        ].into_iter().map(Argument::Positional).collect(),
    };
    let instance = heap.call(class, args)?;
    let error = instance.get()?.object().expect("UnicodeEncodeError exception object");
    heap.raise(error)
}

fn format_bytes(heap: &mut Heap, value: &Value) -> RuntimeResult<Rc<[u8]>> {
    if let Some(bytes) = heap.native_bytes(value)? {
        return Ok(bytes);
    }
    if let Some(text) = heap.native_unicode(value)? {
        if text.is_ascii() {
            return Ok(Rc::from(text.as_bytes()));
        }
        let start = text.chars().take_while(|ch| ch.is_ascii()).count();
        let end = start + text.chars().skip(start).take_while(|ch| !ch.is_ascii()).count();
        return Err(ascii_error(heap, text, start, end)?);
    }
    Err(RuntimeError::TypeError(format!(
        "Struct() argument 1 must be a str or bytes object, not {}",
        heap.type_metadata(heap.type_of(value)?)?.name,
    )))
}

fn compile_layout(heap: &Heap, format: &[u8]) -> RuntimeResult<Value> {
    let layout = engine::Format::parse(format).and_then(|format| format.store_layout())
        .map_err(|error| engine_error(heap, error))?;
    Ok(Value::from(layout))
}

fn read_layout(heap: &Heap, layout: &Value) -> RuntimeResult<engine::Format> {
    let Value::Bytes(layout) = layout else {
        return Err(engine_error(heap, engine::Error::InvalidLayout));
    };
    engine::Format::restore_layout(layout).map_err(|error| engine_error(heap, error))
}

fn clear(heap: &Heap, cache: ObjectHandle) -> RuntimeResult<()> {
    for (key, _) in heap.dict_items(cache)? {
        heap.dict_remove(cache, &key)?;
    }
    Ok(())
}

fn cached_layout(heap: &mut Heap, cache: ObjectHandle, source: &Value) -> RuntimeResult<engine::Format> {
    let format = format_bytes(heap, source)?;
    let key = Value::Bytes(format.clone());
    if let Some(layout) = heap.dict_get(cache, &key)? {
        return read_layout(heap, &layout);
    }
    let layout = compile_layout(heap, &format)?;
    let plan = read_layout(heap, &layout)?;
    if heap.dict_len(cache)? >= CACHE_CAPACITY {
        clear(heap, cache)?;
    }
    heap.dict_set(cache, key, layout)?;
    Ok(plan)
}

fn integer(heap: &Heap, value: &Value) -> RuntimeResult<Option<BigInt>> {
    if let Some(value) = heap.native_integer(value)? {
        return Ok(Some(value));
    }
    let Some(index) = invoke_special(heap, value, "__index__", &[])? else {
        return Ok(None);
    };
    let index = index.get()?;
    if let Some(value) = heap.native_integer(&index)? {
        return Ok(Some(value));
    }
    let name = heap.type_metadata(heap.type_of(&index)?)?.name;
    Err(RuntimeError::TypeError(format!("__index__ returned non-int (type {name})")))
}

fn float_value(heap: &Heap, value: &Value) -> RuntimeResult<engine::Value> {
    use engine::Value as Item;
    match value {
        Value::Float(value) => return Ok(Item::Float(*value)),
        Value::Int(value) => return Ok(Item::Integer(value.clone())),
        Value::Bool(value) => return Ok(Item::Bool(*value)),
        _ => {}
    }
    let bad_float = || engine_error(heap, engine::Error::ExpectedFloat);
    if let Some(result) = invoke_special(heap, value, "__float__", &[]).map_err(|_| bad_float())? {
        return match result.get()? {
            Value::Float(value) => Ok(Item::Float(value)),
            _ => Err(bad_float()),
        };
    }
    integer(heap, value).map_err(|_| bad_float())?.map(Item::Integer).ok_or_else(bad_float)
}

fn pack_item(heap: &Heap, value: &Value, code: u8) -> RuntimeResult<engine::Value> {
    use engine::Value as Item;
    match code {
        b'?' => return Ok(Item::Bool(truthy(heap, value)?)),
        b'f' | b'd' => return float_value(heap, value),
        b'c' | b's' | b'p' => {
            if let Some(bytes) = heap.native_bytes(value)? {
                return Ok(Item::Bytes(bytes.to_vec()));
            }
            if code == b'c' {
                return Err(engine_error(heap, engine::Error::ExpectedSingleByte));
            }
            if let Some(handle) = value.object()
                && heap.kind(handle)? == ObjectKind::ByteArray
            {
                return heap.bytearray_data(handle, |bytes| Item::Bytes(bytes.to_vec()));
            }
            return Err(engine_error(heap, engine::Error::ExpectedBytes(code)));
        }
        _ => {}
    }
    integer(heap, value)?.map(Item::Integer)
        .ok_or_else(|| engine_error(heap, engine::Error::ExpectedInteger))
}

fn pack_value(heap: &Heap, plan: &engine::Format, values: &[Value]) -> RuntimeResult<Value> {
    plan.pack_with(values.len(), |index, code| pack_item(heap, &values[index], code),
        |error| engine_error(heap, error)).map(Value::from)
}

fn unpack_value(heap: &Heap, plan: &engine::Format, buffer: &Value) -> RuntimeResult<Value> {
    let bytes = readable_bytes(heap, buffer)?;
    let values = plan.unpack(&bytes).map_err(|error| engine_error(heap, error))?;
    let values = values.into_iter().map(|value| match value {
        engine::Value::Integer(value) => Value::Int(value),
        engine::Value::Float(value) => Value::Float(value),
        engine::Value::Bool(value) => Value::Bool(value),
        engine::Value::Bytes(value) => Value::from(value),
    }).collect();
    Ok(Value::Object(heap.tuple(values)?))
}

fn receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(env)?.object()
        .ok_or_else(|| RuntimeError::TypeError("expected a Struct instance".into()))
}

fn storage(heap: &Heap, instance: ObjectHandle) -> RuntimeResult<Option<[Value; 2]>> {
    let Some(value) = heap.instance_slot_value(instance, STORAGE_SLOT)? else {
        return Ok(None);
    };
    let tuple = value.object().ok_or_else(|| engine_error(heap, engine::Error::InvalidLayout))?;
    heap.tuple_items(tuple)?.try_into().map(Some)
        .map_err(|_| engine_error(heap, engine::Error::InvalidLayout))
}

fn initialized(heap: &Heap, instance: ObjectHandle) -> RuntimeResult<[Value; 2]> {
    storage(heap, instance)?.ok_or_else(|| RuntimeError::RuntimeError("Struct object is not initialized".into()))
}

fn method_arguments(call: BoundCall, parameters: Vec<Parameter>) -> RuntimeResult<BoundCall> {
    let arguments = CallArgs {
        arguments: call.varargs.into_iter().map(Argument::Positional)
            .chain(call.varkw.into_iter().map(|(name, value)| Argument::Keyword(name, value)))
            .collect(),
    };
    Ok(Signature { parameters, ..Default::default() }.bind(&arguments)?)
}

fn struct_init(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let instance = receiver(heap, env)?;
    let call = method_arguments(call, vec![Parameter::required("format", ParameterKind::PositionalOrKeyword)])?;
    let format = format_bytes(heap, argument(&call, "format"))?;
    let layout = compile_layout(heap, &format)?;
    let format = std::str::from_utf8(&format).map_err(|_| engine_error(heap, engine::Error::InvalidLayout))?;
    let tuple = heap.root(Value::Object(heap.tuple(vec![Value::from(format), layout])?))?;
    heap.store_instance_slot_value(instance, STORAGE_SLOT, Some(tuple.get()?))?;
    Ok(Value::None)
}

fn struct_format(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let [format, _] = initialized(heap, receiver(heap, env)?)?;
    Ok(format)
}

fn struct_size(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    if let Some([_, layout]) = storage(heap, receiver(heap, env)?)? {
        return Ok(Value::Int(BigInt::from(read_layout(heap, &layout)?.size())));
    }
    Ok(Value::from(-1i64))
}

fn struct_repr(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let instance = receiver(heap, env)?;
    let [format, _] = initialized(heap, instance)?;
    let name = heap.type_metadata(heap.type_of(&Value::Object(instance))?)?.name;
    Ok(Value::from(format!("{name}({})", representation_value(heap, &format)?)))
}

fn struct_pack(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError("Struct.pack() takes no keyword arguments".into()));
    }
    let [_, layout] = initialized(heap, receiver(heap, env)?)?;
    pack_value(heap, &read_layout(heap, &layout)?, &call.varargs)
}

fn struct_unpack(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let call = method_arguments(call, vec![Parameter::required("buffer", ParameterKind::PositionalOnly)])?;
    let [_, layout] = initialized(heap, receiver(heap, env)?)?;
    unpack_value(heap, &read_layout(heap, &layout)?, argument(&call, "buffer"))
}

fn clear_cache(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    clear(heap, env.expect("struct cache"))?;
    Ok(Value::None)
}

fn calcsize(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let plan = cached_layout(heap, env.expect("struct cache"), argument(&call, "format"))?;
    Ok(Value::Int(BigInt::from(plan.size())))
}

fn pack(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let plan = cached_layout(heap, env.expect("struct cache"), argument(&call, "format"))?;
    pack_value(heap, &plan, &call.varargs)
}

fn unpack(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let plan = cached_layout(heap, env.expect("struct cache"), argument(&call, "format"))?;
    unpack_value(heap, &plan, argument(&call, "buffer"))
}

fn install_struct_type(heap: &Heap, module: ObjectHandle) -> RuntimeResult<()> {
    let class = heap.type_object(TypeMetadata {
        name: "Struct".into(),
        module: MODULE.into(),
        bases: vec![heap.builtin_type(BuiltinType::Object)?],
    })?;
    let _root = heap.root(Value::Object(class))?;
    heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type)?))?;
    heap.store_type_slot_layout(class, NativeSlotLayout {
        dictionary: false,
        weakrefs: true,
        entries: vec![(class, "compiled_format".into())],
        solid_base: Some(class),
    })?;
    for (name, code) in [("__init__", struct_init as NativeCode), ("__repr__", struct_repr)] {
        let method = heap.slot_wrapper_descriptor(class, name, None, code)?;
        heap.set_attr(class, name, Value::Object(method))?;
    }
    for (name, code) in [("pack", struct_pack as NativeCode), ("unpack", struct_unpack)] {
        let method = heap.method_descriptor(class, name, None, code)?;
        heap.set_attr(class, name, Value::Object(method))?;
    }
    for (name, code) in [("format", struct_format as NativeCode), ("size", struct_size)] {
        let property = heap.getset_descriptor(class, name, None, Some(code), None)?;
        heap.set_attr(class, name, Value::Object(property))?;
    }
    heap.set_attr(module, "Struct", Value::Object(class))
}

fn initialize(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = env.expect("native struct initializer");
    let error = if let Some(existing) = heap.cached_native_class(ERROR_TYPE)? {
        existing
    } else {
        let class = heap.type_object(TypeMetadata {
            name: "error".into(),
            module: "struct".into(),
            bases: vec![heap.builtin_type(BuiltinType::Exception)?],
        })?;
        let _root = heap.root(Value::Object(class))?;
        heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type)?))?;
        heap.cache_native_class(ERROR_TYPE, class)?;
        class
    };
    heap.set_attr(module, "error", Value::Object(error))?;
    heap.set_attr(module, "__doc__", Value::from("Pack and unpack binary data using format strings."))?;
    install_struct_type(heap, module)?;

    let cache = heap.dict()?;
    let _cache = heap.root(Value::Object(cache))?;
    let positional = |name| Parameter::required(name, ParameterKind::PositionalOnly);
    for (name, code, parameters, packed) in [
        ("_clearcache", clear_cache as NativeCode, vec![], false),
        ("calcsize", calcsize, vec![positional("format")], false),
        ("pack", pack, vec![positional("format")], true),
        ("unpack", unpack, vec![positional("format"), positional("buffer")], false),
    ] {
        let function = heap.builtin_function(NativeFunction {
            code,
            environment: Some(cache),
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: name.into(),
                module: MODULE.into(),
                signature: Signature {
                    parameters,
                    varargs: packed.then(|| "values".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        heap.bind_builtin_receiver(function, Value::Object(module))?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    Ok(Value::None)
}
