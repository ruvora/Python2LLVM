//! Bytes subtypes retain immutable octets alongside ordinary instance state.
use super::check_size;
use crate::*;
use num_traits::ToPrimitive;
use std::rc::Rc;

impl Heap {
    pub(crate) fn native_bytes(&self, value: &Value) -> RuntimeResult<Option<Rc<[u8]>>> {
        match value {
            Value::Bytes(bytes) => Ok(Some(bytes.clone())),
            Value::Object(object) if self.kind(*object)? == ObjectKind::Instance => {
                Ok(match self.native_instance_payload(*object)? {
                    Some(NativeInstancePayload::Bytes(bytes)) => Some(bytes),
                    _ => None,
                })
            }
            _ => Ok(None),
        }
    }

    pub(crate) fn bytes_dictionary_key(
        &self,
        instance: ObjectHandle,
    ) -> RuntimeResult<Option<Value>> {
        let Some(bytes) = self.native_bytes(&Value::Object(instance))? else {
            return Ok(None);
        };
        let class = self.instance_class(instance)?;
        let base = self.builtin_type(BuiltinType::Bytes)?;
        let hash = self.lookup_type_attr(class, "__hash__")?;
        if hash == Some(Value::None) {
            return Err(RuntimeError::TypeError(format!(
                "unhashable type: '{}'",
                self.type_metadata(class)?.name
            )));
        }
        if hash != self.get_attr(base, "__hash__")?
            || self.lookup_type_attr(class, "__eq__")? != self.get_attr(base, "__eq__")?
        {
            return Err(RuntimeError::Unsupported(
                "custom bytes subtype dictionary hashing/equality is not implemented",
            ));
        }
        Ok(Some(Value::Bytes(bytes)))
    }

    pub(crate) fn bytes_slot_is_canonical(&self, value: &Value, slot: &str) -> RuntimeResult<bool> {
        let Some(object) = value.object() else {
            return Ok(false);
        };
        if self.native_bytes(value)?.is_none() {
            return Ok(false);
        }
        let base = self.builtin_type(BuiltinType::Bytes)?;
        Ok(self.lookup_type_attr(self.instance_class(object)?, slot)?
            == self.get_attr(base, slot)?)
    }

    pub(crate) fn concat_bytes(&self, left: &[u8], right: &Value) -> RuntimeResult<Value> {
        let right = match crate::bytearrays::buffer_bytes(self, right) {
            Ok(bytes) => bytes,
            Err(RuntimeError::TypeError(_) | RuntimeError::BufferError(_)) => {
                let name = self.type_metadata(self.type_of(right)?)?.name;
                return Err(RuntimeError::TypeError(format!(
                    "can't concat {name} to bytes"
                )));
            }
            Err(error) => return Err(error),
        };
        let mut output = reserve(self, left.len().checked_add(right.len()))?;
        output.extend_from_slice(left);
        output.extend_from_slice(&right);
        Ok(Value::from(output))
    }

    pub(crate) fn repeat_bytes(
        &self,
        source: &Value,
        bytes: Rc<[u8]>,
        count: usize,
    ) -> RuntimeResult<Value> {
        if count == 1 {
            return Ok(exact_result(source, bytes));
        }
        let mut output = reserve(self, bytes.len().checked_mul(count))?;
        if !bytes.is_empty() {
            for _ in 0..count {
                output.extend_from_slice(&bytes);
            }
        }
        Ok(Value::from(output))
    }

    pub(crate) fn construct_bytes(
        &mut self,
        class: ObjectHandle,
        args: &CallArgs,
    ) -> RuntimeResult<RootGuard> {
        match args.arguments.as_slice() {
            [] => return self.root(self.construct_bytes_from(None)?),
            [Argument::Positional(source)] => {
                return self.root(self.construct_bytes_from(Some(source))?);
            }
            _ => {}
        }
        let call = variadic_signature().bind(args)?;
        let value = construct(self, class, &call.varargs, &call.varkw)?;
        self.root(value)
    }
}

fn variadic_signature() -> Signature {
    Signature {
        varargs: Some("args".into()),
        varkw: Some("kwargs".into()),
        ..Default::default()
    }
}

pub(super) fn initialize(heap: &Heap, class: ObjectHandle) -> RuntimeResult<()> {
    let function = heap.builtin_function(NativeFunction {
        code: new,
        environment: None,
        metadata: FunctionMetadata {
            name: "__new__".into(),
            qualname: "bytes.__new__".into(),
            module: "builtins".into(),
            signature: variadic_signature(),
            ..Default::default()
        },
    })?;
    let _function = heap.root(Value::Object(function))?;
    heap.bind_builtin_receiver(function, Value::Object(class))?;
    heap.set_function_attribute(function, "__module__", Value::None)?;
    heap.set_attr(class, "__new__", Value::Object(function))?;
    for (name, code) in [
        ("__repr__", repr as NativeCode),
        ("__str__", repr),
        ("__len__", len),
        ("__iter__", iter),
        ("__getitem__", getitem),
        ("__contains__", contains),
        ("__eq__", eq),
        ("__ne__", ne),
        ("__lt__", lt),
        ("__le__", le),
        ("__gt__", gt),
        ("__ge__", ge),
        ("__add__", add),
        ("__mul__", repeat),
        ("__rmul__", repeat),
    ] {
        let descriptor = heap.slot_wrapper_descriptor(class, name, None, code)?;
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    for (name, code) in [("__bytes__", copy as NativeCode), ("join", join)] {
        let descriptor = heap.method_descriptor(class, name, None, code)?;
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    Ok(())
}

fn new(heap: &mut Heap, _env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let Some((class, args)) = call.varargs.split_first() else {
        return Err(RuntimeError::TypeError(
            "bytes.__new__(): not enough arguments".into(),
        ));
    };
    let Some(class) = class
        .object()
        .filter(|class| heap.kind(*class) == Ok(ObjectKind::Type))
    else {
        return Err(RuntimeError::TypeError(format!(
            "bytes.__new__(X): X is not a type object ({})",
            heap.type_metadata(heap.type_of(class)?)?.name
        )));
    };
    if !heap.is_subclass(class, heap.builtin_type(BuiltinType::Bytes)?)? {
        let name = heap.type_metadata(class)?.name;
        return Err(RuntimeError::TypeError(format!(
            "bytes.__new__({name}): {name} is not a subtype of bytes"
        )));
    }
    construct(heap, class, args, &call.varkw)
}

fn construct(
    heap: &mut Heap,
    class: ObjectHandle,
    positional: &[Value],
    keywords: &[(String, Value)],
) -> RuntimeResult<Value> {
    let supplied = positional.len() + keywords.len();
    if supplied > 3 {
        return Err(RuntimeError::TypeError(format!(
            "bytes() takes at most 3 arguments ({supplied} given)"
        )));
    }
    let names = ["source", "encoding", "errors"];
    let mut values = [positional.first(), positional.get(1), positional.get(2)];
    for (name, value) in keywords {
        let Some(index) = names.iter().position(|accepted| accepted == name) else {
            return Err(RuntimeError::TypeError(format!(
                "bytes() got an unexpected keyword argument '{name}'"
            )));
        };
        if values[index].replace(value).is_some() {
            return Err(RuntimeError::TypeError(format!(
                "argument for bytes() given by name ('{name}') and position ({})",
                index + 1
            )));
        }
    }
    let [source, encoding, errors] = values;
    let argument_text = |value: &Value, name: &str| -> RuntimeResult<Rc<str>> {
        let Some(text) = heap.native_unicode(value)? else {
            let actual = heap.type_metadata(heap.type_of(value)?)?.name;
            return Err(RuntimeError::TypeError(format!(
                "bytes() argument '{name}' must be str, not {actual}"
            )));
        };
        if text.contains('\0') {
            return Err(RuntimeError::ValueError("embedded null character".into()));
        }
        Ok(text)
    };
    let encoding = encoding
        .map(|value| argument_text(value, "encoding"))
        .transpose()?;
    let errors = errors
        .map(|value| argument_text(value, "errors"))
        .transpose()?;
    let value = match (source, encoding, errors) {
        (Some(source), Some(encoding), errors) if heap.native_unicode(source)?.is_some() => {
            let encoding = crate::text_codecs::normalize_encoding(&encoding, '-');
            crate::text_codecs::encode_value(
                heap,
                source.clone(),
                &encoding,
                errors.unwrap_or_else(|| Rc::from("strict")),
            )?
        }
        (_, Some(_), _) => {
            return Err(RuntimeError::TypeError(
                "encoding without a string argument".into(),
            ));
        }
        (Some(source), None, _) if heap.native_unicode(source)?.is_some() => {
            return Err(RuntimeError::TypeError(
                "string argument without an encoding".into(),
            ));
        }
        (_, None, Some(_)) => {
            return Err(RuntimeError::TypeError(
                "errors without a string argument".into(),
            ));
        }
        (source, None, None) => heap.construct_bytes_from(source)?,
    };
    if class == heap.builtin_type(BuiltinType::Bytes)? {
        return Ok(value);
    }
    let data = heap
        .native_bytes(&value)?
        .expect("bytes constructor must return native bytes");
    heap.allocate_instance_payload(class, Some(NativeInstancePayload::Bytes(data)))
        .map(Value::Object)
}

pub(super) fn receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<(Value, Rc<[u8]>)> {
    let value = heap.native_method_receiver(env)?;
    let bytes = heap
        .native_bytes(&value)?
        .ok_or_else(|| RuntimeError::TypeError("bytes descriptor requires native bytes".into()))?;
    Ok((value, bytes))
}

pub(super) fn exact_result(receiver: &Value, bytes: Rc<[u8]>) -> Value {
    if matches!(receiver, Value::Bytes(_)) {
        Value::Bytes(bytes)
    } else {
        Value::Bytes(Rc::from(bytes.as_ref()))
    }
}

fn args<'a>(call: &'a BoundCall, name: &str, arity: usize) -> RuntimeResult<&'a [Value]> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "bytes.{name}() takes no keyword arguments"
        )));
    }
    if call.varargs.len() != arity {
        return Err(RuntimeError::TypeError(format!(
            "expected {arity} arguments, got {}",
            call.varargs.len()
        )));
    }
    Ok(&call.varargs)
}

fn copy(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    args(&call, "__bytes__", 0)?;
    let (source, bytes) = receiver(heap, env)?;
    Ok(exact_result(&source, bytes))
}

fn repr(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    args(&call, "__repr__", 0)?;
    let (_, bytes) = receiver(heap, env)?;
    Ok(Value::from(crate::ops::bytes_repr(&bytes)))
}

fn len(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    args(&call, "__len__", 0)?;
    let (_, bytes) = receiver(heap, env)?;
    Ok(Value::Int(bytes.len().into()))
}

fn iter(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    args(&call, "__iter__", 0)?;
    let (source, _) = receiver(heap, env)?;
    heap.native_iterator(crate::iterators::IteratorState {
        source: Some(source),
        index: 0,
        kind: crate::iterators::IteratorKind::Bytes,
    })
    .map(Value::Object)
}

fn getitem(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let index = args(&call, "__getitem__", 1)?[0].clone();
    let (_, bytes) = receiver(heap, env)?;
    // Use the exact bytes index/slice path without redispatching this wrapper.
    crate::get_item(heap, Value::Bytes(bytes), index)
}

fn contains(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let item = &args(&call, "__contains__", 1)?[0];
    let (_, bytes) = receiver(heap, env)?;
    let needle = crate::bytearrays::find_needle(heap, item)?;
    Ok(Value::Bool(
        needle.is_empty()
            || bytes
                .windows(needle.len())
                .any(|window| window == needle.as_ref()),
    ))
}

macro_rules! comparison {
    ($name:ident, $op:tt) => {
        fn $name(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
            let other = &args(&call, stringify!($name), 1)?[0];
            let (_, left) = receiver(heap, env)?;
            let Some(right) = heap.native_bytes(other)? else { return Ok(Value::NotImplemented); };
            Ok(Value::Bool(left $op right))
        }
    };
}
comparison!(eq, ==);
comparison!(ne, !=);
comparison!(lt, <);
comparison!(le, <=);
comparison!(gt, >);
comparison!(ge, >=);

fn add(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let other = &args(&call, "__add__", 1)?[0];
    let (_, left) = receiver(heap, env)?;
    heap.concat_bytes(&left, other)
}

fn repeat(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let count = &args(&call, "__mul__", 1)?[0];
    let (source, bytes) = receiver(heap, env)?;
    let Value::Int(count) = native_operator_index(heap, count)? else {
        unreachable!("index returns int")
    };
    let count = count
        .to_isize()
        .ok_or_else(|| {
            RuntimeError::OverflowError("cannot fit 'int' into an index-sized integer".into())
        })?
        .max(0) as usize;
    heap.repeat_bytes(&source, bytes, count)
}

fn reserve(heap: &Heap, total: Option<usize>) -> RuntimeResult<Vec<u8>> {
    let total =
        total.ok_or_else(|| RuntimeError::OverflowError("byte string is too large".into()))?;
    check_size(total)?;
    let mut output = Vec::new();
    if output.try_reserve_exact(total).is_err() {
        return Err(crate::bytearrays::bytes_memory_error(heap)?);
    }
    Ok(output)
}

fn join(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let iterable = args(&call, "join", 1)?[0].clone();
    let (_, separator) = receiver(heap, env)?;
    let iterator = get_iterator(heap, iterable)?;
    // Like PySequence_Fast, exhaust the iterator before inspecting elements.
    let mut items = Vec::new();
    while let Some(item) = iterator_next(heap, &iterator.get()?)? {
        items.push(item);
    }
    if let [item] = items.as_slice() {
        if let bytes @ Value::Bytes(_) = item.get()? {
            return Ok(bytes);
        }
    }
    let mut total = separator.len().checked_mul(items.len().saturating_sub(1));
    let mut chunks = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let item = item.get()?;
        let bytes = if let Some(bytes) = heap.native_bytes(&item)? {
            bytes
        } else {
            match crate::bytearrays::buffer_bytes(heap, &item) {
                Ok(bytes) => Rc::from(bytes.as_ref()),
                Err(RuntimeError::TypeError(_)) => {
                    return Err(RuntimeError::TypeError(format!(
                        "sequence item {index}: expected a bytes-like object, {} found",
                        heap.type_metadata(heap.type_of(&item)?)?.name
                    )));
                }
                Err(error) => return Err(error),
            }
        };
        total = total.and_then(|total| total.checked_add(bytes.len()));
        chunks.push(bytes);
    }
    let mut output = reserve(heap, total)?;
    for (index, chunk) in chunks.iter().enumerate() {
        if index != 0 {
            output.extend_from_slice(&separator);
        }
        output.extend_from_slice(chunk);
    }
    Ok(Value::from(output))
}
