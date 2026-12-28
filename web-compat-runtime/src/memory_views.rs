//! One-dimensional native views over bytes and bytearray storage.
use crate::*;
use num_bigint::BigInt;
use num_traits::{Signed, ToPrimitive, Zero};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    UnsignedByte,
    UnsignedInt,
}

impl Format {
    fn code(self) -> &'static str {
        match self {
            Self::UnsignedByte => "B",
            Self::UnsignedInt => "I",
        }
    }

    fn size(self) -> usize {
        match self {
            Self::UnsignedByte => 1,
            Self::UnsignedInt => size_of::<u32>(),
        }
    }

    fn read(self, data: &[u8]) -> u32 {
        match self {
            Self::UnsignedByte => u32::from(data[0]),
            Self::UnsignedInt => {
                u32::from_ne_bytes(data.try_into().expect("native unsigned int length"))
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct MemoryView {
    pub owner: Value,
    _export: Option<Rc<ByteArrayExport>>,
    offset: usize,
    stride: i128,
    pub length: usize,
    format: Format,
    readonly: bool,
}

impl MemoryView {
    fn new(heap: &Heap, owner: Value) -> RuntimeResult<Self> {
        if crate::native_array::is_array(heap, &owner)? {
            return Err(RuntimeError::Unsupported("native array writable buffer exports are not implemented"));
        }
        let (length, export) = match &owner {
            Value::Bytes(bytes) => (bytes.len(), None),
            Value::Object(handle) if heap.kind(*handle)? == ObjectKind::Instance => {
                let Some(bytes) = heap.native_bytes(&owner)? else {
                    return Err(non_buffer_error(heap, &owner)?);
                };
                (bytes.len(), None)
            }
            Value::Object(handle) if heap.kind(*handle)? == ObjectKind::ByteArray => {
                let (length, export) = heap.export_bytearray(*handle)?;
                (length, Some(export))
            }
            Value::Object(handle) if heap.kind(*handle)? == ObjectKind::MemoryView => {
                return heap.memory_view(*handle);
            }
            _ => return Err(non_buffer_error(heap, &owner)?),
        };
        Ok(Self {
            owner,
            readonly: export.is_none(),
            _export: export,
            offset: 0,
            stride: 1,
            length,
            format: Format::UnsignedByte,
        })
    }

    fn with_bytes<T>(&self, heap: &Heap, read: impl FnOnce(&[u8]) -> T) -> RuntimeResult<T> {
        match &self.owner {
            Value::Bytes(bytes) => Ok(read(bytes)),
            Value::Object(handle) if self.readonly => {
                let bytes = heap.native_bytes(&Value::Object(*handle))?.expect("immutable view owner");
                Ok(read(&bytes))
            }
            Value::Object(handle) => heap.bytearray_data(*handle, read),
            _ => unreachable!("memoryview stores a supported native buffer"),
        }
    }

    pub(crate) fn contiguous(&self) -> bool {
        self.length == 1 || self.stride == self.format.size() as i128
    }

    pub(crate) fn item_size(&self) -> usize {
        self.format.size()
    }

    pub(crate) fn with_writable_bytes<T>(
        &self,
        heap: &Heap,
        operation: impl FnOnce(&mut [u8]) -> T,
    ) -> RuntimeResult<T> {
        if self.readonly {
            return Err(RuntimeError::TypeError(
                "readinto() argument must be read-write bytes-like object, not memoryview".into(),
            ));
        }
        if self.length != 0 && !self.contiguous() {
            return Err(RuntimeError::BufferError(
                "memoryview: underlying buffer is not C-contiguous".into(),
            ));
        }
        let owner = self.owner.object().expect("writable memoryview owner");
        let end = self.offset + self.length * self.format.size();
        heap.mutate_bytearray(owner, false, |buffer| {
            Ok(operation(&mut buffer[self.offset..end]))
        })
    }

    fn offset_at(&self, index: usize) -> usize {
        (self.offset as i128 + self.stride * index as i128)
            .try_into()
            .expect("view slice remains within native buffer bounds")
    }

    pub(crate) fn get(&self, heap: &Heap, index: usize) -> RuntimeResult<Value> {
        let offset = self.offset_at(index);
        let number = self.with_bytes(heap, |bytes| {
            self.format
                .read(&bytes[offset..offset + self.format.size()])
        })?;
        Ok(Value::Int(number.into()))
    }

    pub(crate) fn bytes(&self, heap: &Heap) -> RuntimeResult<Vec<u8>> {
        self.with_bytes(heap, |bytes| {
            let width = self.format.size();
            if self.contiguous() {
                return bytes[self.offset..self.offset + self.length * width].to_vec();
            }
            let mut result = Vec::with_capacity(self.length * width);
            for index in 0..self.length {
                let start = self.offset_at(index);
                result.extend_from_slice(&bytes[start..start + width]);
            }
            result
        })
    }

    fn slice(mut self, bounds: crate::slices::Bounds) -> RuntimeResult<Self> {
        let (start, stop) = bounds.normalized_for_length(self.length.into());
        let step_limit = isize::MAX as i128;
        let step = bounds
            .step
            .max(BigInt::from(-step_limit))
            .min(BigInt::from(step_limit));
        let count: BigInt = if step.is_positive() && start < stop {
            (&stop - &start - 1) / &step + 1
        } else if step.is_negative() && start > stop {
            (&start - &stop - 1) / -&step + 1
        } else {
            BigInt::zero()
        };
        self.length = count.to_usize().expect("normalized memoryview slice count");
        if self.length != 0 {
            self.offset =
                self.offset_at(start.to_usize().expect("normalized memoryview slice start"));
        }
        self.stride = self
            .stride
            .checked_mul(step.to_i128().expect("bounded slice step"))
            .ok_or(RuntimeError::Unsupported(
                "memoryview stride exceeds native layout limits",
            ))?;
        Ok(self)
    }

    fn cast(mut self, format: Format) -> RuntimeResult<Self> {
        if !self.contiguous() {
            return Err(RuntimeError::TypeError(
                "memoryview: casts are restricted to C-contiguous views".into(),
            ));
        }
        if self.format != Format::UnsignedByte && format != Format::UnsignedByte {
            return Err(RuntimeError::TypeError(
                "memoryview: cannot cast between two non-byte formats".into(),
            ));
        }
        let size = self.length * self.format.size();
        if !size.is_multiple_of(format.size()) {
            return Err(RuntimeError::TypeError(
                "memoryview: length is not a multiple of itemsize".into(),
            ));
        }
        self.format = format;
        self.length = size / format.size();
        self.stride = format.size() as i128;
        Ok(self)
    }
}

fn non_buffer_error(heap: &Heap, owner: &Value) -> RuntimeResult<RuntimeError> {
    let name = heap.type_metadata(heap.type_of(owner)?)?.name;
    Ok(RuntimeError::TypeError(format!("memoryview: a bytes-like object is required, not '{name}'")))
}

impl Heap {
    pub(crate) fn construct_memory_view(&self, call: &CallArgs) -> RuntimeResult<RootGuard> {
        let [Argument::Positional(owner)] = call.arguments.as_slice() else {
            return Err(RuntimeError::TypeError(
                "memoryview() requires one positional argument".into(),
            ));
        };
        let view = MemoryView::new(self, owner.clone())?;
        self.root(Value::Object(self.allocate_memory_view(view)?))
    }

    pub(crate) fn initialize_memory_view_type(&self, class: ObjectHandle) -> RuntimeResult<()> {
        for (name, code) in [
            ("__getitem__", get_item as NativeCode),
            ("__setitem__", set_item),
            ("__len__", view_len),
        ] {
            let descriptor = self.slot_wrapper_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        for (name, code) in [
            ("__enter__", enter as NativeCode),
            ("__exit__", exit),
            ("tobytes", to_bytes),
            ("tolist", to_list),
            ("release", release),
            ("toreadonly", to_readonly),
            ("cast", cast),
        ] {
            let descriptor = self.method_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        for (name, code) in [
            ("obj", owner as NativeCode),
            ("format", format),
            ("itemsize", itemsize),
            ("nbytes", nbytes),
            ("ndim", ndim),
            ("shape", shape),
            ("strides", strides),
            ("readonly", readonly),
            ("contiguous", contiguous),
            ("c_contiguous", contiguous),
            ("f_contiguous", contiguous),
        ] {
            let descriptor = self.getset_descriptor(class, name, None, Some(code), None)?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        Ok(())
    }

    pub(crate) fn memory_view_attribute(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let class = self.builtin_type(BuiltinType::MemoryView)?;
        if name == "__class__" {
            return self.root(Value::Object(class));
        }
        if let Some(descriptor) = self.lookup_type_attr(class, name)? {
            return self.descriptor_get(descriptor, Some(Value::Object(handle)), class);
        }
        Err(RuntimeError::AttributeMissing {
            object: handle,
            name: name.into(),
        })
    }
}

fn receiver(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: &BoundCall,
    count: usize,
) -> RuntimeResult<ObjectHandle> {
    if !call.varkw.is_empty() || call.varargs.len() != count {
        return Err(RuntimeError::TypeError(
            "invalid memoryview method arguments".into(),
        ));
    }
    heap.native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected memoryview".into()))
}

fn position(heap: &Heap, value: &Value, length: usize) -> RuntimeResult<usize> {
    let Value::Int(mut number) = native_operator_index(heap, value)? else {
        unreachable!("operator.index returns an integer")
    };
    if number.is_negative() {
        number += length;
    }
    number
        .to_usize()
        .filter(|number| *number < length)
        .ok_or_else(|| RuntimeError::IndexError("index out of bounds on dimension 1".into()))
}

fn get_item(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, 1)?;
    let view = heap.memory_view(handle)?;
    let item = &call.varargs[0];
    if let Some([start, stop, step]) = crate::slice_objects::item_parts(heap, item)? {
        let bounds = crate::slices::Bounds::unpack(heap, Some(start), Some(stop), Some(step))?;
        return Ok(Value::Object(
            heap.allocate_memory_view(heap.memory_view(handle)?.slice(bounds)?)?,
        ));
    }
    let index = position(heap, item, view.length)?;
    heap.memory_view(handle)?.get(heap, index)
}

fn set_item(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, 2)?;
    let view = heap.memory_view(handle)?;
    if view.readonly {
        return Err(RuntimeError::TypeError(
            "cannot modify read-only memory".into(),
        ));
    }
    if crate::slice_objects::item_parts(heap, &call.varargs[0])?.is_some() {
        return Err(RuntimeError::Unsupported(
            "memoryview slice assignment is not implemented",
        ));
    }
    let index = position(heap, &call.varargs[0], view.length)?;
    let Value::Int(value) =
        native_operator_index(heap, &call.varargs[1]).map_err(|error| match error {
            RuntimeError::TypeError(_) => RuntimeError::TypeError(format!(
                "memoryview: invalid type for format '{}'",
                view.format.code()
            )),
            other => other,
        })?
    else {
        unreachable!("operator.index returns an integer")
    };
    let max = if view.format == Format::UnsignedByte {
        u32::from(u8::MAX)
    } else {
        u32::MAX
    };
    let number = value
        .to_u32()
        .filter(|number| *number <= max)
        .ok_or_else(|| {
            RuntimeError::ValueError(format!(
                "memoryview: invalid value for format '{}'",
                view.format.code()
            ))
        })?;
    let view = heap.memory_view(handle)?;
    let offset = view.offset_at(index);
    let backing = view.owner.object().expect("writable bytearray owner");
    heap.mutate_bytearray(backing, false, |bytes| {
        match view.format {
            Format::UnsignedByte => bytes[offset] = number as u8,
            Format::UnsignedInt => {
                bytes[offset..offset + size_of::<u32>()].copy_from_slice(&number.to_ne_bytes())
            }
        }
        Ok(Value::None)
    })
}

fn view_len(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Int(
        heap.memory_view(receiver(heap, env, &call, 0)?)?
            .length
            .into(),
    ))
}

fn release(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    heap.release_memory_view(receiver(heap, env, &call, 0)?)?;
    Ok(Value::None)
}

fn enter(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, 0)?;
    heap.memory_view(handle)?;
    Ok(Value::Object(handle))
}

fn exit(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    heap.release_memory_view(receiver(heap, env, &call, 3)?)?;
    Ok(Value::None)
}

fn cast(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let view = heap.memory_view(receiver(heap, env, &call, 1)?)?;
    let Value::Unicode(format) = &call.varargs[0] else {
        return Err(RuntimeError::TypeError(
            "memoryview: argument 'format' must be str".into(),
        ));
    };
    let format = match &**format {
        "B" => Format::UnsignedByte,
        "I" => Format::UnsignedInt,
        _ => {
            return Err(RuntimeError::Unsupported(
                "memoryview cast format is not implemented",
            ));
        }
    };
    Ok(Value::Object(
        heap.allocate_memory_view(view.cast(format)?)?,
    ))
}

fn to_bytes(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(
        heap.memory_view(receiver(heap, env, &call, 0)?)?
            .bytes(heap)?,
    ))
}

fn to_list(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let view = heap.memory_view(receiver(heap, env, &call, 0)?)?;
    let values = view.with_bytes(heap, |bytes| {
        (0..view.length)
            .map(|index| {
                let start = view.offset_at(index);
                Value::Int(
                    view.format
                        .read(&bytes[start..start + view.format.size()])
                        .into(),
                )
            })
            .collect()
    })?;
    Ok(Value::Object(heap.list(values)?))
}

fn to_readonly(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let mut view = heap.memory_view(receiver(heap, env, &call, 0)?)?;
    view.readonly = true;
    Ok(Value::Object(heap.allocate_memory_view(view)?))
}

fn owner(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(heap.memory_view(receiver(heap, env, &call, 0)?)?.owner)
}

fn format(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(
        heap.memory_view(receiver(heap, env, &call, 0)?)?
            .format
            .code(),
    ))
}

fn itemsize(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Int(
        heap.memory_view(receiver(heap, env, &call, 0)?)?
            .format
            .size()
            .into(),
    ))
}

fn nbytes(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let view = heap.memory_view(receiver(heap, env, &call, 0)?)?;
    Ok(Value::Int((view.length * view.format.size()).into()))
}

fn ndim(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    heap.memory_view(receiver(heap, env, &call, 0)?)?;
    Ok(Value::from(1_i64))
}

fn shape(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let view = heap.memory_view(receiver(heap, env, &call, 0)?)?;
    Ok(Value::Object(
        heap.tuple(vec![Value::Int(view.length.into())])?,
    ))
}

fn strides(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let view = heap.memory_view(receiver(heap, env, &call, 0)?)?;
    Ok(Value::Object(
        heap.tuple(vec![Value::Int(view.stride.into())])?,
    ))
}

fn readonly(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Bool(
        heap.memory_view(receiver(heap, env, &call, 0)?)?.readonly,
    ))
}

fn contiguous(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Bool(
        heap.memory_view(receiver(heap, env, &call, 0)?)?
            .contiguous(),
    ))
}
