//! Actual native PEP 695 parameter values. Python typing machinery is called
//! through the original compiled module registry, never replaced by a fake
//! alias or a runtime interpreter.
use crate::*;
use num_traits::ToPrimitive;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeParameterKind {
    TypeVar,
    ParamSpec,
    TypeVarTuple,
}
impl TypeParameterKind {
    pub fn builtin(self) -> BuiltinType {
        match self {
            Self::TypeVar => BuiltinType::TypeVar,
            Self::ParamSpec => BuiltinType::ParamSpec,
            Self::TypeVarTuple => BuiltinType::TypeVarTuple,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::TypeVar => "TypeVar",
            Self::ParamSpec => "ParamSpec",
            Self::TypeVarTuple => "TypeVarTuple",
        }
    }
}
#[derive(Clone, Debug)]
pub struct NativeTypeParameter {
    pub kind: TypeParameterKind,
    pub name: String,
    pub name_value: Value,
    pub bound: Option<Value>,
    pub bound_evaluator: Option<ObjectHandle>,
    pub constraints: Option<Value>,
    pub constraints_evaluator: Option<ObjectHandle>,
    pub default: Option<Value>,
    pub default_evaluator: Option<ObjectHandle>,
    pub covariant: bool,
    pub contravariant: bool,
    pub infer_variance: bool,
    pub attributes: Vec<(String, Value)>,
    pub(crate) evaluating: u8,
}
impl NativeTypeParameter {
    pub(crate) fn edges(&self) -> Vec<Value> {
        self.bound
            .iter()
            .chain(self.constraints.iter())
            .chain(self.default.iter())
            .cloned()
            .chain(std::iter::once(self.name_value.clone()))
            .chain(
                self.bound_evaluator
                    .into_iter()
                    .chain(self.constraints_evaluator)
                    .chain(self.default_evaluator)
                    .map(Value::Object),
            )
            .chain(self.attributes.iter().map(|(_, v)| v.clone()))
            .collect()
    }
}
#[derive(Clone, Debug)]
pub struct NativeParamSpecProjection {
    pub origin: Value,
    pub kwargs: bool,
}

fn parameter_binding_error(name: &str, error: BindError) -> RuntimeError {
    let name = name.to_ascii_lowercase();
    let message = match error {
        BindError::MissingRequired(_) => {
            format!("{name}() missing required argument 'name' (pos 1)")
        }
        BindError::MultipleValues(parameter) => {
            format!("argument for {name}() given by name ('{parameter}') and position (1)")
        }
        BindError::DuplicateKeyword(parameter) => {
            format!("{name}() got multiple values for keyword argument '{parameter}'")
        }
        BindError::UnexpectedKeyword(parameter) | BindError::PositionalOnlyKeyword(parameter) => {
            format!("{name}() got an unexpected keyword argument '{parameter}'")
        }
        BindError::TooManyPositional { supplied, .. } => {
            format!("{name}() takes exactly 1 positional argument ({supplied} given)")
        }
        BindError::InvalidSignature(_) => {
            return RuntimeError::Unsupported("invalid native type parameter signature");
        }
    };
    RuntimeError::TypeError(message)
}
fn missing(heap: &Heap, h: ObjectHandle, name: &str) -> RuntimeResult<RuntimeError> {
    let typename = heap.type_metadata(heap.type_of(&Value::Object(h))?)?;
    let e = heap.builtin_exception(
        BuiltinType::AttributeError,
        vec![Value::from(format!(
            "'{}.{}' object has no attribute '{name}'",
            typename.module, typename.name
        ))],
        None,
    )?;
    heap.raise(e)
}
fn hook(
    heap: &Heap,
    name: &str,
    values: Vec<Value>,
    keywords: Vec<(String, Value)>,
) -> RuntimeResult<RootGuard> {
    let roots = values
        .iter()
        .cloned()
        .chain(keywords.iter().map(|(_, v)| v.clone()))
        .map(|v| heap.root(v))
        .collect::<RuntimeResult<Vec<_>>>()?;
    let mut facade = heap.clone();
    let module = facade.import_typing_intrinsic()?;
    if module.get()?.object().is_none() {
        let typename = heap.type_metadata(heap.type_of(&module.get()?)?)?.name;
        let error = heap.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(format!(
                "'{typename}' object has no attribute '{name}'"
            ))],
            None,
        )?;
        let error = heap.raise(error)?;
        return Err(heap.property_access_error(error, module.get()?, name)?);
    }
    let callable = facade.get_attribute(module.get()?, name)?;
    let arguments = CallArgs {
        arguments: values
            .into_iter()
            .map(Argument::Positional)
            .chain(keywords.into_iter().map(|(k, v)| Argument::Keyword(k, v)))
            .collect(),
    };
    let result = facade.call(
        callable
            .get()?
            .object()
            .ok_or_else(|| RuntimeError::TypeError(format!("typing.{name} is not callable")))?,
        arguments,
    );
    drop(roots);
    result
}
impl Heap {
    /// Mirror PyImport_ImportModule at native typing intrinsics: source globals'
    /// current __builtins__ chooses the hook, its result is discarded, then
    /// the actual sys.modules cache value is returned (including None).
    pub(crate) fn import_typing_intrinsic(&self) -> RuntimeResult<RootGuard> {
        let Some(globals) = self.type_parameter_import_globals()? else {
            return self.clone().import_module("typing");
        };
        let globals_root = self.root(Value::Object(globals))?;
        let builtins = get_item(self, globals_root.get()?, Value::from("__builtins__"))?;
        let cache = self.modules_dict()?;
        let fromlist = Value::Object(self.list(vec![])?);
        let _builtins = self.root(builtins.clone())?;
        let hook = match builtins
            .object()
            .filter(|h| self.kind(*h) == Ok(ObjectKind::Module))
        {
            Some(module) => self
                .clone()
                .get_attribute(Value::Object(module), "__import__")?
                .get()?,
            None => get_item(self, builtins, Value::from("__import__"))?,
        };
        let callable = match hook.object() {
            Some(h) => h,
            None => {
                return Err(RuntimeError::TypeError(format!(
                    "'{}' object is not callable",
                    self.type_metadata(self.type_of(&hook)?)?.name
                )))
            }
        };
        self.clone().call(
            callable,
            CallArgs {
                arguments: vec![
                    Value::from("typing"),
                    globals_root.get()?,
                    globals_root.get()?,
                    fromlist,
                    Value::from(0),
                ]
                .into_iter()
                .map(Argument::Positional)
                .collect(),
            },
        )?;
        self.root(get_item(self, Value::Object(cache), Value::from("typing"))?)
    }
    pub(crate) fn construct_type_parameter(
        &self,
        kind: TypeParameterKind,
        arguments: &CallArgs,
    ) -> RuntimeResult<RootGuard> {
        if kind != TypeParameterKind::TypeVar {
            let maximum = if kind == TypeParameterKind::TypeVarTuple {
                2
            } else {
                6
            };
            if arguments.arguments.len() > maximum {
                return Err(RuntimeError::TypeError(format!(
                    "{}() takes at most {maximum} arguments ({} given)",
                    kind.name().to_ascii_lowercase(),
                    arguments.arguments.len()
                )));
            }
        }
        let mut parameters = vec![Parameter::required(
            "name",
            ParameterKind::PositionalOrKeyword,
        )];
        if kind != TypeParameterKind::TypeVarTuple {
            parameters.push(Parameter::defaulted(
                "bound",
                ParameterKind::KeywordOnly,
                Value::None,
            ));
        }
        parameters.push(Parameter::defaulted(
            "default",
            ParameterKind::KeywordOnly,
            Value::Object(self.no_default()?),
        ));
        if kind != TypeParameterKind::TypeVarTuple {
            for name in ["covariant", "contravariant", "infer_variance"] {
                parameters.push(Parameter::defaulted(
                    name,
                    ParameterKind::KeywordOnly,
                    Value::Bool(false),
                ));
            }
        }
        let call = Signature {
            parameters,
            varargs: if kind == TypeParameterKind::TypeVar {
                Some("constraints".into())
            } else {
                None
            },
            varkw: None,
        }
        .bind(arguments)
        .map_err(|e| parameter_binding_error(kind.name(), e))?;
        let name = call.get("name").unwrap().clone();
        let Value::Unicode(text) = &name else {
            return Err(RuntimeError::TypeError(format!(
                "{}() argument 'name' must be str, not {}",
                kind.name().to_ascii_lowercase(),
                if name == Value::None {
                    "None".into()
                } else {
                    self.type_metadata(self.type_of(&name)?)?.name
                }
            )));
        };
        let covariant = call
            .get("covariant")
            .map(|v| crate::truthy(self, v))
            .transpose()?
            .unwrap_or(false);
        let contravariant = call
            .get("contravariant")
            .map(|v| crate::truthy(self, v))
            .transpose()?
            .unwrap_or(false);
        let infer_variance = call
            .get("infer_variance")
            .map(|v| crate::truthy(self, v))
            .transpose()?
            .unwrap_or(false);
        if covariant && contravariant {
            return Err(RuntimeError::ValueError(
                "Bivariant types are not supported.".into(),
            ));
        }
        if infer_variance && (covariant || contravariant) {
            return Err(RuntimeError::ValueError(
                "Variance cannot be specified with infer_variance.".into(),
            ));
        }
        let mut bound = call.get("bound").cloned();
        if kind == TypeParameterKind::TypeVar {
            bound = bound.filter(|v| *v != Value::None);
            if let Some(v) = bound {
                bound = Some(
                    hook(
                        self,
                        "_type_check",
                        vec![v, Value::from("Bound must be a type.")],
                        vec![],
                    )?
                    .get()?,
                );
            }
        }
        if call.varargs.len() == 1 {
            return Err(RuntimeError::TypeError(
                "A single constraint is not allowed".into(),
            ));
        }
        if !call.varargs.is_empty() && bound.is_some() {
            return Err(RuntimeError::TypeError(
                "Constraints cannot be combined with bound=...".into(),
            ));
        }
        let default = call.get("default").cloned();
        let constraints = if call.varargs.is_empty() {
            None
        } else {
            Some(Value::Object(self.tuple(call.varargs)?))
        };
        let module = self.type_parameter_caller_module()?;
        let info = NativeTypeParameter {
            kind,
            name: text.to_string(),
            name_value: name,
            bound,
            bound_evaluator: None,
            constraints,
            constraints_evaluator: None,
            default,
            default_evaluator: None,
            covariant,
            contravariant,
            infer_variance,
            attributes: vec![("__module__".into(), module)],
            evaluating: 0,
        };
        self.root(Value::Object(self.allocate_type_parameter(info)?))
    }
    pub(crate) fn type_parameter_aux_attribute(
        &self,
        h: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        if name == "__class__" {
            return self.root(Value::Object(self.type_of(&Value::Object(h))?));
        }
        if self.kind(h)? == ObjectKind::ParamSpecProjection && name == "__origin__" {
            return self.root(self.param_spec_projection_info(h)?.origin);
        }
        let class = self.type_of(&Value::Object(h))?;
        if let Some(value) = self.lookup_type_attr(class, name)? {
            return self
                .clone()
                .descriptor_get(value, Some(Value::Object(h)), class);
        }
        Err(missing(self, h, name)?)
    }
    /// Compiler intrinsic. These values use inferred variance and no synthetic
    /// caller module assignment, just like CPython's implicit parameters.
    pub fn new_type_parameter(
        &self,
        name: &str,
        kind: TypeParameterKind,
        bound_evaluator: Option<ObjectHandle>,
        constraints_evaluator: Option<ObjectHandle>,
    ) -> RuntimeResult<RootGuard> {
        if kind != TypeParameterKind::TypeVar
            && (bound_evaluator.is_some() || constraints_evaluator.is_some())
        {
            return Err(RuntimeError::Unsupported(
                "only TypeVar source bounds and constraints are implemented",
            ));
        }
        if bound_evaluator.is_some() && constraints_evaluator.is_some() {
            return Err(RuntimeError::TypeError(
                "Constraints cannot be combined with bound=...".into(),
            ));
        }
        let info = NativeTypeParameter {
            kind,
            name: name.into(),
            name_value: Value::from(name),
            bound: None,
            bound_evaluator,
            constraints: None,
            constraints_evaluator,
            default: None,
            default_evaluator: None,
            covariant: false,
            contravariant: false,
            infer_variance: kind != TypeParameterKind::TypeVarTuple,
            attributes: vec![],
            evaluating: 0,
        };
        let h = self.allocate_type_parameter(info)?;
        self.root(Value::Object(h))
    }
    pub fn type_parameter_generic_base(
        &self,
        parameters: ObjectHandle,
    ) -> RuntimeResult<RootGuard> {
        let _params = self.root(Value::Object(parameters))?;
        let params = self.unpack_type_parameters(parameters)?;
        let _params = self.root(Value::Object(params))?;
        hook(
            self,
            "_GenericAlias",
            vec![
                Value::Object(self.builtin_type(BuiltinType::Generic)?),
                Value::Object(params),
            ],
            vec![],
        )
    }
    pub(crate) fn unpack_type_parameter(&self, value: Value) -> RuntimeResult<Value> {
        let _value = self.root(value.clone())?;
        let mut facade = self.clone();
        let typing = facade.import_typing_intrinsic()?;
        let unpack = facade.get_attribute(typing.get()?, "Unpack")?;
        crate::get_item(self, unpack.get()?, value)
    }
    pub(crate) fn unpack_type_parameters(
        &self,
        parameters: ObjectHandle,
    ) -> RuntimeResult<ObjectHandle> {
        let _params = self.root(Value::Object(parameters))?;
        let original = self.tuple_items(parameters)?;
        let mut values = Vec::new();
        let mut roots = Vec::new();
        let mut changed = false;
        for value in original {
            let unpack = value.object().is_some_and(|h| {
                self.kind(h) == Ok(ObjectKind::TypeParameter)
                    && self
                        .type_parameter_info(h)
                        .is_ok_and(|p| p.kind == TypeParameterKind::TypeVarTuple)
            });
            let value = if unpack {
                changed = true;
                self.unpack_type_parameter(value)?
            } else {
                value
            };
            roots.push(self.root(value.clone())?);
            values.push(value);
        }
        let params = if changed {
            self.tuple(values)?
        } else {
            parameters
        };
        Ok(params)
    }
    pub(crate) fn initialize_generic_parameter_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        if matches!(
            kind,
            BuiltinType::ParamSpecArgs | BuiltinType::ParamSpecKwargs
        ) {
            for (name, code) in [
                ("__eq__", projection_eq as NativeCode),
                ("__ne__", projection_ne),
                ("__mro_entries__", projection_mro),
            ] {
                let f = self.function(NativeFunction {
                    code,
                    environment: None,
                    metadata: FunctionMetadata {
                        name: name.into(),
                        qualname: format!("{}.{name}", kind.name()),
                        module: "typing".into(),
                        signature: Signature {
                            varargs: Some("args".into()),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                })?;
                self.set_attr(class, name, Value::Object(f))?;
            }
        }
        if kind == BuiltinType::TypeVarTuple {
            for (name, code) in [("__iter__", parameter_unpack as NativeCode)] {
                let descriptor = self.slot_wrapper_descriptor(class, name, None, code)?;
                self.set_attr(class, name, Value::Object(descriptor))?;
            }
        }
        if kind == BuiltinType::TypeVar || kind == BuiltinType::ParamSpec {
            for (name, code) in [
                ("__or__", parameter_or as NativeCode),
                ("__ror__", parameter_ror),
            ] {
                let descriptor = self.slot_wrapper_descriptor(class, name, None, code)?;
                self.set_attr(class, name, Value::Object(descriptor))?;
            }
        }
        if kind == BuiltinType::Generic {
            for (name, code) in [
                ("__class_getitem__", generic_getitem as NativeCode),
                ("__init_subclass__", generic_init_subclass),
            ] {
                let method = self.function(NativeFunction {
                    code,
                    environment: None,
                    metadata: FunctionMetadata {
                        name: name.into(),
                        qualname: format!("Generic.{name}"),
                        module: "typing".into(),
                        signature: Signature {
                            varargs: Some("args".into()),
                            varkw: Some("kwargs".into()),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                })?;
                let method = self.class_method(method)?;
                self.set_attr(class, name, Value::Object(method))?;
            }
        }
        Ok(())
    }
    fn type_parameter_evaluate(&self, h: ObjectHandle, field: &str) -> RuntimeResult<Value> {
        let _root = self.root(Value::Object(h))?;
        let info = self.type_parameter_info(h)?;
        let (constant, evaluator) = match field {
            "bound" => (info.bound, info.bound_evaluator),
            "constraints" => (info.constraints, info.constraints_evaluator),
            "default" => (info.default, info.default_evaluator),
            _ => unreachable!(),
        };
        if let Some(v) = constant {
            return Ok(v);
        }
        let Some(evaluator) = evaluator else {
            return match field {
                "constraints" => Ok(Value::Object(self.template_empty_tuple()?)),
                "default" => Ok(Value::Object(self.no_default()?)),
                _ => Ok(Value::None),
            };
        };
        let _evaluating = self.begin_type_parameter_evaluation(h, field)?;
        let result = self.clone().call(evaluator, CallArgs::default())?;
        let value = result.get()?;
        self.cache_type_parameter_value(h, field, value.clone())?;
        Ok(value)
    }
    pub(crate) fn type_parameter_attribute(
        &self,
        h: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let info = self.type_parameter_info(h)?;
        let value = match name {
            "__class__" => Value::Object(self.builtin_type(info.kind.builtin())?),
            "__name__" => info.name_value,
            "__bound__" if info.kind != TypeParameterKind::TypeVarTuple => {
                self.type_parameter_evaluate(h, "bound")?
            }
            "__constraints__" if info.kind == TypeParameterKind::TypeVar => {
                self.type_parameter_evaluate(h, "constraints")?
            }
            "__default__" => self.type_parameter_evaluate(h, "default")?,
            "__covariant__" if info.kind != TypeParameterKind::TypeVarTuple => {
                Value::Bool(info.covariant)
            }
            "__contravariant__" if info.kind != TypeParameterKind::TypeVarTuple => {
                Value::Bool(info.contravariant)
            }
            "__infer_variance__" if info.kind != TypeParameterKind::TypeVarTuple => {
                Value::Bool(info.infer_variance)
            }
            "evaluate_bound" | "evaluate_constraints"
                if info.kind == TypeParameterKind::TypeVar =>
            {
                let (evaluator, constant) = if name == "evaluate_bound" {
                    (info.bound_evaluator, info.bound)
                } else {
                    (info.constraints_evaluator, info.constraints)
                };
                match (evaluator, constant) {
                    (Some(h), _) => Value::Object(h),
                    (_, Some(v)) => Value::Object(self.const_evaluator(v)?),
                    _ => Value::None,
                }
            }
            "evaluate_default" => match (info.default_evaluator, info.default) {
                (Some(h), _) => Value::Object(h),
                (_, Some(v)) => Value::Object(self.const_evaluator(v)?),
                _ => Value::None,
            },
            "args" | "kwargs" if info.kind == TypeParameterKind::ParamSpec => {
                Value::Object(self.param_spec_projection(Value::Object(h), name == "kwargs")?)
            }
            "__module__" => info
                .attributes
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
                .unwrap_or(Value::from("typing")),
            "has_default" | "__typing_subst__" | "__typing_prepare_subst__" => {
                return self.type_parameter_method(h, name);
            }
            _ => {
                if let Some((_, v)) = info.attributes.iter().find(|(k, _)| k == name) {
                    v.clone()
                } else {
                    let class = self.builtin_type(info.kind.builtin())?;
                    if let Some(method) = self.lookup_type_attr(class, name)? {
                        return self
                            .clone()
                            .descriptor_get(method, Some(Value::Object(h)), class);
                    }
                    return Err(missing(self, h, name)?);
                }
            }
        };
        self.root(value)
    }
    fn type_parameter_method(&self, h: ObjectHandle, name: &str) -> RuntimeResult<RootGuard> {
        let info = self.type_parameter_info(h)?;
        if name == "__typing_subst__" && info.kind == TypeParameterKind::TypeVarTuple {
            return Err(missing(self, h, name)?);
        }
        let env = self.tuple(vec![Value::Object(h), Value::from(name)])?;
        let f = self.builtin_function(NativeFunction {
            code: parameter_method,
            environment: Some(env),
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: format!("{}.{}", info.kind.name(), name),
                module: String::new(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.bind_builtin_receiver(f, Value::Object(h))?;
        self.root(Value::Object(f))
    }
    pub(crate) fn type_parameter_set_attribute(
        &self,
        h: ObjectHandle,
        name: &str,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        let info = self.type_parameter_info(h)?;
        let readonly = name == "__name__"
            || info.kind != TypeParameterKind::TypeVarTuple
                && matches!(
                    name,
                    "__covariant__" | "__contravariant__" | "__infer_variance__"
                )
            || info.kind == TypeParameterKind::ParamSpec && name == "__bound__";
        let managed = matches!(name, "__default__" | "evaluate_default")
            || info.kind == TypeParameterKind::TypeVar
                && matches!(
                    name,
                    "__bound__" | "__constraints__" | "evaluate_bound" | "evaluate_constraints"
                )
            || info.kind == TypeParameterKind::ParamSpec && matches!(name, "args" | "kwargs");
        if readonly || managed {
            let text = if readonly {
                "readonly attribute".into()
            } else {
                format!(
                    "attribute '{name}' of 'typing.{}' objects is not writable",
                    info.kind.name()
                )
            };
            let e =
                self.builtin_exception(BuiltinType::AttributeError, vec![Value::from(text)], None)?;
            return Err(self.raise(e)?);
        }
        self.store_type_parameter_attribute(h, name, value)
    }
    pub fn type_parameter_representation(&self, h: ObjectHandle) -> RuntimeResult<String> {
        let p = self.type_parameter_info(h)?;
        Ok(format!(
            "{}{}",
            if p.infer_variance || p.kind == TypeParameterKind::TypeVarTuple {
                ""
            } else if p.covariant {
                "+"
            } else if p.contravariant {
                "-"
            } else {
                "~"
            },
            p.name
        ))
    }
    pub(crate) fn call_const_evaluator(
        &self,
        h: ObjectHandle,
        call: CallArgs,
    ) -> RuntimeResult<RootGuard> {
        if call
            .arguments
            .iter()
            .any(|a| matches!(a, Argument::Keyword(..)))
        {
            return Err(RuntimeError::TypeError(
                "constevaluator.__call__() takes no keyword arguments".into(),
            ));
        }
        let values = call.values().cloned().collect::<Vec<_>>();
        if values.len() != 1 {
            return Err(RuntimeError::TypeError(format!(
                "constevaluator.__call__() takes exactly 1 argument ({} given)",
                values.len()
            )));
        }
        let number = match self.native_integer(&values[0])? {
            Some(n) => n,
            None => match invoke_special(self, &values[0], "__index__", &[])? {
                Some(result) => {
                    let v = result.get()?;
                    match self.native_integer(&v)? {
                        Some(n) => n,
                        None => {
                            return Err(RuntimeError::TypeError(format!(
                                "__index__ returned non-int (type {})",
                                self.type_metadata(self.type_of(&v)?)?.name
                            )))
                        }
                    }
                }
                None => {
                    return Err(RuntimeError::TypeError(format!(
                        "'{}' object cannot be interpreted as an integer",
                        self.type_metadata(self.type_of(&values[0])?)?.name
                    )))
                }
            },
        };
        let long = if cfg!(windows) {
            number.to_i32().map(i64::from)
        } else {
            number.to_i64()
        }
        .ok_or_else(|| {
            RuntimeError::OverflowError("Python int too large to convert to C long".into())
        })?;
        let format = i32::try_from(long).map_err(|_| {
            RuntimeError::OverflowError(
                if long > 0 {
                    "signed integer is greater than maximum"
                } else {
                    "signed integer is less than minimum"
                }
                .into(),
            )
        })?;
        let value = self.const_evaluator_value(h)?;
        if format == 4 {
            return self.root(Value::from(self.typing_type_representation(&value)?));
        }
        self.root(value)
    }
    fn typing_type_representation(&self, value: &Value) -> RuntimeResult<String> {
        if let Some(h) = value.object() {
            if self.kind(h)? == ObjectKind::Type {
                let module = self.clone().get_attribute(value.clone(), "__module__")?;
                let module = module.get()?;
                if module == Value::None {
                    return crate::representation_value(self, value);
                }
                return Ok(if module == Value::from("builtins") {
                    self.type_qualname(h)?
                } else {
                    format!(
                        "{}.{}",
                        crate::string_value(self, &module)?,
                        self.type_qualname(h)?
                    )
                });
            }
            if self.kind(h)? == ObjectKind::Tuple {
                let parts = self
                    .tuple_items(h)?
                    .iter()
                    .map(|v| {
                        if v.object()
                            .is_some_and(|h| self.kind(h) == Ok(ObjectKind::Tuple))
                        {
                            crate::representation_value(self, v)
                        } else {
                            self.typing_type_representation(v)
                        }
                    })
                    .collect::<RuntimeResult<Vec<_>>>()?;
                return Ok(format!("({})", parts.join(", ")));
            }
        }
        crate::representation_value(self, value)
    }
}
fn parameter_method(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let env = heap.tuple_items(env.unwrap())?;
    let h = env[0].object().unwrap();
    let Value::Unicode(name) = &env[1] else {
        unreachable!()
    };
    let info = heap.type_parameter_info(h)?;
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{}() takes no keyword arguments",
            name
        )));
    }
    if name.as_ref() == "has_default" {
        if !call.varargs.is_empty() {
            return Err(RuntimeError::TypeError(
                "has_default() takes no arguments".into(),
            ));
        }
        let no_default = Value::Object(heap.no_default()?);
        return Ok(Value::Bool(
            info.default_evaluator.is_some() || info.default.is_some_and(|v| v != no_default),
        ));
    }
    let hook_name = match (name.as_ref(), info.kind) {
        ("__typing_subst__", TypeParameterKind::TypeVar) => "_typevar_subst",
        ("__typing_subst__", TypeParameterKind::ParamSpec) => "_paramspec_subst",
        ("__typing_prepare_subst__", TypeParameterKind::TypeVar) => {
            if call.varargs.len() != 2 {
                return Err(RuntimeError::TypeError(format!(
                    "__typing_prepare_subst__() takes exactly 2 arguments ({} given)",
                    call.varargs.len()
                )));
            }
            let alias = call.varargs[0].clone();
            let arguments = call.varargs[1].clone();
            let params = heap
                .clone()
                .get_attribute(alias.clone(), "__parameters__")?;
            let handle = params
                .get()?
                .object()
                .filter(|h| heap.kind(*h) == Ok(ObjectKind::Tuple))
                .ok_or(RuntimeError::Unsupported(
                    "custom alias parameter sequences in substitution are not implemented",
                ))?;
            let mut index = None;
            for (i, p) in heap.tuple_items(handle)?.into_iter().enumerate() {
                if p == Value::Object(h)
                    || truthy(
                        heap,
                        &compare_values(heap, p, Value::Object(h), Comparison::Equal)?,
                    )?
                {
                    index = Some(i);
                    break;
                }
            }
            let index = index
                .ok_or_else(|| RuntimeError::ValueError("tuple.index(x): x not in tuple".into()))?;
            let length = crate::length(heap, &arguments)?;
            if index < length {
                return Ok(arguments);
            }
            if index == length {
                let default = heap.type_parameter_evaluate(h, "default")?;
                if default != Value::Object(heap.no_default()?) {
                    return add(heap, arguments, Value::Object(heap.tuple(vec![default])?));
                }
            }
            return Err(RuntimeError::TypeError(format!(
                "Too few arguments for {}; actual {length}, expected at least {}",
                string_value(heap, &alias)?,
                index + 1
            )));
        }
        ("__typing_prepare_subst__", TypeParameterKind::ParamSpec) => "_paramspec_prepare_subst",
        ("__typing_prepare_subst__", TypeParameterKind::TypeVarTuple) => {
            "_typevartuple_prepare_subst"
        }
        _ => unreachable!(),
    };
    let mut values = vec![Value::Object(h)];
    values.extend(call.varargs);
    hook(heap, hook_name, values, vec![])?.get()
}
fn generic_getitem(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    hook(heap, "_generic_class_getitem", call.varargs, call.varkw)?.get()
}
fn generic_init_subclass(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    hook(heap, "_generic_init_subclass", call.varargs, call.varkw)?.get()
}
fn projection_compare(heap: &Heap, call: BoundCall, operation: Comparison) -> RuntimeResult<Value> {
    if call.varargs.len() != 2 {
        return Err(RuntimeError::TypeError("expected 1 argument".into()));
    }
    let left = call.varargs[0]
        .object()
        .ok_or_else(|| RuntimeError::TypeError("invalid ParamSpec projection receiver".into()))?;
    let Some(right) = call.varargs[1]
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::ParamSpecProjection))
    else {
        return Ok(Value::NotImplemented);
    };
    let left = heap.param_spec_projection_info(left)?;
    let right = heap.param_spec_projection_info(right)?;
    if left.kwargs != right.kwargs {
        return Ok(Value::NotImplemented);
    }
    crate::compare_values(heap, left.origin, right.origin, operation)
}
fn projection_eq(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    projection_compare(heap, call, Comparison::Equal)
}
fn projection_ne(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    projection_compare(heap, call, Comparison::NotEqual)
}
fn projection_mro(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let h = call
        .varargs
        .first()
        .and_then(Value::object)
        .ok_or_else(|| RuntimeError::TypeError("invalid ParamSpec projection receiver".into()))?;
    Err(RuntimeError::TypeError(format!(
        "Cannot subclass an instance of {}",
        if heap.param_spec_projection_info(h)?.kwargs {
            "ParamSpecKwargs"
        } else {
            "ParamSpecArgs"
        }
    )))
}
fn parameter_unpack(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varargs.is_empty() || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "__iter__() takes no arguments".into(),
        ));
    }
    let value = heap.unpack_type_parameter(heap.native_method_receiver(env)?)?;
    let tuple = heap.tuple(vec![value])?;
    get_iterator(heap, Value::Object(tuple))?.get()
}
fn parameter_or(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if call.varargs.len() != 1 || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError("expected 1 argument".into()));
    }
    heap.type_union_or(heap.native_method_receiver(env)?, call.varargs[0].clone())
}
fn parameter_ror(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if call.varargs.len() != 1 || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError("expected 1 argument".into()));
    }
    heap.type_union_or(call.varargs[0].clone(), heap.native_method_receiver(env)?)
}
fn typing_idfunc(_: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(call.get("x").unwrap().clone())
}
/// The actual finite `_typing` extension exports; the original `typing.py`
/// remains compiled from its verified source inventory.
pub fn initialize_typing_core(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = env.ok_or(RuntimeError::Unsupported(
        "_typing initializer requires its module",
    ))?;
    for kind in [
        BuiltinType::TypeVar,
        BuiltinType::ParamSpec,
        BuiltinType::TypeVarTuple,
        BuiltinType::ParamSpecArgs,
        BuiltinType::ParamSpecKwargs,
        BuiltinType::TypeAliasType,
        BuiltinType::Generic,
        BuiltinType::Union,
    ] {
        heap.set_attr(module, kind.name(), Value::Object(heap.builtin_type(kind)?))?;
    }
    heap.set_attr(module, "NoDefault", Value::Object(heap.no_default()?))?;
    let id = heap.builtin_function(NativeFunction {
        code: typing_idfunc,
        environment: None,
        metadata: FunctionMetadata {
            name: "_idfunc".into(),
            qualname: "_idfunc".into(),
            module: "_typing".into(),
            signature: Signature {
                parameters: vec![Parameter::required("x", ParameterKind::PositionalOnly)],
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    heap.set_attr(module, "_idfunc", Value::Object(id))?;
    Ok(Value::None)
}
pub(crate) fn typing_core_definition() -> crate::modules::RegisteredModule {
    crate::modules::RegisteredModule::Native {
        spec: ModuleSpec {
            name: "_typing".into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize_typing_core,
        provenance: ModuleProvenance::default(),
    }
}
