use super::*;

fn args(call: BoundCall, name: &str, min: usize, max: usize) -> RuntimeResult<Vec<Value>> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes no keyword arguments"
        )));
    }
    if call.varargs.len() < min || call.varargs.len() > max {
        return Err(RuntimeError::TypeError(format!(
            "{name} expected {} argument{}, got {}",
            if min == max {
                min.to_string()
            } else {
                format!("{min} to {max}")
            },
            if max == 1 { "" } else { "s" },
            call.varargs.len()
        )));
    }
    Ok(call.varargs)
}
fn receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("invalid context method receiver".into()))
}
fn method(heap: &Heap, class: ObjectHandle, name: &str, code: NativeCode) -> RuntimeResult<()> {
    let descriptor = heap.method_descriptor(class, name, None, code)?;
    heap.set_attr(class, name, Value::Object(descriptor))
}

impl Heap {
    pub(crate) fn construct_context_builtin(
        &self,
        class: ObjectHandle,
        call: &CallArgs,
    ) -> RuntimeResult<Option<RootGuard>> {
        let Some(kind) = self.cached_builtin_kind(class)? else {
            return Ok(None);
        };
        if !matches!(
            kind,
            BuiltinType::ContextVar
                | BuiltinType::Context
                | BuiltinType::ContextToken
                | BuiltinType::TokenMissing
                | BuiltinType::ContextKeysIterator
                | BuiltinType::ContextValuesIterator
                | BuiltinType::ContextItemsIterator
        ) {
            return Ok(None);
        }
        if kind == BuiltinType::ContextToken {
            return Err(RuntimeError::RuntimeError(
                "Tokens can only be created by ContextVars".into(),
            ));
        }
        if kind == BuiltinType::TokenMissing {
            return Err(RuntimeError::TypeError(
                "cannot create 'Token.MISSING' instances".into(),
            ));
        }
        if matches!(
            kind,
            BuiltinType::ContextKeysIterator
                | BuiltinType::ContextValuesIterator
                | BuiltinType::ContextItemsIterator
        ) {
            return Err(RuntimeError::TypeError(format!(
                "cannot create '{}' instances",
                kind.name()
            )));
        }
        if kind == BuiltinType::Context {
            if !call.arguments.is_empty() {
                return Err(RuntimeError::TypeError(
                    "Context() does not accept any arguments".into(),
                ));
            }
            return self.root(Value::Object(self.context_new()?)).map(Some);
        }
        let positional = call
            .arguments
            .iter()
            .filter_map(|arg| {
                if let Argument::Positional(v) = arg {
                    Some(v)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        if positional.len() != 1 {
            return Err(RuntimeError::TypeError(format!(
                "ContextVar() takes exactly 1 positional argument ({} given)",
                positional.len()
            )));
        }
        let Value::Unicode(name) = positional[0] else {
            return Err(RuntimeError::TypeError(
                "ContextVar() argument 1 must be str".into(),
            ));
        };
        let mut default = None;
        for arg in &call.arguments {
            if let Argument::Keyword(key, value) = arg {
                if key != "default" {
                    return Err(RuntimeError::TypeError(format!(
                        "'{key}' is an invalid keyword argument for ContextVar()"
                    )));
                }
                if default.is_some() {
                    return Err(RuntimeError::TypeError(
                        "ContextVar() got multiple values for keyword argument 'default'".into(),
                    ));
                }
                default = Some(value.clone());
            }
        }
        self.root(Value::Object(self.context_var(name, default)?))
            .map(Some)
    }
    pub(crate) fn initialize_context_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        let methods: &[(&str, NativeCode)] = match kind {
            BuiltinType::ContextVar => &[
                ("get", var_get),
                ("set", var_set),
                ("reset", var_reset),
                ("__repr__", repr),
                ("__class_getitem__", generic),
            ],
            BuiltinType::ContextToken => &[
                ("__enter__", token_enter),
                ("__exit__", token_exit),
                ("__repr__", repr),
                ("__class_getitem__", generic),
            ],
            BuiltinType::Context => &[
                ("run", run),
                ("copy", copy),
                ("get", get),
                ("keys", keys),
                ("values", values),
                ("items", items),
                ("__iter__", keys),
                ("__len__", len),
                ("__contains__", contains),
                ("__getitem__", item),
                ("__eq__", equal),
                ("__ne__", not_equal),
                ("__repr__", repr),
            ],
            BuiltinType::TokenMissing => &[("__repr__", repr)],
            BuiltinType::ContextKeysIterator
            | BuiltinType::ContextValuesIterator
            | BuiltinType::ContextItemsIterator => &[
                ("__iter__", iter_self),
                ("__next__", next),
                ("__repr__", repr),
            ],
            _ => return Ok(()),
        };
        for (name, code) in methods {
            if *name == "__class_getitem__" {
                let descriptor = self.class_method_descriptor(class, name, None, *code)?;
                self.set_attr(class, *name, Value::Object(descriptor))?;
            } else {
                method(self, class, name, *code)?;
            }
        }
        let new = self.builtin_function(NativeFunction {
            code: constructor_new,
            environment: Some(class),
            metadata: FunctionMetadata {
                name: "__new__".into(),
                qualname: format!("{}.__new__", kind.name()),
                module: "_contextvars".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.set_attr(class, "__new__", Value::Object(new))?;
        if matches!(kind, BuiltinType::Context | BuiltinType::ContextToken) {
            self.set_attr(class, "__hash__", Value::None)?;
        }
        if kind == BuiltinType::ContextToken {
            self.set_attr(class, "MISSING", Value::Object(self.context_missing()?))?;
        }
        Ok(())
    }
    pub(crate) fn context_attribute(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let value = match self.kind(handle)? {
            ObjectKind::ContextVar if name == "name" => {
                Some(Value::from(self.context_var_info(handle)?.name))
            }
            ObjectKind::ContextToken if name == "var" => {
                Some(Value::Object(self.context_token_info(handle)?.variable))
            }
            ObjectKind::ContextToken if name == "old_value" => Some(
                self.context_token_info(handle)?
                    .old_value
                    .unwrap_or(Value::Object(self.context_missing()?)),
            ),
            _ => None,
        };
        if let Some(value) = value {
            return self.root(value);
        }
        let class = self.type_of(&Value::Object(handle))?;
        if name == "__class__" {
            return self.root(Value::Object(class));
        }
        if let Some(attr) = self.lookup_type_attr(class, name)? {
            return self.descriptor_get(attr, Some(Value::Object(handle)), class);
        }
        Err(RuntimeError::AttributeMissing {
            object: handle,
            name: name.into(),
        })
    }
    pub(crate) fn readonly_context_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<()> {
        let readonly = match self.kind(handle)? {
            ObjectKind::ContextVar => name == "name",
            ObjectKind::ContextToken => matches!(name, "var" | "old_value"),
            _ => false,
        };
        if readonly {
            let error = self.builtin_exception(
                BuiltinType::AttributeError,
                vec![Value::from("readonly attribute")],
                None,
            )?;
            return Err(self.raise(error)?);
        }
        Err(RuntimeError::AttributeMissing {
            object: handle,
            name: name.into(),
        })
    }
}
fn var_get(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let v = receiver(heap, env)?;
    let a = args(call, "ContextVar.get", 0, 1)?;
    heap.context_var_get(v, a.into_iter().next())?.get()
}
fn var_set(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let v = receiver(heap, env)?;
    let a = args(call, "ContextVar.set", 1, 1)?;
    heap.context_var_set(v, a[0].clone())?.get()
}
fn var_reset(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let v = receiver(heap, env)?;
    let a = args(call, "ContextVar.reset", 1, 1)?;
    let token = a[0]
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::ContextToken))
        .ok_or_else(|| RuntimeError::TypeError("expected an instance of Token".into()))?;
    heap.context_var_reset(v, token)?;
    Ok(Value::None)
}
fn token_enter(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let token = receiver(heap, env)?;
    args(call, "__enter__", 0, 0)?;
    Ok(Value::Object(token))
}
fn token_exit(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let token = receiver(heap, env)?;
    args(call, "__exit__", 3, 3)?;
    heap.context_var_reset(heap.context_token_info(token)?.variable, token)?;
    Ok(Value::None)
}
fn run(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let ctx = receiver(heap, env)?;
    if call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(
            "run() missing 1 required positional argument".into(),
        ));
    }
    let callee = call.varargs[0].clone();
    let arguments = CallArgs {
        arguments: call
            .varargs
            .into_iter()
            .skip(1)
            .map(Argument::Positional)
            .chain(call.varkw.into_iter().map(|(k, v)| Argument::Keyword(k, v)))
            .collect(),
    };
    heap.context_scope(ctx, |heap| {
        let callee = callee.object().ok_or_else(|| {
            RuntimeError::TypeError(format!(
                "'{}' object is not callable",
                crate::async_protocol::type_name(heap, &callee)
                    .unwrap_or_else(|_| "unknown".into())
            ))
        })?;
        heap.call(callee, arguments)?.get()
    })
}
fn copy(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let ctx = receiver(heap, env)?;
    args(call, "copy", 0, 0)?;
    heap.context_copy(ctx)?.get()
}
fn get(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let ctx = receiver(heap, env)?;
    let a = args(call, "get", 1, 2)?;
    heap.context_get(ctx, &a[0], a.get(1).cloned().unwrap_or(Value::None))?
        .get()
}
fn keys(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let ctx = receiver(heap, env)?;
    args(call, "keys", 0, 0)?;
    heap.context_iterator(ctx, ContextIterationKind::Keys)?
        .get()
}
fn values(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let ctx = receiver(heap, env)?;
    args(call, "values", 0, 0)?;
    heap.context_iterator(ctx, ContextIterationKind::Values)?
        .get()
}
fn items(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let ctx = receiver(heap, env)?;
    args(call, "items", 0, 0)?;
    heap.context_iterator(ctx, ContextIterationKind::Items)?
        .get()
}
fn len(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let ctx = receiver(heap, env)?;
    args(call, "__len__", 0, 0)?;
    Ok(Value::from(heap.context_len(ctx)? as i64))
}
fn contains(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let ctx = receiver(heap, env)?;
    let a = args(call, "__contains__", 1, 1)?;
    Ok(Value::Bool(heap.context_contains(ctx, &a[0])?))
}
fn item(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let ctx = receiver(heap, env)?;
    let a = args(call, "__getitem__", 1, 1)?;
    heap.context_item(ctx, &a[0])?.get()
}
fn equal(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let ctx = receiver(heap, env)?;
    let a = args(call, "__eq__", 1, 1)?;
    heap.context_equal(ctx, &a[0])
}
fn not_equal(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    match equal(heap, env, call)? {
        Value::Bool(b) => Ok(Value::Bool(!b)),
        other => Ok(other),
    }
}
fn repr(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let ctx = receiver(heap, env)?;
    args(call, "__repr__", 0, 0)?;
    Ok(Value::from(heap.context_repr(ctx)?))
}
fn iter_self(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let it = receiver(heap, env)?;
    args(call, "__iter__", 0, 0)?;
    Ok(Value::Object(it))
}
fn next(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let it = receiver(heap, env)?;
    args(call, "__next__", 0, 0)?;
    heap.context_iterator_next(it)
}
fn generic(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let class = receiver(heap, env)?;
    let a = args(call, "__class_getitem__", 1, 1)?;
    Ok(Value::Object(heap.generic_alias(
        Value::Object(class),
        a[0].clone(),
        false,
    )?))
}
fn copy_current(
    heap: &mut Heap,
    _env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    args(call, "copy_context", 0, 0)?;
    heap.copy_context()?.get()
}
fn constructor_new(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let class = env.expect("native constructor class");
    let Some(actual) = call.varargs.first().and_then(Value::object) else {
        return Err(RuntimeError::TypeError(
            "__new__ requires a type argument".into(),
        ));
    };
    if actual != class {
        return Err(RuntimeError::TypeError(format!(
            "{}.__new__ requires its exact native type",
            heap.type_metadata(class)?.name
        )));
    }
    let arguments = CallArgs {
        arguments: call
            .varargs
            .into_iter()
            .skip(1)
            .map(Argument::Positional)
            .chain(call.varkw.into_iter().map(|(k, v)| Argument::Keyword(k, v)))
            .collect(),
    };
    heap.construct_context_builtin(class, &arguments)?
        .expect("context builtin")
        .get()
}
pub fn initialize_contextvars(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _call: BoundCall,
) -> RuntimeResult<Value> {
    let module =
        env.ok_or_else(|| RuntimeError::TypeError("missing _contextvars module".into()))?;
    for kind in [
        BuiltinType::ContextVar,
        BuiltinType::ContextToken,
        BuiltinType::Context,
    ] {
        heap.set_attr(module, kind.name(), Value::Object(heap.builtin_type(kind)?))?;
    }
    let function = heap.builtin_function(NativeFunction {
        code: copy_current,
        environment: None,
        metadata: FunctionMetadata {
            name: "copy_context".into(),
            qualname: "copy_context".into(),
            module: "_contextvars".into(),
            signature: Signature {
                varargs: Some("args".into()),
                varkw: Some("kwargs".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    heap.set_attr(module, "copy_context", Value::Object(function))?;
    Ok(Value::None)
}

pub(crate) fn contextvars_definition() -> crate::modules::RegisteredModule {
    crate::modules::RegisteredModule::Native {
        spec: ModuleSpec {
            name: "_contextvars".into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize_contextvars,
        provenance: ModuleProvenance::default(),
    }
}
