//! Mutable native byte sequences.
use crate::*;
use num_traits::{Signed, ToPrimitive};
use std::{borrow::Cow, cmp::Ordering, ops::Range};
pub(crate) mod hex;

pub(crate) fn to_octet(heap: &Heap, value: &Value) -> RuntimeResult<u8> {
    octet_with_error(heap, value, "byte must be in range(0, 256)")
}

fn octet_with_error(heap: &Heap, value: &Value, range_error: &str) -> RuntimeResult<u8> {
    let Value::Int(integer) = native_operator_index(heap, value)? else {
        unreachable!("index protocol returns an integer")
    };
    integer
        .to_u8()
        .ok_or_else(|| RuntimeError::ValueError(range_error.into()))
}

fn collect_octets(heap: &Heap, source: Value) -> RuntimeResult<Vec<u8>> {
    if let Some(bytes) = heap.native_bytes(&source)? {
        return Ok(bytes.to_vec());
    }
    if let Some(handle) = source.object() {
        if heap.kind(handle)? == ObjectKind::ByteArray {
            return heap.bytearray_data(handle, |data| data.to_vec());
        }
    }
    let iterator = get_iterator(heap, source)?;
    collect_iterator_octets(heap, &iterator, 0, "byte must be in range(0, 256)")
}

pub(crate) fn collect_iterator_octets(
    heap: &Heap,
    iterator: &RootGuard,
    hint: usize,
    range_error: &str,
) -> RuntimeResult<Vec<u8>> {
    let mut buffer = Vec::new();
    if buffer.try_reserve_exact(hint).is_err() {
        return Err(bytes_memory_error(heap)?);
    }
    while let Some(byte) = heap.native_host_scope(|heap| {
        let Some(item) = iterator_next(heap, &iterator.get()?)? else {
            return Ok(None);
        };
        octet_with_error(heap, &item.get()?, range_error).map(Some)
    })? {
        if buffer.len() == buffer.capacity() && buffer.try_reserve(1).is_err() {
            return Err(bytes_memory_error(heap)?);
        }
        buffer.push(byte);
    }
    Ok(buffer)
}

pub(crate) fn bytes_memory_error(heap: &Heap) -> RuntimeResult<RuntimeError> {
    heap.raise(heap.builtin_exception(BuiltinType::MemoryError, vec![], None)?)
}

impl Heap {
    pub(crate) fn initialize_bytearray_type(&self, class: ObjectHandle) -> RuntimeResult<()> {
        install_maketrans(self, class, BuiltinType::ByteArray)?;
        for (name, code) in [
            ("append", append as NativeCode),
            ("extend", extend),
            ("clear", clear),
            ("find", find),
            ("index", index),
            ("hex", hex::bytearray_hex),
            ("startswith", startswith),
            ("ljust", ljust),
            ("translate", translate),
        ] {
            let method = self.method_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(method))?;
        }
        let concat = self.slot_wrapper_descriptor(class, "__iadd__", None, inplace_concat)?;
        self.set_attr(class, "__iadd__", Value::Object(concat))?;
        for (name, code) in [
            ("__eq__", bytearray_eq as NativeCode), ("__ne__", bytearray_ne),
            ("__lt__", bytearray_lt), ("__le__", bytearray_le),
            ("__gt__", bytearray_gt), ("__ge__", bytearray_ge),
        ] {
            let descriptor = self.slot_wrapper_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        Ok(())
    }

    pub(crate) fn construct_bytearray(&self, args: &CallArgs) -> RuntimeResult<RootGuard> {
        let call = Signature {
            parameters: vec![Parameter::defaulted(
                "source",
                ParameterKind::PositionalOrKeyword,
                Value::None,
            )],
            ..Default::default()
        }
        .bind(args)?;
        let source = call.get("source").unwrap();
        let _source = self.root(source.clone())?;
        let buffer = if args.arguments.is_empty() {
            Vec::new()
        } else if *source == Value::None {
            return Err(RuntimeError::TypeError(
                "cannot convert 'NoneType' object to bytearray".into(),
            ));
        } else if matches!(source, Value::Unicode(_)) {
            return Err(RuntimeError::TypeError(
                "string argument without an encoding".into(),
            ));
        } else if let Some(count) = self.native_integer(source)? {
            if count.is_negative() {
                return Err(RuntimeError::ValueError("negative count".into()));
            }
            let count = count.to_isize().ok_or_else(|| {
                RuntimeError::OverflowError("cannot fit 'int' into an index-sized integer".into())
            })? as usize;
            let mut buffer = Vec::new();
            buffer.try_reserve_exact(count).map_err(|_| {
                RuntimeError::Unsupported("bytearray allocation exceeds available memory")
            })?;
            buffer.resize(count, 0);
            buffer
        } else if let Some(bytes) = crate::native_array::packed_bytes(self, source)? {
            bytes
        } else {
            collect_octets(self, source.clone())?
        };
        self.root(Value::Object(self.bytearray(buffer)?))
    }
}

pub(crate) fn install_maketrans(heap: &Heap, class: ObjectHandle, kind: BuiltinType) -> RuntimeResult<()> {
    let function = heap.builtin_function(NativeFunction {
        code: maketrans,
        environment: Some(class),
        metadata: FunctionMetadata {
            name: "maketrans".into(),
            qualname: format!("{}.maketrans", kind.name()),
            module: "builtins".into(),
            signature: Signature {
                varargs: Some("args".into()),
                varkw: Some("kwargs".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    let _function = heap.root(Value::Object(function))?;
    heap.bind_builtin_receiver(function, Value::None)?;
    heap.set_function_attribute(function, "__module__", Value::None)?;
    heap.store_native_method_doc(function, Some("Return a translation table for the given bytes-like operands.".into()))?;
    let descriptor = heap.static_method(function)?;
    heap.set_attr(class, "maketrans", Value::Object(descriptor))
}

fn maketrans(heap: &mut Heap, owner: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        let owner = heap.type_metadata(owner.expect("maketrans owner"))?.name;
        return Err(RuntimeError::TypeError(format!("{owner}.maketrans() takes no keyword arguments")));
    }
    let [from, to] = call.varargs.as_slice() else {
        return Err(RuntimeError::TypeError(format!("maketrans expected 2 arguments, got {}", call.varargs.len())));
    };
    let from = buffer_bytes(heap, from)?;
    let to = buffer_bytes(heap, to)?;
    if from.len() != to.len() {
        return Err(RuntimeError::ValueError("maketrans arguments must have same length".into()));
    }
    let mut table: [u8; 256] = std::array::from_fn(|index| index as u8);
    for (&from, &to) in from.iter().zip(to.iter()) {
        table[usize::from(from)] = to;
    }
    Ok(Value::Bytes(table.as_slice().into()))
}

fn receiver(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: &BoundCall,
    name: &str,
    arity: usize,
) -> RuntimeResult<ObjectHandle> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "bytearray.{name}() takes no keyword arguments"
        )));
    }
    if call.varargs.len() != arity {
        let count = call.varargs.len();
        let label = if arity == 0 {
            "no arguments"
        } else {
            "exactly one argument"
        };
        return Err(RuntimeError::TypeError(format!(
            "bytearray.{name}() takes {label} ({count} given)"
        )));
    }
    heap.native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected bytearray".into()))
}

fn compare(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: &BoundCall,
    name: &str,
    matches: fn(Ordering) -> bool,
) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, call, name, 1)?;
    let other = &call.varargs[0];
    let compare_to = |right: &[u8]| {
        heap.bytearray_data(handle, |left| Value::Bool(matches(left.cmp(right))))
    };
    if let Some(bytes) = heap.native_bytes(other)? {
        return compare_to(&bytes);
    }
    if let Some(other_handle) = other.object() {
        match heap.kind(other_handle)? {
            ObjectKind::ByteArray => return heap.bytearray_data(other_handle, compare_to)?,
            ObjectKind::MemoryView => {
                let view = match heap.memory_view(other_handle) {
                    Ok(view) if view.contiguous() => view,
                    Ok(_) | Err(RuntimeError::ValueError(_)) => return Ok(Value::NotImplemented),
                    Err(error) => return Err(error),
                };
                return compare_to(&view.bytes(heap)?);
            }
            _ => {}
        }
    }
    if let Some(bytes) = crate::native_array::packed_bytes(heap, other)? {
        return compare_to(&bytes);
    }
    Ok(Value::NotImplemented)
}

macro_rules! comparison {
    ($name:ident, $slot:literal, $order:expr) => {
        fn $name(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
            compare(heap, env, &call, $slot, $order)
        }
    };
}
comparison!(bytearray_eq, "__eq__", Ordering::is_eq);
comparison!(bytearray_ne, "__ne__", Ordering::is_ne);
comparison!(bytearray_lt, "__lt__", Ordering::is_lt);
comparison!(bytearray_le, "__le__", Ordering::is_le);
comparison!(bytearray_gt, "__gt__", Ordering::is_gt);
comparison!(bytearray_ge, "__ge__", Ordering::is_ge);

fn append(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, "append", 1)?;
    let octet = to_octet(heap, &call.varargs[0])?;
    heap.mutate_bytearray(handle, true, |buffer| {
        buffer.push(octet);
        Ok(Value::None)
    })
}

fn extend(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, "extend", 1)?;
    let octets = collect_octets(heap, call.varargs[0].clone())?;
    heap.mutate_bytearray(handle, !octets.is_empty(), |buffer| {
        buffer.extend(octets);
        Ok(Value::None)
    })
}

fn clear(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, "clear", 0)?;
    let changes_length = heap.bytearray_data(handle, |buffer| !buffer.is_empty())?;
    heap.mutate_bytearray(handle, changes_length, |buffer| {
        buffer.clear();
        Ok(Value::None)
    })
}

pub(crate) fn has_byte_buffer(heap: &Heap, value: &Value) -> RuntimeResult<bool> {
    match value {
        Value::Bytes(_) => Ok(true),
        Value::Object(handle) => Ok(matches!(
            heap.kind(*handle)?,
            ObjectKind::ByteArray | ObjectKind::MemoryView
        ) || heap.native_bytes(value)?.is_some()),
        _ => Ok(false),
    }
}

pub(crate) fn buffer_bytes<'a>(heap: &Heap, source: &'a Value) -> RuntimeResult<Cow<'a, [u8]>> {
    match source {
        Value::Bytes(bytes) => return Ok(Cow::Borrowed(bytes)),
        Value::Object(handle) => match heap.kind(*handle)? {
            ObjectKind::ByteArray => {
                return heap.bytearray_data(*handle, |data| Cow::Owned(data.to_vec()));
            }
            ObjectKind::MemoryView => {
                let view = heap.memory_view(*handle)?;
                if !view.contiguous() {
                    return Err(RuntimeError::BufferError(
                        "memoryview: underlying buffer is not C-contiguous".into(),
                    ));
                }
                return view.bytes(heap).map(Cow::Owned);
            }
            ObjectKind::Instance => {
                if let Some(bytes) = heap.native_bytes(source)? {
                    return Ok(Cow::Owned(bytes.to_vec()));
                }
            }
            _ => {}
        },
        _ => {}
    }
    let name = heap.type_metadata(heap.type_of(source)?)?.name;
    Err(RuntimeError::TypeError(format!(
        "a bytes-like object is required, not '{name}'"
    )))
}

fn inplace_concat(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, "__iadd__", 1)?;
    let other = &call.varargs[0];
    let _self_export = if other.object() == Some(handle) {
        Some(heap.export_bytearray(handle)?)
    } else {
        None
    };
    let octets = match buffer_bytes(heap, other) {
        Ok(octets) => octets,
        Err(
            RuntimeError::TypeError(_) | RuntimeError::BufferError(_) | RuntimeError::ValueError(_),
        ) => {
            let name = heap.type_metadata(heap.type_of(other)?)?.name;
            return Err(RuntimeError::TypeError(format!(
                "can't concat {name} to bytearray"
            )));
        }
        Err(error) => return Err(error),
    };
    heap.mutate_bytearray(handle, !octets.is_empty(), |buffer| {
        buffer.extend_from_slice(&octets);
        Ok(Value::Object(handle))
    })
}

pub(crate) struct ByteTranslation([Option<u8>; 256]);

impl ByteTranslation {
    pub(crate) fn apply(
        &self,
        bytes: &[u8],
    ) -> Result<Option<Vec<u8>>, std::collections::TryReserveError> {
        let Some(changed) = bytes
            .iter()
            .position(|&byte| self.0[usize::from(byte)] != Some(byte))
        else {
            return Ok(None);
        };
        let mut translated = Vec::new();
        translated.try_reserve_exact(bytes.len())?;
        translated.extend_from_slice(&bytes[..changed]);
        translated.extend(
            bytes[changed..]
                .iter()
                .filter_map(|&byte| self.0[usize::from(byte)]),
        );
        Ok(Some(translated))
    }
}

pub(crate) fn translation(heap: &Heap, call: &BoundCall) -> RuntimeResult<ByteTranslation> {
    let Some(table) = call.varargs.first() else {
        return Err(RuntimeError::TypeError(
            "translate() takes at least 1 positional argument (0 given)".into(),
        ));
    };
    let total = call.varargs.len() + call.varkw.len();
    if total > 2 {
        return Err(RuntimeError::TypeError(format!(
            "translate() takes at most 2 arguments ({total} given)"
        )));
    }
    let mut deletions = call.varargs.get(1);
    if let Some((name, value)) = call.varkw.first() {
        if name != "delete" {
            return Err(RuntimeError::TypeError(format!(
                "translate() got an unexpected keyword argument '{name}'"
            )));
        }
        deletions = Some(value);
    }
    let table = if *table == Value::None {
        None
    } else {
        Some(buffer_bytes(heap, table)?)
    };
    if table.as_ref().is_some_and(|bytes| bytes.len() != 256) {
        return Err(RuntimeError::ValueError(
            "translation table must be 256 characters long".into(),
        ));
    }
    let mut mapping =
        std::array::from_fn(|index| Some(table.as_ref().map_or(index as u8, |table| table[index])));
    if let Some(source) = deletions {
        for &byte in buffer_bytes(heap, source)?.iter() {
            mapping[usize::from(byte)] = None;
        }
    }
    Ok(ByteTranslation(mapping))
}

fn translate(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let translation = translation(heap, &call)?;
    let handle = heap
        .native_method_receiver(env)?
        .object()
        .expect("bytearray method receiver");
    let result = heap.bytearray_data(handle, |data| {
        translation
            .apply(data)
            .map(|translated| translated.unwrap_or_else(|| data.to_vec()))
    })?;
    let Ok(translated) = result else {
        return Err(bytes_memory_error(heap)?);
    };
    Ok(Value::Object(heap.bytearray(translated)?))
}

pub(crate) fn ljust_arguments(
    heap: &Heap,
    call: &BoundCall,
    kind: &str,
) -> RuntimeResult<(usize, u8)> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{kind}.ljust() takes no keyword arguments"
        )));
    }
    let values = &call.varargs;
    if values.is_empty() {
        return Err(RuntimeError::TypeError(
            "ljust expected at least 1 argument, got 0".into(),
        ));
    }
    if values.len() > 2 {
        return Err(RuntimeError::TypeError(format!(
            "ljust expected at most 2 arguments, got {}",
            values.len()
        )));
    }
    let Value::Int(width) = native_operator_index(heap, &values[0])? else {
        unreachable!("index protocol returns an integer")
    };
    let width = width.to_isize().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into())
    })?;
    let Some(value) = values.get(1) else {
        return Ok((width.max(0) as usize, b' '));
    };
    let content = match value {
        Value::Bytes(bytes) => Some(("bytes", bytes.len(), bytes.first().copied())),
        Value::Object(handle) if heap.kind(*handle)? == ObjectKind::ByteArray => {
            Some(heap.bytearray_data(*handle, |bytes| {
                ("bytearray", bytes.len(), bytes.first().copied())
            })?)
        }
        _ => None,
    };
    match content {
        Some((_, 1, Some(byte))) => Ok((width.max(0) as usize, byte)),
        Some((kind, length, _)) => Err(RuntimeError::TypeError(format!(
            "ljust(): argument 2 must be a byte string of length 1, not a {kind} object of length {length}"
        ))),
        None => {
            let kind = heap.type_metadata(heap.type_of(value)?)?.name;
            Err(RuntimeError::TypeError(format!(
                "ljust() argument 2 must be a byte string of length 1, not {kind}"
            )))
        }
    }
}

pub(crate) fn padded_bytes(
    bytes: &[u8],
    width: usize,
    fill: u8,
) -> Result<Vec<u8>, std::collections::TryReserveError> {
    let len = width.max(bytes.len());
    let mut padded = Vec::new();
    padded.try_reserve_exact(len)?;
    padded.extend_from_slice(bytes);
    padded.resize(len, fill);
    Ok(padded)
}

fn ljust(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (width, fill) = ljust_arguments(heap, &call, "bytearray")?;
    let handle = heap
        .native_method_receiver(env)?
        .object()
        .expect("validated bytearray receiver");
    let padded = heap.bytearray_data(handle, |data| padded_bytes(data, width, fill))?;
    let Ok(padded) = padded else {
        return Err(bytes_memory_error(heap)?);
    };
    Ok(Value::Object(heap.bytearray(padded)?))
}

fn find(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    search(heap, env, &call, "find")
}

fn index(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let offset = search(heap, env, &call, "index")?;
    if offset == Value::from(-1) {
        return Err(RuntimeError::ValueError("subsection not found".into()));
    }
    Ok(offset)
}

fn search(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: &BoundCall,
    method: &str,
) -> RuntimeResult<Value> {
    let handle = heap
        .native_method_receiver(env)?
        .object()
        .expect("validated bytearray receiver");
    let bounds = search_bounds(heap, call, "bytearray", method)?;
    let needle = find_needle(heap, &call.varargs[0])?;
    heap.bytearray_data(handle, |data| find_in(data, &needle, bounds))
}

fn startswith(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let receiver = heap.native_method_receiver(env)?;
    affix_test(heap, &receiver, &call, "bytearray", false)
}

pub(crate) fn affix_test(
    heap: &Heap,
    receiver: &Value,
    call: &BoundCall,
    kind: &str,
    suffix: bool,
) -> RuntimeResult<Value> {
    let method = if suffix { "endswith" } else { "startswith" };
    let bounds = search_bounds(heap, call, kind, method)?;
    let immutable = heap.native_bytes(receiver)?;
    let matches = |candidate: &Value| -> RuntimeResult<bool> {
        let candidate = buffer_bytes(heap, candidate)?;
        let test = |data: &[u8]| {
            bounds.range(data.len()).is_some_and(|range| {
                if suffix {
                    data[range].ends_with(&candidate)
                } else {
                    data[range].starts_with(&candidate)
                }
            })
        };
        if let Some(data) = &immutable {
            return Ok(test(data));
        }
        let handle = receiver.object().expect("validated bytearray receiver");
        heap.bytearray_data(handle, test)
    };
    let argument = &call.varargs[0];
    if let Value::Object(tuple) = argument
        && heap.kind(*tuple)? == ObjectKind::Tuple
    {
        for candidate in heap.tuple_items(*tuple)? {
            if matches(&candidate)? {
                return Ok(Value::Bool(true));
            }
        }
        return Ok(Value::Bool(false));
    }
    if !has_byte_buffer(heap, argument)? {
        let name = heap.type_metadata(heap.type_of(argument)?)?.name;
        return Err(RuntimeError::TypeError(format!(
            "{method} first arg must be bytes or a tuple of bytes, not {name}"
        )));
    }
    matches(argument).map(Value::Bool)
}

#[derive(Clone, Copy)]
pub(crate) struct ByteSearchBounds {
    start: isize,
    end: isize,
}

impl ByteSearchBounds {
    pub(crate) fn range(self, length: usize) -> Option<Range<usize>> {
        let relative = |offset: isize| {
            if offset < 0 {
                (offset + length as isize).max(0) as usize
            } else {
                offset as usize
            }
        };
        let start = relative(self.start);
        let end = relative(self.end).min(length);
        (start <= end).then_some(start..end)
    }
}

pub(crate) fn search_bounds(
    heap: &Heap,
    call: &BoundCall,
    kind: &str,
    method: &str,
) -> RuntimeResult<ByteSearchBounds> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{kind}.{method}() takes no keyword arguments"
        )));
    }
    let count = call.varargs.len();
    if count == 0 || count > 3 {
        let label = if count == 0 {
            "at least 1 argument"
        } else {
            "at most 3 arguments"
        };
        return Err(RuntimeError::TypeError(format!(
            "{method} expected {label}, got {count}"
        )));
    }
    let index = |position: usize, omitted: isize| {
        crate::slices::index(heap, call.varargs.get(position).cloned()).map(|bound| {
            bound.map_or(omitted, |bound| {
                bound.to_isize().unwrap_or_else(|| {
                    if bound.is_negative() {
                        isize::MIN
                    } else {
                        isize::MAX
                    }
                })
            })
        })
    };
    Ok(ByteSearchBounds {
        start: index(1, 0)?,
        end: index(2, isize::MAX)?,
    })
}

pub(crate) fn find_needle<'a>(heap: &Heap, needle: &'a Value) -> RuntimeResult<Cow<'a, [u8]>> {
    if has_byte_buffer(heap, needle)? {
        return buffer_bytes(heap, needle);
    }
    let index = heap.native_integer(needle)?.is_some()
        || match heap.special_class(needle)? {
            Some(class) => heap.lookup_type_attr(class, "__index__")?.is_some(),
            None => false,
        };
    if !index {
        let name = heap.type_metadata(heap.type_of(needle)?)?.name;
        return Err(RuntimeError::TypeError(format!(
            "argument should be integer or bytes-like object, not '{name}'"
        )));
    }
    Ok(Cow::Owned(vec![to_octet(heap, needle)?]))
}

pub(crate) fn find_in(data: &[u8], needle: &[u8], bounds: ByteSearchBounds) -> Value {
    let Some(range) = bounds.range(data.len()) else {
        return Value::from(-1);
    };
    let start = range.start;
    let data = &data[range];
    let offset = match needle {
        [] => Some(0),
        [byte] => data.iter().position(|value| value == byte),
        _ => data.windows(needle.len()).position(|part| part == needle),
    };
    offset.map_or_else(
        || Value::from(-1),
        |offset| Value::Int((start + offset).into()),
    )
}
