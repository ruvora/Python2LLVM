//! Typed signed C-int arrays used by the original POSIX multiprocessing code.
use crate::heap::{NativeInstancePayload, slots::NativeSlotLayout};
use crate::iterators::{IteratorKind, IteratorState};
use crate::modules::RegisteredModule;
use crate::*;
use num_traits::ToPrimitive;
use std::cell::RefCell;
use std::collections::TryReserveError;
use std::ffi::{c_int, c_long};
use std::rc::Rc;

pub(crate) const CLASS: &str = "array.array";
const ITEM_SIZE: usize = size_of::<c_int>();
const REFERENCE_TYPES: &str = "bBuwhHiIlLqQfd";

pub(crate) fn definition() -> RegisteredModule {
    RegisteredModule::Native {
        spec: ModuleSpec {
            name: "array".into(), filename: None, package: String::new(), search_paths: None,
        },
        code: initialize,
        provenance: ModuleProvenance::default(),
    }
}

fn initialize(heap: &mut Heap, environment: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = environment.expect("native array module");
    let class = class(heap)?;
    heap.set_attr(module, "array", Value::Object(class))?;
    heap.set_attr(module, "ArrayType", Value::Object(class))?;
    heap.set_attr(module, "typecodes", Value::from("i"))?;
    heap.set_attr(module, "__doc__", Value::from("Compact, mutable, native signed C-int arrays."))?;
    Ok(Value::None)
}

fn class(heap: &Heap) -> RuntimeResult<ObjectHandle> {
    if let Some(class) = heap.cached_native_class(CLASS)? {
        return Ok(class);
    }
    let class = heap.type_object(TypeMetadata {
        name: "array".into(), module: "array".into(),
        bases: vec![heap.builtin_type(BuiltinType::Object)?],
    })?;
    let _class = heap.root(Value::Object(class))?;
    heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type)?))?;
    heap.store_type_slot_layout(class, NativeSlotLayout {
        dictionary: false, weakrefs: true, entries: Vec::new(), solid_base: Some(class),
    })?;
    heap.set_attr(class, "__module__", Value::from("array"))?;
    heap.set_attr(class, "__doc__", Value::from("array('i', [initializer]) creates a native signed C-int array."))?;
    heap.set_attr(class, "__hash__", Value::None)?;

    let new = heap.builtin_function(NativeFunction {
        code: construct,
        environment: Some(class),
        metadata: FunctionMetadata {
            name: "__new__".into(), qualname: "array.__new__".into(), module: "array".into(),
            signature: Signature {
                parameters: vec![Parameter::required("type", ParameterKind::PositionalOnly)],
                varargs: Some("args".into()), varkw: Some("kwargs".into()), ..Default::default()
            },
            ..Default::default()
        },
    })?;
    let _new = heap.root(Value::Object(new))?;
    heap.set_attr(class, "__new__", Value::Object(heap.static_method(new)?))?;
    for (name, code) in [
        ("__iter__", iter as NativeCode), ("__len__", length), ("__repr__", repr),
        ("__getitem__", get_item), ("__setitem__", set_item),
        ("__eq__", equal), ("__ne__", not_equal),
    ] {
        let descriptor = heap.slot_wrapper_descriptor(class, name, None, code)?;
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    for (name, code) in [("append", append as NativeCode), ("tolist", tolist),
                         ("tobytes", tobytes), ("frombytes", frombytes)] {
        let descriptor = heap.method_descriptor(class, name, None, code)?;
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    for (name, code) in [("itemsize", itemsize as NativeCode), ("typecode", typecode)] {
        let descriptor = heap.getset_descriptor(class, name, None, Some(code), None)?;
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    heap.cache_native_class(CLASS, class)?;
    Ok(class)
}

fn data(heap: &Heap, value: &Value) -> RuntimeResult<Option<Rc<RefCell<Vec<c_int>>>>> {
    let Some(handle) = value.object() else { return Ok(None) };
    if heap.kind(handle)? != ObjectKind::Instance {
        return Ok(None);
    }
    Ok(match heap.native_instance_payload(handle)? {
        Some(NativeInstancePayload::Array(data)) => Some(data),
        _ => None,
    })
}

pub(crate) fn is_array(heap: &Heap, value: &Value) -> RuntimeResult<bool> {
    Ok(data(heap, value)?.is_some())
}

pub(crate) fn packed_bytes(heap: &Heap, value: &Value) -> RuntimeResult<Option<Vec<u8>>> {
    data(heap, value)?.map(|data| encode(heap, &data)).transpose()
}

pub(crate) fn iterator_item(heap: &Heap, value: &Value, index: usize) -> RuntimeResult<Option<Value>> {
    let data = data(heap, value)?.ok_or_else(|| RuntimeError::TypeError("expected native array".into()))?;
    let item = data.borrow().get(index).map(|number| Value::from(i64::from(*number)));
    Ok(item)
}

fn require_typecode(heap: &Heap, value: &Value) -> RuntimeResult<()> {
    let Some(code) = heap.native_unicode(value)? else {
        return Err(RuntimeError::TypeError(format!(
            "array() argument 1 must be a unicode character, not {}",
            crate::async_protocol::type_name(heap, value)?,
        )));
    };
    let count = code.chars().count();
    if count != 1 {
        return Err(RuntimeError::TypeError(format!(
            "array() argument 1 must be a unicode character, not a string of length {count}",
        )));
    }
    if code.as_ref() == "i" {
        return Ok(());
    }
    if REFERENCE_TYPES.contains(code.as_ref()) {
        return Err(RuntimeError::Unsupported("native array supports signed C-int typecode 'i'"));
    }
    Err(RuntimeError::ValueError("bad typecode (must be b, B, u, w, h, H, i, I, l, L, q, Q, f or d)".into()))
}

fn native_integer(heap: &Heap, value: &Value) -> RuntimeResult<c_int> {
    let Value::Int(value) = native_operator_index(heap, value)? else { unreachable!("native index returns int") };
    let long = value.to_i64().and_then(|value| c_long::try_from(value).ok()).ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C long".into())
    })?;
    c_int::try_from(long).map_err(|_| RuntimeError::OverflowError(if long < 0 {
        "signed integer is less than minimum".into()
    } else {
        "signed integer is greater than maximum".into()
    }))
}

fn encode(heap: &Heap, data: &RefCell<Vec<c_int>>) -> RuntimeResult<Vec<u8>> {
    let mut bytes = Vec::new();
    let result = {
        let items = data.borrow();
        bytes.try_reserve_exact(items.len() * ITEM_SIZE).map(|()| {
            for item in items.iter() {
                bytes.extend_from_slice(&item.to_ne_bytes());
            }
        })
    };
    if result.is_err() {
        return Err(crate::bytearrays::bytes_memory_error(heap)?);
    }
    Ok(bytes)
}

fn check_byte_length(bytes: &[u8]) -> RuntimeResult<()> {
    if !bytes.len().is_multiple_of(ITEM_SIZE) {
        return Err(RuntimeError::ValueError("bytes length not a multiple of item size".into()));
    }
    Ok(())
}

fn append_aligned(values: &mut Vec<c_int>, bytes: &[u8]) -> Result<(), TryReserveError> {
    values.try_reserve(bytes.len() / ITEM_SIZE)?;
    values.extend(bytes.chunks_exact(ITEM_SIZE).map(|bytes| {
        c_int::from_ne_bytes(bytes.try_into().expect("native C-int byte width"))
    }));
    Ok(())
}

fn initialize_from_bytes(heap: &Heap, bytes: &[u8]) -> RuntimeResult<Vec<c_int>> {
    check_byte_length(bytes)?;
    let mut values = Vec::new();
    if append_aligned(&mut values, bytes).is_err() {
        return Err(crate::bytearrays::bytes_memory_error(heap)?);
    }
    Ok(values)
}

fn collect_values(heap: &Heap, source: &Value) -> RuntimeResult<Vec<c_int>> {
    let mut values = Vec::new();
    if heap.native_unicode(source)?.is_some() {
        return Err(RuntimeError::TypeError("cannot use a str to initialize an array with typecode 'i'".into()));
    }
    if let Some(bytes) = heap.native_bytes(source)? {
        return initialize_from_bytes(heap, &bytes);
    }
    if let Some(data) = data(heap, source)? {
        let result = {
            let data = data.borrow();
            values.try_reserve_exact(data.len()).map(|()| values.extend_from_slice(&data))
        };
        if result.is_err() {
            return Err(crate::bytearrays::bytes_memory_error(heap)?);
        }
        return Ok(values);
    }
    if let Some(handle) = source.object() {
        let count = match heap.kind(handle)? {
            ObjectKind::ByteArray => {
                let bytes = heap.bytearray_data(handle, |bytes| bytes.to_vec())?;
                return initialize_from_bytes(heap, &bytes);
            }
            ObjectKind::List => Some(heap.list_len(handle)?),
            ObjectKind::Tuple => Some(heap.tuple_len(handle)?),
            _ => None,
        };
        if let Some(count) = count {
            if values.try_reserve_exact(count).is_err() {
                return Err(crate::bytearrays::bytes_memory_error(heap)?);
            }
            for index in 0..count {
                let item = crate::get_item(heap, source.clone(), Value::Int(index.into()))?;
                values.push(native_integer(heap, &item)?);
            }
            return Ok(values);
        }
    }
    let iterator = get_iterator(heap, source.clone())?;
    while let Some(item) = iterator_next(heap, &iterator.get()?)? {
        let item = native_integer(heap, &item.get()?)?;
        if values.try_reserve(1).is_err() {
            return Err(crate::bytearrays::bytes_memory_error(heap)?);
        }
        values.push(item);
    }
    Ok(values)
}

fn construct(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let base = environment.expect("native array class");
    let class = call.get("type").and_then(Value::object).filter(|class| heap.kind(*class) == Ok(ObjectKind::Type))
        .ok_or_else(|| RuntimeError::TypeError("array.array.__new__ requires a type".into()))?;
    if !heap.is_subclass(class, base)? {
        return Err(RuntimeError::TypeError("array.array.__new__ requires an array subtype".into()));
    }
    if !call.varkw.is_empty()
        && (class == base || heap.lookup_type_attr(class, "__init__")? == heap.lookup_type_attr(base, "__init__")?)
    {
        return Err(RuntimeError::TypeError("array.array() takes no keyword arguments".into()));
    }
    let args = &call.varargs;
    let Some(code) = args.first() else {
        return Err(RuntimeError::TypeError("array() takes at least 1 argument (0 given)".into()));
    };
    if args.len() > 2 {
        return Err(RuntimeError::TypeError(format!("array() takes at most 2 arguments ({} given)", args.len())));
    }
    require_typecode(heap, code)?;
    let values = match args.get(1) {
        Some(source) => collect_values(heap, source)?,
        None => Vec::new(),
    };
    Ok(Value::Object(heap.allocate_instance_payload(
        class, Some(NativeInstancePayload::Array(Rc::new(RefCell::new(values)))),
    )?))
}

fn receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<Rc<RefCell<Vec<c_int>>>> {
    data(heap, &heap.native_method_receiver(env)?)?
        .ok_or_else(|| RuntimeError::TypeError("expected native array receiver".into()))
}

fn arity(call: &BoundCall, name: &str, count: usize) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!("{name}() takes no keyword arguments")));
    }
    if call.varargs.len() != count {
        return Err(RuntimeError::TypeError(format!("{name}() expected {count} arguments, got {}", call.varargs.len())));
    }
    Ok(())
}

fn length(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    arity(&call, "__len__", 0)?;
    let len = receiver(heap, env)?.borrow().len();
    Ok(Value::Int(len.into()))
}

fn typecode(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from("i"))
}

fn itemsize(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Int(ITEM_SIZE.into()))
}

fn iter(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    arity(&call, "__iter__", 0)?;
    let source = heap.native_method_receiver(env)?;
    Ok(Value::Object(heap.native_iterator(IteratorState {
        source: Some(source), index: 0, kind: IteratorKind::Array,
    })?))
}

fn repr(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    arity(&call, "__repr__", 0)?;
    let object = heap.native_method_receiver(env)?;
    let name = heap.type_metadata(heap.type_of(&object)?)?.name;
    let data = receiver(heap, env)?;
    let data = data.borrow();
    Ok(Value::from(if data.is_empty() {
        format!("{name}('i')")
    } else {
        format!("{name}('i', {data:?})")
    }))
}

fn index(heap: &Heap, value: &Value) -> RuntimeResult<isize> {
    if let Some(handle) = value.object() && heap.kind(handle)? == ObjectKind::Slice {
        return Err(RuntimeError::Unsupported("native array slicing is not implemented"));
    }
    let has_index = heap.native_integer(value)?.is_some() || heap.special_class(value)?
        .map(|class| heap.lookup_type_attr(class, "__index__"))
        .transpose()?.flatten().is_some();
    if !has_index {
        return Err(RuntimeError::TypeError("array indices must be integers".into()));
    }
    let Value::Int(index) = native_operator_index(heap, value)? else { unreachable!("native index returns int") };
    if let Some(index) = index.to_isize() {
        return Ok(index);
    }
    Err(RuntimeError::IndexError(format!(
        "cannot fit '{}' into an index-sized integer", crate::async_protocol::type_name(heap, value)?,
    )))
}

fn resolve_index(index: isize, len: usize, assignment: bool) -> RuntimeResult<usize> {
    let adjusted = if index < 0 { len as isize + index } else { index };
    usize::try_from(adjusted).ok().filter(|&adjusted| adjusted < len).ok_or_else(|| {
        RuntimeError::IndexError(if assignment { "array assignment index out of range".into() }
            else { "array index out of range".into() })
    })
}

fn get_item(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    arity(&call, "__getitem__", 1)?;
    let index = index(heap, &call.varargs[0])?;
    let data = receiver(heap, env)?;
    let data = data.borrow();
    Ok(Value::from(i64::from(data[resolve_index(index, data.len(), false)?])))
}

fn set_item(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    arity(&call, "__setitem__", 2)?;
    let index = index(heap, &call.varargs[0])?;
    let data = receiver(heap, env)?;
    let index = resolve_index(index, data.borrow().len(), true)?;
    let value = native_integer(heap, &call.varargs[1])?;
    let mut data = data.borrow_mut();
    let item = data.get_mut(index).ok_or_else(|| RuntimeError::IndexError("array assignment index out of range".into()))?;
    *item = value;
    Ok(Value::None)
}

fn append(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    arity(&call, "append", 1)?;
    let item = native_integer(heap, &call.varargs[0])?;
    let data = receiver(heap, env)?;
    let failed = {
        let mut data = data.borrow_mut();
        data.try_reserve(1).map(|()| data.push(item)).is_err()
    };
    if failed {
        return Err(crate::bytearrays::bytes_memory_error(heap)?);
    }
    Ok(Value::None)
}

fn tolist(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    arity(&call, "tolist", 0)?;
    let values = receiver(heap, env)?.borrow().iter().map(|item| Value::from(i64::from(*item))).collect();
    Ok(Value::Object(heap.list(values)?))
}

fn tobytes(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    arity(&call, "tobytes", 0)?;
    let data = receiver(heap, env)?;
    Ok(Value::from(encode(heap, &data)?))
}

fn frombytes(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    arity(&call, "frombytes", 1)?;
    let source = &call.varargs[0];
    let data = receiver(heap, env)?;
    if let Some(bytes) = heap.native_bytes(source)? {
        return append_from_bytes(heap, &data, &bytes);
    }
    if let Some(handle) = source.object() {
        match heap.kind(handle)? {
            ObjectKind::ByteArray => {
                let bytes = heap.bytearray_data(handle, |bytes| bytes.to_vec())?;
                return append_from_bytes(heap, &data, &bytes);
            }
            ObjectKind::MemoryView => {
                let view = heap.memory_view(handle)?;
                if view.length != 0 && !view.contiguous() {
                    return Err(RuntimeError::BufferError("memoryview: underlying buffer is not C-contiguous".into()));
                }
                if view.item_size() != 1 {
                    return Err(RuntimeError::TypeError("a bytes-like object is required".into()));
                }
                let bytes = view.bytes(heap)?;
                return append_from_bytes(heap, &data, &bytes);
            }
            _ => {}
        }
    }
    if is_array(heap, source)? {
        return Err(RuntimeError::TypeError("a bytes-like object is required".into()));
    }
    Err(RuntimeError::TypeError(format!(
        "a bytes-like object is required, not '{}'", crate::async_protocol::type_name(heap, source)?,
    )))
}

fn append_from_bytes(heap: &Heap, data: &RefCell<Vec<c_int>>, bytes: &[u8]) -> RuntimeResult<Value> {
    check_byte_length(bytes)?;
    let result = append_aligned(&mut data.borrow_mut(), bytes);
    if result.is_err() {
        return Err(crate::bytearrays::bytes_memory_error(heap)?);
    }
    Ok(Value::None)
}

fn compare(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall, want_equal: bool) -> RuntimeResult<Value> {
    arity(&call, "array comparison", 1)?;
    let left = receiver(heap, env)?;
    let Some(right) = data(heap, &call.varargs[0])? else { return Ok(Value::NotImplemented) };
    let equal = *left.borrow() == *right.borrow();
    Ok(Value::Bool(equal == want_equal))
}

fn equal(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    compare(heap, env, call, true)
}

fn not_equal(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    compare(heap, env, call, false)
}
