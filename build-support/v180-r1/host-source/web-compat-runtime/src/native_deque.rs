//! Native storage and descriptors for the deque exported by original collections.
use crate::iterators::{IteratorKind, IteratorState};
use crate::modules::RegisteredModule;
use crate::*;
use num_traits::ToPrimitive;
use std::collections::VecDeque;

#[derive(Clone, Debug, Default)]
pub(crate) struct DequeState {
    pub items: VecDeque<Value>,
    pub maxlen: Option<usize>,
    pub version: u64,
}

impl DequeState {
    fn changed(&mut self) -> RuntimeResult<()> {
        self.version = self
            .version
            .checked_add(1)
            .ok_or(RuntimeError::Unsupported(
                "deque mutation version exhausted",
            ))?;
        Ok(())
    }

    fn append(&mut self, value: Value, left: bool) -> RuntimeResult<()> {
        self.changed()?;
        if left {
            self.items.push_front(value);
            if self.maxlen.is_some_and(|limit| self.items.len() > limit) {
                self.items.pop_back();
            }
        } else {
            self.items.push_back(value);
            if self.maxlen.is_some_and(|limit| self.items.len() > limit) {
                self.items.pop_front();
            }
        }
        Ok(())
    }
}

pub(crate) fn definition() -> RegisteredModule {
    RegisteredModule::Native {
        spec: ModuleSpec {
            name: "_collections".into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize_collections,
        provenance: ModuleProvenance::default(),
    }
}

fn initialize_collections(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment.ok_or_else(|| RuntimeError::TypeError("_collections requires a module".into()))?;
    for kind in [
        BuiltinType::Deque,
        BuiltinType::DefaultDict,
        BuiltinType::DequeIterator,
        BuiltinType::DequeReverseIterator,
    ] {
        let class = heap.builtin_type(kind)?;
        heap.set_attr(module, kind.name(), Value::Object(class))?;
    }
    Ok(Value::None)
}

impl Heap {
    pub(crate) fn construct_deque(&self, arguments: &CallArgs) -> RuntimeResult<RootGuard> {
        let call = Signature {
            parameters: vec![
                Parameter::defaulted("iterable", ParameterKind::PositionalOrKeyword, Value::None),
                Parameter::defaulted("maxlen", ParameterKind::PositionalOrKeyword, Value::None),
            ],
            ..Default::default()
        }
        .bind(arguments)?;
        let maxlen = call.get("maxlen").unwrap();
        let maxlen = if *maxlen == Value::None {
            None
        } else {
            let integer = self
                .native_integer(maxlen)?
                .ok_or_else(|| RuntimeError::TypeError("an integer is required".into()))?;
            let number = integer.to_isize().ok_or_else(|| {
                RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into())
            })?;
            Some(
                usize::try_from(number)
                    .map_err(|_| RuntimeError::ValueError("maxlen must be non-negative".into()))?,
            )
        };
        let handle = self.allocate_deque(DequeState {
            maxlen,
            ..Default::default()
        })?;
        let root = self.root(Value::Object(handle))?;
        let has_iterable = arguments.arguments.iter().any(|argument| match argument {
            Argument::Positional(_) => true,
            Argument::Keyword(name, _) => name == "iterable",
        });
        if has_iterable {
            extend_from(self, handle, call.get("iterable").unwrap().clone(), false)?;
        }
        Ok(root)
    }

    pub(crate) fn initialize_deque_type(&self, class: ObjectHandle) -> RuntimeResult<()> {
        for (name, code) in [
            ("append", append as NativeCode),
            ("appendleft", append_left),
            ("extend", extend),
            ("extendleft", extend_left),
            ("pop", pop),
            ("popleft", pop_left),
            ("clear", clear),
            ("rotate", rotate),
            ("reverse", reverse),
            ("copy", copy),
            ("__copy__", copy),
            ("insert", insert),
            ("remove", remove),
            ("__reversed__", reverse_iterator),
        ] {
            let descriptor = self.method_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        for (name, code) in [
            ("__len__", len as NativeCode),
            ("__iter__", forward_iterator),
            ("__repr__", repr),
            ("__getitem__", get_item),
            ("__setitem__", set_item),
            ("__delitem__", del_item),
        ] {
            let descriptor = self.slot_wrapper_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        self.set_attr(class, "__hash__", Value::None)?;
        let descriptor = self.getset_descriptor(class, "maxlen", None, Some(maxlen), None)?;
        self.set_attr(class, "maxlen", Value::Object(descriptor))
    }

    pub(crate) fn deque_attribute(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let class = self.builtin_type(BuiltinType::Deque)?;
        if name == "__class__" {
            return self.root(Value::Object(class));
        }
        if let Some(slot) = self.lookup_type_attr(class, name)? {
            return self.descriptor_get(slot, Some(Value::Object(handle)), class);
        }
        Err(RuntimeError::AttributeMissing {
            object: handle,
            name: name.into(),
        })
    }

    pub(crate) fn deque_iterator(
        &self,
        handle: ObjectHandle,
        reverse: bool,
    ) -> RuntimeResult<ObjectHandle> {
        let (length, version) =
            self.read_deque(handle, |deque| (deque.items.len(), deque.version))?;
        self.native_iterator(IteratorState {
            source: Some(Value::Object(handle)),
            index: 0,
            kind: IteratorKind::Deque {
                reverse,
                length,
                version,
                failed: false,
            },
        })
    }
}

fn receiver(
    heap: &Heap,
    environment: Option<ObjectHandle>,
    call: &BoundCall,
    method: &str,
    count: usize,
) -> RuntimeResult<ObjectHandle> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "deque.{method}() takes no keyword arguments"
        )));
    }
    if call.varargs.len() != count {
        return Err(RuntimeError::TypeError(format!(
            "deque.{method}() expected {count} arguments, got {}",
            call.varargs.len()
        )));
    }
    heap.native_method_receiver(environment)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected deque".into()))
}

fn append(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, "append", 1)?;
    heap.mutate_deque(handle, |deque| deque.append(call.varargs[0].clone(), false))?;
    Ok(Value::None)
}

fn append_left(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, "appendleft", 1)?;
    heap.mutate_deque(handle, |deque| deque.append(call.varargs[0].clone(), true))?;
    Ok(Value::None)
}

fn extend_from(heap: &Heap, handle: ObjectHandle, source: Value, left: bool) -> RuntimeResult<()> {
    let source = if source.object() == Some(handle) {
        let values = heap.read_deque(handle, |deque| deque.items.iter().cloned().collect())?;
        Value::Object(heap.list(values)?)
    } else {
        source
    };
    let iterator = get_iterator(heap, source)?;
    let iterator_value = iterator.get()?;
    let discard = heap.read_deque(handle, |deque| deque.maxlen == Some(0))?;
    while let Some(item) = iterator_next(heap, &iterator_value)? {
        if !discard {
            let value = item.get()?;
            heap.mutate_deque(handle, |deque| deque.append(value, left))?;
        }
    }
    Ok(())
}

fn extend(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, "extend", 1)?;
    extend_from(heap, handle, call.varargs[0].clone(), false)?;
    Ok(Value::None)
}

fn extend_left(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, "extendleft", 1)?;
    extend_from(heap, handle, call.varargs[0].clone(), true)?;
    Ok(Value::None)
}

fn remove_end(heap: &Heap, handle: ObjectHandle, left: bool) -> RuntimeResult<Value> {
    heap.mutate_deque(handle, |deque| {
        if deque.items.is_empty() {
            return Err(RuntimeError::IndexError("pop from an empty deque".into()));
        }
        deque.changed()?;
        Ok(if left {
            deque.items.pop_front()
        } else {
            deque.items.pop_back()
        }
        .unwrap())
    })
}

fn pop(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    remove_end(heap, receiver(heap, env, &call, "pop", 0)?, false)
}

fn pop_left(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    remove_end(heap, receiver(heap, env, &call, "popleft", 0)?, true)
}

fn clear(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, "clear", 0)?;
    heap.mutate_deque(handle, |deque| {
        if !deque.items.is_empty() {
            deque.changed()?;
            deque.items.clear();
        }
        Ok(Value::None)
    })
}

fn reverse(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, "reverse", 0)?;
    heap.mutate_deque(handle, |deque| {
        deque.items.make_contiguous().reverse();
        Ok(Value::None)
    })
}

fn rotate(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let count = usize::from(!call.varargs.is_empty());
    let handle = receiver(heap, env, &call, "rotate", count)?;
    let amount = match call.varargs.first() {
        Some(value) => ssize(heap, value)?,
        None => 1,
    };
    heap.mutate_deque(handle, |deque| {
        if deque.items.len() > 1 {
            deque.changed()?;
            deque
                .items
                .rotate_right(amount.rem_euclid(deque.items.len() as isize) as usize);
        }
        Ok(Value::None)
    })
}

fn ssize(heap: &Heap, value: &Value) -> RuntimeResult<isize> {
    let Value::Int(index) = native_operator_index(heap, value)? else {
        unreachable!("operator.index returns int")
    };
    index.to_isize().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into())
    })
}

fn item_index(heap: &Heap, value: &Value) -> RuntimeResult<isize> {
    if heap.native_integer(value)?.is_none()
        && heap
            .special_class(value)?
            .map(|class| heap.lookup_type_attr(class, "__index__"))
            .transpose()?
            .flatten()
            .is_none()
    {
        let name = heap.type_metadata(heap.type_of(value)?)?.name;
        return Err(RuntimeError::TypeError(format!(
            "sequence index must be integer, not '{name}'"
        )));
    }
    ssize(heap, value)
}

fn normal_index(index: isize, length: usize) -> RuntimeResult<usize> {
    let index = if index < 0 {
        index + length as isize
    } else {
        index
    };
    usize::try_from(index)
        .ok()
        .filter(|index| *index < length)
        .ok_or_else(|| RuntimeError::IndexError("deque index out of range".into()))
}

fn get_item(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, "__getitem__", 1)?;
    let index = item_index(heap, &call.varargs[0])?;
    heap.read_deque(handle, |deque| {
        Ok(deque.items[normal_index(index, deque.items.len())?].clone())
    })?
}

fn set_item(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, "__setitem__", 2)?;
    let index = item_index(heap, &call.varargs[0])?;
    heap.mutate_deque(handle, |deque| {
        let index = normal_index(index, deque.items.len())?;
        deque.items[index] = call.varargs[1].clone();
        Ok(Value::None)
    })
}

fn del_item(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, "__delitem__", 1)?;
    let index = item_index(heap, &call.varargs[0])?;
    heap.mutate_deque(handle, |deque| {
        let index = normal_index(index, deque.items.len())?;
        deque.changed()?;
        deque.items.remove(index);
        Ok(Value::None)
    })
}

fn insert(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, "insert", 2)?;
    let index = ssize(heap, &call.varargs[0])?;
    heap.mutate_deque(handle, |deque| {
        if deque.maxlen == Some(deque.items.len()) {
            return Err(RuntimeError::IndexError(
                "deque already at its maximum size".into(),
            ));
        }
        let length = deque.items.len() as isize;
        let index = if index < 0 { index + length } else { index }.clamp(0, length) as usize;
        deque.changed()?;
        deque.items.insert(index, call.varargs[1].clone());
        Ok(Value::None)
    })
}

fn remove(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, "remove", 1)?;
    let needle = &call.varargs[0];
    let (length, version) = heap.read_deque(handle, |deque| (deque.items.len(), deque.version))?;
    for index in 0..length {
        let candidate = heap.read_deque(handle, |deque| deque.items[index].clone())?;
        let _candidate = heap.root(candidate.clone())?;
        let equal = candidate
            .object()
            .is_some_and(|object| Some(object) == needle.object())
            || truthy(
                heap,
                &compare_values(heap, candidate, needle.clone(), Comparison::Equal)?,
            )?;
        if heap.read_deque(handle, |deque| deque.version != version)? {
            return Err(RuntimeError::IndexError(
                "deque mutated during iteration".into(),
            ));
        }
        if equal {
            return heap.mutate_deque(handle, |deque| {
                deque.changed()?;
                deque.items.remove(index);
                Ok(Value::None)
            });
        }
    }
    Err(RuntimeError::ValueError(
        "deque.remove(x): x not in deque".into(),
    ))
}

fn copy(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, "copy", 0)?;
    let state = heap.read_deque(handle, |deque| DequeState {
        items: deque.items.clone(),
        maxlen: deque.maxlen,
        version: 0,
    })?;
    Ok(Value::Object(heap.allocate_deque(state)?))
}

fn len(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    heap.read_deque(receiver(heap, env, &call, "__len__", 0)?, |deque| {
        Value::Int(deque.items.len().into())
    })
}

fn maxlen(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    heap.read_deque(receiver(heap, env, &call, "maxlen", 0)?, |deque| {
        deque
            .maxlen
            .map_or(Value::None, |length| Value::Int(length.into()))
    })
}

fn forward_iterator(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.deque_iterator(
        receiver(heap, env, &call, "__iter__", 0)?,
        false,
    )?))
}

fn reverse_iterator(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.deque_iterator(
        receiver(heap, env, &call, "__reversed__", 0)?,
        true,
    )?))
}

fn repr(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let handle = receiver(heap, env, &call, "__repr__", 0)?;
    Ok(Value::from(representation_value(
        heap,
        &Value::Object(handle),
    )?))
}
