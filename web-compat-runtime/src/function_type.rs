//! Bind already compiled AOT code to explicit namespaces and lexical cells.
//! There is no bytecode, source evaluation or interpreter fallback.
use crate::*;
fn keyword_suggestion(name: &str) -> Option<&'static str> {
    let source = name.as_bytes();
    if source.len() > 40 {
        return None;
    }
    let mut selected = None;
    let mut best = usize::MAX;
    for candidate in [
        "code",
        "globals",
        "name",
        "argdefs",
        "closure",
        "kwdefaults",
    ] {
        let target = candidate.as_bytes();
        let threshold = ((source.len() + target.len() + 3) * 2 / 6).min(best.saturating_sub(1));
        let mut previous = (0..=target.len()).map(|n| n * 2).collect::<Vec<_>>();
        for (i, a) in source.iter().enumerate() {
            let mut row = vec![(i + 1) * 2];
            for (j, b) in target.iter().enumerate() {
                let replacement = if a == b {
                    0
                } else if a.is_ascii_alphabetic()
                    && b.is_ascii_alphabetic()
                    && a.eq_ignore_ascii_case(b)
                {
                    1
                } else {
                    2
                };
                row.push(
                    (previous[j + 1] + 2)
                        .min(row[j] + 2)
                        .min(previous[j] + replacement),
                );
            }
            previous = row;
        }
        let distance = previous[target.len()];
        if distance <= threshold && distance < best {
            best = distance;
            selected = Some(candidate);
        }
    }
    selected
}
impl Heap {
    pub(crate) fn construct_function_type(&self, arguments: &CallArgs) -> RuntimeResult<RootGuard> {
        if arguments.arguments.len() > 6 {
            return Err(RuntimeError::TypeError(format!(
                "function() takes at most 6 arguments ({} given)",
                arguments.arguments.len()
            )));
        }
        let positional = arguments
            .arguments
            .iter()
            .filter(|a| matches!(a, Argument::Positional(_)))
            .count();
        for (index, name) in ["code", "globals"].into_iter().enumerate() {
            if positional <= index
                && !arguments
                    .arguments
                    .iter()
                    .any(|a| matches!(a,Argument::Keyword(n,_)if n==name))
            {
                return Err(RuntimeError::TypeError(format!(
                    "function() missing required argument '{name}' (pos {})",
                    index + 1
                )));
            }
        }
        let call = Signature {
            parameters: vec![
                Parameter::required("code", ParameterKind::PositionalOrKeyword),
                Parameter::required("globals", ParameterKind::PositionalOrKeyword),
                Parameter::defaulted("name", ParameterKind::PositionalOrKeyword, Value::None),
                Parameter::defaulted("argdefs", ParameterKind::PositionalOrKeyword, Value::None),
                Parameter::defaulted("closure", ParameterKind::PositionalOrKeyword, Value::None),
                Parameter::defaulted(
                    "kwdefaults",
                    ParameterKind::PositionalOrKeyword,
                    Value::None,
                ),
            ],
            ..Default::default()
        }
        .bind(arguments)
        .map_err(|e| {
            RuntimeError::TypeError(match e {
                BindError::MissingRequired(names) => {
                    let n = &names[0];
                    format!(
                        "function() missing required argument '{n}' (pos {})",
                        if n == "code" { 1 } else { 2 }
                    )
                }
                BindError::TooManyPositional { supplied, .. } => {
                    format!("function() takes at most 6 arguments ({supplied} given)")
                }
                BindError::UnexpectedKeyword(n) | BindError::PositionalOnlyKeyword(n) => {
                    let mut message =
                        format!("function() got an unexpected keyword argument '{n}'");
                    if let Some(candidate) = keyword_suggestion(&n) {
                        message.push_str(&format!(". Did you mean '{candidate}'?"));
                    }
                    message
                }
                BindError::MultipleValues(n) => {
                    let i = [
                        "code",
                        "globals",
                        "name",
                        "argdefs",
                        "closure",
                        "kwdefaults",
                    ]
                    .iter()
                    .position(|s| *s == n)
                    .unwrap_or(0)
                        + 1;
                    format!("argument for function() given by name ('{n}') and position ({i})")
                }
                other => format!("invalid function() arguments: {other:?}"),
            })
        })?;
        let code = call.get("code").unwrap();
        let globals = call.get("globals").unwrap();
        let type_name = |value: &Value| -> RuntimeResult<String> {
            if *value == Value::None {
                Ok("None".into())
            } else {
                Ok(self.type_metadata(self.type_of(value)?)?.name)
            }
        };
        let code_handle = match code.object() {
            Some(h) if self.kind(h)? == ObjectKind::Code => h,
            _ => {
                return Err(RuntimeError::TypeError(format!(
                    "function() argument 'code' must be code, not {}",
                    type_name(code)?
                )))
            }
        };
        let globals_handle = match globals.object() {
            Some(h) if self.kind(h)? == ObjectKind::Dict => h,
            _ => {
                return Err(RuntimeError::TypeError(format!(
                    "function() argument 'globals' must be dict, not {}",
                    type_name(globals)?
                )))
            }
        };
        let name = call.get("name").unwrap();
        let defaults = call.get("argdefs").unwrap();
        let closure = call.get("closure").unwrap();
        let kwdefaults = call.get("kwdefaults").unwrap();
        if *name != Value::None && !matches!(name, Value::Unicode(_)) {
            return Err(RuntimeError::TypeError(
                "arg 3 (name) must be None or string".into(),
            ));
        }
        if *defaults != Value::None
            && !defaults.object().is_some_and(|h| {
                matches!(self.kind(h), Ok(ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct))
            })
        {
            return Err(RuntimeError::TypeError(
                "arg 4 (defaults) must be None or tuple".into(),
            ));
        }
        let metadata = self.code_info(code_handle)?;
        if !closure
            .object()
            .is_some_and(|h| matches!(self.kind(h), Ok(ObjectKind::Tuple | ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct)))
        {
            if *closure == Value::None && !metadata.freevars.is_empty() {
                return Err(RuntimeError::TypeError(
                    "arg 5 (closure) must be tuple".into(),
                ));
            }
            if *closure != Value::None {
                return Err(RuntimeError::TypeError(
                    "arg 5 (closure) must be None or tuple".into(),
                ));
            }
        }
        if *kwdefaults != Value::None
            && !kwdefaults
                .object()
                .is_some_and(|h| self.kind(h) == Ok(ObjectKind::Dict))
        {
            return Err(RuntimeError::TypeError(
                "arg 6 (kwdefaults) must be None or dict".into(),
            ));
        }
        let cells = match closure.object() {
            Some(h) => self.tuple_items(h)?,
            None => Vec::new(),
        };
        if cells.len() != metadata.freevars.len() {
            return Err(RuntimeError::ValueError(format!(
                "{} requires closure of length {}, not {}",
                metadata.name,
                metadata.freevars.len(),
                cells.len()
            )));
        }
        for cell in cells {
            if !cell
                .object()
                .is_some_and(|h| self.kind(h) == Ok(ObjectKind::Cell))
            {
                return Err(RuntimeError::TypeError(format!(
                    "arg 5 (closure) expected cell, found {}",
                    self.type_metadata(self.type_of(&cell)?)?.name
                )));
            }
        }
        let entry = self.code_function_entry(code_handle)?;
        let doc = entry.doc.ok_or(RuntimeError::Unsupported(
            "native code static docstring has not been installed",
        ))?;
        let globals_module = self.function_globals_namespace(globals_handle)?;
        let _globals = self.root(Value::Object(globals_module))?;
        let environment = if metadata.freevars.is_empty() {
            globals_module
        } else {
            self.closure_environment(globals_module, closure.object().unwrap())?
        };
        let (code_name, qualname) = self.code_name_values(code_handle)?;
        let name = if *name == Value::None {
            code_name
        } else {
            name.clone()
        };
        let Value::Unicode(text) = &name else {
            unreachable!()
        };
        let function = self.function_with_globals(
            NativeFunction {
                code: entry.code,
                environment: Some(environment),
                metadata: FunctionMetadata {
                    name: text.to_string(),
                    qualname: metadata.qualname,
                    module: String::new(),
                    signature: entry.signature,
                    ..Default::default()
                },
            },
            globals_module,
            closure.object(),
        )?;
        let result = self.root(Value::Object(function))?;
        self.attach_function_code(function, code_handle)?;
        self.install_function_constructor_values(
            function,
            name,
            qualname,
            doc,
            defaults.object(),
            kwdefaults.object(),
        )?;
        Ok(result)
    }
}
