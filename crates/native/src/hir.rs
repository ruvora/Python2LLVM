//! Resolve Python bindings and effects before choosing machine instructions.
use crate::{
    CompileOptions, Diagnostic, DictValue, Language, ListElement, SemanticType as Ty, Span,
};
use rustpython_parser::ast::{self as py, Ranged};
use std::collections::{BTreeMap, BTreeSet};

mod call_binding;
pub mod service;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BridgeMode {
    Roundtrip,
    CollectFixture,
    StaleFixture,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Constant {
    Int(i64),
    Float(f64),
    Bool(bool),
    None,
}

impl Constant {
    pub fn ty(self) -> Ty {
        match self {
            Self::Int(_) => Ty::Int,
            Self::Float(_) => Ty::Float,
            Self::Bool(_) => Ty::Bool,
            Self::None => Ty::None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binary {
    Add,
    Sub,
    Mul,
    Divide,
    FloorDivide,
    Modulo,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Binary {
    pub fn comparison(self) -> bool {
        matches!(
            self,
            Self::Eq | Self::Ne | Self::Lt | Self::Le | Self::Gt | Self::Ge
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unary {
    Negate,
    Not,
    IntToFloat,
    BoolToInt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Fault {
    IntegerRange = 1,
    ZeroDivision = 2,
    InputFormat = 3,
    Eof = 4,
    Index = 5,
    Bridge = 6,
    Io = 7,
    Memory = 8,
    Overflow = 9,
    Value = 10,
    ListSize = 11,
    Key = 12,
    DictSize = 13,
    StringKey = 14,
    HashSeed = 15,
    CallBinding = 16,
    StopIteration = 17,
    ValueMessage = 18,
    NoActiveException = 19,
    ServiceHttp = 20,
    ServiceCancelled = 21,
    ServiceTimeout = 22,
    PostgresConnection = 23,
    PostgresSql = 24,
    PostgresConstraint = 25,
    PostgresCommitUnknown = 26,
    PostgresState = 27,
    ServiceHttpDynamic = 28,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceOperation {
    Timer,
    TcpExchange,
    Http(HttpOperation),
    Postgres(PostgresOperation),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum HttpOperation {
    Open = 3,
    Get,
    Post,
    Close,
    Json,
    Raise,
    Environment,
    EnvironmentOptional,
}

impl HttpOperation {
    const CALLS: [(Self, &'static str); 8] = [
        (Self::Open, "open"),
        (Self::Get, "get"),
        (Self::Post, "post"),
        (Self::Close, "close"),
        (Self::Json, "json"),
        (Self::Raise, "raise_response"),
        (Self::Environment, "environment"),
        (Self::EnvironmentOptional, "environment_optional"),
    ];

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Self::CALLS.iter().find(|(_, label)| *label == name).map(|(operation, _)| *operation)
    }

    #[cfg(feature = "service-runtime-http-client")]
    pub(crate) fn from_tag(tag: u32) -> Option<Self> {
        Self::CALLS.iter().map(|(operation, _)| *operation).find(|operation| *operation as u32 == tag)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum PostgresOperation {
    Open = 16,
    Close,
    Acquire,
    Release,
    Begin,
    Commit,
    Rollback,
    Execute,
    FetchInt,
    FetchBool,
    FetchText,
    FetchBytes,
    FetchIsNull,
    OpenLiteral,
    FetchRows,
    FetchRow,
    RowCount,
    RowInt,
    RowText,
    DropRows,
    ExecuteSchema,
    FetchValueInt,
    FetchValueBool,
    FetchValueText,
}

impl PostgresOperation {
    pub(crate) const MAX_PARAMETERS: usize = 8;
    pub(crate) const MAX_ARGUMENTS: usize = Self::MAX_PARAMETERS + 2;

    const CALLS: [(Self, &'static str); 24] = [
        (Self::Open, "open_pool"),
        (Self::Close, "close_pool"),
        (Self::Acquire, "acquire"),
        (Self::Release, "release"),
        (Self::Begin, "begin"),
        (Self::Commit, "commit"),
        (Self::Rollback, "rollback"),
        (Self::Execute, "execute"),
        (Self::FetchInt, "fetch_int"),
        (Self::FetchBool, "fetch_bool"),
        (Self::FetchText, "fetch_text"),
        (Self::FetchBytes, "fetch_bytes"),
        (Self::FetchIsNull, "fetch_is_null"),
        (Self::OpenLiteral, "open_literal"),
        (Self::FetchRows, "fetch_rows"),
        (Self::FetchRow, "fetch_row"),
        (Self::RowCount, "row_count"),
        (Self::RowInt, "row_int"),
        (Self::RowText, "row_text"),
        (Self::DropRows, "drop_rows"),
        (Self::ExecuteSchema, "execute_schema"),
        (Self::FetchValueInt, "fetchval_int"),
        (Self::FetchValueBool, "fetchval_bool"),
        (Self::FetchValueText, "fetchval_text"),
    ];

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Self::CALLS.iter().find(|(_, label)| *label == name).map(|(op, _)| *op)
    }

    #[cfg(feature = "service-runtime-http")]
    pub(crate) fn from_tag(tag: u32) -> Option<Self> {
        Self::CALLS.iter().map(|(op, _)| *op).find(|op| *op as u32 == tag)
    }

    pub(crate) fn query(self) -> bool {
        matches!(self, Self::Execute | Self::FetchInt | Self::FetchBool | Self::FetchText
            | Self::FetchBytes | Self::FetchIsNull | Self::FetchRows | Self::FetchRow | Self::ExecuteSchema
            | Self::FetchValueInt | Self::FetchValueBool | Self::FetchValueText)
    }

    pub(crate) fn accepts_parameter(ty: &Ty) -> bool {
        matches!(ty.optional_payload().unwrap_or(ty), Ty::Int | Ty::Bool | Ty::Str | Ty::Bytes)
            || *ty == Ty::None
    }
}

impl ServiceOperation {
    pub const MAX_SECONDS: f64 = 300.0;
    pub const MAX_BYTES: usize = 1 << 20;

    pub(crate) fn tag(self) -> u32 {
        match self {
            Self::Timer => 1,
            Self::TcpExchange => 2,
            Self::Http(op) => op as u32,
            Self::Postgres(op) => op as u32,
        }
    }

    pub(crate) fn params(self) -> &'static [Ty] {
        use PostgresOperation as Pg;
        use HttpOperation as Http;
        match self {
            Self::Timer => &[Ty::Float, Ty::Float],
            Self::TcpExchange => &[Ty::Bytes, Ty::Int, Ty::Bytes, Ty::Int, Ty::Float],
            Self::Http(Http::Open) => &[Ty::Int, Ty::Float, Ty::Bool, Ty::Bool],
            Self::Http(Http::Get) => &[Ty::Int, Ty::Str, Ty::Str, Ty::Str],
            Self::Http(Http::Post) => &[Ty::Int, Ty::Str, Ty::Str, Ty::Str, Ty::Str],
            Self::Http(Http::Close) => &[Ty::Int],
            Self::Http(Http::Json) => &[Ty::Bytes],
            Self::Http(Http::Raise) => &[Ty::Int, Ty::Bytes],
            Self::Http(Http::Environment | Http::EnvironmentOptional) => &[Ty::Str],
            Self::Postgres(Pg::Open | Pg::OpenLiteral) => &[Ty::Str, Ty::Int, Ty::Float],
            Self::Postgres(Pg::RowCount | Pg::DropRows) => &[Ty::Int],
            Self::Postgres(Pg::RowInt | Pg::RowText) => &[Ty::Int, Ty::Int, Ty::Str],
            Self::Postgres(op) if op.query() => &[Ty::Str, Ty::Float],
            Self::Postgres(_) => &[Ty::Float],
        }
    }

    pub(crate) fn accepts(self, inputs: &[Ty]) -> bool {
        let prefix = self.params();
        let Some(rest) = inputs.strip_prefix(prefix) else { return false };
        match self {
            Self::Http(HttpOperation::Get | HttpOperation::Post) => {
                inputs.len() <= PostgresOperation::MAX_ARGUMENTS && rest.iter().all(|ty| *ty == Ty::Str)
            }
            Self::Postgres(op) if op.query() => rest.len() <= PostgresOperation::MAX_PARAMETERS
                && rest.iter().all(PostgresOperation::accepts_parameter),
            _ => rest.is_empty(),
        }
    }

    pub(crate) fn result(self) -> Ty {
        use PostgresOperation as Pg;
        match self {
            Self::TcpExchange | Self::Http(HttpOperation::Get | HttpOperation::Post | HttpOperation::Json)
            | Self::Postgres(Pg::FetchBytes) => Ty::Bytes,
            Self::Http(HttpOperation::Environment) | Self::Postgres(Pg::FetchText | Pg::RowText) => Ty::Str,
            Self::Postgres(Pg::Execute | Pg::ExecuteSchema | Pg::FetchInt | Pg::FetchRows
                | Pg::FetchRow | Pg::RowCount | Pg::RowInt) => Ty::Int,
            Self::Postgres(Pg::FetchBool | Pg::FetchIsNull) => Ty::Bool,
            Self::Postgres(Pg::FetchValueInt) => Ty::Optional(Box::new(Ty::Int)),
            Self::Postgres(Pg::FetchValueBool) => Ty::Optional(Box::new(Ty::Bool)),
            Self::Http(HttpOperation::EnvironmentOptional) | Self::Postgres(Pg::FetchValueText) => Ty::Optional(Box::new(Ty::Str)),
            _ => Ty::None,
        }
    }

    pub(crate) fn owns_result(self) -> bool {
        let result = self.result();
        matches!(result.optional_payload().unwrap_or(&result), Ty::Str | Ty::Bytes)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LocalId(pub usize);

#[derive(Clone, Debug)]
pub struct Expression {
    pub ty: Ty,
    pub span: Span,
    pub kind: Expr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EnvironmentConversion {
    Text,
    Int,
    Bool,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
pub struct StartupEnvironment {
    pub key: String,
    pub default: Option<String>,
    pub required: bool,
    pub conversion: EnvironmentConversion,
}

impl StartupEnvironment {
    pub(crate) fn valid(&self) -> bool {
        !self.key.is_empty() && !self.key.contains(['=', '\0'])
            && !(self.required && self.default.is_some())
    }

    pub(crate) fn result(&self) -> Ty {
        match self.conversion {
            EnvironmentConversion::Text if self.required || self.default.is_some() => Ty::Str,
            EnvironmentConversion::Text => Ty::Optional(Box::new(Ty::Str)),
            EnvironmentConversion::Int => Ty::Int,
            EnvironmentConversion::Bool => Ty::Bool,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Expr {
    ContainerIteratorNext(ContainerIterator),
    Constant(Constant),
    String(String),
    Bytes(Vec<u8>),
    BytesLength(Box<Expression>),
    BytesFromArray(Box<Expression>),
    BytesBase64(Box<Expression>),
    ServiceCheckpoint,
    ServiceAwait(ServiceOperation, Vec<Expression>),
    StartupEnvironment(StartupEnvironment),
    JsonSyntaxOffset(Box<Expression>),
    BytesIndex(Box<Expression>, Box<Expression>),
    BytesSlice(Box<Expression>, Box<Expression>, Box<Expression>, u8),
    StringLength(Box<Expression>),
    OptionalNone,
    OptionalValue(Box<Expression>),
    OptionalTest { value: Box<Expression>, invert: bool, guard: Option<usize> },
    OptionalNarrowed(usize),
    List(Vec<Expression>),
    ListLength(Box<Expression>),
    ListIndex(Box<Expression>, Box<Expression>),
    ListAppend(Box<Expression>, Box<Expression>),
    ListPop(Box<Expression>, Box<Expression>),
    ListSlice(Box<Expression>, Box<Expression>, Box<Expression>, u8),
    Dict(Vec<(Expression, Expression)>),
    DictLength(Box<Expression>),
    DictRead(Box<Expression>, Box<Expression>),
    DictGet {
        dict: Box<Expression>,
        key: Box<Expression>,
        default: Box<Expression>,
    },
    DictContains(Box<Expression>, Box<Expression>, bool),
    StringIndex(Box<Expression>, Box<Expression>),
    Slice {
        value: Box<Expression>,
        lower: Box<Expression>,
        upper: Box<Expression>,
        step: u8,
    },
    Read(LocalId),
    Binary(Binary, Box<Expression>, Box<Expression>),
    Identity(Box<Expression>, Box<Expression>, bool),
    Unary(Unary, Box<Expression>),
    ShortCircuit {
        and: bool,
        parts: Vec<Expression>,
    },
    Call {
        function: usize,
        args: CallArguments,
    },
    Record {
        class: usize,
        args: CallArguments,
    },
    JsonRecord {
        class: usize,
        input: Box<Expression>,
        shape: JsonShape,
    },
    JsonEncode(Box<Expression>, JsonOutput),
    NativeIo(IoKind, Vec<Expression>),
    Field(Box<Expression>, usize),
    Aggregate(Vec<Expression>),
    EvaluateThen(Box<Expression>, Box<Expression>),
    Index(Box<Expression>, usize),
    Input,
    Print(Box<Expression>),
    Bridge {
        value: Box<Expression>,
        mode: BridgeMode,
    },
    Raise(Fault),
}

#[derive(Clone, Debug)]
pub struct CallArguments {
    pub source_order: Vec<Expression>,
    pub parameter_order: Option<Vec<usize>>,
}

#[derive(Clone, Copy, Debug)]
pub enum JsonOutput {
    Record(usize),
    RecordList(usize),
    String,
}

#[derive(Clone, Copy, Debug)]
pub enum IoKind {
    ReadFile,
    WriteNewFile,
    TcpExchange,
    TcpReadInto,
    TcpReceive,
    AwaitTcpReceive,
    AwaitHttpRead,
    AwaitHttpWrite,
    AwaitHttpSleep,
}

impl IoKind {
    fn builtin(name: &str) -> Option<Self> {
        match name {
            "__pyrustc_read_file" => Some(Self::ReadFile),
            "__pyrustc_write_new_file" => Some(Self::WriteNewFile),
            "__pyrustc_tcp_exchange" => Some(Self::TcpExchange),
            "__pyrustc_tcp_read_into" => Some(Self::TcpReadInto),
            "__pyrustc_tcp_receive" => Some(Self::TcpReceive),
            _ => None,
        }
    }

    pub(crate) fn params(self) -> &'static [Ty] {
        match self {
            Self::ReadFile => &[Ty::Bytes, Ty::Int, Ty::Int],
            Self::WriteNewFile => &[Ty::Bytes, Ty::Bytes],
            Self::TcpExchange => &[Ty::Int, Ty::Bytes, Ty::Int],
            Self::TcpReadInto => &[Ty::Int, Ty::List(ListElement::ByteArray), Ty::Int],
            Self::TcpReceive | Self::AwaitTcpReceive => &[Ty::Int, Ty::Int, Ty::Int],
            Self::AwaitHttpRead => &[],
            Self::AwaitHttpWrite => &[Ty::Bytes],
            Self::AwaitHttpSleep => &[Ty::Int],
        }
    }

    pub(crate) fn result(self) -> Ty {
        match self {
            Self::WriteNewFile => Ty::Int,
            Self::AwaitHttpSleep => Ty::None,
            Self::ReadFile | Self::TcpExchange | Self::TcpReceive | Self::AwaitTcpReceive
                | Self::AwaitHttpRead | Self::AwaitHttpWrite => Ty::Bytes,
            Self::TcpReadInto => Ty::Tuple(vec![Ty::Int, Ty::Int]),
        }
    }
}

#[derive(Debug)]
pub enum Statement {
    Assign(LocalId, Expression),
    StoreElement {
        list: Expression,
        index: Expression,
        value: Expression,
        update: Option<Binary>,
    },
    StoreField {
        record: Expression,
        field: usize,
        value: Expression,
        update: Option<Binary>,
    },
    StoreDict {
        dict: Expression,
        key: Expression,
        value: Expression,
    },
    DeleteDict {
        dict: Expression,
        key: Expression,
    },
    Evaluate(Expression),
    Return(Expression),
    Raise { fault: Fault, span: Span, message: Option<Expression> },
    Reraise(Span),
    Try { body: Vec<Statement>, handlers: Vec<ExceptionHandler>, otherwise: Vec<Statement>,
        finally: Vec<Statement>, span: Span },
    If {
        condition: Expression,
        yes: Vec<Self>,
        no: Vec<Self>,
    },
    While {
        condition: Expression,
        body: Vec<Self>,
    },
    For {
        target: LocalId,
        stop: Expression,
        body: Vec<Self>,
        otherwise: Vec<Self>,
    },
    ForList {
        target: LocalId,
        list: Expression,
        body: Vec<Self>,
        otherwise: Vec<Self>,
    },
    ForDict {
        target: LocalId,
        dict: Expression,
        body: Vec<Self>,
        otherwise: Vec<Self>,
    },
    StartContainerIterator {
        iterator: ContainerIterator,
        source: Expression,
    },
    ForContainerIterator {
        iterator: ContainerIterator,
        target: LocalId,
        body: Vec<Self>,
        otherwise: Vec<Self>,
    },
    Break,
    Continue,
}

#[derive(Debug)]
pub struct ExceptionHandler {
    pub faults: Option<Vec<Fault>>,
    pub body: Vec<Statement>,
}

#[derive(Clone, Copy, Debug)]
pub struct ContainerIterator {
    pub container: LocalId,
    pub cursor: LocalId,
}

#[derive(Debug)]
pub struct Function {
    pub name: String,
    pub params: Vec<Ty>,
    pub result: Ty,
    pub locals: Vec<Ty>,
    pub body: Vec<Statement>,
    pub(crate) recurrent_records: Vec<(usize, Span)>,
}

#[derive(Clone, Debug)]
pub enum FieldInit {
    Param(usize),
    Constant(Constant),
    String(String),
}

#[derive(Debug)]
pub struct Record {
    pub name: String,
    pub fields: Vec<(String, Ty)>,
    pub params: Vec<Ty>,
    pub initializers: Vec<(usize, FieldInit)>,
}

impl Record {
    pub(crate) fn json_fields(&self) -> Option<Vec<(&str, &Ty)>> {
        self.json_schema_fields(false)
    }

    fn json_schema_fields(&self, output: bool) -> Option<Vec<(&str, &Ty)>> {
        if self.params.len() != self.fields.len() || self.params.len() > 64 {
            return None;
        }
        let mut ordered = vec![None; self.params.len()];
        for &(field, ref initialization) in &self.initializers {
            let FieldInit::Param(index) = initialization else { return None; };
            let (name, ty) = self.fields.get(field)?;
            let base = ty.optional_payload().unwrap_or(ty);
            if (!matches!(base, Ty::Int | Ty::Bool | Ty::Float | Ty::Str)
                && !matches!(ty, Ty::Record(_) | Ty::List(ListElement::Record(_)))
                && !(output && matches!(ty, Ty::List(ListElement::Int | ListElement::Bool))))
                || self.params.get(*index)? != ty
                || ordered[*index].replace((name.as_str(), ty)).is_some()
            {
                return None;
            }
        }
        ordered.into_iter().collect()
    }
}

#[derive(Clone, Debug)]
pub enum JsonShape {
    Leaf(Ty),
    Record(usize, Vec<Self>),
    RecordList(usize, Box<Self>),
}

impl JsonShape {
    pub(crate) fn requires_layout(&self) -> bool {
        self.leaf_types().iter().any(|ty| matches!(ty, Ty::List(_)))
    }

    pub(crate) fn contains_string(&self) -> bool {
        match self {
            Self::Leaf(ty) => *ty == Ty::Str || ty.optional_payload() == Some(&Ty::Str),
            Self::Record(_, fields) => fields.iter().any(Self::contains_string),
            Self::RecordList(_, item) => item.contains_string(),
        }
    }

    pub(crate) fn transport_types(&self) -> Vec<Ty> {
        self.leaf_types().into_iter().map(|ty| {
            if ty == Ty::Str || ty.optional_payload() == Some(&Ty::Str)
                || matches!(ty, Ty::List(ListElement::Record(_))) { Ty::Int } else { ty }
        }).collect()
    }

    pub(crate) fn leaf_types(&self) -> Vec<Ty> {
        fn collect(shape: &JsonShape, out: &mut Vec<Ty>) {
            match shape {
                JsonShape::Leaf(ty) => out.push(ty.clone()),
                JsonShape::Record(_, fields) => fields.iter().for_each(|field| collect(field, out)),
                JsonShape::RecordList(class, _) => out.push(Ty::List(ListElement::Record(*class))),
            }
        }
        let mut out = Vec::new();
        collect(self, &mut out);
        out
    }
}

pub(crate) fn json_shape(records: &[Record], class: usize) -> Option<JsonShape> {
    json_schema_shape(records, class, false)
}

pub(crate) fn json_output_shape(records: &[Record], class: usize) -> Option<JsonShape> {
    json_schema_shape(records, class, true)
}

fn json_schema_shape(records: &[Record], class: usize, output: bool) -> Option<JsonShape> {
    fn record(records: &[Record], class: usize, remaining: &mut usize, depth: usize,
              allow_list: bool, output: bool) -> Option<JsonShape> {
        if depth > 16 {
            return None;
        }
        let fields = records.get(class)?.json_schema_fields(output)?;
        *remaining = remaining.checked_sub(fields.len())?;
        let fields = fields.into_iter().map(|(_, ty)| match ty {
            Ty::Record(child) if *child < class => record(records, *child, remaining, depth + 1, allow_list, output),
            Ty::Record(_) => None,
            Ty::List(ListElement::Record(child)) if allow_list && *child < class => {
                let item = record(records, *child, remaining, depth + 2, false, output)?;
                Some(JsonShape::RecordList(*child, Box::new(item)))
            }
            Ty::List(ListElement::Int | ListElement::Bool) if output => Some(JsonShape::Leaf(ty.clone())),
            Ty::List(_) => None,
            ty => Some(JsonShape::Leaf(ty.clone())),
        }).collect::<Option<Vec<_>>>()?;
        Some(JsonShape::Record(class, fields))
    }
    record(records, class, &mut 64, 1, true, output)
}

#[derive(Debug)]
pub struct Program {
    pub language: Language,
    pub functions: Vec<Function>,
    pub records: Vec<Record>,
    pub entry: Function,
}

#[derive(Clone)]
struct Signature {
    id: usize,
    asynchronous: bool,
    params: Vec<Parameter>,
    captured_roots: Vec<DefaultRoot>,
    result: Ty,
}

#[derive(Clone)]
struct Parameter {
    name: String,
    ty: Ty,
    kind: ParameterKind,
    default: Option<DefaultValue>,
}

#[derive(Clone)]
enum DefaultValue {
    Constant(Expression),
    Definition(py::Expr),
    Root(DefaultRoot),
}

#[derive(Clone)]
struct DefaultRoot {
    slot: LocalId,
    ty: Ty,
}

#[derive(Clone)]
struct MethodDefinition<'source> {
    node: &'source py::StmtFunctionDef,
    params: Vec<Parameter>,
    result: Ty,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ParameterKind {
    PositionOnly,
    PositionOrKeyword,
    KeywordOnly,
}

struct Module {
    options: CompileOptions,
    signatures: BTreeMap<String, Signature>,
    records: Vec<Record>,
    constructors: Vec<Option<Vec<Parameter>>>,
    methods: BTreeMap<(usize, String), Signature>,
    default_roots: Vec<DefaultRoot>,
    service_http_sites: usize,
}

fn span(node: &impl Ranged) -> Span {
    Span(node.start().into())
}

fn unsupported(node: &impl Ranged, text: &str) -> Diagnostic {
    Diagnostic::new("E1604 UnsupportedSyntax", span(node), text)
}

fn mismatch(at: Span, expected: &Ty, actual: &Ty) -> Diagnostic {
    Diagnostic::new(
        "E1605 RepresentationConflict",
        at,
        format!("expected {expected:?}, got {actual:?}"),
    )
}

fn constant(span: Span, value: Constant) -> Expression {
    Expression {
        span,
        ty: value.ty(),
        kind: Expr::Constant(value),
    }
}

fn target_names(target: &py::Expr, names: &mut BTreeSet<String>) {
    match target {
        py::Expr::Name(name) => {
            names.insert(name.id.to_string());
        }
        py::Expr::Tuple(tuple) => tuple
            .elts
            .iter()
            .for_each(|value| target_names(value, names)),
        py::Expr::List(list) => list
            .elts
            .iter()
            .for_each(|value| target_names(value, names)),
        py::Expr::Starred(value) => target_names(&value.value, names),
        _ => {}
    }
}

pub(crate) fn collect_bindings(body: &[py::Stmt], names: &mut BTreeSet<String>) {
    for node in body {
        match node {
            py::Stmt::Assign(stmt) => stmt
                .targets
                .iter()
                .for_each(|target| target_names(target, names)),
            py::Stmt::AnnAssign(stmt) => target_names(&stmt.target, names),
            py::Stmt::AugAssign(stmt) => target_names(&stmt.target, names),
            py::Stmt::If(stmt) => {
                collect_bindings(&stmt.body, names);
                collect_bindings(&stmt.orelse, names);
            }
            py::Stmt::While(stmt) => {
                collect_bindings(&stmt.body, names);
                collect_bindings(&stmt.orelse, names);
            }
            py::Stmt::Try(stmt) => {
                collect_bindings(&stmt.body, names);
                collect_bindings(&stmt.orelse, names);
                collect_bindings(&stmt.finalbody, names);
                for handler in &stmt.handlers {
                    let py::ExceptHandler::ExceptHandler(handler) = handler;
                    collect_bindings(&handler.body, names);
                }
            }
            py::Stmt::For(stmt) => {
                target_names(&stmt.target, names);
                collect_bindings(&stmt.body, names);
                collect_bindings(&stmt.orelse, names);
            }
            py::Stmt::FunctionDef(def) => {
                names.insert(def.name.to_string());
            }
            py::Stmt::AsyncFunctionDef(def) => {
                names.insert(def.name.to_string());
            }
            py::Stmt::ClassDef(def) => {
                names.insert(def.name.to_string());
            }
            _ => {}
        }
    }
}

impl Module {
    fn annotation(&self, annotation: &py::Expr) -> Result<Ty, Diagnostic> {
        let ty = match annotation {
            py::Expr::Constant(value) if value.value == py::Constant::None => Ty::None,
            py::Expr::BinOp(union) if union.op == py::Operator::BitOr => {
                let left = self.annotation(&union.left)?;
                let right = self.annotation(&union.right)?;
                let payload = match (left, right) {
                    (Ty::None, value) | (value, Ty::None) if value.supports_optional() => value,
                    _ => return Err(unsupported(annotation, "optional annotation must be an exact supported type joined with None")),
                };
                Ty::Optional(Box::new(payload))
            }
            py::Expr::Name(value) => match value.id.as_str() {
                "int" => Ty::Int,
                "float" => Ty::Float,
                "bool" => Ty::Bool,
                "str" => Ty::Str,
                "bytes" => Ty::Bytes,
                "bytearray" => Ty::List(ListElement::ByteArray),
                name => Ty::Record(
                    self.records
                        .iter()
                        .position(|record| record.name == name)
                        .ok_or_else(|| {
                            unsupported(annotation, "annotation must name a supported exact type")
                        })?,
                ),
            },
            py::Expr::Subscript(value) if matches!(&*value.value, py::Expr::Name(name) if name.id.as_str() == "list") =>
            {
                let ty = self.annotation(&value.slice)?;
                Ty::List(ListElement::from_type(&ty).ok_or_else(|| {
                    unsupported(
                        annotation,
                        "list elements must be exact int, float, bool, str, or native record types",
                    )
                })?)
            }
            py::Expr::Subscript(value) if matches!(&*value.value, py::Expr::Name(name) if name.id.as_str() == "dict") =>
            {
                let py::Expr::Tuple(args) = &*value.slice else {
                    return Err(unsupported(
                        value,
                        "dict annotation needs an exact key and value type",
                    ));
                };
                let [key, item] = args.elts.as_slice() else {
                    return Err(unsupported(
                        value,
                        "dict annotation needs an exact key and value type",
                    ));
                };
                let key_type = self.annotation(key)?;
                let ty = self.annotation(item)?;
                Ty::Dict(DictValue::from_type(&ty).ok_or_else(|| {
                    unsupported(item, "native dict values must be exact int, float, str, or a native record")
                })?.with_key(&key_type).ok_or_else(|| {
                    unsupported(key, "native dict needs an exact int or str key, with str keys for str values")
                })?)
            }
            py::Expr::Subscript(value) if matches!(&*value.value, py::Expr::Name(name) if name.id.as_str() == "tuple") =>
            {
                let items = match &*value.slice {
                    py::Expr::Tuple(tuple) => tuple
                        .elts
                        .iter()
                        .map(|item| self.annotation(item))
                        .collect::<Result<Vec<_>, _>>()?,
                    expr => vec![self.annotation(expr)?],
                };
                if items.iter().any(|ty| !ty.scalar()) {
                    return Err(Diagnostic::new(
                        "E1608 TupleReferenceOrIdentity",
                        span(annotation),
                        "tuple fields must be plain scalar values",
                    ));
                }
                Ty::Tuple(items)
            }
            _ => {
                return Err(unsupported(
                    annotation,
                    "observable or deferred annotation expressions are unsupported",
                ));
            }
        };
        Ok(ty)
    }

    fn signature(
        &self,
        function: &py::StmtFunctionDef,
        bindings: &BTreeSet<String>,
        receiver: Option<usize>,
    ) -> Result<(Vec<Parameter>, Ty), Diagnostic> {
        if !function.decorator_list.is_empty() || !function.type_params.is_empty() {
            return Err(unsupported(
                function,
                "decorators and type parameters are unsupported",
            ));
        }
        let params = self.parameters(function, bindings, receiver)?;
        let returns = match function.returns.as_deref() {
            Some(annotation) if !annotation_shadowed(annotation, bindings) => {
                self.annotation(annotation)?
            }
            Some(annotation) => {
                return Err(unsupported(
                    annotation,
                    "return annotation refers to a rebound builtin",
                ));
            }
            None => Ty::None,
        };
        Ok((params, returns))
    }

    fn record(
        &self,
        class: &py::StmtClassDef,
        bindings: &BTreeSet<String>,
    ) -> Result<(Record, Vec<Parameter>, Option<usize>), Diagnostic> {
        if !class.keywords.is_empty()
            || !class.decorator_list.is_empty()
            || !class.type_params.is_empty()
        {
            return Err(unsupported(class, "native records require plain closed classes"));
        }
        let base = match class.bases.as_slice() {
            [] => None,
            [py::Expr::Name(name)] => Some(self.records.iter().enumerate()
                .position(|(id, record)| record.name == name.id.as_str() && self.constructors[id].is_some())
                .ok_or_else(|| unsupported(name, "the base must be a previously initialized native class"))?),
            _ => return Err(unsupported(class, "native records support one exact base class")),
        };
        let mut fields = base.map(|base| self.records[base].fields.clone()).unwrap_or_default();
        let inherited_fields = fields.len();
        let mut constructor = None;
        for stmt in &class.body {
            match stmt {
                py::Stmt::AnnAssign(field) if field.value.is_none() => {
                    let py::Expr::Name(name) = &*field.target else {
                        return Err(unsupported(field, "expected an annotated field name"));
                    };
                    let ty = self.annotation(&field.annotation)?;
                    if !record_parameter_type(&ty)
                        || annotation_shadowed(&field.annotation, bindings)
                        || fields.iter().any(|(field, _)| field == name.id.as_str())
                    {
                        return Err(unsupported(
                            field,
                            "record fields need unique scalar, string, exact record, or supported container annotations",
                        ));
                    }
                    fields.push((name.id.to_string(), ty));
                }
                py::Stmt::FunctionDef(function)
                    if function.name.as_str() == "__init__" && constructor.is_none() =>
                {
                    constructor = Some(function)
                }
                py::Stmt::FunctionDef(function) if !function.name.starts_with("__") => {}
                py::Stmt::Pass(_) => {}
                _ => {
                    return Err(unsupported(
                        stmt,
                        "native classes support annotated fields, a constructor, and plain instance methods",
                    ));
                }
            }
        }
        let Some(init) = constructor else {
            let base_id = base.ok_or_else(|| unsupported(class, "missing native record constructor"))?;
            if fields.len() != inherited_fields {
                return Err(unsupported(class, "an inherited constructor cannot initialize new fields"));
            }
            let base_record = &self.records[base_id];
            return Ok((Record {
                name: class.name.to_string(), fields,
                params: base_record.params.clone(), initializers: base_record.initializers.clone(),
            }, self.constructors[base_id].as_ref().unwrap().clone(), base));
        };
        if !init.decorator_list.is_empty()
            || !init.type_params.is_empty()
            || init.returns.as_deref().is_some_and(
                |value| !matches!(value, py::Expr::Constant(c) if c.value == py::Constant::None),
            )
        {
            return Err(unsupported(
                init,
                "unsupported native constructor signature",
            ));
        }
        let mut args = self.parameters(init, bindings, Some(self.records.len()))?;
        let owner = args.remove(0);
        if args.iter().any(|arg| !record_parameter_type(&arg.ty)) {
            return Err(unsupported(init, "constructor parameters must have supported exact field types"));
        }
        let params: Vec<_> = args.iter().map(|arg| arg.ty.clone()).collect();
        let mut initializers = Vec::new();
        let mut assigned = BTreeSet::new();
        for stmt in &init.body {
            let py::Stmt::Assign(assign) = stmt else {
                return Err(unsupported(stmt, "constructor may only initialize fields"));
            };
            let [py::Expr::Attribute(field)] = assign.targets.as_slice() else {
                return Err(unsupported(stmt, "expected one receiver field"));
            };
            if !matches!(&*field.value, py::Expr::Name(name) if name.id.as_str() == owner.name) {
                return Err(unsupported(field, "constructor target is not the receiver"));
            }
            let index = fields
                .iter()
                .position(|(name, _)| name == field.attr.as_str())
                .ok_or_else(|| unsupported(field, "field is not declared"))?;
            if !assigned.insert(index) {
                return Err(unsupported(field, "field is initialized twice"));
            }
            let (value, ty) = if let py::Expr::Name(value) = &*assign.value {
                let index = args
                    .iter()
                    .position(|arg| arg.name == value.id.as_str())
                    .ok_or_else(|| {
                        unsupported(
                            value,
                            "constructor value must be a parameter or a scalar literal",
                        )
                    })?;
                (FieldInit::Param(index), params[index].clone())
            } else if let Some(value) = literal(&assign.value) {
                (FieldInit::Constant(value), value.ty())
            } else if let py::Expr::Constant(value) = &*assign.value
                && let py::Constant::Str(text) = &value.value
            {
                (FieldInit::String(text.clone()), Ty::Str)
            } else {
                return Err(unsupported(
                    &*assign.value,
                    "constructor value must be an exact scalar literal",
                ));
            };
            if ty != fields[index].1 && !optional_accepts(&fields[index].1, &ty) {
                return Err(mismatch(span(field), &fields[index].1, &ty));
            }
            initializers.push((index, value));
        }
        if fields.is_empty() || initializers.len() != fields.len() {
            return Err(unsupported(
                class,
                "constructor must initialize all declared fields",
            ));
        }
        Ok((Record {
            name: class.name.to_string(),
            fields,
            params,
            initializers,
        }, args, base))
    }
}

fn record_parameter_type(ty: &Ty) -> bool {
    ty.scalar() || matches!(ty, Ty::Str | Ty::Record(_)) || ty.container_field_layout().is_some()
        || ty.optional_payload().is_some_and(Ty::supports_optional)
}

pub(crate) fn optional_accepts(expected: &Ty, actual: &Ty) -> bool {
    expected.optional_payload().is_some_and(|inner| *actual == Ty::None || actual == inner)
}

fn annotation_shadowed(expr: &py::Expr, names: &BTreeSet<String>) -> bool {
    match expr {
        py::Expr::Name(name) => {
            matches!(
                name.id.as_str(),
                "int" | "bool" | "float" | "tuple" | "dict" | "str" | "list"
            ) && names.contains(name.id.as_str())
        }
        py::Expr::Subscript(value) => {
            annotation_shadowed(&value.value, names) || annotation_shadowed(&value.slice, names)
        }
        py::Expr::Tuple(items) => items
            .elts
            .iter()
            .any(|item| annotation_shadowed(item, names)),
        py::Expr::BinOp(union) if union.op == py::Operator::BitOr =>
            annotation_shadowed(&union.left, names) || annotation_shadowed(&union.right, names),
        _ => false,
    }
}

fn literal(expr: &py::Expr) -> Option<Constant> {
    match expr {
        py::Expr::Constant(value) => match &value.value {
            py::Constant::Int(n) => n.to_string().parse().ok().map(Constant::Int),
            py::Constant::Float(x) => Some(Constant::Float(*x)),
            py::Constant::Bool(x) => Some(Constant::Bool(*x)),
            py::Constant::None => Some(Constant::None),
            _ => None,
        },
        py::Expr::UnaryOp(value) if matches!(value.op, py::UnaryOp::USub | py::UnaryOp::UAdd) => {
            if let py::Expr::Constant(inner) = &*value.operand {
                match (&inner.value, value.op) {
                    (py::Constant::Int(n), py::UnaryOp::USub) => {
                        return format!("-{n}").parse().ok().map(Constant::Int);
                    }
                    (py::Constant::Float(n), py::UnaryOp::USub) => {
                        return Some(Constant::Float(-n));
                    }
                    _ => {}
                }
            }
            if value.op == py::UnaryOp::UAdd {
                literal(&value.operand)
            } else {
                None
            }
        }
        _ => None,
    }
}

struct Body {
    bindings: BTreeSet<String>,
    globals: BTreeSet<String>,
    slots: BTreeMap<String, LocalId>,
    initialized: BTreeSet<LocalId>,
    captured_roots: BTreeMap<LocalId, LocalId>,
    handler_depth: usize,
    finally_depth: usize,
    locals: Vec<Ty>,
    result: Ty,
    loops: Vec<BTreeSet<LocalId>>,
    recurrent_records: Vec<(usize, Span)>,
    entry: bool,
    asynchronous: bool,
    narrowed: std::cell::RefCell<BTreeMap<OptionalPlace, (usize, Ty)>>,
    next_optional_guard: usize,
    container_iterators: BTreeMap<String, ContainerIterator>,
    suite_depth: usize,
}

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
enum OptionalPlace {
    Local(LocalId),
    Field(LocalId, usize),
}

fn optional_comparison(node: &py::Expr) -> Option<(&py::Expr, bool)> {
    let py::Expr::Compare(test) = node else { return None };
    let ([op], [right]) = (test.ops.as_slice(), test.comparators.as_slice()) else { return None };
    let invert = match op { py::CmpOp::Is => true, py::CmpOp::IsNot => false, _ => return None };
    if matches!(literal(right), Some(Constant::None)) {
        Some((&test.left, invert))
    } else if matches!(literal(&test.left), Some(Constant::None)) {
        Some((right, invert))
    } else {
        None
    }
}

impl Body {
    fn new(bindings: BTreeSet<String>, globals: BTreeSet<String>, result: Ty, entry: bool) -> Self {
        Self {
            bindings,
            globals,
            slots: BTreeMap::new(),
            initialized: BTreeSet::new(),
            captured_roots: BTreeMap::new(),
            handler_depth: 0,
            finally_depth: 0,
            locals: Vec::new(),
            result,
            loops: Vec::new(),
            recurrent_records: Vec::new(),
            entry,
            asynchronous: false,
            narrowed: Default::default(),
            next_optional_guard: 0,
            container_iterators: BTreeMap::new(),
            suite_depth: 0,
        }
    }

    fn slot(&mut self, name: &str, ty: &Ty, at: Span) -> Result<LocalId, Diagnostic> {
        if self.container_iterators.contains_key(name) {
            return Err(Diagnostic::new("E1605 RepresentationConflict", at,
                "a native iterator binding cannot hold an ordinary value"));
        }
        if let Some(&id) = self.slots.get(name) {
            if &self.locals[id.0] != ty {
                return Err(mismatch(at, &self.locals[id.0], ty));
            }
            return Ok(id);
        }
        let id = self.hidden_local(ty.clone());
        self.slots.insert(name.into(), id);
        Ok(id)
    }

    fn hidden_local(&mut self, ty: Ty) -> LocalId {
        let id = LocalId(self.locals.len());
        self.locals.push(ty);
        id
    }

    fn container_iterator_element(&self, iterator: ContainerIterator) -> Ty {
        match self.locals[iterator.container.0] {
            Ty::List(element) => element.ty(),
            Ty::Dict(layout) => layout.key(),
            _ => unreachable!(),
        }
    }

    fn container_iterator_binding(
        &mut self,
        module: &Module,
        target: &py::Expr,
        value: &py::Expr,
    ) -> Result<Option<Option<Statement>>, Diagnostic> {
        let origin = match value {
            py::Expr::Call(call) if self.builtin("iter")
                && matches!(&*call.func, py::Expr::Name(name) if name.id.as_str() == "iter") => {
                let [argument] = call.args.as_slice() else {
                    return Err(unsupported(call, "iter requires one exact container argument"));
                };
                if !call.keywords.is_empty() {
                    return Err(unsupported(call, "iter accepts its argument positionally"));
                }
                argument
            }
            py::Expr::Name(name) if self.container_iterators.contains_key(name.id.as_str()) => value,
            _ => return Ok(None),
        };
        let py::Expr::Name(target) = target else {
            return Err(unsupported(target, "native iterator state requires a local binding"));
        };
        if self.suite_depth != usize::from(!self.entry) || self.slots.contains_key(target.id.as_str()) {
            return Err(unsupported(target, "native iterator bindings require an unconditional local assignment"));
        }
        let (iterator, statement) = if let py::Expr::Name(name) = origin
            && let Some(&alias) = self.container_iterators.get(name.id.as_str())
        {
            (alias, None)
        } else {
            let source = self.expr(module, origin)?;
            if !matches!(source.ty, Ty::List(_) | Ty::Dict(_)) {
                return Err(unsupported(origin, "explicit native iterator requires an exact list or dictionary"));
            }
            let iterator = ContainerIterator {
                container: self.hidden_local(source.ty.clone()),
                cursor: self.hidden_local(Ty::Int),
            };
            (iterator, Some(Statement::StartContainerIterator { iterator, source }))
        };
        self.container_iterators.insert(target.id.to_string(), iterator);
        Ok(Some(statement))
    }

    fn read_raw(&self, name: &py::ExprName) -> Result<Expression, Diagnostic> {
        if self.container_iterators.contains_key(name.id.as_str()) {
            return Err(unsupported(name, "local native iterator state cannot escape"));
        }
        if let Some(&id) = self
            .slots
            .get(name.id.as_str())
            .filter(|id| self.initialized.contains(id))
        {
            return Ok(Expression {
                ty: self.locals[id.0].clone(),
                span: span(name),
                kind: Expr::Read(id),
            });
        }
        let code = if self.bindings.contains(name.id.as_str())
            || self.slots.contains_key(name.id.as_str())
        {
            "E1609 PossiblyUnbound"
        } else {
            "E1602 DynamicBinding"
        };
        Err(Diagnostic::new(
            code,
            span(name),
            format!("{} has no proven local binding on this path", name.id),
        ))
    }

    fn read(&self, name: &py::ExprName) -> Result<Expression, Diagnostic> {
        self.read_raw(name).map(|value| self.narrow(value))
    }

    fn narrow(&self, value: Expression) -> Expression {
        let Some(place) = self.optional_place(&value) else { return value };
        let facts = self.narrowed.borrow();
        let Some((guard, ty)) = facts.get(&place) else { return value };
        Expression { ty: ty.clone(), span: value.span, kind: Expr::OptionalNarrowed(*guard) }
    }

    fn optional_place(&self, value: &Expression) -> Option<OptionalPlace> {
        value.ty.optional_payload()?;
        match &value.kind {
            Expr::Read(local) => Some(OptionalPlace::Local(*local)),
            Expr::Field(base, field) => match base.kind {
                Expr::Read(local) if matches!(base.ty, Ty::Record(_)) => Some(OptionalPlace::Field(local, *field)),
                _ => None,
            },
            _ => None,
        }
    }

    fn raw_value(&self, module: &Module, node: &py::Expr) -> Result<Expression, Diagnostic> {
        match node {
            py::Expr::Name(name) => self.read_raw(name),
            py::Expr::Attribute(field) => {
                let (base, index, ty) = self.field(module, field)?;
                Ok(Expression { ty, span: span(node), kind: Expr::Field(Box::new(base), index) })
            }
            _ => self.expr(module, node),
        }
    }

    fn forget_field_guards(&self) {
        self.narrowed.borrow_mut().retain(|place, _| matches!(place, OptionalPlace::Local(_)));
    }

    fn forget_binding(&self, local: LocalId) {
        self.narrowed.borrow_mut().retain(|place, _| match place {
            OptionalPlace::Local(id) | OptionalPlace::Field(id, _) => *id != local,
        });
    }

    fn builtin(&self, name: &str) -> bool {
        !self.bindings.contains(name) && !self.globals.contains(name)
    }

    fn field(
        &self,
        module: &Module,
        expr: &py::ExprAttribute,
    ) -> Result<(Expression, usize, Ty), Diagnostic> {
        let value = self.expr(module, &expr.value)?;
        let Ty::Record(class) = value.ty else {
            return Err(unsupported(expr, "dynamic attribute access is unsupported"));
        };
        let fields = &module.records[class].fields;
        let index = fields
            .iter()
            .position(|(field, _)| field == expr.attr.as_str())
            .ok_or_else(|| unsupported(expr, "attribute is not a field of the closed record"))?;
        Ok((value, index, fields[index].1.clone()))
    }

    fn coroutine_call(&self, module: &Module, value: &py::Expr, allow_io: bool) -> Result<Expression, Diagnostic> {
        let py::Expr::Call(call) = value else {
            return Err(unsupported(value, "native coroutine requires a direct call"));
        };
        let py::Expr::Name(target) = &*call.func else {
            return Err(unsupported(call, "native coroutine requires a statically known target"));
        };
        let name = target.id.as_str();
        let at = span(call);
        if self.bindings.contains(name) {
            return Err(unsupported(call, "a local binding cannot be a native coroutine target"));
        }
        if name == "<service-checkpoint>" && allow_io {
            if !call.args.is_empty() || !call.keywords.is_empty() {
                return Err(unsupported(call, "invalid verified service checkpoint"));
            }
            return Ok(Expression { ty: Ty::None, span: at, kind: Expr::ServiceCheckpoint });
        }
        let service = match name {
            "<service-timer>" => Some(ServiceOperation::Timer),
            "<service-tcp-exchange>" => Some(ServiceOperation::TcpExchange),
            _ => name.strip_prefix("<service-postgres-").and_then(|name| name.strip_suffix('>'))
                .and_then(PostgresOperation::from_name).map(ServiceOperation::Postgres)
                .or_else(|| name.strip_prefix("<service-http-").and_then(|name| name.strip_suffix('>'))
                    .and_then(HttpOperation::from_name).map(ServiceOperation::Http)),
        };
        if let Some(operation) = service.filter(|_| allow_io) {
            if !call.keywords.is_empty() {
                return Err(unsupported(call, "Native service await accepts positional arguments"));
            }
            let mut args = call.args.iter().map(|arg| self.expr(module, arg)).collect::<Result<Vec<_>, _>>()?;
            for (arg, expected) in args.iter_mut().zip(operation.params()) {
                if *expected == Ty::Float && arg.ty == Ty::Int {
                    *arg = Expression {
                        ty: Ty::Float, span: arg.span, kind: Expr::Unary(Unary::IntToFloat, Box::new(arg.clone())),
                    };
                }
            }
            let inputs = args.iter().map(|arg| arg.ty.clone()).collect::<Vec<_>>();
            if !operation.accepts(&inputs) {
                return Err(unsupported(call, "incorrect arguments for the typed Native service operation"));
            }
            return Ok(Expression { ty: operation.result(), span: at, kind: Expr::ServiceAwait(operation, args) });
        }
        let await_io = match name {
            "__pyrustc_tcp_receive" => Some(IoKind::AwaitTcpReceive),
            "__pyrustc_http_read" => Some(IoKind::AwaitHttpRead),
            "__pyrustc_http_write" => Some(IoKind::AwaitHttpWrite),
            "__pyrustc_http_sleep" => Some(IoKind::AwaitHttpSleep),
            _ => None,
        };
        if let Some(operation) = await_io.filter(|_| allow_io && self.builtin(name)) {
            if !call.keywords.is_empty() {
                return Err(unsupported(call, "native I/O await accepts positional arguments"));
            }
            let args = call.args.iter().map(|arg| self.expr(module, arg)).collect::<Result<Vec<_>, _>>()?;
            check_args(at, operation.params(), &args)?;
            return Ok(Expression { ty: operation.result(), span: at, kind: Expr::NativeIo(operation, args) });
        }
        let signature = module.signatures.get(name).filter(|sig| sig.asynchronous)
            .ok_or_else(|| unsupported(call, "unsupported native await target"))?;
        let args = self.bind_call(module, call, &signature.params, None, &signature.captured_roots)?;
        self.forget_field_guards();
        Ok(Expression { ty: signature.result.clone(), span: at,
            kind: Expr::Call { function: signature.id, args } })
    }

    fn call(&self, module: &Module, call: &py::ExprCall) -> Result<Expression, Diagnostic> {
        let at = span(call);
        if let py::Expr::Attribute(method) = &*call.func {
            let receiver = self.expr(module, &method.value)?;
            if let Ty::Dict(layout) = receiver.ty
                && method.attr.as_str() == "get"
            {
                let value_ty = layout.ty();
                if !value_ty.scalar() {
                    return Err(unsupported(call, "native dict.get currently requires scalar values"));
                }
                let (key, default) = match (call.args.as_slice(), call.keywords.as_slice()) {
                    ([key], []) => (key, constant(at, Constant::None)),
                    ([key, default], []) => (key, self.expr(module, default)?),
                    _ => return Err(unsupported(call, "dict.get takes a key and optional positional default")),
                };
                let key = self.dict_key(module, key, &layout.key())?;
                let ty = if default.ty == value_ty {
                    value_ty
                } else if default.ty == Ty::None {
                    Ty::Optional(Box::new(value_ty))
                } else {
                    return Err(mismatch(at, &value_ty, &default.ty));
                };
                let default = Self::coerce_optional(&ty, default);
                return Ok(Expression {
                    ty, span: at, kind: Expr::DictGet {
                        dict: Box::new(receiver), key: Box::new(key), default: Box::new(default),
                    },
                });
            }
            if let Ty::Record(class) = receiver.ty {
                let signature = module.methods.get(&(class, method.attr.to_string()))
                    .ok_or_else(|| unsupported(method, "no exact instance method for this receiver"))?;
                let args = self.bind_call(module, call, &signature.params, Some(receiver), &signature.captured_roots)?;
                self.forget_field_guards();
                return Ok(Expression {
                    ty: signature.result.clone(),
                    span: at,
                    kind: Expr::Call { function: signature.id, args },
                });
            }
            return self.list_method(module, call, method, receiver);
        }
        let py::Expr::Name(name) = &*call.func else {
            return Err(unsupported(call, "only direct calls are supported"));
        };
        let target = name.id.as_str();
        if target == "__pyrustc_run" && self.builtin(target) {
            let [task] = call.args.as_slice() else {
                return Err(unsupported(call, "native run expects one coroutine call"));
            };
            if !self.entry || !call.keywords.is_empty() {
                return Err(unsupported(call, "native run is restricted to the program entry"));
            }
            return self.coroutine_call(module, task, false);
        }
        if target == "__pyrustc_json_decode" && self.builtin(target) {
            let [py::Expr::Name(model), input] = call.args.as_slice() else {
                return Err(unsupported(call, "JSON decode requires an exact record class and bytes"));
            };
            let class = module.records.iter().position(|record| record.name == model.id.as_str())
                .filter(|_| !self.bindings.contains(model.id.as_str()) && call.keywords.is_empty())
                .ok_or_else(|| unsupported(model, "JSON decode requires a visible record class"))?;
            let shape = json_shape(&module.records, class)
                .ok_or_else(|| unsupported(model, "JSON decode requires an exact bounded record schema"))?;
            let input = self.expr(module, input)?;
            if input.ty != Ty::Bytes {
                return Err(mismatch(input.span, &Ty::Bytes, &input.ty));
            }
            return Ok(Expression { ty: Ty::Record(class), span: at, kind: Expr::JsonRecord {
                class, input: Box::new(input), shape,
            }});
        }
        if target == "next" && self.builtin(target) {
            if let [py::Expr::Name(name)] = call.args.as_slice()
                && call.keywords.is_empty()
                && let Some(&iterator) = self.container_iterators.get(name.id.as_str())
            {
                return Ok(Expression {
                    ty: self.container_iterator_element(iterator), span: at,
                    kind: Expr::ContainerIteratorNext(iterator),
                });
            }
            return Err(unsupported(call, "next requires one local native iterator"));
        }
        if !self.entry && self.bindings.contains(target) {
            return Err(Diagnostic::new(
                "E1602 DynamicBinding",
                at,
                "a local value shadows the direct target",
            ));
        }
        if let Some(function) = module.signatures.get(target) {
            if function.asynchronous {
                return Err(unsupported(call, "a native coroutine must be awaited or run at entry"));
            }
            let args = self.bind_call(module, call, &function.params, None, &function.captured_roots)?;
            self.forget_field_guards();
            return Ok(Expression {
                ty: function.result.clone(),
                span: at,
                kind: Expr::Call { function: function.id, args },
            });
        }
        if let Some(class) = module.records.iter().position(|class| class.name == target) {
            let params = module.constructors[class].as_ref().ok_or_else(|| {
                unsupported(call, "class constructor is unavailable until the class definition completes")
            })?;
            let args = self.bind_call(module, call, params, None, &[])?;
            return Ok(Expression { ty: Ty::Record(class), span: at, kind: Expr::Record { class, args } });
        }
        if !call.keywords.is_empty() {
            return Err(unsupported(call, "native builtins accept positional arguments only"));
        }
        let (ty, kind) = if self.builtin(target) && target == "int" {
            if let [py::Expr::Call(input)] = call.args.as_slice()
                && matches!(&*input.func, py::Expr::Name(name) if name.id.as_str() == "input")
                && self.builtin("input")
                && input.args.is_empty()
                && input.keywords.is_empty()
                && module.options.language == Language::Native
            {
                (Ty::Int, Expr::Input)
            } else {
                return Err(unsupported(
                    call,
                    "only the Native int(input()) adapter is supported",
                ));
            }
        } else if self.builtin(target) && target == "float" {
            let [arg] = call.args.as_slice() else {
                return Err(unsupported(call, "float requires one argument"));
            };
            if let py::Expr::Constant(value) = arg
                && let py::Constant::Str(value) = &value.value
            {
                let number = match value.as_str() {
                    "nan" => f64::NAN,
                    "inf" => f64::INFINITY,
                    "-inf" => f64::NEG_INFINITY,
                    _ => {
                        return Err(unsupported(
                            arg,
                            "only nan, inf and -inf string constants are supported",
                        ));
                    }
                };
                (Ty::Float, Expr::Constant(Constant::Float(number)))
            } else {
                let value = self.expr(module, arg)?;
                match value.ty {
                    Ty::Int => (Ty::Float, Expr::Unary(Unary::IntToFloat, Box::new(value))),
                    Ty::Float => return Ok(value),
                    _ => return Err(unsupported(arg, "float requires an exact int or float")),
                }
            }
        } else {
            let mut args = call
                .args
                .iter()
                .map(|arg| self.expr(module, arg))
                .collect::<Result<Vec<_>, _>>()?;
            if target == "<service-discard>" {
                if args.len() != 1 {
                    return Err(unsupported(call, "discard requires one Native expression"));
                }
                (Ty::Int, Expr::EvaluateThen(Box::new(args.remove(0)), Box::new(constant(at, Constant::Int(0)))))
            } else if target == "<service-base64-encode>" {
                check_args(at, &[Ty::Bytes], &args)?;
                (Ty::Bytes, Expr::BytesBase64(Box::new(args.remove(0))))
            } else if target == "<service-json>" {
                let [value] = args.as_slice() else {
                    return Err(unsupported(call, "expected one Native JSON value"));
                };
                let output = match value.ty {
                    Ty::Record(class) if json_output_shape(&module.records, class).is_some() => JsonOutput::Record(class),
                    Ty::List(ListElement::Record(class)) if json_output_shape(&module.records, class).is_some() => JsonOutput::RecordList(class),
                    Ty::Str => JsonOutput::String,
                    _ => return Err(unsupported(call, "unverified Native JSON value")),
                };
                (Ty::Bytes, Expr::JsonEncode(Box::new(args.remove(0)), output))
            } else if self.builtin(target) && target == "print" {
                if args.len() != 1 || !matches!(args[0].ty, Ty::Int | Ty::Bool | Ty::None | Ty::Str)
                {
                    return Err(unsupported(
                        call,
                        "print accepts one int, bool, str, or None",
                    ));
                }
                (Ty::None, Expr::Print(Box::new(args.remove(0))))
            } else if let Some(operation) = IoKind::builtin(target).filter(|_| self.builtin(target)) {
                check_args(at, operation.params(), &args)?;
                (operation.result(), Expr::NativeIo(operation, args))
            } else if self.builtin(target) && target == "bytes" {
                match args.as_slice() {
                    [] => (Ty::Bytes, Expr::Bytes(Vec::new())),
                    [arg] if arg.ty == Ty::Bytes => return Ok(args.remove(0)),
                    [arg] if arg.ty == Ty::List(ListElement::ByteArray) =>
                        (Ty::Bytes, Expr::BytesFromArray(Box::new(args.remove(0)))),
                    _ => return Err(unsupported(call, "native bytes requires no argument or an exact bytes or bytearray value")),
                }
            } else if self.builtin(target) && target == "__pyrustc_json_syntax_offset" {
                check_args(at, &[Ty::Bytes], &args)?;
                (Ty::Int, Expr::JsonSyntaxOffset(Box::new(args.remove(0))))
            } else if self.builtin(target) && target == "__pyrustc_json_encode" {
                let [record] = args.as_slice() else {
                    return Err(unsupported(call, "JSON encode requires one exact record"));
                };
                let Ty::Record(class) = record.ty else {
                    return Err(unsupported(call, "JSON encode requires an exact scalar record"));
                };
                if json_output_shape(&module.records, class).is_none() {
                    return Err(unsupported(call, "JSON encode requires an exact bounded record schema"));
                }
                (Ty::Bytes, Expr::JsonEncode(Box::new(args.remove(0)), JsonOutput::Record(class)))
            } else if self.builtin(target) && target == "bytearray" {
                let kind = match args.as_slice() {
                    [] => Expr::List(Vec::new()),
                    [Expression { kind: Expr::Bytes(data), .. }] =>
                        Expr::List(data.iter().map(|byte| constant(at, Constant::Int(i64::from(*byte)))).collect()),
                    [value] if value.ty == Ty::List(ListElement::ByteArray) => Expr::ListSlice(
                        Box::new(args.remove(0)),
                        Box::new(constant(at, Constant::Int(0))),
                        Box::new(constant(at, Constant::Int(i64::MAX))),
                        1,
                    ),
                    _ => return Err(unsupported(call, "native bytearray currently accepts no argument, a bytes literal, or an exact bytearray")),
                };
                (Ty::List(ListElement::ByteArray), kind)
            } else if self.builtin(target) && target == "len" {
                match args.as_slice() {
                    [value] if value.ty == Ty::Bytes => {
                        (Ty::Int, Expr::BytesLength(Box::new(args.remove(0))))
                    }
                    [value] if matches!(value.ty, Ty::List(_)) => {
                        (Ty::Int, Expr::ListLength(Box::new(args.remove(0))))
                    }
                    [value] if matches!(value.ty, Ty::Dict(_)) => {
                        (Ty::Int, Expr::DictLength(Box::new(args.remove(0))))
                    }
                    _ => {
                        check_args(at, &[Ty::Str], &args)?;
                        (Ty::Int, Expr::StringLength(Box::new(args.remove(0))))
                    }
                }
            } else if self.builtin(target)
                && module.options.bridge_probe
                && matches!(
                    target,
                    "__pyrustc_bridge_i64" | "__pyrustc_bridge_roundtrip" | "__pyrustc_bridge_stale"
                )
            {
                check_args(at, &[Ty::Int], &args)?;
                (
                    Ty::Int,
                    Expr::Bridge {
                        value: Box::new(args.remove(0)),
                        mode: match target {
                            "__pyrustc_bridge_i64" => BridgeMode::Roundtrip,
                            "__pyrustc_bridge_stale" => BridgeMode::StaleFixture,
                            _ => BridgeMode::CollectFixture,
                        },
                    },
                )
            } else {
                return Err(Diagnostic::new(
                    "E1602 DynamicBinding",
                    at,
                    format!(
                        "{target} is not a previously bound direct function or supported builtin"
                    ),
                ));
            }
        };
        Ok(Expression { ty, span: at, kind })
    }

    fn list_method(
        &self,
        module: &Module,
        call: &py::ExprCall,
        method: &py::ExprAttribute,
        list: Expression,
    ) -> Result<Expression, Diagnostic> {
        let Ty::List(element) = list.ty else {
            return Err(unsupported(
                call,
                "only methods on an exact native list are supported",
            ));
        };
        if !call.keywords.is_empty() {
            return Err(unsupported(
                call,
                "native list methods accept positional arguments only",
            ));
        }
        let at = span(call);
        let (ty, kind) = match (method.attr.as_str(), call.args.as_slice()) {
            ("append", [arg]) => {
                let value = self.expr_with_expected_type(module, arg, Some(&element.ty()))?;
                if value.ty != element.ty() {
                    return Err(mismatch(value.span, &element.ty(), &value.ty));
                }
                (Ty::None, Expr::ListAppend(Box::new(list), Box::new(value)))
            }
            ("pop", args @ ([] | [_])) => {
                let index = match args.first() {
                    None => constant(at, Constant::Int(-1)),
                    Some(arg) => self.index_operand(module, arg)?,
                };
                (element.ty(), Expr::ListPop(Box::new(list), Box::new(index)))
            }
            _ => {
                return Err(unsupported(
                    call,
                    "native list methods are append(value) and pop([index])",
                ));
            }
        };
        Ok(Expression { ty, span: at, kind })
    }

    fn expr_with_expected_type(
        &self,
        module: &Module,
        expr: &py::Expr,
        expected: Option<&Ty>,
    ) -> Result<Expression, Diagnostic> {
        if let Some(optional) = expected && let Some(inner) = optional.optional_payload() {
            let value = if matches!(expr, py::Expr::Name(_) | py::Expr::Attribute(_)) {
                self.raw_value(module, expr)?
            } else {
                self.expr_with_expected_type(module, expr, Some(inner))?
            };
            return Ok(Self::coerce_optional(optional, value));
        }
        if let Some(ty @ Ty::List(element)) = expected
            && *element != ListElement::ByteArray
            && let py::Expr::List(list) = expr
        {
            let element = element.ty();
            let values = list.elts.iter()
                .map(|value| self.expr_with_expected_type(module, value, Some(&element)))
                .collect::<Result<Vec<_>, _>>()?;
            check_args(span(expr), &vec![element; values.len()], &values)?;
            return Ok(Expression {
                ty: ty.clone(),
                span: span(expr),
                kind: Expr::List(values),
            });
        }
        if let Some(Ty::Dict(item)) = expected
            && let py::Expr::Dict(dict) = expr
        {
            return self.dict_literal(module, expr, dict, Some(*item));
        }
        self.expr(module, expr)
    }

    fn coerce_optional(expected: &Ty, value: Expression) -> Expression {
        if !optional_accepts(expected, &value.ty) {
            return value;
        }
        Expression {
            ty: expected.clone(), span: value.span,
            kind: if value.ty == Ty::None { Expr::OptionalNone } else { Expr::OptionalValue(Box::new(value)) },
        }
    }

    fn dict_key(&self, module: &Module, node: &py::Expr, ty: &Ty) -> Result<Expression, Diagnostic> {
        let key = self.expr(module, node)?;
        if &key.ty != ty {
            return Err(mismatch(key.span, ty, &key.ty));
        }
        Ok(key)
    }

    fn dict_literal(&self, module: &Module, node: &py::Expr, dict: &py::ExprDict, expected: Option<DictValue>) -> Result<Expression, Diagnostic> {
        let mut pairs = Vec::with_capacity(dict.keys.len());
        for (key, value) in dict.keys.iter().zip(&dict.values) {
            let key = key.as_ref().ok_or_else(|| unsupported(node, "dict unpacking is unsupported"))?;
            pairs.push((self.expr(module, key)?,
                self.expr_with_expected_type(module, value, expected.map(DictValue::ty).as_ref())?));
        }
        let item = expected.or_else(|| {
            let (key, value) = pairs.first()?;
            DictValue::from_type(&value.ty)?.with_key(&key.ty)
        }).ok_or_else(|| unsupported(node, "native dict needs exact int or str keys and a supported exact value type"))?;
        for (key, value) in &pairs {
            if key.ty != item.key() {
                return Err(mismatch(key.span, &item.key(), &key.ty));
            }
            if value.ty != item.ty() {
                return Err(mismatch(value.span, &item.ty(), &value.ty));
            }
        }
        Ok(Expression { ty: Ty::Dict(item), span: span(node), kind: Expr::Dict(pairs) })
    }

    fn expr(&self, module: &Module, expr: &py::Expr) -> Result<Expression, Diagnostic> {
        let at = span(expr);
        if let Some((operand, invert)) = optional_comparison(expr) {
            let value = self.raw_value(module, operand)?;
            if value.ty.optional_payload().is_some() {
                return Ok(Expression { ty: Ty::Bool, span: at,
                    kind: Expr::OptionalTest { value: Box::new(value), invert, guard: None } });
            }
        }
        if let Some(value) = literal(expr) {
            return Ok(constant(at, value));
        }
        let (ty, kind) = match expr {
            py::Expr::Name(name) => return self.read(name),
            py::Expr::Call(call) => return self.call(module, call),
            py::Expr::Await(wait) if self.asynchronous => return self.coroutine_call(module, &wait.value, true),
            py::Expr::Constant(value) if matches!(&value.value, py::Constant::Int(_)) => {
                if module.options.language == Language::PythonSubset {
                    return Err(Diagnostic::new(
                        "E1601 IntegerRangeUnproven",
                        at,
                        "Python integer literal is outside i64",
                    ));
                }
                (Ty::Int, Expr::Raise(Fault::IntegerRange))
            }
            py::Expr::Constant(value) => match &value.value {
                py::Constant::Str(text) => (Ty::Str, Expr::String(text.clone())),
                py::Constant::Bytes(data) => (Ty::Bytes, Expr::Bytes(data.clone())),
                _ => return Err(unsupported(value, "unsupported literal in native code")),
            },
            py::Expr::BinOp(expr) => {
                let left = self.expr(module, &expr.left)?;
                let right = self.expr(module, &expr.right)?;
                let op = binary(expr.op, expr)?;
                let ty = binary_type(op, &left.ty, &right.ty, at)?;
                if op == Binary::Add
                    && let (Expr::String(a), Expr::String(b)) = (&left.kind, &right.kind)
                {
                    return Ok(Expression {
                        ty,
                        span: at,
                        kind: Expr::String(a.clone() + b),
                    });
                }
                (ty, Expr::Binary(op, Box::new(left), Box::new(right)))
            }
            py::Expr::UnaryOp(expr) => {
                let value = self.expr(module, &expr.operand)?;
                match expr.op {
                    py::UnaryOp::Not if value.ty.truth_value() => {
                        (Ty::Bool, Expr::Unary(Unary::Not, Box::new(value)))
                    }
                    py::UnaryOp::USub if matches!(value.ty, Ty::Int | Ty::Float) => (
                        value.ty.clone(),
                        Expr::Unary(Unary::Negate, Box::new(value)),
                    ),
                    py::UnaryOp::UAdd if matches!(value.ty, Ty::Int | Ty::Float) => {
                        return Ok(value);
                    }
                    _ => return Err(unsupported(expr, "unsupported unary operation")),
                }
            }
            py::Expr::Compare(expr) if expr.ops.len() == 1 => {
                let left = self.expr(module, &expr.left)?;
                let right = self.expr(module, &expr.comparators[0])?;
                let op = match expr.ops[0] {
                    py::CmpOp::In | py::CmpOp::NotIn if matches!(right.ty, Ty::Dict(_)) => {
                        let Ty::Dict(item) = right.ty else { unreachable!() };
                        if left.ty != item.key() {
                            return Err(mismatch(left.span, &item.key(), &left.ty));
                        }
                        return Ok(Expression {
                            ty: Ty::Bool,
                            span: at,
                            kind: Expr::DictContains(
                                Box::new(left),
                                Box::new(right),
                                expr.ops[0] == py::CmpOp::NotIn,
                            ),
                        });
                    }
                    py::CmpOp::Eq => Binary::Eq,
                    py::CmpOp::NotEq => Binary::Ne,
                    py::CmpOp::Lt => Binary::Lt,
                    py::CmpOp::LtE => Binary::Le,
                    py::CmpOp::Gt => Binary::Gt,
                    py::CmpOp::GtE => Binary::Ge,
                    py::CmpOp::Is | py::CmpOp::IsNot
                        if left.ty.identity_reference() && right.ty.identity_reference() =>
                    {
                        return Ok(Expression {
                            span: at,
                            ty: Ty::Bool,
                            kind: Expr::Identity(
                                Box::new(left),
                                Box::new(right),
                                expr.ops[0] == py::CmpOp::IsNot,
                            ),
                        });
                    }
                    _ => {
                        return Err(unsupported(
                            expr,
                            "identity and membership are outside the native subset",
                        ));
                    }
                };
                let ty = binary_type(op, &left.ty, &right.ty, at)?;
                (ty, Expr::Binary(op, Box::new(left), Box::new(right)))
            }
            py::Expr::BoolOp(expr) => {
                let parts = expr
                    .values
                    .iter()
                    .map(|value| self.expr(module, value))
                    .collect::<Result<Vec<_>, _>>()?;
                let ty = parts[0].ty.clone();
                if !ty.truth_value() || parts.iter().any(|value| value.ty != ty) {
                    return Err(unsupported(
                        expr,
                        "short-circuit values must have one scalar type",
                    ));
                }
                (
                    ty,
                    Expr::ShortCircuit {
                        and: expr.op == py::BoolOp::And,
                        parts,
                    },
                )
            }
            py::Expr::Attribute(expr) => {
                let (value, index, ty) = self.field(module, expr)?;
                return Ok(self.narrow(Expression { ty, span: at, kind: Expr::Field(Box::new(value), index) }));
            }
            py::Expr::Tuple(expr) => {
                let values = expr
                    .elts
                    .iter()
                    .map(|item| self.expr(module, item))
                    .collect::<Result<Vec<_>, _>>()?;
                if values.iter().any(|value| !value.ty.scalar()) {
                    return Err(Diagnostic::new(
                        "E1608 TupleReferenceOrIdentity",
                        at,
                        "a tuple may only contain flat scalar fields",
                    ));
                }
                (
                    Ty::Tuple(values.iter().map(|value| value.ty.clone()).collect()),
                    Expr::Aggregate(values),
                )
            }
            py::Expr::List(expr) => {
                let values = expr
                    .elts
                    .iter()
                    .map(|item| self.expr(module, item))
                    .collect::<Result<Vec<_>, _>>()?;
                let element = values.first().and_then(|value| ListElement::from_type(&value.ty))
                    .ok_or_else(|| unsupported(expr, "native list needs a supported exact element type; annotate an empty list"))?;
                check_args(at, &vec![element.ty(); values.len()], &values)?;
                (Ty::List(element), Expr::List(values))
            }
            py::Expr::Dict(expr)
                if expr.keys.iter().all(|key| {
                    matches!(key,
                Some(py::Expr::Constant(k)) if matches!(&k.value, py::Constant::Str(_)))
                }) =>
            {
                let mut fields = Vec::new();
                let mut values = Vec::new();
                for (key, value) in expr.keys.iter().zip(&expr.values) {
                    let Some(py::Expr::Constant(key)) = key else {
                        return Err(unsupported(expr, "projection keys must be string literals"));
                    };
                    let py::Constant::Str(key) = &key.value else {
                        return Err(unsupported(key, "projection keys must be strings"));
                    };
                    if fields.iter().any(|(name, _)| name == key) {
                        return Err(unsupported(
                            expr,
                            "duplicate projection keys are unsupported",
                        ));
                    }
                    let value = self.expr(module, value)?;
                    if !value.ty.scalar() {
                        return Err(unsupported(expr, "projection values must be scalar"));
                    }
                    fields.push((key.clone(), value.ty.clone()));
                    values.push(value);
                }
                (Ty::Projection(fields), Expr::Aggregate(values))
            }
            py::Expr::Dict(dict) => return self.dict_literal(module, expr, dict, None),
            py::Expr::Subscript(expr) => {
                let value = self.expr(module, &expr.value)?;
                match &value.ty {
                    Ty::Dict(item) => {
                        let key = self.dict_key(module, &expr.slice, &item.key())?;
                        (item.ty(), Expr::DictRead(Box::new(value), Box::new(key)))
                    }
                    Ty::Str => (Ty::Str, self.string_subscript(module, value, &expr.slice)?),
                    Ty::Bytes => match self.string_subscript(module, value, &expr.slice)? {
                        Expr::StringIndex(value, index) => (Ty::Int, Expr::BytesIndex(value, index)),
                        Expr::Slice { value, lower, upper, step } =>
                            (Ty::Bytes, Expr::BytesSlice(value, lower, upper, step)),
                        _ => unreachable!("verified subscript expression"),
                    },
                    Ty::List(element) => {
                        let ty = element.ty();
                        match self.string_subscript(module, value, &expr.slice)? {
                            Expr::StringIndex(list, index) => (ty, Expr::ListIndex(list, index)),
                            Expr::Slice {
                                value,
                                lower,
                                upper,
                                step,
                            } => (value.ty.clone(), Expr::ListSlice(value, lower, upper, step)),
                            _ => unreachable!(),
                        }
                    }
                    Ty::Tuple(items) => {
                        let Some(Constant::Int(raw)) = literal(&expr.slice) else {
                            return Err(unsupported(
                                expr,
                                "tuple index must be an integer literal",
                            ));
                        };
                        let count = items.len() as i64;
                        let index = if raw < 0 { raw + count } else { raw };
                        if !(0..count).contains(&index) {
                            // Preserve evaluation of the tuple before raising the indexing error.
                            (Ty::Int, Expr::Index(Box::new(value), usize::MAX))
                        } else {
                            (
                                items[index as usize].clone(),
                                Expr::Index(Box::new(value), index as usize),
                            )
                        }
                    }
                    Ty::Projection(fields) => {
                        let py::Expr::Constant(key) = &*expr.slice else {
                            return Err(unsupported(expr, "projection key must be constant"));
                        };
                        let py::Constant::Str(key) = &key.value else {
                            return Err(unsupported(key, "projection key must be a string"));
                        };
                        let index = fields
                            .iter()
                            .position(|(name, _)| name == key)
                            .ok_or_else(|| unsupported(expr, "unknown fixed projection key"))?;
                        (fields[index].1.clone(), Expr::Index(Box::new(value), index))
                    }
                    _ => {
                        return Err(unsupported(
                            expr,
                            "subscript needs a tuple or fixed projection",
                        ));
                    }
                }
            }
            _ => {
                return Err(unsupported(
                    expr,
                    "expression is outside the V160 native subset",
                ));
            }
        };
        Ok(Expression { ty, span: at, kind })
    }

    fn assign(
        &mut self,
        module: &Module,
        target: &py::Expr,
        value: Expression,
        update: Option<Binary>,
    ) -> Result<Statement, Diagnostic> {
        match target {
            py::Expr::Name(name) => {
                if self.entry
                    && (module.signatures.contains_key(name.id.as_str())
                        || module
                            .records
                            .iter()
                            .any(|record| record.name == name.id.as_str()))
                {
                    return Err(Diagnostic::new(
                        "E1602 DynamicBinding",
                        span(name),
                        "rebinding a module definition is unsupported",
                    ));
                }
                let value = if let Some(op) = update {
                    let left = self.read(name)?;
                    let ty = binary_type(op, &left.ty, &value.ty, span(name))?;
                    Expression {
                        ty,
                        span: span(name),
                        kind: Expr::Binary(op, Box::new(left), Box::new(value)),
                    }
                } else {
                    value
                };
                let value = if let Some(id) = self.slots.get(name.id.as_str()) {
                    Self::coerce_optional(&self.locals[id.0], value)
                } else {
                    value
                };
                let id = self.slot(name.id.as_str(), &value.ty, span(name))?;
                if let Ty::Record(class) = value.ty
                    && !self.loops.is_empty()
                    && matches!(&value.kind, Expr::Record { .. })
                    && self.loops.iter().any(|entry| entry.contains(&id))
                {
                    self.recurrent_records.push((class, span(name)));
                }
                self.initialized.insert(id);
                self.forget_binding(id);
                Ok(Statement::Assign(id, value))
            }
            py::Expr::Attribute(attr) => {
                let (record, field, ty) = self.field(module, attr)?;
                let value = Self::coerce_optional(&ty, value);
                let supplied = if let Some(op) = update {
                    binary_type(op, &ty, &value.ty, span(attr))?
                } else {
                    value.ty.clone()
                };
                if supplied != ty {
                    return Err(mismatch(span(attr), &ty, &supplied));
                }
                self.forget_field_guards();
                Ok(Statement::StoreField {
                    record,
                    field,
                    value,
                    update,
                })
            }
            py::Expr::Subscript(subscript) if !matches!(*subscript.slice, py::Expr::Slice(_)) => {
                let list = self.expr(module, &subscript.value)?;
                if let Ty::Dict(item) = list.ty {
                    if update.is_some() {
                        return Err(unsupported(
                            subscript,
                            "dict subscript augmented assignment is unsupported",
                        ));
                    }
                    if value.ty != item.ty() {
                        return Err(mismatch(value.span, &item.ty(), &value.ty));
                    }
                    return Ok(Statement::StoreDict {
                        dict: list,
                        key: self.dict_key(module, &subscript.slice, &item.key())?,
                        value,
                    });
                }
                let Ty::List(element) = list.ty else {
                    return Err(unsupported(
                        subscript,
                        "element assignment requires a native list",
                    ));
                };
                let ty = element.ty();
                let supplied = if let Some(op) = update {
                    binary_type(op, &ty, &value.ty, span(subscript))?
                } else {
                    value.ty.clone()
                };
                if supplied != ty {
                    return Err(mismatch(value.span, &ty, &supplied));
                }
                let index = self.index_operand(module, &subscript.slice)?;
                Ok(Statement::StoreElement {
                    list,
                    index,
                    value,
                    update,
                })
            }
            _ => Err(unsupported(
                target,
                "unsupported assignment target or escaping object",
            )),
        }
    }

    fn block(
        &mut self,
        module: &Module,
        nodes: &[py::Stmt],
    ) -> Result<(Vec<Statement>, bool), Diagnostic> {
        self.suite_depth += 1;
        let mut body = Vec::new();
        let mut live = true;
        for node in nodes {
            if !live {
                break;
            }
            let (stmt, flows) = self.statement(module, node)?;
            if let Some(stmt) = stmt {
                body.push(stmt);
            }
            live = flows;
        }
        self.suite_depth -= 1;
        Ok((body, live))
    }

    fn for_blocks(
        &mut self,
        module: &Module,
        target: LocalId,
        node: &py::StmtFor,
    ) -> Result<(Vec<Statement>, Vec<Statement>), Diagnostic> {
        let before = self.initialized.clone();
        self.loops.push(before.clone());
        self.initialized.insert(target);
        let (body, _) = self.block(module, &node.body)?;
        self.initialized = self.loops.pop().unwrap();
        self.narrowed.get_mut().clear();
        let (otherwise, _) = self.block(module, &node.orelse)?;
        // A break can bypass the else suite and a zero-trip loop never binds its target.
        self.initialized = before;
        self.narrowed.get_mut().clear();
        Ok((body, otherwise))
    }

    fn statement(
        &mut self,
        module: &Module,
        node: &py::Stmt,
    ) -> Result<(Option<Statement>, bool), Diagnostic> {
        let statement = match node {
            py::Stmt::Pass(_) => return Ok((None, true)),
            py::Stmt::Expr(node) => {
                if matches!(&*node.value, py::Expr::Constant(c) if matches!(c.value, py::Constant::Str(_)))
                {
                    return Ok((None, true));
                }
                Statement::Evaluate(self.expr(module, &node.value)?)
            }
            py::Stmt::Assign(node) => {
                let [target] = node.targets.as_slice() else {
                    return Err(unsupported(node, "assignment requires a single target"));
                };
                if let Some(statement) = self.container_iterator_binding(module, target, &node.value)? {
                    return Ok((statement, true));
                }
                if let py::Expr::Attribute(attribute) = target {
                    let (_, _, ty) = self.field(module, attribute)?;
                    let expected = (ty.container_field_layout().is_some() || ty.optional_payload().is_some()).then_some(&ty);
                    let value = self.expr_with_expected_type(module, &node.value, expected)?;
                    if value.ty != ty {
                        return Err(mismatch(span(attribute), &ty, &value.ty));
                    }
                    let (record, field, _) = self.field(module, attribute)?;
                    self.forget_field_guards();
                    Statement::StoreField { record, field, value, update: None }
                } else {
                    let expected = match target {
                        py::Expr::Name(name) => self.slots.get(name.id.as_str()).map(|id| self.locals[id.0].clone()),
                        py::Expr::Subscript(subscript) if matches!(&*node.value, py::Expr::List(_) | py::Expr::Dict(_)) =>
                            match self.expr(module, &subscript.value)?.ty {
                                Ty::List(element) => Some(element.ty()),
                                Ty::Dict(item) => Some(item.ty()),
                                _ => None,
                            },
                        _ => None,
                    };
                    let value = self.expr_with_expected_type(module, &node.value, expected.as_ref())?;
                    self.assign(module, target, value, None)?
                }
            }
            py::Stmt::Delete(node) => {
                let [py::Expr::Subscript(target)] = node.targets.as_slice() else {
                    return Err(unsupported(node, "del requires one native container subscript"));
                };
                let container = self.expr(module, &target.value)?;
                match container.ty {
                    Ty::Dict(item) => Statement::DeleteDict {
                        dict: container,
                        key: self.dict_key(module, &target.slice, &item.key())?,
                    },
                    Ty::List(element) if matches!(element, ListElement::Record(_)) || element.nested() => Statement::Evaluate(Expression {
                        ty: element.ty(),
                        span: span(node),
                        kind: Expr::ListPop(Box::new(container), Box::new(self.index_operand(module, &target.slice)?)),
                    }),
                    _ => return Err(unsupported(node, "del requires an exact dict or record list")),
                }
            }
            py::Stmt::AnnAssign(node) => {
                let value = node
                    .value
                    .as_deref()
                    .ok_or_else(|| unsupported(node, "annotated assignment requires a value"))?;
                if annotation_shadowed(&node.annotation, &self.globals) {
                    return Err(unsupported(node, "rebound annotation type"));
                }
                let expected = module.annotation(&node.annotation).ok();
                let value = self.expr_with_expected_type(module, value, expected.as_ref())?;
                if let Ty::Projection(fields) = &value.ty
                    && let py::Expr::Subscript(annotation) = &*node.annotation
                    && matches!(&*annotation.value, py::Expr::Name(name) if name.id.as_str() == "dict")
                    && let py::Expr::Tuple(args) = &*annotation.slice
                    && let [py::Expr::Name(key), item] = args.elts.as_slice()
                    && key.id.as_str() == "str"
                {
                    let expected = module.annotation(item)?;
                    for (_, actual) in fields {
                        if actual != &expected {
                            return Err(mismatch(span(node), &expected, actual));
                        }
                    }
                } else {
                    let expected = module.annotation(&node.annotation)?;
                    if value.ty != expected {
                        return Err(mismatch(span(node), &expected, &value.ty));
                    }
                }
                self.assign(module, &node.target, value, None)?
            }
            py::Stmt::AugAssign(node) => self.assign(
                module,
                &node.target,
                self.expr(module, &node.value)?,
                Some(binary(node.op, node)?),
            )?,
            py::Stmt::Return(node) if !self.entry => {
                let value = node.value.as_deref().map_or_else(
                    || Ok(Self::coerce_optional(&self.result, constant(span(node), Constant::None))),
                    |value| self.expr_with_expected_type(module, value, Some(&self.result)),
                )?;
                if value.ty != self.result {
                    return Err(mismatch(value.span, &self.result, &value.ty));
                }
                return Ok((Some(Statement::Return(value)), false));
            }
            py::Stmt::Raise(node) if node.cause.is_none() => {
                if node.exc.is_none() && (self.handler_depth != 0 || self.finally_depth != 0) {
                    return Ok((Some(Statement::Reraise(span(node))), false));
                }
                let exception = node.exc.as_deref().ok_or_else(|| {
                    unsupported(node, "re-raise requires an active native exception handler")
                })?;
                if let py::Expr::Name(name) = exception
                    && let Some(site) = name.id.as_str().strip_prefix("<service-http:").and_then(|name| name.strip_suffix('>'))
                    && let Ok(site) = site.parse::<u32>()
                    && (site as usize) < module.service_http_sites
                {
                    return Ok((Some(Statement::Raise {
                        fault: Fault::ServiceHttp, span: Span(site), message: None,
                    }), false));
                }
                let (target, message) = match exception {
                    py::Expr::Name(name) => (name, None),
                    py::Expr::Call(call) if call.keywords.is_empty() => {
                        let py::Expr::Name(name) = &*call.func else {
                            return Err(unsupported(call, "native raise requires an exact builtin exception"));
                        };
                        let message = match call.args.as_slice() {
                            [] => None,
                            [value] if name.id.as_str() == "ValueError" => {
                                let value = self.expr(module, value)?;
                                if value.ty != Ty::Str {
                                    return Err(mismatch(value.span, &Ty::Str, &value.ty));
                                }
                                Some(value)
                            }
                            _ => return Err(unsupported(call, "exception payload needs a supported native message")),
                        };
                        (name, message)
                    }
                    _ => return Err(unsupported(exception, "exception payloads require a verified native error slot")),
                };
                let fault = match target.id.as_str() {
                    "ValueError" if message.is_some() => Fault::ValueMessage,
                    "ValueError" => Fault::Value,
                    "TypeError" => Fault::CallBinding,
                    "IndexError" => Fault::Index,
                    "ZeroDivisionError" => Fault::ZeroDivision,
                    "MemoryError" => Fault::Memory,
                    "OverflowError" => Fault::Overflow,
                    "StopIteration" => Fault::StopIteration,
                    _ => return Err(unsupported(target, "unsupported native exception class")),
                };
                if !self.builtin(target.id.as_str()) {
                    return Err(unsupported(target, "native exception class must not be rebound"));
                }
                return Ok((Some(Statement::Raise { fault, span: span(node), message }), false));
            }
            py::Stmt::Try(node) => {
                let before = self.initialized.clone();
                self.narrowed.get_mut().clear();
                let (body, body_live) = self.block(module, &node.body)?;
                let (otherwise, else_live) = if body_live {
                    self.block(module, &node.orelse)?
                } else {
                    (vec![], false)
                };
                let mut live = else_live.then(|| self.initialized.clone());
                let mut handlers = Vec::new();
                for (index, handler) in node.handlers.iter().enumerate() {
                    let py::ExceptHandler::ExceptHandler(handler) = handler;
                    if handler.name.is_some() {
                        return Err(unsupported(handler, "binding a native exception object is unsupported"));
                    }
                    if handler.type_.is_none() && index + 1 != node.handlers.len() {
                        return Err(unsupported(handler, "bare except must be the last handler"));
                    }
                    let faults = match handler.type_.as_deref() {
                        None => None,
                        Some(py::Expr::Name(name)) if self.builtin(name.id.as_str()) => {
                            exception_filter(name)?
                        }
                        Some(filter) => return Err(unsupported(filter, "expected an exact builtin exception filter")),
                    };
                    self.initialized.clone_from(&before);
                    self.narrowed.get_mut().clear();
                    self.handler_depth += 1;
                    let outcome = self.block(module, &handler.body);
                    self.handler_depth -= 1;
                    let (body, handler_live) = outcome?;
                    if handler_live {
                        if let Some(known) = &mut live {
                            known.retain(|slot| self.initialized.contains(slot));
                        } else {
                            live = Some(self.initialized.clone());
                        }
                    }
                    handlers.push(ExceptionHandler { faults, body });
                }
                self.narrowed.get_mut().clear();
                self.initialized.clone_from(&before);
                self.finally_depth += 1;
                let result = self.block(module, &node.finalbody);
                self.finally_depth -= 1;
                let (finally, finally_live) = result?;
                let continues = live.is_some() && finally_live;
                if let Some(normal) = live {
                    self.initialized.extend(normal);
                }
                self.narrowed.get_mut().clear();
                return Ok((Some(Statement::Try { body, handlers, otherwise, finally, span: span(node) }), continues));
            }
            py::Stmt::If(node) => {
                if let py::Expr::BoolOp(test) = node.test.as_ref()
                    && test.op == py::BoolOp::Or
                    && let [first, next, rest @ ..] = test.values.as_slice()
                    && optional_comparison(first).is_some()
                    && matches!(node.body.as_slice(), [py::Stmt::Raise(_)] | [py::Stmt::Return(_)])
                {
                    // Keep the ordinary optional branch proof on the edge
                    // that evaluates the remaining disjunction. The original
                    // terminating arm runs exactly once if any test succeeds.
                    let remaining = if rest.is_empty() {
                        next.clone()
                    } else {
                        py::Expr::BoolOp(py::ExprBoolOp {
                            range: test.range, op: test.op,
                            values: std::iter::once(next.clone()).chain(rest.iter().cloned()).collect(),
                        })
                    };
                    let mut outer = node.clone();
                    let mut inner = node.clone();
                    outer.test = Box::new(first.clone());
                    inner.test = Box::new(remaining);
                    outer.orelse = vec![py::Stmt::If(inner)];
                    return self.statement(module, &py::Stmt::If(outer));
                }
                let mut condition = self.condition(module, &node.test)?;
                let mut branch_guard = None;
                if let Expr::OptionalTest { value, invert, guard } = &mut condition.kind
                    && let Some(place) = self.optional_place(value)
                {
                    let id = self.next_optional_guard;
                    self.next_optional_guard += 1;
                    *guard = Some(id);
                    branch_guard = Some((place, (id, value.ty.optional_payload().unwrap().clone()), *invert));
                }
                let prior = self.narrowed.get_mut().clone();
                if let Some((place, fact, false)) = &branch_guard {
                    self.narrowed.get_mut().insert(*place, fact.clone());
                }
                let before = self.initialized.clone();
                let (yes, yes_live) = self.block(module, &node.body)?;
                let yes_facts = std::mem::replace(self.narrowed.get_mut(), prior);
                if let Some((place, fact, true)) = &branch_guard {
                    self.narrowed.get_mut().insert(*place, fact.clone());
                }
                let yes_set = std::mem::replace(&mut self.initialized, before);
                let (no, no_live) = self.block(module, &node.orelse)?;
                match (yes_live, no_live) {
                    (true, true) => self.narrowed.get_mut().retain(|key, fact| yes_facts.get(key) == Some(fact)),
                    (true, false) => *self.narrowed.get_mut() = yes_facts,
                    _ => {}
                }
                self.initialized = match (yes_live, no_live) {
                    (true, true) => self.initialized.intersection(&yes_set).copied().collect(),
                    (true, false) => yes_set,
                    _ => std::mem::take(&mut self.initialized),
                };
                return Ok((
                    Some(Statement::If { condition, yes, no }),
                    yes_live || no_live,
                ));
            }
            py::Stmt::While(node) if node.orelse.is_empty() => {
                self.narrowed.get_mut().clear();
                let condition = self.condition(module, &node.test)?;
                self.loops.push(self.initialized.clone());
                let (body, _) = self.block(module, &node.body)?;
                self.initialized = self.loops.pop().unwrap();
                self.narrowed.get_mut().clear();
                Statement::While { condition, body }
            }
            py::Stmt::For(node) => {
                self.narrowed.get_mut().clear();
                let py::Expr::Name(target) = &*node.target else {
                    return Err(unsupported(node, "for target must be a local name"));
                };
                let iterable = if let py::Expr::Call(call) = &*node.iter
                    && self.builtin("iter")
                    && matches!(&*call.func, py::Expr::Name(name) if name.id.as_str() == "iter")
                {
                    let [source] = call.args.as_slice() else {
                        return Err(unsupported(call, "iter requires one exact container argument"));
                    };
                    if !call.keywords.is_empty() {
                        return Err(unsupported(call, "iter accepts its argument positionally"));
                    }
                    source
                } else {
                    &*node.iter
                };
                if let py::Expr::Name(name) = iterable
                    && let Some(&iterator) = self.container_iterators.get(name.id.as_str())
                {
                    let ty = self.container_iterator_element(iterator);
                    let target = self.slot(target.id.as_str(), &ty, span(target))?;
                    let (body, otherwise) = self.for_blocks(module, target, node)?;
                    return Ok((Some(Statement::ForContainerIterator { iterator, target, body, otherwise }), true));
                }
                if !matches!(&*node.iter, py::Expr::Call(call) if matches!(&*call.func, py::Expr::Name(name) if name.id.as_str() == "range"))
                {
                    let list = self.expr(module, iterable)?;
                    let ty = match list.ty {
                        Ty::List(element) => element.ty(),
                        Ty::Dict(item) => item.key(),
                        _ => {
                            return Err(unsupported(
                                node,
                                "for requires range(stop), an exact list, or an exact dict",
                            ));
                        }
                    };
                    let id = self.slot(target.id.as_str(), &ty, span(target))?;
                    let (body, otherwise) = self.for_blocks(module, id, node)?;
                    return Ok((
                        Some(if matches!(list.ty, Ty::Dict(_)) {
                            Statement::ForDict {
                                target: id,
                                dict: list,
                                body,
                                otherwise,
                            }
                        } else {
                            Statement::ForList {
                                target: id,
                                list,
                                body,
                                otherwise,
                            }
                        }),
                        true,
                    ));
                }
                let py::Expr::Call(range) = &*node.iter else {
                    return Err(unsupported(node, "only range(stop) loops are supported"));
                };
                let [stop] = range.args.as_slice() else {
                    return Err(unsupported(range, "range needs one positional bound"));
                };
                if !matches!(&*range.func, py::Expr::Name(name) if name.id.as_str() == "range")
                    || !self.builtin("range")
                    || !range.keywords.is_empty()
                {
                    return Err(unsupported(range, "range must be the builtin"));
                }
                let stop = self.expr(module, stop)?;
                if stop.ty != Ty::Int {
                    return Err(mismatch(stop.span, &Ty::Int, &stop.ty));
                }
                let id = self.slot(target.id.as_str(), &Ty::Int, span(target))?;
                let (body, otherwise) = self.for_blocks(module, id, node)?;
                Statement::For {
                    target: id,
                    stop,
                    body,
                    otherwise,
                }
            }
            py::Stmt::Break(_) if !self.loops.is_empty() => {
                return Ok((Some(Statement::Break), false));
            }
            py::Stmt::Continue(_) if !self.loops.is_empty() => {
                return Ok((Some(Statement::Continue), false));
            }
            _ => {
                return Err(unsupported(
                    node,
                    "statement is outside the V160 native subset",
                ));
            }
        };
        Ok((Some(statement), true))
    }

    fn condition(&self, module: &Module, node: &py::Expr) -> Result<Expression, Diagnostic> {
        let value = self.expr(module, node)?;
        if value.ty.truth_value() {
            Ok(value)
        } else {
            Err(unsupported(node, "truthiness requires an exact scalar"))
        }
    }

    fn string_subscript(
        &self,
        module: &Module,
        value: Expression,
        subscript: &py::Expr,
    ) -> Result<Expr, Diagnostic> {
        let bound =
            |node: Option<&py::Expr>, default: i64| -> Result<Box<Expression>, Diagnostic> {
                Ok(Box::new(match node {
                    None => constant(value.span, Constant::Int(default)),
                    Some(node) if matches!(literal(node), Some(Constant::None)) => {
                        constant(span(node), Constant::Int(default))
                    }
                    Some(node) => self.index_operand(module, node)?,
                }))
            };
        if let py::Expr::Slice(slice) = subscript {
            let lower = bound(slice.lower.as_deref(), 0)?;
            let upper = bound(slice.upper.as_deref(), i64::MAX)?;
            let step = match slice.step.as_deref().map(literal) {
                None | Some(Some(Constant::None | Constant::Int(1) | Constant::Bool(true))) => 1,
                Some(Some(Constant::Int(0) | Constant::Bool(false))) => 0,
                _ => {
                    return Err(unsupported(
                        slice,
                        "native slice step must be 1, None, or a literal zero error",
                    ));
                }
            };
            Ok(Expr::Slice {
                value: Box::new(value),
                lower,
                upper,
                step,
            })
        } else {
            Ok(Expr::StringIndex(
                Box::new(value),
                Box::new(self.index_operand(module, subscript)?),
            ))
        }
    }

    fn index_operand(&self, module: &Module, node: &py::Expr) -> Result<Expression, Diagnostic> {
        let value = self.expr(module, node)?;
        match value.ty {
            Ty::Int => Ok(value),
            Ty::Bool => Ok(Expression {
                ty: Ty::Int,
                span: value.span,
                kind: Expr::Unary(Unary::BoolToInt, Box::new(value)),
            }),
            _ => Err(unsupported(
                node,
                "sequence index requires an exact int or bool",
            )),
        }
    }
}

fn binary(op: py::Operator, node: &impl Ranged) -> Result<Binary, Diagnostic> {
    Ok(match op {
        py::Operator::Add => Binary::Add,
        py::Operator::Sub => Binary::Sub,
        py::Operator::Mult => Binary::Mul,
        py::Operator::Div => Binary::Divide,
        py::Operator::FloorDiv => Binary::FloorDivide,
        py::Operator::Mod => Binary::Modulo,
        _ => return Err(unsupported(node, "unsupported arithmetic operator")),
    })
}

pub(crate) fn binary_type(op: Binary, left: &Ty, right: &Ty, at: Span) -> Result<Ty, Diagnostic> {
    if op.comparison() && matches!((left, right), (Ty::Int, Ty::Float) | (Ty::Float, Ty::Int)) {
        return Ok(Ty::Bool);
    }
    if left != right {
        return Err(mismatch(at, left, right));
    }
    if op.comparison() && matches!(left, Ty::Int | Ty::Float | Ty::Bool | Ty::Str) {
        return Ok(Ty::Bool);
    }
    if *left == Ty::Bytes && matches!(op, Binary::Eq | Binary::Ne) {
        return Ok(Ty::Bool);
    }
    match (op, left) {
        (Binary::Add, Ty::Str | Ty::Bytes) => Ok(left.clone()),
        (Binary::Divide, Ty::Int | Ty::Float) => Ok(Ty::Float),
        (Binary::FloorDivide | Binary::Modulo, Ty::Int) => Ok(Ty::Int),
        (Binary::Add | Binary::Sub | Binary::Mul, Ty::Int | Ty::Float) => Ok(left.clone()),
        _ => Err(Diagnostic::new(
            "E1604 UnsupportedSyntax",
            at,
            "operator requires matching supported scalar types",
        )),
    }
}

fn check_args(at: Span, expected: &[Ty], args: &[Expression]) -> Result<(), Diagnostic> {
    if args.len() != expected.len() {
        return Err(Diagnostic::new(
            "E1602 DynamicBinding",
            at,
            format!("expected {} positional arguments", expected.len()),
        ));
    }
    for (expected, value) in expected.iter().zip(args) {
        if expected != &value.ty {
            return Err(mismatch(value.span, expected, &value.ty));
        }
    }
    Ok(())
}

fn exception_filter(name: &py::ExprName) -> Result<Option<Vec<Fault>>, Diagnostic> {
    let faults = match name.id.as_str() {
        "Exception" => return Ok(None),
        "ValueError" => vec![Fault::Value, Fault::ValueMessage],
        "TypeError" => vec![Fault::CallBinding],
        "KeyError" => vec![Fault::Key, Fault::StringKey],
        "IndexError" => vec![Fault::Index],
        "ZeroDivisionError" => vec![Fault::ZeroDivision],
        "MemoryError" => vec![Fault::Memory],
        "OverflowError" => vec![Fault::Overflow],
        "StopIteration" => vec![Fault::StopIteration],
        "RuntimeError" => vec![Fault::NoActiveException],
        _ => return Err(unsupported(name, "unsupported native exception filter")),
    };
    Ok(Some(faults))
}

fn function_body(
    module: &Module,
    definition: &py::StmtFunctionDef,
    signature: &Signature,
    globals: &BTreeSet<String>,
    name: String,
) -> Result<Function, Diagnostic> {
    let mut bindings = signature.params.iter().map(|param| param.name.clone()).collect();
    collect_bindings(&definition.body, &mut bindings);
    let mut body = Body::new(bindings, globals.clone(), signature.result.clone(), false);
    body.asynchronous = signature.asynchronous;
    for param in &signature.params {
        let id = body.slot(&param.name, &param.ty, span(definition))?;
        body.initialized.insert(id);
    }
    for root in &signature.captured_roots {
        let id = LocalId(body.locals.len());
        body.locals.push(root.ty.clone());
        body.initialized.insert(id);
        body.captured_roots.insert(root.slot, id);
    }
    let (mut statements, live) = body.block(module, &definition.body)?;
    if live {
        if signature.result != Ty::None {
            return Err(unsupported(definition, "a typed function must return on every reachable path"));
        }
        statements.push(Statement::Return(constant(span(definition), Constant::None)));
    }
    Ok(Function {
        name,
        params: signature.params.iter().map(|param| param.ty.clone())
            .chain(signature.captured_roots.iter().map(|root| root.ty.clone())).collect(),
        result: signature.result.clone(),
        locals: body.locals,
        body: statements,
        recurrent_records: body.recurrent_records,
    })
}

pub fn lower(suite: &[py::Stmt], options: CompileOptions) -> Result<Program, Diagnostic> {
    lower_with_records(suite, options, Vec::new())
}

pub(crate) fn lower_with_records(
    suite: &[py::Stmt], options: CompileOptions, records: Vec<Record>,
) -> Result<Program, Diagnostic> {
    lower_with_service_records(suite, options, records, &BTreeSet::new(), 0)
}

pub(crate) fn lower_with_service_records(
    suite: &[py::Stmt], options: CompileOptions, records: Vec<Record>,
    service_constructors: &BTreeSet<usize>,
    service_http_sites: usize,
) -> Result<Program, Diagnostic> {
    let mut globals = BTreeSet::new();
    collect_bindings(suite, &mut globals);
    let mut writes = BTreeSet::new();
    for stmt in suite
        .iter()
        .filter(|stmt| !matches!(stmt, py::Stmt::FunctionDef(_) | py::Stmt::AsyncFunctionDef(_) | py::Stmt::ClassDef(_)))
    {
        collect_bindings(std::slice::from_ref(stmt), &mut writes);
    }
    let constructors = records.iter().enumerate().map(|(index, record)| {
        service_constructors.contains(&index).then(|| record.fields.iter().map(|(name, ty)| Parameter {
            name: name.clone(), ty: ty.clone(), kind: ParameterKind::KeywordOnly, default: None,
        }).collect())
    }).collect();
    let mut class_methods: Vec<BTreeMap<String, MethodDefinition<'_>>> =
        (0..records.len()).map(|_| BTreeMap::new()).collect();
    let mut module = Module {
        options,
        signatures: BTreeMap::new(),
        records,
        constructors,
        methods: BTreeMap::new(),
        default_roots: Vec::new(),
        service_http_sites,
    };
    let mut entry = Body::new(BTreeSet::new(), globals.clone(), Ty::None, true);
    let mut entry_body = Vec::new();
    let mut functions = Vec::new();
    let mut defs = BTreeSet::new();
    for stmt in suite {
        match stmt {
            py::Stmt::FunctionDef(_) | py::Stmt::AsyncFunctionDef(_) => {
                let async_definition;
                let (def, asynchronous) = match stmt {
                    py::Stmt::FunctionDef(def) => (def, false),
                    py::Stmt::AsyncFunctionDef(node) => {
                        async_definition = py::StmtFunctionDef {
                            range: node.range, name: node.name.clone(), args: node.args.clone(),
                            body: node.body.clone(), decorator_list: node.decorator_list.clone(),
                            returns: node.returns.clone(), type_comment: node.type_comment.clone(),
                            type_params: node.type_params.clone(),
                        };
                        (&async_definition, true)
                    }
                    _ => unreachable!(),
                };
                if writes.contains(def.name.as_str()) || !defs.insert(def.name.to_string()) {
                    return Err(unsupported(def, "module definitions cannot be rebound"));
                }
                let (mut params, result) = module.signature(def, &globals, None)?;
                let captured_roots = module.default_roots.clone();
                module.prepare_defaults(&mut params, &mut entry, &mut entry_body)?;
                let signature = Signature {
                    id: functions.len(), asynchronous, params, captured_roots, result,
                };
                let name = def.name.to_string();
                functions.push(function_body(&module, def, &signature, &globals, name.clone())?);
                module.signatures.insert(name, signature);
            }
            py::Stmt::ClassDef(class) => {
                if writes.contains(class.name.as_str()) || !defs.insert(class.name.to_string()) {
                    return Err(unsupported(class, "module definitions cannot be rebound"));
                }
                let class_id = module.records.len();
                let (record, mut constructor, base) = module.record(class, &globals)?;
                module.records.push(record);
                module.constructors.push(None);
                let mut definitions = base.map(|id| class_methods[id].clone()).unwrap_or_default();
                let mut names = BTreeSet::new();
                for stmt in &class.body {
                    let py::Stmt::FunctionDef(method) = stmt else { continue };
                    let name = method.name.to_string();
                    if name == "__init__" {
                        module.prepare_defaults(&mut constructor, &mut entry, &mut entry_body)?;
                        continue;
                    }
                    if !names.insert(name.clone())
                        || module.records[class_id].fields.iter().any(|(field, _)| field == &name)
                    {
                        return Err(unsupported(method, "native method conflicts with a class member"));
                    }
                    let (mut params, result) = module.signature(method, &globals, Some(class_id))?;
                    if let Some(inherited) = definitions.get(&name) {
                        let old = &inherited.params;
                        if inherited.result != result || old.len() != params.len()
                            || old[1..].iter().zip(&params[1..]).any(|(base, derived)| {
                                base.name != derived.name || base.ty != derived.ty || base.kind != derived.kind
                                    || base.default.is_some() != derived.default.is_some()
                            })
                        {
                            return Err(unsupported(method, "override requires the inherited call signature"));
                        }
                    }
                    module.prepare_defaults(&mut params, &mut entry, &mut entry_body)?;
                    definitions.insert(name, MethodDefinition { node: method, params, result });
                }
                if definitions.keys().any(|name| module.records[class_id].fields.iter().any(|(field, _)| field == name)) {
                    return Err(unsupported(class, "a field conflicts with an inherited method"));
                }
                module.constructors[class_id] = Some(constructor);
                let first_method = functions.len();
                let methods: Vec<_> = definitions.iter().enumerate().map(|(offset, (name, method))| {
                    let mut params = method.params.clone();
                    params[0].ty = Ty::Record(class_id);
                    let signature = Signature { id: first_method + offset, asynchronous: false, params,
                        captured_roots: module.default_roots.clone(), result: method.result.clone() };
                    module.methods.insert((class_id, name.clone()), signature.clone());
                    (method.node, name, signature)
                }).collect();
                for (method, name, signature) in methods {
                    functions.push(function_body(&module, method, &signature, &globals, format!("{}.{name}", class.name))?);
                }
                class_methods.push(definitions);
            }
            stmt => {
                let (value, _) = entry.statement(&module, stmt)?;
                if let Some(value) = value {
                    entry_body.push(value);
                }
            }
        }
    }
    entry_body.push(Statement::Return(constant(Span(0), Constant::None)));
    Ok(Program {
        language: options.language,
        functions,
        records: module.records,
        entry: Function {
            name: "<module>".into(),
            params: vec![],
            result: Ty::None,
            locals: entry.locals,
            body: entry_body,
            recurrent_records: entry.recurrent_records,
        },
    })
}
