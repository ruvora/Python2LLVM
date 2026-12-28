use crate::{Heap, ObjectHandle, RootGuard, RuntimeError, RuntimeResult, Value};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParameterKind {
    PositionalOnly,
    PositionalOrKeyword,
    KeywordOnly,
}

#[derive(Clone, Debug)]
pub struct Parameter {
    pub name: String,
    pub kind: ParameterKind,
    pub default: Option<Value>,
}
impl Parameter {
    pub fn required(name: &str, kind: ParameterKind) -> Self {
        Self {
            name: name.into(),
            kind,
            default: None,
        }
    }
    pub fn defaulted(name: &str, kind: ParameterKind, value: Value) -> Self {
        Self {
            name: name.into(),
            kind,
            default: Some(value),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Signature {
    pub parameters: Vec<Parameter>,
    pub varargs: Option<String>,
    pub varkw: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindError {
    InvalidSignature(String),
    TooManyPositional { maximum: usize, supplied: usize },
    MultipleValues(String),
    DuplicateKeyword(String),
    PositionalOnlyKeyword(String),
    UnexpectedKeyword(String),
    MissingRequired(Vec<String>),
}

#[derive(Clone, Debug)]
pub enum Argument {
    Positional(Value),
    Keyword(String, Value),
}

/// Post-expansion argument values, retaining evaluation/keyword insertion order.
#[derive(Clone, Debug, Default)]
pub struct CallArgs {
    pub arguments: Vec<Argument>,
}
impl CallArgs {
    pub fn positional(&mut self, value: Value) {
        self.arguments.push(Argument::Positional(value));
    }
    pub fn keyword(&mut self, name: impl Into<String>, value: Value) {
        self.arguments.push(Argument::Keyword(name.into(), value));
    }
    pub fn values(&self) -> impl Iterator<Item = &Value> {
        self.arguments.iter().map(|a| match a {
            Argument::Positional(v) | Argument::Keyword(_, v) => v,
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct BoundCall {
    pub parameters: Vec<(String, Value)>,
    pub varargs: Vec<Value>,
    pub varkw: Vec<(String, Value)>,
}
impl BoundCall {
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.parameters
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v)
    }
    pub fn values(&self) -> impl Iterator<Item = &Value> {
        self.parameters
            .iter()
            .map(|(_, v)| v)
            .chain(self.varargs.iter())
            .chain(self.varkw.iter().map(|(_, v)| v))
    }
}

impl Signature {
    pub fn validate(&self) -> Result<(), BindError> {
        let mut names = HashSet::new();
        let mut rank = 0;
        let mut default_seen = false;
        for parameter in &self.parameters {
            if parameter.name.is_empty() || !names.insert(parameter.name.as_str()) {
                return Err(BindError::InvalidSignature(
                    "empty or duplicate parameter name".into(),
                ));
            }
            let next = match parameter.kind {
                ParameterKind::PositionalOnly => 0,
                ParameterKind::PositionalOrKeyword => 1,
                ParameterKind::KeywordOnly => 2,
            };
            if next < rank {
                return Err(BindError::InvalidSignature(
                    "parameter kinds are out of order".into(),
                ));
            }
            rank = next;
            if next < 2 {
                if parameter.default.is_some() {
                    default_seen = true;
                } else if default_seen {
                    return Err(BindError::InvalidSignature(
                        "required positional parameter follows a default".into(),
                    ));
                }
            }
        }
        for name in [&self.varargs, &self.varkw].into_iter().flatten() {
            if name.is_empty() || !names.insert(name) {
                return Err(BindError::InvalidSignature(
                    "duplicate variadic name".into(),
                ));
            }
        }
        Ok(())
    }

    pub fn bind(&self, arguments: &CallArgs) -> Result<BoundCall, BindError> {
        self.validate()?;
        let positional = arguments
            .arguments
            .iter()
            .filter_map(|a| match a {
                Argument::Positional(v) => Some(v),
                _ => None,
            })
            .collect::<Vec<_>>();
        let positional_parameters = self
            .parameters
            .iter()
            .take_while(|p| p.kind != ParameterKind::KeywordOnly)
            .count();
        let mut values: Vec<Option<Value>> = vec![None; self.parameters.len()];
        for (index, value) in positional.iter().take(positional_parameters).enumerate() {
            values[index] = Some((*value).clone());
        }
        let mut extra = Vec::new();
        let mut keyword_names = HashSet::new();
        for argument in &arguments.arguments {
            let Argument::Keyword(name, value) = argument else {
                continue;
            };
            if !keyword_names.insert(name.as_str()) {
                return Err(BindError::DuplicateKeyword(name.clone()));
            }
            match self.parameters.iter().position(|p| p.name == *name) {
                Some(index) if self.parameters[index].kind != ParameterKind::PositionalOnly => {
                    if values[index].is_some() {
                        return Err(BindError::MultipleValues(name.clone()));
                    }
                    values[index] = Some(value.clone());
                }
                Some(_) if self.varkw.is_none() => {
                    return Err(BindError::PositionalOnlyKeyword(name.clone()));
                }
                _ if self.varkw.is_some() => extra.push((name.clone(), value.clone())),
                _ => return Err(BindError::UnexpectedKeyword(name.clone())),
            }
        }
        // CPython resolves keyword conflicts before excess positional arity.
        if self.varargs.is_none() && positional.len() > positional_parameters {
            return Err(BindError::TooManyPositional {
                maximum: positional_parameters,
                supplied: positional.len(),
            });
        }
        let mut missing = Vec::new();
        for (slot, parameter) in values.iter_mut().zip(&self.parameters) {
            if slot.is_none() {
                if let Some(default) = &parameter.default {
                    *slot = Some(default.clone());
                } else {
                    missing.push(parameter.name.clone());
                }
            }
        }
        if !missing.is_empty() {
            return Err(BindError::MissingRequired(missing));
        }
        Ok(BoundCall {
            parameters: self
                .parameters
                .iter()
                .zip(values)
                .map(|(p, v)| (p.name.clone(), v.expect("bound parameter")))
                .collect(),
            varargs: positional
                .into_iter()
                .skip(positional_parameters)
                .cloned()
                .collect(),
            varkw: extra,
        })
    }
}

pub type NativeCode = fn(&mut Heap, Option<ObjectHandle>, BoundCall) -> RuntimeResult<Value>;
pub type NativeEval = fn(&mut Heap, Option<ObjectHandle>) -> RuntimeResult<Value>;

#[derive(Clone, Debug, Default)]
pub struct FunctionMetadata {
    pub name: String,
    pub qualname: String,
    pub module: String,
    pub signature: Signature,
    pub annotations: Vec<(String, Value)>,
    pub wrapped: Option<ObjectHandle>,
}

#[derive(Clone, Debug)]
pub struct NativeFunction {
    pub code: NativeCode,
    pub environment: Option<ObjectHandle>,
    pub metadata: FunctionMetadata,
}
impl NativeFunction {
    pub(crate) fn handles(&self) -> impl Iterator<Item = ObjectHandle> + '_ {
        self.environment.into_iter().chain(self.metadata.wrapped)
            .chain(self.metadata.signature.parameters.iter().filter_map(|parameter| {
                parameter.default.as_ref().and_then(Value::object)
            }))
            .chain(self.metadata.annotations.iter().filter_map(|(_, value)| value.object()))
    }
    pub(crate) fn edges(&self) -> Vec<Value> {
        self.environment
            .into_iter()
            .chain(self.metadata.wrapped)
            .map(Value::Object)
            .chain(
                self.metadata
                    .signature
                    .parameters
                    .iter()
                    .filter_map(|p| p.default.clone()),
            )
            .chain(self.metadata.annotations.iter().map(|(_, v)| v.clone()))
            .collect()
    }
}

pub struct ArgumentExpression {
    pub keyword: Option<String>,
    pub code: NativeEval,
    pub environment: Option<ObjectHandle>,
}

/// Owns argument/environment roots until binding/invocation completes.
pub struct RootedCallArgs {
    arguments: CallArgs,
    _roots: Vec<RootGuard>,
}
impl RootedCallArgs {
    pub fn evaluate(heap: &mut Heap, expressions: Vec<ArgumentExpression>) -> RuntimeResult<Self> {
        let frame = heap.begin_frame()?;
        let mut roots = Vec::new();
        for expression in &expressions {
            if let Some(env) = expression.environment {
                roots.push(heap.root(Value::Object(env))?);
            }
        }
        let mut arguments = CallArgs::default();
        for expression in expressions {
            let value = (expression.code)(heap, expression.environment)?;
            roots.push(heap.root(value.clone())?);
            if let Some(name) = expression.keyword {
                arguments.keyword(name, value);
            } else {
                arguments.positional(value);
            }
        }
        drop(frame);
        Ok(Self {
            arguments,
            _roots: roots,
        })
    }
    pub fn arguments(&self) -> &CallArgs {
        &self.arguments
    }
    pub fn call(&self, heap: &mut Heap, function: ObjectHandle) -> RuntimeResult<RootGuard> {
        heap.call(function, self.arguments.clone())
    }
}

impl From<BindError> for RuntimeError {
    fn from(error: BindError) -> Self {
        Self::Binding(error)
    }
}
