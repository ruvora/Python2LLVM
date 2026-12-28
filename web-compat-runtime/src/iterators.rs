//! Native builtin and Python special-method iteration, without a Python VM.
use crate::{
    BuiltinType, Heap, ObjectHandle, ObjectKind, RootGuard, RuntimeError, RuntimeResult, Value,
    invoke_special,
};
use num_traits::ToPrimitive;

/// Unobservable cursor used by an ordinary source `for` statement. Iterators
/// explicitly produced by `iter()` or a Python method keep their identity.
pub struct SourceLoop(LoopCursor);

enum LoopCursor {
    Sequence { source: ObjectHandle, _root: RootGuard, index: usize, list: bool },
    Range { next: Option<i64>, stop: i64, step: i64 },
    Protocol(RootGuard),
}

impl SourceLoop {
    pub fn new(heap: &Heap, value: Value) -> RuntimeResult<Self> {
        if let Some(source) = value.object() {
            let kind = heap.kind(source)?;
            if matches!(kind, ObjectKind::List | ObjectKind::Tuple)
                && heap.exact_sequence_len(source)?.is_some()
            {
                return Ok(Self(LoopCursor::Sequence {
                    source, _root: heap.root(value)?, index: 0, list: kind == ObjectKind::List,
                }));
            }
            if kind == ObjectKind::Range {
                let range = heap.range_info(source)?;
                if let (Some(start), Some(stop), Some(step)) =
                    (range.start.to_i64(), range.stop.to_i64(), range.step.to_i64())
                {
                    return Ok(Self(LoopCursor::Range { next: Some(start), stop, step }));
                }
            }
        }
        Ok(Self(LoopCursor::Protocol(iter_value(heap, &value)?)))
    }

    pub fn next(&mut self, heap: &Heap) -> RuntimeResult<Option<Value>> {
        match &mut self.0 {
            LoopCursor::Sequence { source, index, list, .. } => {
                // Fetch the live element on every step, since the body can
                // append, remove or replace elements in an exact list.
                let value = if *list {
                    heap.list_item_at(*source, *index)?
                } else {
                    heap.tuple_item_at(*source, *index)?
                };
                *index += usize::from(value.is_some());
                Ok(value)
            }
            LoopCursor::Range { next, stop, step } => {
                let Some(value) = *next else { return Ok(None) };
                if (*step > 0 && value >= *stop) || (*step < 0 && value <= *stop) {
                    return Ok(None);
                }
                // If adding the step leaves i64, it also passes the i64 stop.
                *next = value.checked_add(*step);
                Ok(Some(Value::from(value)))
            }
            LoopCursor::Protocol(iterator) => iterator_next(heap, &iterator.get()?)?
                .map(|root| root.get()).transpose(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum IteratorKind {
    CallableSentinel,
    Formatter,
    FormatterFieldName,
    List,
    ListReverse,
    Deque { reverse: bool, length: usize, version: u64, failed: bool },
    ReverseSequence,
    Tuple,
    Template,
    GenericAlias,
    Dict {
        expected_len: usize,
        remaining: usize,
        failed: bool,
    },
    DictView {
        kind: crate::DictionaryViewKind,
        reverse: bool,
        expected_len: usize,
        remaining: usize,
        failed: bool,
    },
    Set {
        expected_len: usize,
        failed: bool,
    },
    Unicode { ascii: bool },
    Bytes,
    ByteArray,
    Array,
    MemoryView,
    Sequence,
}
#[derive(Clone, Debug)]
pub(crate) struct IteratorState {
    pub source: Option<Value>,
    pub index: usize,
    pub kind: IteratorKind,
}

fn has_special(heap: &Heap, value: &Value, name: &str) -> RuntimeResult<bool> {
    match heap.special_class(value)? {
        Some(class) => Ok(heap.lookup_type_attr(class, name)?.is_some()),
        None => Ok(false),
    }
}
fn iterator_result(heap: &Heap, result: RootGuard) -> RuntimeResult<RootGuard> {
    let value = result.get()?;
    if let Some(handle) = value.object() {
        if matches!(
            heap.kind(handle)?,
            ObjectKind::Iterator
                | ObjectKind::Generator
                | ObjectKind::CoroutineWrapper
                | ObjectKind::AsyncGeneratorASend
                | ObjectKind::AsyncGeneratorAThrow
                | ObjectKind::AnextAwaitable
        ) || has_special(heap, &value, "__next__")?
        {
            return Ok(result);
        }
    }
    Err(RuntimeError::TypeError(format!(
        "iter() returned non-iterator of type '{}'",
        crate::async_protocol::type_name(heap, &value)?
    )))
}

/// Return the native iterator identity, invoking class-level __iter__ when set.
/// Missing __iter__ alone permits the legacy __getitem__ sequence fallback.
pub fn iter_value(heap: &Heap, value: &Value) -> RuntimeResult<RootGuard> {
    let _value = heap.root(value.clone())?;
    if let Some(h)=value.object().filter(|h|heap.kind(*h)==Ok(ObjectKind::List)) {if heap.list_native_class(h)?.is_some(){if let Some(iterator)=invoke_special(heap,value,"__iter__",&[])? {return iterator_result(heap,iterator);}}}
    if let Some(h)=value.object().filter(|h|heap.kind(*h)==Ok(ObjectKind::Tuple)) {
        if heap.tuple_native_class(h)?.is_some() {
            if let Some(iterator)=invoke_special(heap,value,"__iter__",&[])? {return iterator_result(heap,iterator);}
        }
    }
    let kind = match value {
        Value::Unicode(text) => Some(IteratorKind::Unicode { ascii: text.is_ascii() }),
        Value::Bytes(_) => Some(IteratorKind::Bytes),
        Value::Object(handle) => match heap.kind(*handle)? {
            ObjectKind::MappingProxy => {
                return iter_value(
                    heap,
                    &Value::Object(heap.mapping_proxy_dictionary(*handle)?),
                );
            }
            ObjectKind::FrameLocalsProxy => {
                let keys = heap.frame_locals_keys(*handle)?;
                return iter_value(heap, &keys.get()?);
            }
            ObjectKind::Iterator
            | ObjectKind::Generator
            | ObjectKind::CoroutineWrapper
            | ObjectKind::AsyncGeneratorASend
            | ObjectKind::AsyncGeneratorAThrow
            | ObjectKind::AnextAwaitable => {
                return heap.root(value.clone());
            }
            ObjectKind::Coroutine => {
                return Err(RuntimeError::TypeError(
                    "'coroutine' object is not iterable".into(),
                ));
            }
            ObjectKind::AsyncGenerator => {
                return Err(RuntimeError::TypeError(
                    "'async_generator' object is not iterable".into(),
                ));
            }
            ObjectKind::List => Some(IteratorKind::List),
            ObjectKind::Deque => return heap.root(Value::Object(heap.deque_iterator(*handle, false)?)),
            ObjectKind::ByteArray => Some(IteratorKind::ByteArray),
            ObjectKind::MemoryView => {
                heap.memory_view(*handle)?;
                Some(IteratorKind::MemoryView)
            }
            ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct => Some(IteratorKind::Tuple),
            ObjectKind::Template => Some(IteratorKind::Template),
            ObjectKind::GenericAlias => Some(IteratorKind::GenericAlias),
            ObjectKind::Interpolation => {
                return Err(RuntimeError::TypeError(
                    "'string.templatelib.Interpolation' object is not iterable".into(),
                ));
            }
            ObjectKind::Dict => {
                let len = heap.dict_len(*handle)?;
                Some(IteratorKind::Dict { expected_len: len, remaining: len, failed: false })
            }
            ObjectKind::DictKeys | ObjectKind::DictValues | ObjectKind::DictItems => {
                return heap.dictionary_view_iterator(*handle,false);
            }
            ObjectKind::Set | ObjectKind::FrozenSet => {
                if let Some(class) = heap.set_native_class(*handle)? {
                    if heap.lookup_type_attr(class, "__iter__")? == Some(Value::None) {
                        return Err(RuntimeError::TypeError(format!("'{}' object is not iterable",
                            heap.type_metadata(class)?.name)));
                    }
                    if let Some(iterator) = invoke_special(heap, value, "__iter__", &[])? {
                        return iterator_result(heap, iterator);
                    }
                }
                return native_set_iterator(heap, *handle);
            }
            _ => None,
        },
        _ => None,
    };
    if let Some(kind) = kind {
        let iterator = heap.native_iterator(IteratorState {
            source: Some(value.clone()),
            index: 0,
            kind,
        })?;
        return heap.root(Value::Object(iterator));
    }
    if let Some(class) = heap.special_class(value)? {
        if heap.lookup_type_attr(class, "__iter__")? == Some(Value::None) {
            return Err(RuntimeError::TypeError(format!(
                "'{}' object is not iterable",
                crate::async_protocol::type_name(heap, value)?
            )));
        }
    }
    if let Some(iterator) = invoke_special(heap, value, "__iter__", &[])? {
        return iterator_result(heap, iterator);
    }
    if has_special(heap, value, "__getitem__")? {
        let iterator = heap.native_iterator(IteratorState {
            source: Some(value.clone()),
            index: 0,
            kind: IteratorKind::Sequence,
        })?;
        return heap.root(Value::Object(iterator));
    }
    Err(RuntimeError::TypeError(format!(
        "'{}' object is not iterable",
        heap.type_metadata(heap.type_of(value)?)?.name
    )))
}

pub(crate) fn native_set_iterator(heap: &Heap, handle: ObjectHandle) -> RuntimeResult<RootGuard> {
    let _source = heap.root(Value::Object(handle))?;
    let iterator = heap.native_iterator(IteratorState {
        source: Some(Value::Object(handle)),
        index: 0,
        kind: IteratorKind::Set {
            expected_len: heap.set_len(handle)?,
            failed: false,
        },
    })?;
    heap.root(Value::Object(iterator))
}

fn stopped(heap: &Heap) -> RuntimeResult<RootGuard> {
    let exception = heap.builtin_exception(BuiltinType::StopIteration, vec![], None)?;
    Err(heap.raise(exception)?)
}
fn finish(heap: &Heap, iterator: ObjectHandle) -> RuntimeResult<RootGuard> {
    heap.exhaust_iterator(iterator)?;
    stopped(heap)
}
fn native_next(heap: &Heap, iterator: ObjectHandle) -> RuntimeResult<RootGuard> {
    let state = heap.iterator_state(iterator)?;
    let Some(source) = state.source else {
        return stopped(heap);
    };
    let mut advance = 1;
    let value = match state.kind {
        IteratorKind::CallableSentinel => {
            return crate::iterator_types::callable::next(heap, iterator, source);
        }
        kind @ (IteratorKind::Formatter | IteratorKind::FormatterFieldName) => {
            let text = heap.native_unicode(&source)?.expect("native format iterator source");
            let mut cursor = state.index;
            let result = match kind {
                IteratorKind::Formatter => crate::native_string::next_part(heap, &text, &mut cursor),
                IteratorKind::FormatterFieldName => crate::native_string::next_access(heap, &text, &mut cursor),
                _ => unreachable!(),
            };
            // CPython consumes the invalid character before reporting an error.
            // Retain the original text for the lifetime of either iterator.
            heap.advance_iterator(iterator, cursor - state.index)?;
            return match result? {
                Some(value) => heap.root(value),
                None => stopped(heap),
            };
        }
        IteratorKind::Deque { reverse, length, version, .. } => {
            let (changed, value) = heap.read_deque(source.object().unwrap(), |deque| {
                if deque.version != version { return (true, None); }
                let value = (state.index < length).then(|| {
                    let index = if reverse { length - 1 - state.index } else { state.index };
                    deque.items[index].clone()
                });
                (false, value)
            })?;
            if changed {
                heap.mark_deque_iterator_mutated(iterator)?;
                return Err(RuntimeError::RuntimeError("deque mutated during iteration".into()));
            }
            let Some(value) = value else { return stopped(heap); };
            let root = heap.root(value)?;
            heap.advance_iterator(iterator, 1)?;
            return Ok(root);
        }
        IteratorKind::ListReverse => {
            if state.index == 0 { return finish(heap, iterator); }
            let value = heap.list_item_at(source.object().unwrap(), state.index - 1)?;
            return match value {
                Some(value)=>{let value=heap.root(value)?;heap.set_reverse_iterator_cursor(iterator,state.index-1)?;Ok(value)},
                None=>finish(heap,iterator),
            };
        }
        IteratorKind::ReverseSequence => {
            if state.index == 0 { return finish(heap, iterator); }
            match crate::get_item(heap,source,Value::Int((state.index-1).into())) {
                // reversed uses the index captured before __getitem__, unlike
                // forward sequence iteration's live post-callback increment.
                Ok(value)=>{let value=heap.root(value)?;heap.set_reverse_iterator_cursor(iterator,state.index-1)?;return Ok(value);},
                Err(error)=>{
                    heap.exhaust_iterator(iterator)?;
                    if heap.error_matches(&error,BuiltinType::IndexError)? || heap.error_matches(&error,BuiltinType::StopIteration)? {
                        if let RuntimeError::Raised(exception)=error {heap.clear_exception(exception)?;}
                        return stopped(heap);
                    }
                    return Err(error);
                }
            }
        }
        IteratorKind::List => heap.list_item_at(source.object().unwrap(), state.index)?,
        IteratorKind::GenericAlias => {
            let info = heap.generic_alias_info(source.object().unwrap())?;
            let value = heap.root(Value::Object(heap.generic_alias(
                info.origin,
                Value::Object(info.arguments),
                true,
            )?))?;
            heap.exhaust_iterator(iterator)?;
            return Ok(value);
        }
        IteratorKind::Tuple => heap.tuple_item_at(source.object().unwrap(), state.index)?,
        IteratorKind::Template => {
            let metadata = heap.template_info(source.object().unwrap())?;
            if state.index % 2 == 1 {
                heap.tuple_item_at(metadata.interpolations, state.index / 2)?
            } else {
                match heap.tuple_item_at(metadata.strings, state.index / 2)? {
                    Some(Value::Unicode(value)) if value.is_empty() => {
                        advance = 2;
                        heap.tuple_item_at(metadata.interpolations, state.index / 2)?
                    }
                    value => value,
                }
            }
        }
        IteratorKind::Dict {
            expected_len,
            remaining,
            failed,
        } => {
            let (len, item) = heap.dictionary_key_cursor(source.object().unwrap(), state.index)?;
            if failed || len != expected_len {
                heap.dict_iterator_step(iterator, None)?;
                return Err(RuntimeError::RuntimeError(
                    "dictionary changed size during iteration".into(),
                ));
            }
            if let Some((serial, key)) = item {
                if remaining == 0 {
                    heap.exhaust_iterator(iterator)?;
                    return Err(RuntimeError::RuntimeError(
                        "dictionary keys changed during iteration".into(),
                    ));
                }
                let value = heap.root(key)?;
                heap.dict_iterator_step(iterator, Some(serial))?;
                return Ok(value);
            }
            None
        }
        IteratorKind::DictView {kind,reverse,expected_len,remaining,failed} => {
            let dictionary=source.object().unwrap();
            let (len,item)=heap.dictionary_view_cursor(dictionary,state.index,reverse)?;
            if failed || len!=expected_len {
                heap.dictionary_view_iterator_step(iterator,None)?;
                return Err(RuntimeError::RuntimeError("dictionary changed size during iteration".into()));
            }
            if let Some((serial,key,value))=item {
                if !reverse && remaining==0 {
                    heap.exhaust_iterator(iterator)?;
                    return Err(RuntimeError::RuntimeError("dictionary keys changed during iteration".into()));
                }
                let value=match kind {
                    crate::DictionaryViewKind::Keys=>key,
                    crate::DictionaryViewKind::Values=>value,
                    crate::DictionaryViewKind::Items=>Value::Object(heap.tuple(vec![key,value])?),
                };
                let result=heap.root(value)?;
                heap.dictionary_view_iterator_step(iterator,Some(serial))?;
                return Ok(result);
            }
            None
        }
        IteratorKind::Set {
            expected_len,
            failed,
        } => {
            let dictionary = heap.set_dictionary(source.object().unwrap())?;
            let (len, item) = heap.dictionary_key_cursor(dictionary, state.index)?;
            if failed || len != expected_len {
                heap.set_iterator_step(iterator, None)?;
                return Err(RuntimeError::RuntimeError(
                    "Set changed size during iteration".into(),
                ));
            }
            if let Some((serial, value)) = item {
                let result = heap.root(value)?;
                heap.set_iterator_step(iterator, Some(serial))?;
                return Ok(result);
            }
            None
        }
        IteratorKind::Unicode { .. } => {
            let text=heap.native_unicode(&source)?.expect("native Unicode iterator source");
            text.get(state.index..)
                .and_then(|tail| tail.chars().next())
                .map(|character| {
                    advance = character.len_utf8();
                    Value::from(character.to_string())
                })
        }
        IteratorKind::Bytes => {
            let bytes = match source {
                Value::Bytes(bytes) => bytes,
                _ => heap.native_bytes(&source)?.expect("native bytes iterator source"),
            };
            bytes
                .get(state.index)
                .map(|byte| Value::from(i64::from(*byte)))
        }
        IteratorKind::ByteArray => heap.bytearray_data(source.object().unwrap(), |data| {
            data.get(state.index).map(|byte| Value::from(i64::from(*byte)))
        })?,
        IteratorKind::Array => crate::native_array::iterator_item(heap, &source, state.index)?,
        IteratorKind::MemoryView => {
            let view = heap.memory_view(source.object().unwrap())?;
            (state.index < view.length).then(|| view.get(heap, state.index)).transpose()?
        }
        IteratorKind::Sequence => {
            if state.index > isize::MAX as usize {
                return Err(RuntimeError::OverflowError("iter index too large".into()));
            }
            match invoke_special(
                heap,
                &source,
                "__getitem__",
                &[Value::Int(state.index.into())],
            ) {
                Ok(Some(result)) => {
                    // Use the current cursor after a reentrant user callback,
                    // rather than overwriting a nested next() increment.
                    heap.advance_iterator(iterator, 1)?;
                    return Ok(result);
                }
                Ok(None) => {
                    return Err(RuntimeError::TypeError(
                        "sequence no longer has __getitem__".into(),
                    ));
                }
                Err(error) => {
                    if heap.error_matches(&error, BuiltinType::IndexError)?
                        || heap.error_matches(&error, BuiltinType::StopIteration)?
                    {
                        if let RuntimeError::Raised(exception) = error {
                            heap.clear_exception(exception)?;
                        }
                        return finish(heap, iterator);
                    }
                    return Err(error);
                }
            }
        }
    };
    if let Some(value) = value {
        let result = heap.root(value)?;
        heap.advance_iterator(iterator, advance)?;
        Ok(result)
    } else {
        finish(heap, iterator)
    }
}

/// Builtin next. User __next__ errors, including StopIteration subclasses,
/// preserve the exact exception identity and do not permanently close the object.
pub fn next_value(heap: &Heap, iterator: &Value) -> RuntimeResult<RootGuard> {
    let _iterator = heap.root(iterator.clone())?;
    if let Some(handle) = iterator.object() {
        if heap.kind(handle)? == ObjectKind::Generator {
            return heap.generator_next(handle);
        }
        if heap.kind(handle)? == ObjectKind::AnextAwaitable {
            return heap.anext_awaitable_next(handle);
        }
        if matches!(
            heap.kind(handle)?,
            ObjectKind::AsyncGeneratorASend | ObjectKind::AsyncGeneratorAThrow
        ) {
            return heap.async_generator_operation_send(handle, Value::None);
        }
        if heap.kind(handle)? == ObjectKind::AsyncGenerator {
            return Err(RuntimeError::TypeError(
                "'async_generator' object is not an iterator".into(),
            ));
        }
        if heap.kind(handle)? == ObjectKind::CoroutineWrapper {
            return heap.coroutine_send(heap.coroutine_wrapper_target(handle)?, Value::None);
        }
        if heap.kind(handle)? == ObjectKind::Coroutine {
            return Err(RuntimeError::TypeError(
                "'coroutine' object is not an iterator".into(),
            ));
        }
        if heap.kind(handle)? == ObjectKind::Iterator {
            return native_next(heap, handle);
        }
    }
    invoke_special(heap, iterator, "__next__", &[])?
        .ok_or_else(|| RuntimeError::TypeError("object is not an iterator".into()))
}

/// The two-argument next form catches only typed StopIteration ancestry.
pub fn next_or_default(heap: &Heap, iterator: &Value, default: &Value) -> RuntimeResult<RootGuard> {
    let _default = heap.root(default.clone())?;
    match next_value(heap, iterator) {
        Ok(value) => Ok(value),
        Err(error) if heap.error_matches(&error, BuiltinType::StopIteration)? => {
            if let RuntimeError::Raised(exception) = error {
                heap.clear_exception(exception)?;
            }
            heap.root(default.clone())
        }
        Err(error) => Err(error),
    }
}

/// AOT for-loop adapter. A yielded None is Some(root(None)); only a typed
/// StopIteration error becomes the outer None and is acknowledged here.
pub fn get_iterator(heap: &Heap, value: Value) -> RuntimeResult<RootGuard> {
    iter_value(heap, &value)
}
pub fn iterator_next(heap: &Heap, iterator: &Value) -> RuntimeResult<Option<RootGuard>> {
    match next_value(heap, iterator) {
        Ok(value) => Ok(Some(value)),
        Err(error) if heap.error_matches(&error, BuiltinType::StopIteration)? => {
            if let RuntimeError::Raised(exception) = error {
                heap.clear_exception(exception)?;
            }
            Ok(None)
        }
        Err(error) => Err(error),
    }
}
