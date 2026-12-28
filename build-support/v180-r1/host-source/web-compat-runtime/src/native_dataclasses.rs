//! Native factories for the method forms emitted by pinned dataclasses.py.
//! The original Python builder still owns field discovery and method installation.
use crate::*;

mod init;
mod methods;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FieldKind {
    Real,
    InitVar,
    ClassVar,
}

pub(super) struct Field {
    pub(super) name: String,
    pub(super) kind: FieldKind,
    pub(super) value: Value,
}

pub(super) struct Factory<'a> {
    pub(super) class: ObjectHandle,
    pub(super) global_namespace: ObjectHandle,
    pub(super) module: String,
    pub(super) fields: Vec<Field>,
    pub(super) locals: &'a BoundCall,
    params: Value,
    missing: Value,
}

impl Factory<'_> {
    pub(super) fn function(
        &self,
        heap: &mut Heap,
        name: &str,
        code: NativeCode,
        signature: Signature,
        captures: Vec<Value>,
    ) -> RuntimeResult<RootGuard> {
        make_function(
            heap,
            self.global_namespace,
            &self.module,
            name,
            &format!("__create_fn__.<locals>.{name}"),
            code,
            signature,
            captures,
        )
    }
}

impl Heap {
    /// This entry point is used only at the verified original _FuncBuilder call
    /// site. The argument is observed as text, but it is never parsed or run.
    pub fn source_exec_dataclass_functions(
        &mut self,
        builder: Value,
        class: Value,
        generated: Value,
        globals: Value,
        namespace: Value,
    ) -> RuntimeResult<Value> {
        let _roots = [
            self.root(builder.clone())?,
            self.root(class.clone())?,
            self.root(generated.clone())?,
            self.root(globals.clone())?,
            self.root(namespace.clone())?,
        ];
        let dataclasses = self.import_module("dataclasses")?;
        let dataclasses_handle = checked_object(self, &dataclasses.get()?, ObjectKind::Module, "missing original dataclasses module")?;
        let builtins = match self.current_frame_builtins()? {
            Some(builtins) => builtins,
            None => Value::Object(self.builtins()?),
        };
        if let Some(exec) = exec_override(self, dataclasses_handle, &builtins)? {
            let mut arguments = CallArgs::default();
            arguments.positional(generated);
            arguments.positional(globals);
            arguments.positional(namespace);
            return self.call_value(exec, arguments)?.get();
        }
        if self.native_unicode(&generated)?.is_none() {
            return Err(RuntimeError::TypeError("dataclass method builder expected source text".into()));
        }
        checked_object(self, &class, ObjectKind::Type, "dataclass owner must be a type")?;
        let globals_handle = checked_object(self, &globals, ObjectKind::Dict, "dataclass globals must be a dict")?;
        let locals_handle = checked_object(self, &namespace, ObjectKind::Dict, "dataclass exec namespace must be a dict")?;
        let builder_class = module_value(self, dataclasses_handle, "_FuncBuilder")?;
        if builder_class != Value::Object(self.type_of(&builder)?) {
            return Err(RuntimeError::Unsupported("native dataclass factory requires the original dataclasses builder"));
        }

        let builder_locals = self.get_attribute(builder.clone(), "locals")?;
        let builder_locals = checked_object(self, &builder_locals.get()?, ObjectKind::Dict, "dataclass builder locals must be a dict")?;
        let parameters = self.dict_items(builder_locals)?.into_iter().map(|(key, _)| {
            let Value::Unicode(key) = key else {
                return Err(RuntimeError::TypeError("dataclass factory local names must be strings".into()));
            };
            Ok(Parameter::required(&key, ParameterKind::PositionalOrKeyword))
        }).collect::<RuntimeResult<Vec<_>>>()?;

        let builtins_key = Value::from("__builtins__");
        if self.dict_get(globals_handle, &builtins_key)?.is_none() {
            self.dict_set(globals_handle, builtins_key, builtins)?;
        }
        let global_namespace = self.function_globals_namespace(globals_handle)?;
        let _globals = self.root(Value::Object(global_namespace))?;
        let module = globals_name(self, globals_handle)?;
        let function = make_function(
            self,
            global_namespace,
            &module,
            "__create_fn__",
            "__create_fn__",
            create_functions,
            Signature { parameters, ..Default::default() },
            vec![builder, class, globals, Value::Object(global_namespace), dataclasses.get()?],
        )?;
        self.dict_set(locals_handle, Value::from("__create_fn__"), function.get()?)?;
        Ok(Value::None)
    }
}

fn exec_override(heap: &Heap, module: ObjectHandle, builtins: &Value) -> RuntimeResult<Option<Value>> {
    if let Some(value) = heap.get_attr(module, "exec")? {
        return Ok(Some(value));
    }
    if let Some(handle) = builtins.object() {
        match heap.kind(handle)? {
            ObjectKind::Module => return heap.get_attr(handle, "exec"),
            ObjectKind::Dict if heap.dictionary_native_class(handle)?.is_none() => {
                return heap.dict_get(handle, &Value::from("exec"));
            }
            _ => {}
        }
    }
    match crate::get_item(heap, builtins.clone(), Value::from("exec")) {
        Ok(value) => Ok(Some(value)),
        Err(error) if heap.error_matches(&error, BuiltinType::KeyError)? => {
            if let RuntimeError::Raised(exception) = error {
                heap.clear_exception(exception)?;
            }
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn checked_object(
    heap: &Heap,
    value: &Value,
    kind: ObjectKind,
    message: &'static str,
) -> RuntimeResult<ObjectHandle> {
    let handle = value.object().ok_or_else(|| RuntimeError::TypeError(message.into()))?;
    if heap.kind(handle)? != kind {
        return Err(RuntimeError::TypeError(message.into()));
    }
    Ok(handle)
}

fn module_value(heap: &Heap, module: ObjectHandle, name: &str) -> RuntimeResult<Value> {
    heap.get_attr(module, name)?.ok_or(RuntimeError::Unsupported(
        "required original dataclasses module metadata is unavailable",
    ))
}

fn globals_name(heap: &Heap, globals: ObjectHandle) -> RuntimeResult<String> {
    Ok(match heap.dict_get(globals, &Value::from("__name__"))? {
        Some(Value::Unicode(name)) => name.to_string(),
        _ => String::new(),
    })
}

fn make_function(
    heap: &Heap,
    globals: ObjectHandle,
    module: &str,
    name: &str,
    qualname: &str,
    code: NativeCode,
    signature: Signature,
    captures: Vec<Value>,
) -> RuntimeResult<RootGuard> {
    let mut metadata = NativeCodeMetadata::new("<native dataclasses>", name, qualname, 1);
    metadata.native_key = format!("dataclasses:{name}");
    metadata.flags = 0x0003; // CO_OPTIMIZED | CO_NEWLOCALS
    if qualname != name {
        metadata.flags |= 0x0010; // CO_NESTED
    }
    for parameter in &signature.parameters {
        match parameter.kind {
            ParameterKind::PositionalOnly => {
                metadata.posonlyargcount += 1;
                metadata.argcount += 1;
            }
            ParameterKind::PositionalOrKeyword => metadata.argcount += 1,
            ParameterKind::KeywordOnly => metadata.kwonlyargcount += 1,
        }
        metadata.varnames.push(parameter.name.clone());
    }
    if let Some(varargs) = &signature.varargs {
        metadata.flags |= 0x0004;
        metadata.varnames.push(varargs.clone());
    }
    if let Some(varkw) = &signature.varkw {
        metadata.flags |= 0x0008;
        metadata.varnames.push(varkw.clone());
    }
    let environment = heap.tuple(captures)?;
    let _environment = heap.root(Value::Object(environment))?;
    let function = heap.function_with_globals(NativeFunction {
        code,
        environment: Some(environment),
        metadata: FunctionMetadata {
            name: name.into(),
            qualname: qualname.into(),
            module: module.into(),
            signature,
            ..Default::default()
        },
    }, globals, None)?;
    let function_root = heap.root(Value::Object(function))?;
    let code = heap.allocate_native_code(metadata)?;
    heap.attach_function_code(function, code)?;
    Ok(function_root)
}

fn create_functions(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let capture = heap.tuple_items(env.ok_or(RuntimeError::Unsupported("missing dataclass factory captures"))?)?;
    let [builder, Value::Object(class), Value::Object(globals), Value::Object(global_namespace), Value::Object(dataclasses)] = capture.as_slice() else {
        return Err(RuntimeError::Unsupported("invalid dataclass factory captures"));
    };
    let names = heap.get_attribute(builder.clone(), "names")?;
    let names = checked_object(heap, &names.get()?, ObjectKind::List, "dataclass builder names must be a list")?;
    let names = heap.list_items(names)?;
    if names.is_empty() {
        return Ok(Value::Object(heap.tuple(vec![])?));
    }

    let fields = heap.get_attribute(Value::Object(*class), "__dataclass_fields__")?;
    let field_map = checked_object(heap, &fields.get()?, ObjectKind::Dict, "dataclass fields must be a dictionary")?;
    let params = heap.get_attribute(Value::Object(*class), "__dataclass_params__")?;
    let real_kind = module_value(heap, *dataclasses, "_FIELD")?;
    let init_kind = module_value(heap, *dataclasses, "_FIELD_INITVAR")?;
    let class_kind = module_value(heap, *dataclasses, "_FIELD_CLASSVAR")?;
    let field_class = module_value(heap, *dataclasses, "Field")?;
    let mut field_rows = Vec::new();
    for (name, value) in heap.dict_items(field_map)? {
        let Value::Unicode(name) = name else {
            return Err(RuntimeError::TypeError("dataclass field names must be strings".into()));
        };
        if field_class != Value::Object(heap.type_of(&value)?) {
            return Err(RuntimeError::Unsupported("native dataclass method generation requires actual Field metadata"));
        }
        let kind = heap.get_attribute(value.clone(), "_field_type")?.get()?;
        let kind = if kind == real_kind {
            FieldKind::Real
        } else if kind == init_kind {
            FieldKind::InitVar
        } else if kind == class_kind {
            FieldKind::ClassVar
        } else {
            return Err(RuntimeError::Unsupported("unrecognized dataclass field kind"));
        };
        field_rows.push(Field { name: name.to_string(), kind, value });
    }

    let factory = Factory {
        class: *class,
        global_namespace: *global_namespace,
        module: globals_name(heap, *globals)?,
        fields: field_rows,
        locals: &call,
        params: params.get()?,
        missing: module_value(heap, *dataclasses, "MISSING")?,
    };
    let mut functions = Vec::new();
    for name in names {
        let Value::Unicode(name) = name else {
            return Err(RuntimeError::TypeError("dataclass builder method names must be strings".into()));
        };
        let value = if name.as_ref() == "__init__" {
            init::build(heap, &factory)?
        } else {
            methods::build(heap, &factory, &name)?
        };
        functions.push(heap.root(value)?);
    }
    let values = functions.iter().map(RootGuard::get).collect::<RuntimeResult<Vec<_>>>()?;
    Ok(Value::Object(heap.tuple(values)?))
}
