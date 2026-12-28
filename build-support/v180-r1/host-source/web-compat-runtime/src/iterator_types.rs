//! Canonical classes for the existing native primitive/sequence iterator states.
use crate::iterators::IteratorKind;
use crate::*;
mod reversed;
pub(crate) mod callable;

pub(crate) fn concrete_iterator_type(kind: BuiltinType) -> bool {
    matches!(
        kind,
        BuiltinType::BytesIterator
            | BuiltinType::ListReverseIterator
            | BuiltinType::Reversed
            | BuiltinType::ByteArrayIterator
            | BuiltinType::ArrayIterator
            | BuiltinType::MemoryIterator
            | BuiltinType::DequeIterator
            | BuiltinType::DequeReverseIterator
            | BuiltinType::ListIterator
            | BuiltinType::TupleIterator
            | BuiltinType::StrAsciiIterator
            | BuiltinType::StrIterator
            | BuiltinType::SequenceIterator
            | BuiltinType::CallableIterator
            | BuiltinType::FormatterIterator
            | BuiltinType::FormatterFieldNameIterator
    )
}

impl Heap {
    pub(crate) fn concrete_iterator_builtin(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<Option<BuiltinType>> {
        Ok(match self.iterator_state(handle)?.kind {
            IteratorKind::Bytes => Some(BuiltinType::BytesIterator),
            IteratorKind::ByteArray => Some(BuiltinType::ByteArrayIterator),
            IteratorKind::Array => Some(BuiltinType::ArrayIterator),
            IteratorKind::MemoryView => Some(BuiltinType::MemoryIterator),
            IteratorKind::Deque { reverse: false, .. } => Some(BuiltinType::DequeIterator),
            IteratorKind::Deque { reverse: true, .. } => Some(BuiltinType::DequeReverseIterator),
            IteratorKind::List => Some(BuiltinType::ListIterator),
            IteratorKind::ListReverse => Some(BuiltinType::ListReverseIterator),
            IteratorKind::ReverseSequence => Some(BuiltinType::Reversed),
            IteratorKind::Tuple => Some(BuiltinType::TupleIterator),
            IteratorKind::Unicode { ascii: true } => Some(BuiltinType::StrAsciiIterator),
            IteratorKind::Unicode { ascii: false } => Some(BuiltinType::StrIterator),
            IteratorKind::Sequence => Some(BuiltinType::SequenceIterator),
            IteratorKind::CallableSentinel => Some(BuiltinType::CallableIterator),
            IteratorKind::Formatter => Some(BuiltinType::FormatterIterator),
            IteratorKind::FormatterFieldName => Some(BuiltinType::FormatterFieldNameIterator),
            _ => None,
        })
    }

    pub(crate) fn concrete_iterator_attribute(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let kind = self
            .concrete_iterator_builtin(handle)?
            .ok_or(RuntimeError::Unsupported("not a primitive native iterator"))?;
        let class = self.builtin_type(kind)?;
        if name == "__class__" {
            return self.root(Value::Object(class));
        }
        if matches!(name, "__reduce__" | "__reduce_ex__" | "__setstate__") {
            return Err(RuntimeError::Unsupported(
                "native iterator serialization/state restoration is not implemented",
            ));
        }
        if let Some(method) = self.lookup_type_attr(class, name)? {
            return self.descriptor_get(method, Some(Value::Object(handle)), class);
        }
        Err(RuntimeError::AttributeMissing {
            object: handle,
            name: name.into(),
        })
    }

    pub(crate) fn readonly_concrete_iterator_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
        assigned: Option<Value>,
    ) -> RuntimeResult<()> {
        if name == "__class__" {
            return Err(RuntimeError::TypeError(match assigned {
                None => "can't delete __class__ attribute".into(),
                Some(value)
                    if value
                        .object()
                        .is_none_or(|h| self.kind(h) != Ok(ObjectKind::Type)) =>
                {
                    format!(
                        "__class__ must be set to a class, not '{}' object",
                        crate::async_protocol::type_name(self, &value)?
                    )
                }
                Some(_) => {
                    "__class__ assignment only supported for mutable types or ModuleType subclasses"
                        .into()
                }
            }));
        }
        let kind = self
            .concrete_iterator_builtin(handle)?
            .ok_or(RuntimeError::Unsupported("not a primitive native iterator"))?;
        let class = self.builtin_type(kind)?;
        let method = self.lookup_type_attr(class, name)?.is_some();
        let message = if method {
            format!("'{}' object attribute '{name}' is read-only", kind.name())
        } else {
            format!(
                "'{}' object has no attribute '{name}' and no __dict__ for setting new attributes",
                kind.name()
            )
        };
        let exception = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(message)],
            None,
        )?;
        if !method {
            self.exception_store_attribute_context(exception, "name", Some(Value::from(name)))?;
            self.exception_store_attribute_context(exception, "obj", Some(Value::Object(handle)))?;
        }
        Err(self.raise(exception)?)
    }

    pub(crate) fn initialize_concrete_iterator_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        self.initialize_reversed_type(kind, class)?;
        if !concrete_iterator_type(kind) {
            return Ok(());
        }
        for (name, code) in [
            ("__iter__", iterator_self as NativeCode),
            ("__next__", iterator_next),
        ] {
            let descriptor = self.slot_wrapper_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        if !matches!(kind, BuiltinType::MemoryIterator | BuiltinType::ArrayIterator | BuiltinType::CallableIterator
            | BuiltinType::FormatterIterator | BuiltinType::FormatterFieldNameIterator)
        {
            let descriptor = self.method_descriptor(class, "__length_hint__", None, iterator_hint)?;
            self.set_attr(class, "__length_hint__", Value::Object(descriptor))?;
        }
        Ok(())
    }

    pub(crate) fn concrete_iterator_length_hint(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<Value> {
        let state = self.iterator_state(handle)?;
        let Some(source) = state.source else {
            return Ok(Value::from(0));
        };
        let remaining = match state.kind {
            IteratorKind::List => self.list_len(source.object().unwrap())?.saturating_sub(state.index),
            IteratorKind::ListReverse => {
                let size = self.list_len(source.object().unwrap())?;
                if state.index <= size { state.index } else { 0 }
            }
            IteratorKind::ReverseSequence => {
                let size = length(self, &source)?;
                let current = self.iterator_state(handle)?;
                if current.source.is_some() && current.index <= size {
                    current.index
                } else {
                    0
                }
            }
            IteratorKind::Tuple => self.tuple_len(source.object().unwrap())?.saturating_sub(state.index),
            IteratorKind::Unicode { .. } => {
                let text=self.native_unicode(&source)?.expect("native Unicode iterator source");
                text.get(state.index..)
                    .map_or(0, |tail| tail.chars().count())
            }
            IteratorKind::Bytes => {
                let Value::Bytes(bytes) = source else {
                    unreachable!()
                };
                bytes.len().saturating_sub(state.index)
            }
            IteratorKind::ByteArray => self
                .bytearray_data(source.object().unwrap(), |data| data.len())?
                .saturating_sub(state.index),
            IteratorKind::Deque { length, failed, .. } => {
                if failed { 0 } else { length.saturating_sub(state.index) }
            }
            IteratorKind::Sequence => {
                let has_length = self
                    .special_class(&source)?
                    .map(|class| self.lookup_type_attr(class, "__len__"))
                    .transpose()?
                    .flatten()
                    .is_some();
                if !has_length {
                    return Ok(Value::NotImplemented);
                }
                // A missing length slot means NotImplemented; exceptions from
                // an existing slot, including TypeError, remain observable.
                let len = length(self, &source)?;
                // __len__ can call next() or exhaust this very iterator.
                let current = self.iterator_state(handle)?;
                if current.source.is_none() {
                    0
                } else {
                    len.saturating_sub(current.index)
                }
            }
            _ => {
                return Err(RuntimeError::TypeError(
                    "expected primitive native iterator".into(),
                ));
            }
        };
        Ok(Value::Int(remaining.into()))
    }
}

fn receiver(
    heap: &Heap,
    environment: Option<ObjectHandle>,
    call: &BoundCall,
) -> RuntimeResult<ObjectHandle> {
    if !call.varargs.is_empty() || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "iterator method takes no arguments".into(),
        ));
    }
    let handle = heap
        .native_method_receiver(environment)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected native iterator".into()))?;
    if heap.kind(handle)? != ObjectKind::Iterator
        || heap.concrete_iterator_builtin(handle)?.is_none()
    {
        return Err(RuntimeError::TypeError(
            "expected primitive native iterator".into(),
        ));
    }
    Ok(handle)
}
fn iterator_self(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::Object(receiver(heap, environment, &call)?))
}
fn iterator_next(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    next_value(heap, &Value::Object(receiver(heap, environment, &call)?))?.get()
}
fn iterator_hint(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    heap.concrete_iterator_length_hint(receiver(heap, environment, &call)?)
}
