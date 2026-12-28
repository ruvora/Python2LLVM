//! Native lazy builtin iterators. The sources/callbacks stay in the traced heap.
use crate::*;
use num_bigint::BigInt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeIteratorKind {
    Enumerate,
    Map,
    Zip,
    Filter,
}
impl NativeIteratorKind {
    pub(crate) fn builtin(self) -> BuiltinType {
        match self {
            Self::Enumerate => BuiltinType::Enumerate,
            Self::Map => BuiltinType::Map,
            Self::Zip => BuiltinType::Zip,
            Self::Filter => BuiltinType::Filter,
        }
    }
}
#[derive(Clone, Debug)]
pub struct NativeIteratorInfo {
    pub kind: NativeIteratorKind,
    pub(crate) sources: Vec<Value>,
    pub(crate) function: Option<Value>,
    pub(crate) index: BigInt,
    pub(crate) strict: bool,
}
impl NativeIteratorInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        self.sources
            .iter()
            .chain(self.function.iter())
            .cloned()
            .collect()
    }
}
fn index(heap: &Heap, value: &Value) -> RuntimeResult<BigInt> {
    if let Some(n) = heap.native_integer(value)? {
        return Ok(n);
    }
    if let Some(n) = invoke_special(heap, value, "__index__", &[])? {
        return heap
            .native_integer(&n.get()?)?
            .ok_or_else(|| RuntimeError::TypeError("__index__ returned non-int".into()));
    }
    Err(RuntimeError::TypeError(format!(
        "'{}' object cannot be interpreted as an integer",
        crate::async_protocol::type_name(heap, value)?
    )))
}
fn stopped(heap: &Heap) -> RuntimeResult<RootGuard> {
    let exception = heap.builtin_exception(BuiltinType::StopIteration, vec![], None)?;
    Err(heap.raise(exception)?)
}
fn acknowledge_stop(heap: &Heap, error: RuntimeError) -> RuntimeResult<()> {
    if let RuntimeError::Raised(e) = error {
        heap.clear_exception(e)?;
    }
    Ok(())
}
fn pull(heap: &Heap, source: &Value) -> RuntimeResult<RootGuard> {
    heap.native_host_scope(|heap| next_value(heap, source))
}
fn snapshot(heap: &Heap, value: &RootGuard) -> RuntimeResult<Value> {
    heap.native_host_scope(|_| value.get())
}
fn callable(heap: &Heap, function: Value, values: Vec<Value>) -> RuntimeResult<RootGuard> {
    let Some(handle) = function.object() else {
        return Err(RuntimeError::TypeError(format!(
            "'{}' object is not callable",
            crate::async_protocol::type_name(heap, &function)?
        )));
    };
    heap.clone().call(
        handle,
        CallArgs {
            arguments: values.into_iter().map(Argument::Positional).collect(),
        },
    )
}
impl Heap {
    pub fn lazy_iterator(
        &self,
        kind: NativeIteratorKind,
        values: Vec<Value>,
        function: Option<Value>,
        start: Value,
        strict: Value,
    ) -> RuntimeResult<ObjectHandle> {
        if (matches!(
            kind,
            NativeIteratorKind::Enumerate | NativeIteratorKind::Filter
        ) && values.len() != 1)
            || (kind == NativeIteratorKind::Map && (values.is_empty() || function.is_none()))
            || (kind == NativeIteratorKind::Filter && function.is_none())
        {
            return Err(RuntimeError::TypeError(
                "invalid native iterator argument shape".into(),
            ));
        }
        let _roots = values
            .iter()
            .chain(function.iter())
            .chain([&start, &strict])
            .map(|v| self.root(v.clone()))
            .collect::<RuntimeResult<Vec<_>>>()?;
        // These conversions precede __iter__ according to the CP constructor.
        let index = if kind == NativeIteratorKind::Enumerate {
            index(self, &start)?
        } else {
            BigInt::from(0)
        };
        let strict = if matches!(kind, NativeIteratorKind::Map | NativeIteratorKind::Zip) {
            truthy(self, &strict)?
        } else {
            false
        };
        let mut sources = vec![];
        let mut guards = vec![];
        for value in values {
            let iterator = self.native_host_scope(|heap| get_iterator(heap, value))?;
            sources.push(snapshot(self, &iterator)?);
            guards.push(iterator);
        }
        self.allocate_native_iterator(NativeIteratorInfo {
            kind,
            sources,
            function,
            index,
            strict,
        })
    }
    pub fn native_iterator_next(&self, object: ObjectHandle) -> RuntimeResult<RootGuard> {
        let _self = self.root(Value::Object(object))?;
        let info = self.native_host_scope(|heap| heap.native_iterator_info(object))?;
        let roots = info
            .edges()
            .into_iter()
            .map(|v| self.root(v))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let result = match info.kind {
            NativeIteratorKind::Enumerate => {
                let item = pull(self, &info.sources[0])?;
                // Upstream __next__ may reenter this exact enumerate object.
                // Read/update the live counter only after that callback returns.
                let n = self.native_iterator_take_index(object)?;
                self.root(Value::Object(
                    self.tuple(vec![Value::Int(n), snapshot(self, &item)?])?,
                ))
            }
            NativeIteratorKind::Filter => {
                let function = info.function.unwrap();
                loop {
                    let item = pull(self, &info.sources[0])?;
                    let value = snapshot(self, &item)?;
                    let accepted = if value_is_bool_filter(self, &function)? {
                        truthy(self, &value)?
                    } else {
                        let good = callable(self, function.clone(), vec![value])?;
                        truthy(self, &snapshot(self, &good)?)?
                    };
                    if accepted {
                        break Ok(item);
                    }
                }
            }
            NativeIteratorKind::Map | NativeIteratorKind::Zip => {
                if info.sources.is_empty() {
                    return stopped(self);
                }
                let mut values = vec![];
                let mut values_roots = vec![];
                for (i, source) in info.sources.iter().enumerate() {
                    match pull(self, source) {
                        Ok(item) => {
                            values.push(snapshot(self, &item)?);
                            values_roots.push(item);
                        }
                        Err(error)
                            if info.strict
                                && self.error_matches(&error, BuiltinType::StopIteration)? =>
                        {
                            acknowledge_stop(self, error)?;
                            if i != 0 {
                                return Err(strict_mismatch(info.kind, i, false));
                            }
                            for (j, other) in info.sources.iter().enumerate().skip(1) {
                                match pull(self, other) {
                                    Ok(_) => return Err(strict_mismatch(info.kind, j, true)),
                                    Err(error)
                                        if self.error_matches(
                                            &error,
                                            BuiltinType::StopIteration,
                                        )? =>
                                    {
                                        acknowledge_stop(self, error)?
                                    }
                                    Err(error) => return Err(error),
                                }
                            }
                            return stopped(self);
                        }
                        Err(error) => return Err(error),
                    }
                }
                if info.kind == NativeIteratorKind::Zip {
                    self.root(Value::Object(self.tuple(values)?))
                } else {
                    callable(self, info.function.unwrap(), values)
                }
            }
        };
        drop(roots);
        result
    }
    pub(crate) fn construct_native_iterator(
        &self,
        kind: NativeIteratorKind,
        arguments: &CallArgs,
    ) -> RuntimeResult<RootGuard> {
        let mut positional = vec![];
        let mut keywords = vec![];
        for argument in &arguments.arguments {
            match argument {
                Argument::Positional(v) => positional.push(v.clone()),
                Argument::Keyword(n, v) => keywords.push((n.as_str(), v.clone())),
            }
        }
        let name = kind.builtin().name();
        let object = match kind {
            NativeIteratorKind::Enumerate => {
                if positional.len() > 2 {
                    return Err(RuntimeError::TypeError(format!(
                        "enumerate() takes at most 2 arguments ({} given)",
                        positional.len()
                    )));
                }
                let mut iterable = positional.first().cloned();
                let mut start = positional.get(1).cloned();
                for (key, value) in keywords {
                    match key {
                        "iterable" if iterable.is_none() => iterable = Some(value),
                        "start" if start.is_none() => start = Some(value),
                        _ => {
                            return Err(RuntimeError::TypeError(format!(
                                "'{key}' is an invalid keyword argument for enumerate()"
                            )));
                        }
                    }
                }
                let iterable = iterable.ok_or_else(|| {
                    RuntimeError::TypeError(
                        "enumerate() missing required argument 'iterable'".into(),
                    )
                })?;
                self.lazy_iterator(
                    kind,
                    vec![iterable],
                    None,
                    start.unwrap_or(Value::from(0i64)),
                    Value::Bool(false),
                )?
            }
            NativeIteratorKind::Map | NativeIteratorKind::Zip => {
                if kind == NativeIteratorKind::Map && positional.len() < 2 {
                    return Err(RuntimeError::TypeError(
                        "map() must have at least two arguments.".into(),
                    ));
                }
                let mut strict = Value::Bool(false);
                for (key, value) in keywords {
                    if key != "strict" {
                        return Err(RuntimeError::TypeError(format!(
                            "{name}() got an unexpected keyword argument '{key}'"
                        )));
                    }
                    strict = value;
                }
                let function = if kind == NativeIteratorKind::Map {
                    Some(positional.remove(0))
                } else {
                    None
                };
                self.lazy_iterator(kind, positional, function, Value::from(0i64), strict)?
            }
            NativeIteratorKind::Filter => {
                if !keywords.is_empty() {
                    return Err(RuntimeError::TypeError(
                        "filter() takes no keyword arguments".into(),
                    ));
                }
                if positional.len() != 2 {
                    return Err(RuntimeError::TypeError(format!(
                        "filter expected 2 arguments, got {}",
                        positional.len()
                    )));
                }
                let function = positional.remove(0);
                self.lazy_iterator(
                    kind,
                    positional,
                    Some(function),
                    Value::from(0i64),
                    Value::Bool(false),
                )?
            }
        };
        self.root(Value::Object(object))
    }
    pub(crate) fn initialize_native_iterator_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        if !matches!(
            kind,
            BuiltinType::Enumerate | BuiltinType::Map | BuiltinType::Zip | BuiltinType::Filter
        ) {
            return Ok(());
        }
        for (name, code) in [("__iter__", identity as NativeCode), ("__next__", next)] {
            let d = self.slot_wrapper_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(d))?;
        }
        let d = self.method_descriptor(class, "__reduce__", None, pending)?;
        self.set_attr(class, "__reduce__", Value::Object(d))?;
        if matches!(kind, BuiltinType::Map | BuiltinType::Zip) {
            let d = self.method_descriptor(class, "__setstate__", None, pending)?;
            self.set_attr(class, "__setstate__", Value::Object(d))?;
        }
        if kind == BuiltinType::Enumerate {
            let d = self.class_method_descriptor(class, "__class_getitem__", None, generic)?;
            self.set_attr(class, "__class_getitem__", Value::Object(d))?;
        }
        Ok(())
    }
    pub(crate) fn native_iterator_attribute(
        &mut self,
        object: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let info = self.native_iterator_info(object)?;
        let class = self.builtin_type(info.kind.builtin())?;
        if name == "__class__" {
            return self.root(Value::Object(class));
        }
        if let Some(value) = self.lookup_type_attr(class, name)? {
            return self.descriptor_get(value, Some(Value::Object(object)), class);
        }
        Err(RuntimeError::AttributeMissing {
            object,
            name: name.into(),
        })
    }
    pub(crate) fn readonly_native_iterator_attribute(
        &self,
        object: ObjectHandle,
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
        let info = self.native_iterator_info(object)?;
        let class = self.builtin_type(info.kind.builtin())?;
        let method = self.lookup_type_attr(class, name)?.is_some();
        let label = info.kind.builtin().name();
        let message = if method {
            format!("'{label}' object attribute '{name}' is read-only")
        } else {
            format!(
                "'{label}' object has no attribute '{name}' and no __dict__ for setting new attributes"
            )
        };
        let error = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(message)],
            None,
        )?;
        if !method {
            self.exception_store_attribute_context(error, "name", Some(Value::from(name)))?;
            self.exception_store_attribute_context(error, "obj", Some(Value::Object(object)))?;
        }
        Err(self.raise(error)?)
    }
}
fn value_is_bool_filter(heap: &Heap, function: &Value) -> RuntimeResult<bool> {
    Ok(
        *function == Value::None
            || function.object() == Some(heap.builtin_type(BuiltinType::Bool)?),
    )
}
fn strict_mismatch(kind: NativeIteratorKind, index: usize, longer: bool) -> RuntimeError {
    RuntimeError::ValueError(format!(
        "{}() argument {} is {} than argument{}{}",
        kind.builtin().name(),
        index + 1,
        if longer { "longer" } else { "shorter" },
        if index == 1 { " " } else { "s 1-" },
        index
    ))
}
fn recv(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected native iterator".into()))
}
fn no_arguments(call: &BoundCall) -> RuntimeResult<()> {
    if !call.varargs.is_empty() || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "iterator method takes no arguments".into(),
        ));
    }
    Ok(())
}
fn identity(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(&call)?;
    Ok(Value::Object(recv(heap, env)?))
}
fn next(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(&call)?;
    heap.native_iterator_next(recv(heap, env)?)?.get()
}
fn pending(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Err(RuntimeError::Unsupported(
        "native builtin iterator reduction/state APIs are not implemented",
    ))
}
fn generic(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if call.varargs.len() != 1 || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "__class_getitem__ takes one argument".into(),
        ));
    }
    Ok(Value::Object(heap.generic_alias(
        Value::Object(recv(heap, env)?),
        call.varargs[0].clone(),
        false,
    )?))
}
