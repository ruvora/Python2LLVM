//! Native TypeAliasType values. Evaluators are compiled native functions;
//! the alias never evaluates Python source or substitutes the original typing module.
use crate::*;
#[derive(Clone, Debug)]
pub struct NativeTypeAlias {
    pub name: Value,
    pub parameters: ObjectHandle,
    pub value: Option<Value>,
    pub evaluator: Option<ObjectHandle>,
    pub module: Option<Value>,
    pub(crate) evaluating: bool,
}
impl NativeTypeAlias {
    pub(crate) fn edges(&self) -> Vec<Value> {
        [self.name.clone(), Value::Object(self.parameters)]
            .into_iter()
            .chain(self.value.iter().cloned())
            .chain(self.module.iter().cloned())
            .chain(self.evaluator.map(Value::Object))
            .collect()
    }
}
impl Heap {
    pub fn new_type_alias(
        &self,
        name: &str,
        parameters: ObjectHandle,
        evaluator: ObjectHandle,
    ) -> RuntimeResult<RootGuard> {
        self.tuple_items(parameters)?;
        if self.kind(evaluator)? != ObjectKind::Function || self.function_is_builtin(evaluator)? {
            return Err(RuntimeError::TypeError(
                "type alias evaluator must be a native source function".into(),
            ));
        }
        self.root(Value::Object(self.allocate_type_alias(
            NativeTypeAlias {
                name: Value::from(name),
                parameters,
                value: None,
                evaluator: Some(evaluator),
                module: None,
                evaluating: false,
            },
        )?))
    }
    pub(crate) fn construct_type_alias(&self, arguments: &CallArgs) -> RuntimeResult<RootGuard> {
        if arguments.arguments.len() > 3 {
            return Err(RuntimeError::TypeError(format!(
                "typealias() takes at most 3 arguments ({} given)",
                arguments.arguments.len()
            )));
        }
        let call = Signature {
            parameters: vec![
                Parameter::required("name", ParameterKind::PositionalOrKeyword),
                Parameter::required("value", ParameterKind::PositionalOrKeyword),
                Parameter::defaulted(
                    "type_params",
                    ParameterKind::KeywordOnly,
                    Value::Object(self.template_empty_tuple()?),
                ),
            ],
            ..Default::default()
        }
        .bind(arguments)
        .map_err(|error| {
            RuntimeError::TypeError(match error {
                BindError::MissingRequired(names) => {
                    let name = &names[0];
                    format!(
                        "typealias() missing required argument '{name}' (pos {})",
                        if name == "name" { 1 } else { 2 }
                    )
                }
                BindError::TooManyPositional { supplied, .. } => {
                    format!("typealias() takes exactly 2 positional arguments ({supplied} given)")
                }
                BindError::MultipleValues(name) => format!(
                    "argument for typealias() given by name ('{name}') and position ({})",
                    if name == "name" { 1 } else { 2 }
                ),
                BindError::UnexpectedKeyword(name) | BindError::PositionalOnlyKeyword(name) => {
                    format!("typealias() got an unexpected keyword argument '{name}'")
                }
                other => format!("invalid TypeAliasType arguments: {other:?}"),
            })
        })?;
        let name = call.get("name").unwrap().clone();
        if !matches!(name, Value::Unicode(_)) {
            return Err(RuntimeError::TypeError(format!(
                "typealias() argument 'name' must be str, not {}",
                if name == Value::None {
                    "None".into()
                } else {
                    self.type_metadata(self.type_of(&name)?)?.name
                }
            )));
        }
        let params = call.get("type_params").unwrap();
        let parameters = params
            .object()
            .filter(|h| self.kind(*h) == Ok(ObjectKind::Tuple))
            .ok_or_else(|| RuntimeError::TypeError("type_params must be a tuple".into()))?;
        let mut default_seen = false;
        for p in self.tuple_items(parameters)? {
            let Some(h) = p
                .object()
                .filter(|h| self.kind(*h) == Ok(ObjectKind::TypeParameter))
            else {
                return Err(RuntimeError::TypeError(format!(
                    "Expected a type param, got {}",
                    representation_value(self, &p)?
                )));
            };
            let default = self.type_parameter_attribute(h, "__default__")?.get()?;
            if default == Value::Object(self.no_default()?) {
                if default_seen {
                    return Err(RuntimeError::TypeError(format!(
                        "non-default type parameter '{}' follows default type parameter",
                        representation_value(self, &p)?
                    )));
                }
            } else {
                default_seen = true;
            }
        }
        self.root(Value::Object(self.allocate_type_alias(
            NativeTypeAlias {
                name,
                parameters,
                value: Some(call.get("value").unwrap().clone()),
                evaluator: None,
                module: Some(self.type_parameter_caller_module()?),
                evaluating: false,
            },
        )?))
    }
    pub fn type_alias_value(&self, h: ObjectHandle) -> RuntimeResult<Value> {
        let _root = self.root(Value::Object(h))?;
        let info = self.type_alias_info(h)?;
        if let Some(value) = info.value {
            return Ok(value);
        }
        let _evaluation = self.begin_type_alias_evaluation(h)?;
        let value = self
            .clone()
            .call(
                info.evaluator.ok_or(RuntimeError::Unsupported(
                    "type alias has no native evaluator",
                ))?,
                CallArgs::default(),
            )?
            .get()?;
        self.cache_type_alias_value(h, value.clone())?;
        Ok(value)
    }
    pub(crate) fn type_alias_attribute(
        &self,
        h: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let _root = self.root(Value::Object(h))?;
        let info = self.type_alias_info(h)?;
        let value = match name {
            "__class__" => Value::Object(self.builtin_type(BuiltinType::TypeAliasType)?),
            "__name__" => info.name,
            "__type_params__" => Value::Object(info.parameters),
            "__parameters__" => Value::Object(self.unpack_type_parameters(info.parameters)?),
            "__value__" => self.type_alias_value(h)?,
            "evaluate_value" => Value::Object(match info.evaluator {
                Some(h) => h,
                None => self.const_evaluator(info.value.unwrap())?,
            }),
            "__module__" => match info.module {
                Some(v) => v,
                None => match info.evaluator {
                    Some(f) => self
                        .clone()
                        .get_attribute(Value::Object(f), "__module__")?
                        .get()?,
                    None => Value::None,
                },
            },
            _ => {
                let class = self.builtin_type(BuiltinType::TypeAliasType)?;
                if let Some(method) = self.lookup_type_attr(class, name)? {
                    return self
                        .clone()
                        .descriptor_get(method, Some(Value::Object(h)), class);
                }
                return Err(RuntimeError::AttributeMissing {
                    object: h,
                    name: name.into(),
                });
            }
        };
        self.root(value)
    }
    pub(crate) fn readonly_type_alias(&self, h: ObjectHandle, name: &str) -> RuntimeResult<()> {
        if name == "__class__" {
            return self.reject_object_attribute_mutation(h, name);
        }
        let text = if name == "__name__" {
            "readonly attribute".into()
        } else if matches!(
            name,
            "__value__" | "__type_params__" | "__parameters__" | "evaluate_value" | "__module__"
        ) {
            format!("attribute '{name}' of 'typing.TypeAliasType' objects is not writable")
        } else {
            return Err(RuntimeError::AttributeMissing {
                object: h,
                name: name.into(),
            });
        };
        Err(self.raise(self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(text)],
            None,
        )?)?)
    }
    pub(crate) fn initialize_type_alias_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        if kind != BuiltinType::TypeAliasType {
            return Ok(());
        }
        for (name, code) in [
            ("__getitem__", alias_subscript as NativeCode),
            ("__reduce__", alias_reduce),
            ("__iter__", alias_unpack),
            ("__or__", alias_or),
            ("__ror__", alias_ror),
        ] {
            let descriptor = self.slot_wrapper_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        Ok(())
    }
}
fn receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected TypeAliasType".into()))
}
fn alias_subscript(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if call.varargs.len() != 1 || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError("expected 1 argument".into()));
    }
    let h = receiver(heap, env)?;
    if heap
        .tuple_items(heap.type_alias_info(h)?.parameters)?
        .is_empty()
    {
        return Err(RuntimeError::TypeError(
            "Only generic type aliases are subscriptable".into(),
        ));
    }
    Ok(Value::Object(heap.generic_alias(
        Value::Object(h),
        call.varargs[0].clone(),
        false,
    )?))
}
fn alias_reduce(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varargs.is_empty() || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "__reduce__() takes no arguments".into(),
        ));
    }
    Ok(heap.type_alias_info(receiver(heap, env)?)?.name)
}
fn alias_unpack(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varargs.is_empty() || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "__iter__() takes no arguments".into(),
        ));
    }
    let value = heap.unpack_type_parameter(Value::Object(receiver(heap, env)?))?;
    let tuple = heap.tuple(vec![value])?;
    get_iterator(heap, Value::Object(tuple))?.get()
}
fn alias_or(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if call.varargs.len() != 1 || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError("expected 1 argument".into()));
    }
    heap.type_union_or(Value::Object(receiver(heap, env)?), call.varargs[0].clone())
}
fn alias_ror(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if call.varargs.len() != 1 || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError("expected 1 argument".into()));
    }
    heap.type_union_or(call.varargs[0].clone(), Value::Object(receiver(heap, env)?))
}
