//! Exception groups are real typed exceptions. Private immutable tree payloads
//! are traced only through their owning exception; the public SDK stays intact.
use crate::*;
use std::{collections::HashSet, rc::Rc};

#[derive(Clone, Debug)]
pub(crate) struct NativeExceptionGroup {
    pub message: Value,
    pub exceptions: ObjectHandle,
    pub sequence_repr: Option<String>,
}
impl NativeExceptionGroup {
    pub(crate) fn edges(&self) -> Vec<Value> {
        vec![self.message.clone(), Value::Object(self.exceptions)]
    }
}
impl Heap {
    pub(crate) fn create_exception_group(
        &self,
        mut class: ObjectHandle,
        arguments: Vec<Value>,
        cause: Option<ObjectHandle>,
    ) -> RuntimeResult<ObjectHandle> {
        let _roots = arguments
            .iter()
            .cloned()
            .chain([Value::Object(class)])
            .chain(cause.map(Value::Object))
            .map(|v| self.root(v))
            .collect::<RuntimeResult<Vec<_>>>()?;
        if arguments.len() != 2 {
            return Err(RuntimeError::TypeError(format!(
                "BaseExceptionGroup.__new__() takes exactly 2 arguments ({} given)",
                arguments.len()
            )));
        }
        let Value::Unicode(_) = &arguments[0] else {
            return Err(RuntimeError::TypeError(format!(
                "BaseExceptionGroup.__new__() argument 1 must be str, not {}",
                self.type_metadata(self.type_of(&arguments[0])?)?.name
            )));
        };
        let sequence = &arguments[1];
        let sequence_kind = sequence.object().map(|h| self.kind(h)).transpose()?;
        let actual_sequence = matches!(sequence, Value::Unicode(_) | Value::Bytes(_))
            || matches!(
                sequence_kind,
                Some(
                    ObjectKind::List
                        | ObjectKind::Tuple
                        | ObjectKind::Range
                        | ObjectKind::StatResult
                        | ObjectKind::SysFlags
                        | ObjectKind::TimeStruct
                )
            );
        let custom_sequence = matches!(
            sequence_kind,
            Some(ObjectKind::Instance | ObjectKind::Exception | ObjectKind::IntSubclass)
        ) && self
            .special_class(sequence)?
            .map(|c| self.lookup_type_attr(c, "__getitem__"))
            .transpose()?
            .flatten()
            .is_some();
        if !actual_sequence && !custom_sequence {
            return Err(RuntimeError::TypeError(
                "second argument (exceptions) must be a sequence".into(),
            ));
        }
        let sequence_repr = if matches!(sequence_kind, Some(ObjectKind::List | ObjectKind::Tuple)) {
            None
        } else {
            Some(crate::representation_value(self, sequence)?)
        };
        let tuple_value = self.tuple_construct(
            self.builtin_type(BuiltinType::Tuple)?,
            Some(sequence.clone()),
        )?;
        let tuple = tuple_value.object().expect("tuple constructor");
        let _tuple = self.root(tuple_value)?;
        let children = self.tuple_items(tuple)?;
        if children.is_empty() {
            return Err(RuntimeError::ValueError(
                "second argument (exceptions) must be a non-empty sequence".into(),
            ));
        }
        let base = self.builtin_type(BuiltinType::BaseException)?;
        let ordinary = self.builtin_type(BuiltinType::Exception)?;
        let mut has_base = false;
        for (index, child) in children.iter().enumerate() {
            let Some(child) = child
                .object()
                .filter(|h| self.kind(*h) == Ok(ObjectKind::Exception))
            else {
                return Err(RuntimeError::ValueError(format!(
                    "Item {index} of second argument (exceptions) is not an exception"
                )));
            };
            if !self.exception_matches(child, base)? {
                return Err(RuntimeError::ValueError(format!(
                    "Item {index} of second argument (exceptions) is not an exception"
                )));
            }
            has_base |= !self.exception_matches(child, ordinary)?;
        }
        let group = self.builtin_type(BuiltinType::BaseExceptionGroup)?;
        let exception_group = self.builtin_type(BuiltinType::ExceptionGroup)?;
        if class == group && !has_base {
            class = exception_group;
        } else if has_base && self.is_subclass(class, ordinary)? {
            let message = if class == exception_group {
                "Cannot nest BaseExceptions in an ExceptionGroup".into()
            } else {
                format!(
                    "Cannot nest BaseExceptions in '{}'",
                    self.type_metadata(class)?.name
                )
            };
            return Err(RuntimeError::TypeError(message));
        }
        let message = arguments[0].clone();
        let exception = self.typed_exception(class, arguments, cause)?;
        self.store_exception_group(
            exception,
            NativeExceptionGroup {
                message,
                exceptions: tuple,
                sequence_repr,
            },
        )?;
        Ok(exception)
    }
    pub(crate) fn initialize_exception_group_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        if kind != BuiltinType::BaseExceptionGroup {
            return Ok(());
        }
        let new = self.builtin_function(NativeFunction {
            code: group_new,
            environment: None,
            metadata: FunctionMetadata {
                name: "__new__".into(),
                qualname: "BaseExceptionGroup.__new__".into(),
                module: "builtins".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.bind_builtin_receiver(new, Value::Object(class))?;
        self.set_attr(class, "__new__", Value::Object(new))?;
        for (name, storage) in [
            (
                "message",
                crate::member_descriptors::MemberStorage::GroupMessage,
            ),
            (
                "exceptions",
                crate::member_descriptors::MemberStorage::GroupExceptions,
            ),
        ] {
            let descriptor =
                self.allocate_member_descriptor(crate::member_descriptors::MemberDescriptorInfo {
                    owner: class,
                    name: name.into(),
                    name_value: Value::from(name),
                    storage,
                    qualname: None,
                })?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        for (name, code) in [
            ("derive", group_derive as NativeCode),
            ("split", group_split),
            ("subgroup", group_subgroup),
        ] {
            let descriptor = self.method_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        for (name, code) in [
            ("__str__", group_str as NativeCode),
            ("__repr__", group_repr),
        ] {
            let descriptor = self.slot_wrapper_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        Ok(())
    }
    pub fn exception_group_split(
        &self,
        group: ObjectHandle,
        condition: Value,
    ) -> RuntimeResult<(Option<RootGuard>, Option<RootGuard>)> {
        self.split_exception_tree(group, condition, true)
    }
    pub fn exception_group_subgroup(
        &self,
        group: ObjectHandle,
        condition: Value,
    ) -> RuntimeResult<Option<RootGuard>> {
        self.split_exception_tree(group, condition, false)
            .map(|(matched, _)| matched)
    }
    fn split_exception_tree(
        &self,
        group: ObjectHandle,
        condition: Value,
        rest: bool,
    ) -> RuntimeResult<(Option<RootGuard>, Option<RootGuard>)> {
        let _condition = self.root(condition.clone())?;
        self.split_tree_with_matcher(group, Matcher::new(self, condition)?, rest)
    }
    fn split_tree_with_matcher(
        &self,
        group: ObjectHandle,
        matcher: Matcher,
        rest: bool,
    ) -> RuntimeResult<(Option<RootGuard>, Option<RootGuard>)> {
        let _group = self.root(Value::Object(group))?;
        if !self.is_exception_group(group)? {
            return Err(RuntimeError::TypeError(
                "expected a BaseExceptionGroup instance".into(),
            ));
        }
        enum Visit {
            Node(ObjectHandle, usize),
            Build(ObjectHandle, usize),
        }
        let mut work = vec![Visit::Node(group, 0)];
        let mut results: Vec<(Option<ObjectHandle>, Option<ObjectHandle>)> = Vec::new();
        let mut roots = Vec::new();
        while let Some(step) = work.pop() {
            match step {
                Visit::Node(node, depth) => {
                    if depth > 256 {
                        return Err(RuntimeError::Unsupported("splitting deeply nested exception groups requires native recursion-limit support"));
                    }
                    if matcher.matches(self, node)? {
                        results.push((Some(node), None));
                        continue;
                    }
                    let Some(info) = self.exception_group_info(node)? else {
                        results.push((None, rest.then_some(node)));
                        continue;
                    };
                    let children = self.tuple_items(info.exceptions)?;
                    work.push(Visit::Build(node, children.len()));
                    work.extend(children.into_iter().rev().map(|v| {
                        Visit::Node(v.object().expect("validated group child"), depth + 1)
                    }));
                }
                Visit::Build(node, count) => {
                    let parts = results.split_off(results.len() - count);
                    let mut left = Vec::new();
                    let mut right = Vec::new();
                    for (a, b) in parts {
                        if let Some(a) = a {
                            left.push(Value::Object(a));
                        }
                        if let Some(b) = b {
                            right.push(Value::Object(b));
                        }
                    }
                    let a = self.exception_group_subset(node, left)?;
                    if let Some(a) = &a {
                        roots.push(self.root(Value::Object(*a))?);
                    }
                    let b = if rest {
                        self.exception_group_subset(node, right)?
                    } else {
                        None
                    };
                    if let Some(b) = &b {
                        roots.push(self.root(Value::Object(*b))?);
                    }
                    results.push((a, b));
                }
            }
        }
        let (a, b) = results.pop().expect("one tree result");
        Ok((
            a.map(|v| self.root(Value::Object(v))).transpose()?,
            b.map(|v| self.root(Value::Object(v))).transpose()?,
        ))
    }
    fn exception_group_subset(
        &self,
        original: ObjectHandle,
        children: Vec<Value>,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        if children.is_empty() {
            return Ok(None);
        }
        let mut heap = self.clone();
        let list = heap.list(children)?;
        let _list = heap.root(Value::Object(list))?;
        let derive = heap.get_attribute(Value::Object(original), "derive")?;
        let result = heap.call(
            derive
                .get()?
                .object()
                .ok_or_else(|| RuntimeError::TypeError("derive is not callable".into()))?,
            CallArgs {
                arguments: vec![Argument::Positional(Value::Object(list))],
            },
        )?;
        let Some(result_handle) = result
            .get()?
            .object()
            .filter(|h| heap.kind(*h) == Ok(ObjectKind::Exception))
        else {
            return Err(RuntimeError::TypeError(
                "derive must return an instance of BaseExceptionGroup".into(),
            ));
        };
        if !heap.is_exception_group(result_handle)? {
            return Err(RuntimeError::TypeError(
                "derive must return an instance of BaseExceptionGroup".into(),
            ));
        }
        let info = heap.exception_info(original)?;
        heap.set_exception_links(result_handle, info.cause, info.context, true)?;
        heap.set_exception_traceback(result_handle, info.traceback)?;
        heap.set_exception_trace_state(result_handle, info.trace_state)?;
        for note in info.notes {
            heap.add_exception_note(result_handle, note)?;
        }
        // Actual Python __notes__ can be explicitly assigned independently of
        // the host notes vector. Preserve its sequence-copy semantics.
        if let Some(notes) = heap.get_attr(original, "__notes__")? {
            let sequence = matches!(notes, Value::Unicode(_) | Value::Bytes(_))
                || notes.object().is_some_and(|h| {
                    matches!(
                        heap.kind(h),
                        Ok(ObjectKind::List | ObjectKind::Tuple | ObjectKind::Range)
                    )
                });
            if sequence {
                let copy = heap.list(vec![])?;
                let _copy = heap.root(Value::Object(copy))?;
                heap.list_extend_native(copy, notes)?;
                heap.set_attribute(
                    Value::Object(result_handle),
                    "__notes__",
                    Value::Object(copy),
                )?;
            }
        }
        Ok(Some(result_handle))
    }
}
impl Heap {
    pub(crate) fn collect_group_leaf_ids(
        &self,
        exception: ObjectHandle,
        ids: &mut HashSet<ObjectHandle>,
    ) -> RuntimeResult<()> {
        let _root = self.root(Value::Object(exception))?;
        let mut work = vec![exception];
        while let Some(node) = work.pop() {
            if let Some(info) = self.exception_group_info(node)? {
                work.extend(
                    self.tuple_items(info.exceptions)?
                        .into_iter()
                        .map(|v| v.object().unwrap()),
                );
            } else {
                ids.insert(node);
            }
        }
        Ok(())
    }
    pub(crate) fn project_exception_group(
        &self,
        original: ObjectHandle,
        ids: HashSet<ObjectHandle>,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        self.split_tree_with_matcher(original, Matcher::LeafIds(ids), false)?
            .0
            .map(|v| v.get().map(|v| v.object().unwrap()))
            .transpose()
    }
    pub(crate) fn same_exception_group_metadata(
        &self,
        a: ObjectHandle,
        b: ObjectHandle,
    ) -> RuntimeResult<bool> {
        let left = self.exception_info(a)?;
        let right = self.exception_info(b)?;
        let notes_left = self.get_attr(a, "__notes__")?;
        let notes_right = self.get_attr(b, "__notes__")?;
        let notes_equal = match (&notes_left, &notes_right) {
            (Some(Value::Unicode(a)), Some(Value::Unicode(b))) => Rc::ptr_eq(a, b),
            (Some(Value::Bytes(a)), Some(Value::Bytes(b))) => Rc::ptr_eq(a, b),
            _ => notes_left == notes_right,
        };
        Ok(notes_equal
            && left.traceback == right.traceback
            && left.cause == right.cause
            && left.context == right.context)
    }
}
enum Matcher {
    LeafIds(HashSet<ObjectHandle>),
    Types(Vec<ObjectHandle>),
    Predicate(Value),
}
impl Matcher {
    fn new(heap: &Heap, value: Value) -> RuntimeResult<Self> {
        let error = || {
            RuntimeError::TypeError("expected an exception type, a tuple of exception types, or a callable (other than a class)".into())
        };
        let Some(handle) = value.object() else {
            return Err(error());
        };
        let values = if heap.kind(handle)? == ObjectKind::Tuple
            && heap.tuple_native_class(handle)?.is_none()
        {
            heap.tuple_items(handle)?
        } else if heap.kind(handle)? == ObjectKind::Type {
            vec![value]
        } else if heap.annotation_callable(&value)? {
            return Ok(Self::Predicate(value));
        } else {
            return Err(error());
        };
        let base = heap.builtin_type(BuiltinType::BaseException)?;
        let mut types = Vec::new();
        for value in values {
            let Some(handle) = value
                .object()
                .filter(|h| heap.kind(*h) == Ok(ObjectKind::Type))
            else {
                return Err(error());
            };
            if !heap.is_subclass(handle, base)? {
                return Err(error());
            }
            types.push(handle);
        }
        Ok(Self::Types(types))
    }
    fn matches(&self, heap: &Heap, exception: ObjectHandle) -> RuntimeResult<bool> {
        match self {
            Self::LeafIds(ids) => Ok(ids.contains(&exception)),
            Self::Types(types) => {
                for class in types {
                    if heap.exception_matches(exception, *class)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Self::Predicate(value) => {
                let mut heap = heap.clone();
                let result = heap.call(
                    value.object().unwrap(),
                    CallArgs {
                        arguments: vec![Argument::Positional(Value::Object(exception))],
                    },
                )?;
                truthy(&heap, &result.get()?)
            }
        }
    }
}
fn receiver(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: &BoundCall,
    count: usize,
) -> RuntimeResult<ObjectHandle> {
    if call.varargs.len() != count || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "invalid exception-group method arguments".into(),
        ));
    }
    let h = heap
        .native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected BaseExceptionGroup instance".into()))?;
    if !heap.is_exception_group(h)? {
        return Err(RuntimeError::TypeError(
            "expected BaseExceptionGroup instance".into(),
        ));
    }
    Ok(h)
}
fn group_new(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let Some(class) = call
        .varargs
        .first()
        .and_then(Value::object)
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Type))
    else {
        return Err(RuntimeError::TypeError(
            "BaseExceptionGroup.__new__ first argument must be a type".into(),
        ));
    };
    if !heap.is_subclass(class, heap.builtin_type(BuiltinType::BaseExceptionGroup)?)? {
        return Err(RuntimeError::TypeError(
            "BaseExceptionGroup.__new__ requires a subtype of BaseExceptionGroup".into(),
        ));
    }
    heap.create_exception_group(class, call.varargs.into_iter().skip(1).collect(), None)
        .map(Value::Object)
}
fn group_derive(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    let info = heap.exception_group_info(h)?.unwrap();
    heap.create_exception_group(
        heap.builtin_type(BuiltinType::BaseExceptionGroup)?,
        vec![info.message, call.varargs[0].clone()],
        None,
    )
    .map(Value::Object)
}
fn group_split(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    let (a, b) = heap.exception_group_split(h, call.varargs[0].clone())?;
    Ok(Value::Object(heap.tuple(vec![
        a.map(|v| v.get()).transpose()?.unwrap_or(Value::None),
        b.map(|v| v.get()).transpose()?.unwrap_or(Value::None),
    ])?))
}
fn group_subgroup(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 1)?;
    heap.exception_group_subgroup(h, call.varargs[0].clone())?
        .map(|v| v.get())
        .transpose()
        .map(|v| v.unwrap_or(Value::None))
}
fn group_str(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 0)?;
    let info = heap.exception_group_info(h)?.unwrap();
    let n = heap.tuple_len(info.exceptions)?;
    let Value::Unicode(message) = info.message else {
        unreachable!()
    };
    Ok(Value::from(format!(
        "{message} ({n} sub-exception{})",
        if n == 1 { "" } else { "s" }
    )))
}
fn group_repr(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, 0)?;
    let _repr_guard = heap.begin_exception_group_repr(h)?;
    let info = heap.exception_group_info(h)?.unwrap();
    let args = heap.exception_info(h)?;
    let children = if let Some(text) = info.sequence_repr {
        text
    } else {
        let children = if args.arguments.len() == 2
            && args.arguments[1]
                .object()
                .is_some_and(|v| heap.kind(v) == Ok(ObjectKind::List))
        {
            Value::Object(heap.list(heap.tuple_items(info.exceptions)?)?)
        } else {
            Value::Object(info.exceptions)
        };
        representation_value(heap, &children)?
    };
    Ok(Value::from(format!(
        "{}({}, {})",
        heap.type_metadata(heap.type_of(&Value::Object(h))?)?.name,
        representation_value(heap, &info.message)?,
        children
    )))
}
