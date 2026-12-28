//! Builtin aiter/anext and the actual default-bearing anext_awaitable object.
//! CPython 3.14 reacquires the wrapped await iterator on every operation; it
//! neither caches an iterator nor adds an independent consumed/closed state.
use crate::*;
#[derive(Clone, Debug)]
pub struct NativeAnextAwaitableInfo {
    pub wrapped: Value,
    pub default: Value,
}
impl NativeAnextAwaitableInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        vec![self.wrapped.clone(), self.default.clone()]
    }
}
pub fn aiter_value(heap: &Heap, value: &Value) -> RuntimeResult<RootGuard> {
    let _value = heap.root(value.clone())?;
    if matches!(value.object(),Some(h)if heap.kind(h)==Ok(ObjectKind::AsyncGenerator)) {
        return heap.root(value.clone());
    }
    let Some(iterator) =
        crate::async_protocol::invoke_async_special(heap, value, "__aiter__", &[])?
    else {
        return Err(RuntimeError::TypeError(format!(
            "'{}' object is not an async iterable",
            crate::async_protocol::type_name(heap, value)?
        )));
    };
    if !crate::async_protocol::is_async_iterator(heap, &iterator.get()?)? {
        return Err(RuntimeError::TypeError(format!(
            "aiter() returned not an async iterator of type '{}'",
            crate::async_protocol::type_name(heap, &iterator.get()?)?
        )));
    }
    Ok(iterator)
}
/// With no default the original __anext__ result is returned without eagerly
/// checking awaitability. Some(None) is an explicit default, not omission.
pub fn anext_value(
    heap: &Heap,
    iterator: Value,
    default: Option<Value>,
) -> RuntimeResult<RootGuard> {
    let _iterator = heap.root(iterator.clone())?;
    let _default = default.as_ref().map(|v| heap.root(v.clone())).transpose()?;
    let wrapped = if let Some(h) = iterator
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::AsyncGenerator))
    {
        heap.async_generator_anext(h)?
    } else {
        match crate::async_protocol::invoke_async_special(heap, &iterator, "__anext__", &[])? {
            Some(value) => value,
            None => {
                return Err(RuntimeError::TypeError(format!(
                    "'{}' object is not an async iterator",
                    crate::async_protocol::type_name(heap, &iterator)?
                )));
            }
        }
    };
    match default {
        None => Ok(wrapped),
        Some(default) => {
            let h = heap.allocate_anext_awaitable(NativeAnextAwaitableInfo {
                wrapped: wrapped.get()?,
                default,
            })?;
            heap.root(Value::Object(h))
        }
    }
}
pub(crate) fn builtin_aiter(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    if !args.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "aiter() takes no keyword arguments".into(),
        ));
    }
    if args.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "aiter() takes exactly one argument ({} given)",
            args.varargs.len()
        )));
    }
    aiter_value(heap, &args.varargs[0])?.get()
}
pub(crate) fn builtin_anext(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    if !args.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "anext() takes no keyword arguments".into(),
        ));
    }
    if args.varargs.is_empty() {
        return Err(RuntimeError::TypeError(
            "anext expected at least 1 argument, got 0".into(),
        ));
    }
    if args.varargs.len() > 2 {
        return Err(RuntimeError::TypeError(format!(
            "anext expected at most 2 arguments, got {}",
            args.varargs.len()
        )));
    }
    anext_value(heap, args.varargs[0].clone(), args.varargs.get(1).cloned())?.get()
}
impl Heap {
    fn convert_anext_stop(
        &self,
        h: ObjectHandle,
        result: RuntimeResult<RootGuard>,
    ) -> RuntimeResult<RootGuard> {
        match result {
            Err(error) if self.error_matches(&error, BuiltinType::StopAsyncIteration)? => {
                let default = self.root(self.anext_awaitable_info(h)?.default)?;
                if let RuntimeError::Raised(e) = error {
                    self.clear_exception(e)?;
                }
                let value = default.get()?;
                let args = if value == Value::None {
                    vec![]
                } else {
                    vec![value.clone()]
                };
                let e = self.builtin_exception(BuiltinType::StopIteration, args, None)?;
                self.set_stop_iteration_value(e, value)?;
                Err(self.raise(e)?)
            }
            other => other,
        }
    }
    pub fn anext_awaitable_next(&self, h: ObjectHandle) -> RuntimeResult<RootGuard> {
        let _owner = self.root(Value::Object(h))?;
        let info = self.anext_awaitable_info(h)?;
        // Acquisition errors, even StopAsyncIteration, are not defaulted.
        let iterator = get_await_iterator(self, info.wrapped)?;
        self.convert_anext_stop(
            h,
            crate::async_protocol::next_await_iterator(self, &iterator.get()?),
        )
    }
    fn anext_proxy(
        &self,
        h: ObjectHandle,
        name: &str,
        args: Vec<Value>,
    ) -> RuntimeResult<RootGuard> {
        let _owner = self.root(Value::Object(h))?;
        let _arguments = args
            .iter()
            .map(|v| self.root(v.clone()))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let iterator = get_await_iterator(self, self.anext_awaitable_info(h)?.wrapped)?;
        let result = (|| {
            let method = self.clone().get_attribute(iterator.get()?, name)?;
            crate::contexts::call_bound(self, &method, args)
        })();
        self.convert_anext_stop(h, result)
    }
    pub fn anext_awaitable_send(&self, h: ObjectHandle, value: Value) -> RuntimeResult<RootGuard> {
        self.anext_proxy(h, "send", vec![value])
    }
    pub fn anext_awaitable_throw(
        &self,
        h: ObjectHandle,
        args: Vec<Value>,
    ) -> RuntimeResult<RootGuard> {
        self.anext_proxy(h, "throw", args)
    }
    pub fn anext_awaitable_close(&self, h: ObjectHandle) -> RuntimeResult<RootGuard> {
        self.anext_proxy(h, "close", vec![])
    }
    pub(crate) fn anext_awaitable_attribute(
        &self,
        h: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        if name == "__class__" {
            return self.root(Value::Object(
                self.builtin_type(BuiltinType::AnextAwaitable)?,
            ));
        }
        if !matches!(
            name,
            "__await__" | "__iter__" | "__next__" | "send" | "throw" | "close"
        ) {
            return Err(RuntimeError::AttributeMissing {
                object: h,
                name: name.into(),
            });
        }
        let _h = self.root(Value::Object(h))?;
        let env = self.tuple(vec![Value::Object(h), Value::from(name)])?;
        let f = self.builtin_function(NativeFunction {
            code: anext_method,
            environment: Some(env),
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: format!("anext_awaitable.{name}"),
                module: "builtins".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.bind_builtin_receiver(f, Value::Object(h))?;
        self.set_function_attribute(f, "__module__", Value::None)?;
        self.root(Value::Object(f))
    }
    pub(crate) fn mutate_anext_attribute(
        &self,
        h: ObjectHandle,
        name: &str,
        value: Value,
    ) -> RuntimeResult<()> {
        self.validate(&value)?;
        if name == "__class__" {
            if !matches!(value.object(),Some(h)if self.kind(h)==Ok(ObjectKind::Type)) {
                return Err(RuntimeError::TypeError(format!(
                    "__class__ must be set to a class, not '{}' object",
                    self.type_metadata(self.type_of(&value)?)?.name
                )));
            }
            return Err(RuntimeError::TypeError(
                "__class__ assignment only supported for mutable types or ModuleType subclasses"
                    .into(),
            ));
        }
        let e=self.builtin_exception(BuiltinType::AttributeError,vec![Value::from(format!("'anext_awaitable' object has no attribute '{name}' and no __dict__ for setting new attributes"))],None)?;
        self.exception_store_attribute_context(e, "obj", Some(Value::Object(h)))?;
        self.exception_store_attribute_context(e, "name", Some(Value::from(name)))?;
        Err(self.raise(e)?)
    }
}
fn anext_method(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let values = heap.tuple_items(env.unwrap())?;
    let h = values[0].object().unwrap();
    let Value::Unicode(name) = &values[1] else {
        unreachable!()
    };
    let slot = matches!(name.as_ref(), "__await__" | "__iter__" | "__next__");
    if !args.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{}{name}() takes no keyword arguments",
            if slot { "wrapper " } else { "anext_awaitable." }
        )));
    }
    let count = if name.as_ref() == "send" { 1 } else { 0 };
    if name.as_ref() != "throw" && args.varargs.len() != count {
        return Err(RuntimeError::TypeError(if slot {
            format!("expected 0 arguments, got {}", args.varargs.len())
        } else if count == 1 {
            format!(
                "anext_awaitable.send() takes exactly one argument ({} given)",
                args.varargs.len()
            )
        } else {
            format!(
                "anext_awaitable.{name}() takes no arguments ({} given)",
                args.varargs.len()
            )
        }));
    }
    match name.as_ref() {
        "__await__" | "__iter__" => Ok(Value::Object(h)),
        "__next__" => heap.anext_awaitable_next(h)?.get(),
        "send" => heap.anext_awaitable_send(h, args.varargs[0].clone())?.get(),
        "throw" => heap.anext_awaitable_throw(h, args.varargs)?.get(),
        "close" => heap.anext_awaitable_close(h)?.get(),
        _ => unreachable!(),
    }
}
