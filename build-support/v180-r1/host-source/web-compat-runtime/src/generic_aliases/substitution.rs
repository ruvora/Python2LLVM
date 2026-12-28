use crate::*;

impl Heap {
    /// Prepare substitutions in parameter order, then apply them in argument order.
    /// The receiver is the actual alias or union, including when its native slot
    /// was called through super() on a Python subclass.
    pub(crate) fn substitute_type_arguments(
        &self,
        alias: &Value,
        arguments: Vec<Value>,
        parameters: ObjectHandle,
        index: Value,
    ) -> RuntimeResult<ObjectHandle> {
        let _depth = self.begin_type_expression()?;
        let _parameters = self.root(Value::Object(parameters))?;
        let parameters_handle = parameters;
        let parameters = self.tuple_items(parameters_handle)?;
        if parameters.is_empty() {
            return Err(RuntimeError::TypeError(format!(
                "{} is not a generic class",
                representation_value(self, alias)?
            )));
        }
        let _argument_roots = arguments
            .iter()
            .cloned()
            .map(|argument| self.root(argument))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let mut prepared = self.root(Value::Object(self.unpack_substitution_index(index)?))?;
        let mut facade = self.clone();
        for parameter in &parameters {
            let Some(prepare) =
                self.optional_type_attribute(parameter.clone(), "__typing_prepare_subst__")?
            else {
                continue;
            };
            if matches!(prepare, Value::None) {
                continue;
            }
            let _prepare = self.root(prepare.clone())?;
            let items = prepared.get()?;
            let items = match self.substitution_tuple_items(&items)? {
                Some(_) => items,
                None => Value::Object(self.tuple(vec![items])?),
            };
            prepared = facade.call_value(
                prepare,
                CallArgs {
                    arguments: vec![
                        Argument::Positional(alias.clone()),
                        Argument::Positional(items),
                    ],
                },
            )?;
        }
        let prepared_item = prepared.get()?;
        let items = self
            .substitution_tuple_items(&prepared_item)?
            .unwrap_or_else(|| vec![prepared_item.clone()]);
        if items.len() != parameters.len() {
            return Err(RuntimeError::TypeError(format!(
                "Too {} arguments for {}; actual {}, expected {}",
                if items.len() > parameters.len() {
                    "many"
                } else {
                    "few"
                },
                representation_value(self, alias)?,
                items.len(),
                parameters.len(),
            )));
        }
        let mut output = Vec::with_capacity(arguments.len());
        let mut output_roots = Vec::with_capacity(arguments.len());
        for argument in arguments {
            if self.is_type_argument_class(&argument)? {
                output.push(argument);
                continue;
            }
            let kind = argument.object().map(|h| self.kind(h)).transpose()?;
            let sequence = match kind {
                Some(ObjectKind::List) => Some(self.list_items(argument.object().unwrap())?),
                _ => self.substitution_tuple_items(&argument)?,
            };
            if let Some(children) = sequence {
                let inner = self.substitute_type_arguments(
                    alias,
                    children,
                    parameters_handle,
                    prepared_item.clone(),
                )?;
                let inner = if kind == Some(ObjectKind::List) {
                    self.list(self.tuple_items(inner)?)?
                } else {
                    inner
                };
                let value = Value::Object(inner);
                output_roots.push(self.root(value.clone())?);
                output.push(value);
                continue;
            }
            let is_unpack = match self
                .optional_type_attribute(argument.clone(), "__typing_is_unpacked_typevartuple__")?
            {
                Some(flag) => {
                    let _flag = self.root(flag.clone())?;
                    truthy(self, &flag)?
                }
                None => false,
            };
            let value = match self.optional_type_attribute(argument.clone(), "__typing_subst__")? {
                Some(subst) => {
                    let item = match parameters.iter().position(|param| param == &argument) {
                        Some(position) => items[position].clone(),
                        None => {
                            let _subst = self.root(subst)?;
                            return Err(RuntimeError::TypeError(format!(
                                "argument {} with __typing_subst__ was not found in __parameters__",
                                representation_value(self, &argument)?,
                            )));
                        }
                    };
                    facade
                        .call_value(
                            subst,
                            CallArgs {
                                arguments: vec![Argument::Positional(item)],
                            },
                        )?
                        .get()?
                }
                None => self.substitute_nested_parameters(argument.clone(), &parameters, &items)?,
            };
            output_roots.push(self.root(value.clone())?);
            if is_unpack {
                let Some(expanded) = self.substitution_tuple_items(&value)? else {
                    return Err(RuntimeError::TypeError(format!(
                        "expected __typing_subst__ of {} objects to return a tuple, not {}",
                        self.type_metadata(self.type_of(&argument)?)?.name,
                        self.type_metadata(self.type_of(&value)?)?.name,
                    )));
                };
                output.extend(expanded);
            } else {
                output.push(value);
            }
        }
        self.tuple(output)
    }

    fn unpack_substitution_index(&self, index: Value) -> RuntimeResult<ObjectHandle> {
        let _index = self.root(index.clone())?;
        let items = self
            .substitution_tuple_items(&index)?
            .unwrap_or_else(|| vec![index]);
        let ellipsis = Value::Object(self.ellipsis()?);
        let mut output = Vec::with_capacity(items.len());
        let mut roots = Vec::new();
        for item in items {
            if !self.is_type_argument_class(&item)? {
                if let Some(unpacked) =
                    self.optional_type_attribute(item.clone(), "__typing_unpacked_tuple_args__")?
                {
                    let root = self.root(unpacked.clone())?;
                    if let Some(values) = self.substitution_tuple_items(&unpacked)? {
                        if values.last() != Some(&ellipsis) {
                            output.extend(values);
                            roots.push(root);
                            continue;
                        }
                    }
                }
            }
            output.push(item);
        }
        self.tuple(output)
    }

    fn substitute_nested_parameters(
        &self,
        argument: Value,
        parameters: &[Value],
        items: &[Value],
    ) -> RuntimeResult<Value> {
        let Some(subparams) = self.optional_type_attribute(argument.clone(), "__parameters__")?
        else {
            return Ok(argument);
        };
        let _subparams = self.root(subparams.clone())?;
        let Some(subparams) = self.substitution_tuple_items(&subparams)? else {
            return Ok(argument);
        };
        if subparams.is_empty() {
            return Ok(argument);
        }
        let mut selected = Vec::with_capacity(subparams.len());
        for param in subparams {
            let Some(position) = parameters.iter().position(|p| p == &param) else {
                selected.push(param);
                continue;
            };
            let item = &items[position];
            if let Some(handle) = param.object() {
                if self.kind(handle)? == ObjectKind::TypeParameter
                    && self.type_parameter_info(handle)?.kind == TypeParameterKind::TypeVarTuple
                {
                    if let Some(expanded) = self.substitution_tuple_items(item)? {
                        selected.extend(expanded);
                        continue;
                    }
                }
            }
            selected.push(item.clone());
        }
        let index = Value::Object(self.tuple(selected)?);
        get_item(self, argument, index)
    }

    fn substitution_tuple_items(&self, value: &Value) -> RuntimeResult<Option<Vec<Value>>> {
        let Some(handle) = value.object() else {
            return Ok(None);
        };
        match self.kind(handle)? {
            ObjectKind::Tuple
            | ObjectKind::StatResult
            | ObjectKind::SysFlags
            | ObjectKind::TimeStruct => self.tuple_items(handle).map(Some),
            _ => Ok(None),
        }
    }

    fn is_type_argument_class(&self, value: &Value) -> RuntimeResult<bool> {
        match value.object() {
            Some(handle) => Ok(self.kind(handle)? == ObjectKind::Type),
            None => Ok(false),
        }
    }
}
