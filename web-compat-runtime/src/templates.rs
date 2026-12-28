//! Native PEP 750 values. Construction stores values and conversion metadata;
//! it never applies str/repr/format to an interpolation's value.
use crate::{
    Argument, BindError, BuiltinType, CallArgs, Heap, ObjectHandle, ObjectKind, Parameter,
    ParameterKind, RootGuard, RuntimeError, RuntimeResult, Signature, Value,
};

#[derive(Clone, Debug)]
pub struct InterpolationInfo {
    pub value: Value,
    pub expression: String,
    pub conversion: Option<char>,
    pub format_spec: String,
}
#[derive(Clone, Debug)]
pub struct TemplateInfo {
    pub strings: ObjectHandle,
    pub interpolations: ObjectHandle,
}

pub(crate) fn qualified_type_name(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    let metadata = heap.type_metadata(heap.type_of(value)?)?;
    Ok(if metadata.module == "builtins" {
        metadata.name
    } else {
        format!("{}.{}", metadata.module, metadata.name)
    })
}

impl Heap {
    /// CPython-compatible constructor accepting only str/Interpolation parts.
    /// Adjacent strings merge, and adjacent interpolations retain empty gaps.
    pub fn template(&self, parts: Vec<Value>) -> RuntimeResult<ObjectHandle> {
        let mut strings = vec![String::new()];
        let mut interpolations = vec![];
        for part in parts {
            self.validate(&part)?;
            match part {
                Value::Unicode(text) => strings.last_mut().unwrap().push_str(&text),
                Value::Object(handle) if self.kind(handle)? == ObjectKind::Interpolation => {
                    interpolations.push(handle);
                    strings.push(String::new());
                }
                other => {
                    return Err(RuntimeError::TypeError(format!(
                        "Template.__new__ *args need to be of type 'str' or 'Interpolation', got {}",
                        qualified_type_name(self, &other)?
                    )));
                }
            }
        }
        self.template_literal(strings, interpolations)
    }
    /// Build a native literal after the compiler has evaluated expression values
    /// and nested format-spec expressions in their original source order.
    pub fn template_literal(
        &self,
        strings: Vec<String>,
        interpolations: Vec<ObjectHandle>,
    ) -> RuntimeResult<ObjectHandle> {
        if interpolations.len().checked_add(1) != Some(strings.len()) {
            return Err(RuntimeError::ValueError(
                "a Template requires one more string than interpolations".into(),
            ));
        }
        for handle in &interpolations {
            if self.kind(*handle)? != ObjectKind::Interpolation {
                return Err(RuntimeError::TypeError(
                    "Template literal children must be native Interpolation objects".into(),
                ));
            }
        }
        let strings = self.tuple(strings.into_iter().map(Value::from).collect())?;
        let _strings = self.root(Value::Object(strings))?;
        let interpolations = if interpolations.is_empty() {
            self.template_empty_tuple()?
        } else {
            self.tuple(interpolations.into_iter().map(Value::Object).collect())?
        };
        let _interpolations = self.root(Value::Object(interpolations))?;
        self.allocate_template(TemplateInfo {
            strings,
            interpolations,
        })
    }
    pub fn interpolation(
        &self,
        value: Value,
        expression: &str,
        conversion: Option<char>,
        format_spec: &str,
    ) -> RuntimeResult<ObjectHandle> {
        self.validate(&value)?;
        if conversion.is_some_and(|value| !matches!(value, 's' | 'a' | 'r')) {
            return Err(RuntimeError::ValueError(
                "Interpolation() argument 'conversion' must be one of 's', 'a' or 'r'".into(),
            ));
        }
        self.allocate_interpolation(InterpolationInfo {
            value,
            expression: expression.into(),
            conversion,
            format_spec: format_spec.into(),
        })
    }
    pub fn template_values(&self, template: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let metadata = self.template_info(template)?;
        let interpolations = self.tuple_items(metadata.interpolations)?;
        if interpolations.is_empty() {
            return Ok(metadata.interpolations);
        }
        let values = interpolations
            .into_iter()
            .map(|value| {
                self.interpolation_info(value.object().unwrap())
                    .map(|info| info.value)
            })
            .collect::<RuntimeResult<Vec<_>>>()?;
        self.tuple(values)
    }
    pub fn template_concat(
        &self,
        left: ObjectHandle,
        right: ObjectHandle,
    ) -> RuntimeResult<ObjectHandle> {
        let left = self.template_info(left)?;
        let right = self.template_info(right)?;
        let mut strings = self
            .tuple_items(left.strings)?
            .into_iter()
            .map(|value| match value {
                Value::Unicode(text) => text.to_string(),
                _ => unreachable!(),
            })
            .collect::<Vec<_>>();
        let mut right_strings =
            self.tuple_items(right.strings)?
                .into_iter()
                .map(|value| match value {
                    Value::Unicode(text) => text.to_string(),
                    _ => unreachable!(),
                });
        strings
            .last_mut()
            .unwrap()
            .push_str(&right_strings.next().unwrap());
        strings.extend(right_strings);
        let mut interpolations = self.tuple_items(left.interpolations)?;
        interpolations.extend(self.tuple_items(right.interpolations)?);
        self.template_literal(
            strings,
            interpolations
                .into_iter()
                .map(|value| value.object().unwrap())
                .collect(),
        )
    }
    pub(crate) fn template_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        if name == "__class__" {
            return self.root(Value::Object(self.type_of(&Value::Object(handle))?));
        }
        let value = match self.kind(handle)? {
            ObjectKind::Template => {
                let info = self.template_info(handle)?;
                match name {
                    "strings" => Value::Object(info.strings),
                    "interpolations" => Value::Object(info.interpolations),
                    "values" => Value::Object(self.template_values(handle)?),
                    _ => {
                        return Err(RuntimeError::AttributeMissing {
                            object: handle,
                            name: name.into(),
                        });
                    }
                }
            }
            ObjectKind::Interpolation => {
                let info = self.interpolation_info(handle)?;
                match name {
                    "value" => info.value,
                    "expression" => Value::from(info.expression),
                    "conversion" => info
                        .conversion
                        .map(|value| Value::from(value.to_string()))
                        .unwrap_or(Value::None),
                    "format_spec" => Value::from(info.format_spec),
                    _ => {
                        return Err(RuntimeError::AttributeMissing {
                            object: handle,
                            name: name.into(),
                        });
                    }
                }
            }
            _ => {
                return Err(RuntimeError::TypeError(
                    "expected Template or Interpolation".into(),
                ));
            }
        };
        self.root(value)
    }
    pub(crate) fn set_template_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<()> {
        let known = match self.kind(handle)? {
            ObjectKind::Template => matches!(name, "strings" | "interpolations" | "values"),
            ObjectKind::Interpolation => {
                matches!(name, "value" | "expression" | "conversion" | "format_spec")
            }
            _ => {
                return Err(RuntimeError::TypeError(
                    "expected Template or Interpolation".into(),
                ));
            }
        };
        let message = if known {
            "readonly attribute".into()
        } else {
            format!(
                "'{}' object has no attribute '{name}' and no __dict__ for setting new attributes",
                qualified_type_name(self, &Value::Object(handle))?
            )
        };
        let exception = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(message)],
            None,
        )?;
        Err(self.raise(exception)?)
    }
    pub(crate) fn construct_template(&self, arguments: &CallArgs) -> RuntimeResult<RootGuard> {
        let mut parts = vec![];
        for argument in &arguments.arguments {
            match argument {
                Argument::Positional(value) => parts.push(value.clone()),
                Argument::Keyword(..) => {
                    return Err(RuntimeError::TypeError(
                        "Template.__new__ only accepts *args arguments".into(),
                    ));
                }
            }
        }
        self.root(Value::Object(self.template(parts)?))
    }
    pub(crate) fn construct_interpolation(&self, arguments: &CallArgs) -> RuntimeResult<RootGuard> {
        if arguments.arguments.len() > 4 {
            return Err(RuntimeError::TypeError(format!(
                "Interpolation() takes at most 4 arguments ({} given)",
                arguments.arguments.len()
            )));
        }
        if !arguments.arguments.iter().any(|argument| match argument {
            Argument::Positional(_) => true,
            Argument::Keyword(name, _) => name == "value",
        }) {
            return Err(RuntimeError::TypeError(
                "Interpolation() missing required argument 'value' (pos 1)".into(),
            ));
        }
        let signature = Signature {
            parameters: vec![
                Parameter::required("value", ParameterKind::PositionalOrKeyword),
                Parameter::defaulted(
                    "expression",
                    ParameterKind::PositionalOrKeyword,
                    Value::from(""),
                ),
                Parameter::defaulted(
                    "conversion",
                    ParameterKind::PositionalOrKeyword,
                    Value::None,
                ),
                Parameter::defaulted(
                    "format_spec",
                    ParameterKind::PositionalOrKeyword,
                    Value::from(""),
                ),
            ],
            ..Default::default()
        };
        let bound = signature.bind(arguments).map_err(|error| match error {
            BindError::MultipleValues(name) => RuntimeError::TypeError(format!(
                "argument for Interpolation() given by name ('{name}') and position ({})",
                ["value", "expression", "conversion", "format_spec"]
                    .iter()
                    .position(|value| *value == name)
                    .unwrap()
                    + 1
            )),
            BindError::UnexpectedKeyword(name) => RuntimeError::TypeError(format!(
                "Interpolation() got an unexpected keyword argument '{name}'"
            )),
            BindError::MissingRequired(_) => RuntimeError::TypeError(
                "Interpolation() missing required argument 'value' (pos 1)".into(),
            ),
            error => RuntimeError::Binding(error),
        })?;
        let get_string = |name: &str| -> RuntimeResult<String> {
            match bound.get(name).unwrap() {
                Value::Unicode(value) => Ok(value.to_string()),
                value => Err(RuntimeError::TypeError(format!(
                    "Interpolation() argument '{name}' must be str, not {}",
                    if matches!(value, Value::None) {
                        "None".into()
                    } else {
                        qualified_type_name(self, value)?
                    }
                ))),
            }
        };
        let expression = get_string("expression")?;
        let conversion = match bound.get("conversion").unwrap() {
            Value::None => None,
            Value::Unicode(value) if matches!(value.as_ref(), "s" | "a" | "r") => {
                value.chars().next()
            }
            Value::Unicode(_) => {
                return Err(RuntimeError::ValueError(
                    "Interpolation() argument 'conversion' must be one of 's', 'a' or 'r'".into(),
                ));
            }
            value => {
                return Err(RuntimeError::TypeError(format!(
                    "Interpolation() argument 'conversion' must be str, not {}",
                    qualified_type_name(self, value)?
                )));
            }
        };
        let format_spec = get_string("format_spec")?;
        self.root(Value::Object(self.interpolation(
            bound.get("value").unwrap().clone(),
            &expression,
            conversion,
            &format_spec,
        )?))
    }
}
