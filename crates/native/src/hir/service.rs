//! Service front-end input and compiler-owned HIR declarations.

pub mod middleware;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::Read;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Location {
    pub file: String,
    pub line: usize,
    pub column: usize,
}

impl fmt::Display for Location {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{}:{}:{}", self.file, self.line, self.column)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Symbol {
    pub name: String,
    pub source: Location,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct LocalAnnotation {
    pub source: Location,
    pub type_ref: TypeRef,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct TypeRef {
    pub kind: String,
    pub arguments: Vec<TypeRef>,
    pub declaration: Option<Symbol>,
    pub name: Option<String>,
    pub constraints: Vec<Constraint>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Constraint {
    pub kind: String,
    pub value: serde_json::Number,
    pub source: Location,
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub struct Model {
    pub symbol: Symbol,
    pub fields: Vec<Field>,
    pub extra: String,
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub struct Field {
    pub name: String,
    pub source: Location,
    pub type_ref: TypeRef,
    pub required: bool,
    pub nullable: bool,
    pub default: Option<DefaultValue>,
    pub alias: Option<String>,
    pub validation_alias: Option<String>,
    pub serialization_alias: Option<String>,
    pub exclude: bool,
    pub storage: String,
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub struct DefaultValue {
    pub source: Location,
    pub value: Value,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Argument {
    pub name: String,
    pub source: String,
    pub type_ref: Option<TypeRef>,
    pub declared_at: Location,
    pub storage: String,
    pub dependency: Option<Value>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct HttpPlan {
    pub parameters: Vec<HttpParameter>,
    pub deferred: Vec<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum HttpSource {
    Path,
    Query,
    Header,
    Cookie,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct HttpParameter {
    pub name: String,
    pub source: HttpSource,
    pub key: String,
    pub type_ref: TypeRef,
    pub default: Option<DefaultValue>,
    pub repeated: bool,
    pub strict: bool,
    pub allow_inf_nan: bool,
    pub declared_at: Location,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct BodyPlan {
    pub parameters: Vec<BodyParameter>,
    pub embedded: bool,
    pub models: Vec<Model>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct BodyParameter {
    pub name: String,
    pub key: String,
    pub type_ref: TypeRef,
    pub default: Option<DefaultValue>,
    pub strict: bool,
    pub allow_inf_nan: bool,
    pub declared_at: Location,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Response {
    pub endpoint: Symbol,
    pub status: u16,
    pub selection: String,
    pub schema: Option<TypeRef>,
    pub by_alias: bool,
    pub alternatives: Vec<Value>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ReturnSlot {
    pub alternative: usize,
    pub source: Location,
    pub modes: Vec<String>,
    pub unresolved: Vec<Vec<Option<String>>>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Boundary {
    pub endpoint: Symbol,
    pub arguments: Vec<Argument>,
    pub returns: Vec<ReturnSlot>,
    pub response: Response,
    pub http: HttpPlan,
    pub body: BodyPlan,
    pub borrow_roots: Vec<String>,
    #[serde(skip_serializing)]
    pub construction: Flow,
    #[serde(skip_serializing)]
    pub request: Flow,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct CacheKey {
    pub target: Symbol,
    pub security_scopes: Vec<String>,
    pub scope: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct CacheSlot {
    pub key: CacheKey,
    pub return_type: Option<TypeRef>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct CacheUse {
    pub occurrence: Occurrence,
    pub slot: usize,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Occurrence {
    pub path: Vec<usize>,
    pub target: Symbol,
    pub source: Location,
    pub argument: Option<String>,
    pub use_cache: bool,
    #[serde(default)]
    pub scope: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct CallSignature {
    pub symbol: Symbol,
    pub asynchronous: bool,
    pub return_type: Option<TypeRef>,
    pub inputs: Vec<CallInput>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct CallInput {
    pub parameter: CallParameter,
    pub source: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct CallParameter {
    pub name: String,
    pub source: Location,
    pub type_ref: Option<TypeRef>,
    #[serde(flatten)]
    pub metadata: BTreeMap<String, Value>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Cache {
    pub endpoint: Symbol,
    pub signatures: Vec<CallSignature>,
    pub slots: Vec<CacheSlot>,
    pub uses: Vec<CacheUse>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Effects {
    pub method: String,
    pub path: String,
    pub cache: Cache,
    pub reads: Vec<Symbol>,
    pub writes: Vec<Symbol>,
    pub uninterrupted_writes: Option<bool>,
    pub serial_sync: Vec<Symbol>,
    pub suspensions: Vec<Value>,
    pub obligations: Vec<EffectObligation>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct EffectObligation {
    pub kind: String,
    pub source: Location,
    pub target: Option<Symbol>,
    pub description: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct FunctionFlow {
    pub symbol: Symbol,
    pub asynchronous: bool,
    pub body: Vec<Value>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct FunctionEffects {
    pub flow: FunctionFlow,
    pub reads: Vec<Symbol>,
    pub writes: Vec<Symbol>,
    pub may_suspend: bool,
    pub may_raise: bool,
    pub obligations: Vec<EffectObligation>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct StateInitialization {
    pub symbol: Symbol,
    pub lifetime: StateLifetime,
    pub type_ref: Option<TypeRef>,
    pub initial: InitialValue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StateLifetime {
    Module,
    Application,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InitialKind {
    Scalar,
    Environment,
    Reference,
    List,
    Dict,
    Model,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct InitialValue {
    pub kind: InitialKind,
    pub environment: Option<super::StartupEnvironment>,
    pub value: Value,
    pub items: Vec<InitialValue>,
    pub fields: Vec<(String, InitialValue)>,
    pub declaration: Option<Symbol>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct State {
    pub application: Symbol,
    pub initialization: Vec<StateInitialization>,
    pub unresolved: Vec<Symbol>,
    pub cleanup: Vec<Symbol>,
    pub application_shutdown: Vec<Symbol>,
    pub module_shutdown: Vec<Symbol>,
    pub members: Vec<Value>,
    pub module_aliases: Vec<Value>,
    pub accesses: Vec<StateAccess>,
    pub calls: Vec<StateCall>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct StateCall {
    pub function: Symbol,
    pub source: Location,
    pub syntax_end: (usize, usize),
    pub name: String,
    pub target: Option<Symbol>,
    pub kind: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct StateAccess {
    pub function: Symbol,
    pub storage: Symbol,
    pub operation: String,
    pub source: Location,
    pub syntax_end: (usize, usize),
    #[serde(default)]
    pub origin: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Route {
    pub method: String,
    pub path: String,
    pub source: Location,
    pub boundary: Boundary,
    pub effects: Effects,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Service {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local_annotations: Vec<LocalAnnotation>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub postgres_compatibility: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub requires_disabled_dotenv: bool,
    pub version: u32,
    pub entry: String,
    #[serde(default)]
    pub concurrency: Concurrency,
    pub root_path: String,
    pub redirect_slashes: bool,
    pub framework_routes: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub middleware: Option<middleware::MiddlewarePlan>,
    #[serde(skip_serializing)]
    pub sources: BTreeMap<String, String>,
    pub models: Vec<Model>,
    pub state: State,
    pub functions: Vec<FunctionEffects>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub direct_helpers: Vec<CallSignature>,
    pub routes: Vec<Route>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifespan: Option<Lifespan>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Lifespan {
    pub source: Symbol,
    pub start: Symbol,
    pub stop: Symbol,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Concurrency {
    #[default]
    Preserve,
    Sequential,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FlowKind {
    Request,
    Aggregate,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    OpenRequestScope,
    ReadBody,
    CommitMember,
    RequestView,
    DecodeRequest,
    BindArguments,
    InvokeEndpoint,
    ValidateResponse,
    AllocateResponse,
    EncodeResponse,
    AllocateError,
    EncodeError,
    PublishHead,
    WriteBody,
    FinishBody,
    AllocateAggregate,
    ConstructMember,
    ReturnAggregate,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    #[serde(rename = "OK")]
    Ok,
    #[serde(rename = "WAIT")]
    Wait,
    #[serde(rename = "END")]
    EndOfBody,
    End,
    Failed,
    Cancelled,
    Unsupported,
    Invalid,
    Raised,
    ParseError,
    SyntaxError,
    Inline,
    Owned,
    Borrowed,
    Composite,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Scope,
    Own,
    Borrow,
    Value,
    Drop,
    Adopt,
    TakeBody,
    ReturnOwner,
    EndScope,
    EndBorrow,
    Forget,
    ReadyBody,
    ReadyEmpty,
    Publish,
    Finish,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Action {
    pub kind: ActionKind,
    pub slot: String,
    pub roots: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Edge {
    pub outcome: Outcome,
    pub target: Option<String>,
    pub actions: Vec<Action>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Step {
    pub name: String,
    pub operation: Operation,
    pub uses: Vec<String>,
    pub edges: Vec<Edge>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Flow {
    pub kind: FlowKind,
    pub entry: String,
    pub steps: Vec<Step>,
}

impl Service {
    pub fn read(input: impl Read) -> Result<Self, String> {
        let service: Self = serde_json::from_reader(input)
            .map_err(|error| format!("invalid service IR input: {error}"))?;
        service.check_references()?;
        Ok(service)
    }

    pub fn check_references(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err(format!(
                "unsupported service IR input version {}",
                self.version
            ));
        }
        let functions: BTreeMap<_, _> = self
            .functions
            .iter()
            .map(|function| (&function.flow.symbol, function))
            .collect();
        if functions.len() != self.functions.len() {
            return Err("duplicate service function declaration".into());
        }
        if let Some(life) = &self.lifespan {
            let valid = self.sources.contains_key(&life.source.source.file)
                && life.start != life.stop
                && self.routes.len() >= 3
                && self.routes[self.routes.len() - 2].boundary.endpoint == life.start
                && self.routes[self.routes.len() - 1].boundary.endpoint == life.stop;
            if !valid {
                return Err("invalid Native lifespan entries".into());
            }
        }
        for symbol in functions.keys() {
            if !self.sources.contains_key(&symbol.source.file) {
                return Err(format!(
                    "{}: missing source for {}",
                    symbol.source, symbol.name
                ));
            }
        }
        let storage: BTreeSet<_> = self
            .state
            .initialization
            .iter()
            .map(|slot| &slot.symbol)
            .collect();
        if storage.len() != self.state.initialization.len() {
            return Err("duplicate shared state declaration".into());
        }
        for route in &self.routes {
            let endpoint = &route.boundary.endpoint;
            let cache = &route.effects.cache;
            let fail = |message| format!("{}: {message}", route.source);
            if !functions.contains_key(endpoint)
                || &cache.endpoint != endpoint
                || &route.boundary.response.endpoint != endpoint
                || route.effects.method != route.method
                || route.effects.path != route.path
            {
                return Err(fail("inconsistent service route identity"));
            }
            let signatures: BTreeSet<_> = cache
                .signatures
                .iter()
                .map(|signature| &signature.symbol)
                .collect();
            if signatures.len() != cache.signatures.len()
                || cache.signatures.iter().any(|signature| {
                    functions
                        .get(&signature.symbol)
                        .is_none_or(|function| function.flow.asynchronous != signature.asynchronous)
                })
            {
                return Err(fail("inconsistent dependency signature"));
            }
            if cache
                .slots
                .iter()
                .any(|slot| !signatures.contains(&slot.key.target))
                || cache.uses.iter().any(|usage| {
                    cache
                        .slots
                        .get(usage.slot)
                        .is_none_or(|slot| slot.key.target != usage.occurrence.target
                            || slot.key.scope != usage.occurrence.scope)
                })
            {
                return Err(fail("inconsistent dependency cache slot"));
            }
            if route
                .effects
                .reads
                .iter()
                .chain(&route.effects.writes)
                .any(|symbol| !storage.contains(symbol))
            {
                return Err(fail("unknown shared state declaration"));
            }
        }
        Ok(())
    }
}
