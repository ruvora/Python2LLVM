//! Compile HTTP and body plans to typed Native binding descriptors.

mod input;
mod json;
mod response;
mod values;

pub use response::ResponseBytes;

use crate::SemanticType;
use crate::hir::service::{
    Boundary, Constraint, DefaultValue, HttpSource, Location, Model, Symbol, TypeRef,
};
use input::{Body, HttpValues, decode_body};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ArgumentValue {
    Null,
    Bool(bool),
    I64(i64),
    F64(f64),
    Str(String),
    List(Vec<Self>),
    Record { model: Arc<Symbol>, fields: Vec<Self> },
}

#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum LocationItem {
    Name(String),
    Index(usize),
}

#[derive(Debug, Serialize)]
pub struct Issue {
    pub loc: Vec<LocationItem>,
    pub code: &'static str,
    pub input: Value,
    pub ctx: Option<Value>,
}

#[derive(Debug, Serialize)]
pub struct Rejection {
    pub status: Option<u16>,
    pub issues: Vec<Issue>,
    pub detail: Option<String>,
}

impl Rejection {
    pub(super) fn unsupported(detail: impl Into<String>) -> Self {
        Self {
            status: None,
            issues: Vec::new(),
            detail: Some(detail.into()),
        }
    }

    fn invalid(issues: Vec<Issue>) -> Self {
        Self {
            status: Some(422),
            issues,
            detail: None,
        }
    }
}

pub(crate) enum BindingFailure {
    Preflight(Rejection),
    Arguments(Rejection),
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum PathValue {
    Integer(i64),
    Text(String),
}

#[derive(Clone, Copy)]
pub enum PathValues<'a> {
    Map(&'a BTreeMap<String, PathValue>),
    #[cfg(feature = "service-runtime-http")]
    Captures(&'a [(&'a str, pyrustc_web_runtime::fastapi_routes::PathParameter)]),
}

pub(super) enum PathValueRef<'a> {
    Text(&'a str),
    Integer(i64),
}

impl<'a> PathValues<'a> {
    pub(super) fn get(self, key: &str) -> Option<PathValueRef<'a>> {
        match self {
            Self::Map(values) => match values.get(key)? {
                PathValue::Text(value) => Some(PathValueRef::Text(value)),
                PathValue::Integer(value) => Some(PathValueRef::Integer(*value)),
            },
            #[cfg(feature = "service-runtime-http")]
            Self::Captures(values) => {
                use pyrustc_web_runtime::fastapi_routes::PathParameter;
                match values.iter().find(|(name, _)| *name == key)?.1 {
                    PathParameter::Text(ref value) => Some(PathValueRef::Text(value)),
                    PathParameter::Integer(value) => Some(PathValueRef::Integer(value)),
                    PathParameter::OutOfRange => None,
                }
            }
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct Request {
    pub path: BTreeMap<String, PathValue>,
    pub query: Vec<u8>,
    pub headers: Vec<(Vec<u8>, Vec<u8>)>,
    pub body: Vec<u8>,
}

#[derive(Clone, Copy)]
pub enum RequestHeaders<'a> {
    Pairs(&'a [(Vec<u8>, Vec<u8>)]),
    #[cfg(feature = "service-runtime-http")]
    Transport(pyrustc_web_runtime::RequestRef<'a>),
}

impl RequestHeaders<'_> {
    fn for_each(self, mut read: impl FnMut(&[u8], &[u8])) {
        match self {
            Self::Pairs(pairs) => pairs.iter().for_each(|(name, value)| read(name, value)),
            #[cfg(feature = "service-runtime-http")]
            Self::Transport(request) => request.headers().for_each(|(name, value)| read(name, value)),
        }
    }
}

/// Borrow the same inputs as the HTTP request view, without owning a second body.
pub struct RequestView<'a> {
    pub path: PathValues<'a>,
    pub query: &'a [u8],
    pub headers: RequestHeaders<'a>,
    pub content_type: Option<&'a [u8]>,
    pub body: &'a [u8],
}

impl Request {
    pub fn view(&self) -> RequestView<'_> {
        RequestView {
            path: PathValues::Map(&self.path),
            query: &self.query,
            headers: RequestHeaders::Pairs(&self.headers),
            content_type: self.headers.iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(b"content-type"))
                .map(|(_, value)| value.as_slice()),
            body: &self.body,
        }
    }
}

#[derive(Debug)]
pub struct BoundArguments<'a> {
    names: &'a [String],
    values: smallvec::SmallVec<[Option<ArgumentValue>; 4]>,
}

impl BoundArguments<'_> {
    pub fn slots(&self) -> impl ExactSizeIterator<Item = (&str, &ArgumentValue)> {
        self.names.iter().map(String::as_str).zip(self.values())
    }

    pub(super) fn values(&self) -> impl ExactSizeIterator<Item = &ArgumentValue> {
        self.values.iter().map(|value| value.as_ref().expect("validated argument slot"))
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
enum Scalar {
    Bool,
    Int,
    Float,
    String,
}

#[derive(Serialize, Deserialize)]
enum Shape {
    Scalar(Scalar),
    Optional(Box<Type>),
    List(Box<Type>),
    Record(usize),
}

#[derive(Serialize, Deserialize)]
struct Type {
    shape: Shape,
    constraints: Vec<Constraint>,
}

#[derive(Serialize, Deserialize)]
struct Field {
    key: String,
    ty: Type,
    default: Option<ArgumentValue>,
}

#[derive(Serialize, Deserialize)]
struct Record {
    symbol: Arc<Symbol>,
    fields: Vec<Field>,
    forbid_extra: bool,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Options {
    strict: bool,
    allow_inf_nan: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            strict: false,
            allow_inf_nan: true,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Parameter {
    slot: usize,
    field: Field,
    options: Options,
}

#[derive(Serialize, Deserialize)]
struct HttpBinding {
    source: HttpSource,
    repeated: bool,
    parameter: Parameter,
}

#[derive(Serialize, Deserialize)]
pub struct BindingProgram {
    slots: Vec<String>,
    http: Vec<HttpBinding>,
    body: Vec<Parameter>,
    embedded: bool,
    records: Vec<Record>,
}

fn lower_type(
    ty: &TypeRef,
    models: &BTreeMap<&Symbol, usize>,
    site: &Location,
) -> Result<Type, String> {
    let shape = match (ty.kind.as_str(), ty.arguments.as_slice()) {
        ("bool", []) => Shape::Scalar(Scalar::Bool),
        ("i64", []) => Shape::Scalar(Scalar::Int),
        ("f64", []) => Shape::Scalar(Scalar::Float),
        ("str", []) => Shape::Scalar(Scalar::String),
        ("optional", [inner]) => Shape::Optional(Box::new(lower_type(inner, models, site)?)),
        ("list", [element]) => Shape::List(Box::new(lower_type(element, models, site)?)),
        ("model", []) => Shape::Record(
            ty.declaration
                .as_ref()
                .and_then(|symbol| models.get(symbol))
                .copied()
                .ok_or_else(|| format!("{site}: unknown request model"))?,
        ),
        _ => {
            return Err(format!(
                "{site}: unsupported Native request type {}",
                ty.kind
            ));
        }
    };
    let mut constraints = BTreeSet::new();
    for constraint in &ty.constraints {
        let supported = match (&shape, constraint.kind.as_str()) {
            (Shape::Scalar(Scalar::Int), "ge" | "gt" | "le" | "lt") => {
                constraint.value.as_i64().is_some()
            }
            (Shape::Scalar(Scalar::Int), "multiple_of") => {
                constraint.value.as_i64().is_some_and(|value| value != 0)
            }
            (Shape::Scalar(Scalar::Float), "ge" | "gt" | "le" | "lt") => {
                constraint.value.as_f64().is_some_and(f64::is_finite)
            }
            (Shape::Scalar(Scalar::String) | Shape::List(_), "min_length" | "max_length") => {
                constraint.value.as_u64().is_some()
            }
            _ => false,
        };
        if !supported || !constraints.insert(constraint.kind.as_str()) {
            return Err(format!(
                "{}: unsupported or repeated Native request constraint {}",
                constraint.source, constraint.kind
            ));
        }
    }
    Ok(Type {
        shape,
        constraints: ty.constraints.clone(),
    })
}

pub(super) fn prove_state_field(ty: &TypeRef, raw: &Value, site: &Location) -> Result<(), String> {
    let ty = lower_type(ty, &BTreeMap::new(), site)?;
    let mut binder = values::Binder::new(&[]);
    let options = Options { strict: true, ..Options::default() };
    match binder.convert(&ty, raw, options, false, &values::LocationPath::root("state")) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(format!(
            "{site}: invalid model state initializer ({})",
            binder.issues.first().map_or("invalid value", |issue| issue.code),
        )),
        Err(rejection) => Err(format!(
            "{site}: unproven model state initializer ({})",
            rejection.detail.as_deref().unwrap_or("outside the Native profile"),
        )),
    }
}

fn literal(ty: &Type, raw: &Value) -> Option<ArgumentValue> {
    match &ty.shape {
        Shape::Optional(_) if raw.is_null() => Some(ArgumentValue::Null),
        Shape::Optional(inner) => literal(inner, raw),
        Shape::List(item) => raw
            .as_array()?
            .iter()
            .map(|value| literal(item, value))
            .collect::<Option<_>>()
            .map(ArgumentValue::List),
        Shape::Record(_) => None,
        Shape::Scalar(Scalar::Bool) => raw.as_bool().map(ArgumentValue::Bool),
        Shape::Scalar(Scalar::Int) => raw.as_i64().map(ArgumentValue::I64),
        Shape::Scalar(Scalar::Float) => raw
            .as_f64()
            .filter(|value| value.is_finite())
            .map(ArgumentValue::F64),
        Shape::Scalar(Scalar::String) => raw.as_str().map(|value| ArgumentValue::Str(value.into())),
    }
}

fn lower_field(
    key: &str,
    ty: &TypeRef,
    default: Option<&DefaultValue>,
    models: &BTreeMap<&Symbol, usize>,
    site: &Location,
) -> Result<Field, String> {
    let ty = lower_type(ty, models, site)?;
    let default = default
        .map(|default| {
            literal(&ty, &default.value).ok_or_else(|| {
                format!(
                    "{}: default does not fit Native request type",
                    default.source
                )
            })
        })
        .transpose()?;
    Ok(Field {
        key: key.into(),
        ty,
        default,
    })
}

fn lower_model(model: &Model, models: &BTreeMap<&Symbol, usize>) -> Result<Record, String> {
    let forbid_extra = match model.extra.as_str() {
        "ignore" => false,
        "forbid" => true,
        _ => {
            return Err(format!(
                "{}: unsupported request model extra policy",
                model.symbol.source
            ));
        }
    };
    let mut fields = Vec::with_capacity(model.fields.len());
    for field in &model.fields {
        if field.required == field.default.is_some() {
            return Err(format!(
                "{}: inconsistent request model field default",
                field.source
            ));
        }
        fields.push(lower_field(
            field.validation_alias.as_deref().unwrap_or(&field.name),
            &field.type_ref,
            field.default.as_ref(),
            models,
            &field.source,
        )?);
    }
    Ok(Record {
        symbol: Arc::new(model.symbol.clone()),
        fields,
        forbid_extra,
    })
}

impl BindingProgram {
    pub fn lower(boundary: &Boundary) -> Result<Self, String> {
        let models: BTreeMap<_, _> = boundary
            .body
            .models
            .iter()
            .enumerate()
            .map(|(index, model)| (&model.symbol, index))
            .collect();
        if models.len() != boundary.body.models.len() {
            return Err(format!(
                "{}: duplicate body model",
                boundary.endpoint.source
            ));
        }
        let records = boundary
            .body
            .models
            .iter()
            .map(|model| lower_model(model, &models))
            .collect::<Result<_, _>>()?;
        let mut slots = Vec::new();
        let mut indices = BTreeMap::new();
        for argument in &boundary.arguments {
            if matches!(
                argument.source.as_str(),
                "path" | "query" | "header" | "cookie" | "body"
            ) {
                if indices
                    .insert(argument.name.as_str(), (slots.len(), argument))
                    .is_some()
                {
                    return Err(format!(
                        "{}: duplicate request argument",
                        argument.declared_at
                    ));
                }
                slots.push(argument.name.clone());
            }
        }
        let fail = |site: &Location| format!("{site}: inconsistent request binding slot");
        let mut seen = BTreeSet::new();
        let mut index = |name, source, ty, site| match indices.get(name) {
            Some(&(index, declared))
                if declared.source == source
                    && declared
                        .type_ref
                        .as_ref()
                        .is_some_and(|declared| same_shape(declared, ty))
                    && seen.insert(index) =>
            {
                Ok(index)
            }
            _ => Err(fail(site)),
        };
        let mut http = Vec::new();
        for descriptor in &boundary.http.parameters {
            let source = match descriptor.source {
                HttpSource::Path => "path",
                HttpSource::Query => "query",
                HttpSource::Header => "header",
                HttpSource::Cookie => "cookie",
            };
            let slot = index(
                descriptor.name.as_str(),
                source,
                &descriptor.type_ref,
                &descriptor.declared_at,
            )?;
            let field = lower_field(
                &descriptor.key,
                &descriptor.type_ref,
                descriptor.default.as_ref(),
                &models,
                &descriptor.declared_at,
            )?;
            let shape = match &field.ty.shape {
                Shape::Optional(inner) => &inner.shape,
                shape => shape,
            };
            let valid = match (shape, descriptor.repeated) {
                (Shape::Scalar(_), false) => true,
                (Shape::List(items), true) => {
                    matches!(descriptor.source, HttpSource::Query | HttpSource::Header)
                        && matches!(items.shape, Shape::Scalar(_))
                }
                _ => false,
            };
            if !valid {
                return Err(format!(
                    "{}: invalid Native HTTP parameter shape",
                    descriptor.declared_at
                ));
            }
            let parameter = Parameter {
                slot,
                field,
                options: Options {
                    strict: descriptor.strict,
                    allow_inf_nan: descriptor.allow_inf_nan,
                },
            };
            http.push(HttpBinding {
                source: descriptor.source,
                repeated: descriptor.repeated,
                parameter,
            });
        }
        // Stable sorting preserves declaration order within each FastAPI parameter source.
        http.sort_by_key(|binding| binding.source);
        let mut body = Vec::new();
        for descriptor in &boundary.body.parameters {
            let slot = index(
                descriptor.name.as_str(),
                "body",
                &descriptor.type_ref,
                &descriptor.declared_at,
            )?;
            let field = lower_field(
                &descriptor.key,
                &descriptor.type_ref,
                descriptor.default.as_ref(),
                &models,
                &descriptor.declared_at,
            )?;
            body.push(Parameter {
                slot,
                field,
                options: Options {
                    strict: descriptor.strict,
                    allow_inf_nan: descriptor.allow_inf_nan,
                },
            });
        }
        if seen.len() != slots.len() || (!boundary.body.embedded && body.len() > 1) {
            return Err(fail(&boundary.endpoint.source));
        }
        Ok(Self {
            slots,
            http,
            body,
            embedded: boundary.body.embedded,
            records,
        })
    }

    pub(super) fn scalar_argument_types(&self) -> Option<Vec<SemanticType>> {
        if !self.body.is_empty() || self.slots.len() != self.http.len() {
            return None;
        }
        let mut types = vec![SemanticType::None; self.slots.len()];
        for binding in &self.http {
            let ty = match binding.parameter.field.ty.shape {
                Shape::Scalar(Scalar::Bool) => SemanticType::Bool,
                Shape::Scalar(Scalar::Int) => SemanticType::Int,
                Shape::Scalar(Scalar::Float) => SemanticType::Float,
                _ => return None,
            };
            types[binding.parameter.slot] = ty;
        }
        Some(types)
    }

    pub fn bind(&self, request: RequestView<'_>) -> Result<BoundArguments<'_>, Rejection> {
        self.bind_for_execution(request).map_err(|error| match error {
            BindingFailure::Preflight(rejection) | BindingFailure::Arguments(rejection) => rejection,
        })
    }

    pub(super) fn bind_for_execution(
        &self,
        request: RequestView<'_>,
    ) -> Result<BoundArguments<'_>, BindingFailure> {
        let body = decode_body(&request, !self.body.is_empty()).map_err(BindingFailure::Preflight)?;
        self.bind_arguments(&request, body).map_err(BindingFailure::Arguments)
    }

    fn bind_arguments(
        &self,
        request: &RequestView<'_>,
        body: Body,
    ) -> Result<BoundArguments<'_>, Rejection> {
        let uses = |source| self.http.iter().any(|binding| binding.source == source);
        let http_values = HttpValues::read(
            request,
            uses(HttpSource::Query),
            uses(HttpSource::Header),
            uses(HttpSource::Cookie),
        );
        let mut state = values::Binder::new(&self.records);
        let mut arguments = smallvec::smallvec![None; self.slots.len()];
        for binding in &self.http {
            let parameter = &binding.parameter;
            let source = match binding.source {
                HttpSource::Path => "path",
                HttpSource::Query => "query",
                HttpSource::Header => "header",
                HttpSource::Cookie => "cookie",
            };
            let raw = http_values.select(
                request,
                binding.source,
                &parameter.field.key,
                binding.repeated,
            );
            let root = values::LocationPath::root(source);
            arguments[parameter.slot] = state.field(
                &parameter.field,
                raw.as_ref(),
                parameter.options,
                false,
                Value::Null,
                &root.field(&parameter.field.key),
            )?;
        }
        for parameter in &self.body {
            let root = values::LocationPath::root("body");
            let child = root.field(&parameter.field.key);
            let loc = if self.embedded { &child } else { &root };
            let raw = match (&body, self.embedded) {
                (Body::Json(value), true) if value.is_object() => value.get(&parameter.field.key),
                (Body::Json(_), true) => {
                    state.issue(loc, "missing", &Value::Null, None);
                    continue;
                }
                (Body::Raw(_), true) | (Body::Missing, _) => None,
                (Body::Json(value) | Body::Raw(value), false) => Some(value),
            };
            arguments[parameter.slot] = state.field(
                &parameter.field,
                raw,
                parameter.options,
                matches!(body, Body::Raw(_)),
                Value::Null,
                loc,
            )?;
        }
        if !state.issues.is_empty() {
            // Dropping the partially initialized frame retires only initialized values.
            return Err(Rejection::invalid(state.issues));
        }
        if arguments.iter().any(Option::is_none) {
            return Err(Rejection::unsupported("incomplete Native arguments"));
        }
        Ok(BoundArguments { names: &self.slots, values: arguments })
    }
}

fn same_shape(left: &TypeRef, right: &TypeRef) -> bool {
    left.kind == right.kind
        && left.declaration == right.declaration
        && left.name == right.name
        && left.arguments.len() == right.arguments.len()
        && left
            .arguments
            .iter()
            .zip(&right.arguments)
            .all(|(left, right)| same_shape(left, right))
}

fn name(value: &str) -> LocationItem {
    LocationItem::Name(value.into())
}
