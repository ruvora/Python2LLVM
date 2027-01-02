#[path = "../../compiler/src/parsing.rs"]
#[allow(dead_code)] // The shared parser exposes the legacy annotation entry point too.
mod parsing;
#[path = "../../compiler/src/parsing_depth.rs"]
mod parsing_depth;

#[cfg(feature = "llvm")]
pub mod backend;
pub mod hir;
pub mod mir;
#[cfg(feature = "service-runtime-http")]
mod service_float;
#[cfg(feature = "service-runtime-http")]
pub mod service_runtime;

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Native,
    PythonSubset,
}

impl Language {
    pub fn name(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::PythonSubset => "python-subset",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SemanticType {
    Int,
    Float,
    Bool,
    None,
    Str,
    Bytes,
    #[doc(hidden)]
    ByteSlot,
    List(ListElement),
    Dict(DictValue),
    Record(usize),
    Optional(Box<Self>),
    Tuple(Vec<Self>),
    Projection(Vec<(String, Self)>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DictValue {
    Int,
    Float,
    StrInt,
    StrFloat,
    StrStr,
    IntRecord(usize),
    StrRecord(usize),
    StrRecordList(usize),
}

impl DictValue {
    pub(crate) fn from_type(ty: &SemanticType) -> Option<Self> {
        match ty {
            SemanticType::Int => Some(Self::Int),
            SemanticType::Float => Some(Self::Float),
            SemanticType::Str => Some(Self::StrStr),
            SemanticType::Record(class) => Some(Self::IntRecord(*class)),
            SemanticType::List(ListElement::Record(class)) => Some(Self::StrRecordList(*class)),
            _ => None,
        }
    }

    pub(crate) fn ty(self) -> SemanticType {
        match self {
            Self::Int | Self::StrInt => SemanticType::Int,
            Self::Float | Self::StrFloat => SemanticType::Float,
            Self::StrStr => SemanticType::Str,
            Self::IntRecord(class) | Self::StrRecord(class) => SemanticType::Record(class),
            Self::StrRecordList(class) => SemanticType::List(ListElement::Record(class)),
        }
    }

    pub(crate) fn key(self) -> SemanticType {
        if self.string_key() { SemanticType::Str } else { SemanticType::Int }
    }

    pub(crate) fn string_key(self) -> bool {
        matches!(self, Self::StrInt | Self::StrFloat | Self::StrStr | Self::StrRecord(_) | Self::StrRecordList(_))
    }

    pub(crate) fn reference_value(self) -> bool {
        self == Self::StrStr
    }

    pub(crate) fn record_class(self) -> Option<usize> {
        match self {
            Self::IntRecord(class) | Self::StrRecord(class) => Some(class),
            _ => None,
        }
    }

    pub(crate) fn managed_value(self) -> bool {
        self.reference_value() || self.pointer_value()
    }

    pub(crate) fn pointer_value(self) -> bool {
        self.record_class().is_some() || matches!(self, Self::StrRecordList(_))
    }

    pub(crate) fn with_key(self, key: &SemanticType) -> Option<Self> {
        match (key, self.ty()) {
            (SemanticType::Str, SemanticType::Int) => Some(Self::StrInt),
            (SemanticType::Str, SemanticType::Float) => Some(Self::StrFloat),
            (SemanticType::Str, SemanticType::Str) => Some(Self::StrStr),
            (SemanticType::Int, SemanticType::Int) => Some(Self::Int),
            (SemanticType::Int, SemanticType::Float) => Some(Self::Float),
            (SemanticType::Int, SemanticType::Record(class)) => Some(Self::IntRecord(class)),
            (SemanticType::Str, SemanticType::Record(class)) => Some(Self::StrRecord(class)),
            (SemanticType::Str, SemanticType::List(ListElement::Record(class))) => Some(Self::StrRecordList(class)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ListElement {
    Int,
    Float,
    Bool,
    ByteArray,
    Str,
    Record(usize),
    IntList,
    StrRecordDict(usize),
}

impl ListElement {
    pub(crate) fn from_type(ty: &SemanticType) -> Option<Self> {
        match ty {
            SemanticType::Int => Some(Self::Int),
            SemanticType::Float => Some(Self::Float),
            SemanticType::Bool => Some(Self::Bool),
            SemanticType::Str => Some(Self::Str),
            SemanticType::Record(class) => Some(Self::Record(*class)),
            SemanticType::List(Self::Int) => Some(Self::IntList),
            SemanticType::Dict(DictValue::StrRecord(class)) => Some(Self::StrRecordDict(*class)),
            _ => None,
        }
    }

    pub(crate) fn ty(self) -> SemanticType {
        match self {
            Self::Int => SemanticType::Int,
            Self::Float => SemanticType::Float,
            Self::Bool => SemanticType::Bool,
            Self::ByteArray => SemanticType::Int,
            Self::Str => SemanticType::Str,
            Self::Record(class) => SemanticType::Record(class),
            Self::IntList => SemanticType::List(Self::Int),
            Self::StrRecordDict(class) => SemanticType::Dict(DictValue::StrRecord(class)),
        }
    }

    pub(crate) fn nested(self) -> bool {
        matches!(self, Self::IntList | Self::StrRecordDict(_))
    }

    pub(crate) fn bytes(self) -> i64 {
        match self {
            Self::Bool | Self::ByteArray => 1,
            Self::Str => 40,
            Self::Int | Self::Float | Self::Record(_) | Self::IntList | Self::StrRecordDict(_) => 8,
        }
    }
}

impl SemanticType {
    pub(crate) fn optional_payload(&self) -> Option<&Self> {
        match self {
            Self::Optional(inner) => Some(inner),
            _ => None,
        }
    }

    pub(crate) fn string_storage(&self) -> bool {
        *self == Self::Str || self.optional_payload() == Some(&Self::Str)
    }

    pub(crate) fn supports_optional(&self) -> bool {
        matches!(self, Self::Int | Self::Float | Self::Bool | Self::Str
            | Self::List(_) | Self::Dict(_) | Self::Record(_))
    }

    pub(crate) fn nested_element(&self) -> Option<Self> {
        match self {
            Self::List(element) if element.nested() => Some(element.ty()),
            Self::Dict(kind @ DictValue::StrRecordList(_)) => Some(kind.ty()),
            _ => None,
        }
    }

    pub(crate) fn container_field_layout(&self) -> Option<ContainerFieldLayout> {
        match self {
            Self::List(ListElement::Int | ListElement::Float | ListElement::Bool) => {
                Some(ContainerFieldLayout::List)
            }
            Self::List(ListElement::Str) => Some(ContainerFieldLayout::StringList),
            Self::List(ListElement::Record(class)) => Some(ContainerFieldLayout::RecordList(*class)),
            Self::List(element) if element.nested() => Some(ContainerFieldLayout::NestedList(*element)),
            Self::Dict(DictValue::Int | DictValue::Float) => Some(ContainerFieldLayout::IntegerDict),
            Self::Dict(DictValue::StrInt | DictValue::StrFloat) => Some(ContainerFieldLayout::StringDict),
            Self::Dict(DictValue::StrStr) => Some(ContainerFieldLayout::StringValueDict),
            Self::Dict(kind @ DictValue::StrRecordList(_)) => Some(ContainerFieldLayout::NestedDict(*kind)),
            Self::Dict(kind @ (DictValue::IntRecord(_) | DictValue::StrRecord(_))) => {
                Some(ContainerFieldLayout::RecordDict(*kind))
            }
            _ => None,
        }
    }

    fn scalar(&self) -> bool {
        matches!(self, Self::Int | Self::Float | Self::Bool | Self::None)
    }

    fn truth_value(&self) -> bool {
        self.scalar() || matches!(self, Self::Str | Self::Bytes | Self::List(_) | Self::Dict(_))
    }

    fn reference(&self) -> bool {
        self.optional_payload().is_some_and(Self::reference) || matches!(
            self,
            Self::Str | Self::Bytes | Self::Record(_) | Self::List(_) | Self::Dict(_)
        )
    }

    fn identity_reference(&self) -> bool {
        matches!(self, Self::Record(_) | Self::List(_) | Self::Dict(_))
    }
}

/// A shared descriptor and the exact V171 element cleanup contract it needs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ContainerFieldLayout {
    List,
    StringList,
    RecordList(usize),
    IntegerDict,
    StringDict,
    StringValueDict,
    RecordDict(DictValue),
    NestedList(ListElement),
    NestedDict(DictValue),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PhysicalType {
    I64,
    F64,
    I1,
    Unit,
    String,
    DirectString,
    RootedString,
    StringCarrier,
    StringCodePoint,
    BytesView,
    I8,
    ListReference(ListElement),
    DictReference(DictValue),
    PlacePointer(usize),
    Optional(Box<Self>),
    Aggregate(Vec<Self>),
}

impl From<&SemanticType> for PhysicalType {
    fn from(value: &SemanticType) -> Self {
        match value {
            SemanticType::Int => Self::I64,
            SemanticType::Float => Self::F64,
            SemanticType::Bool => Self::I1,
            SemanticType::None => Self::Unit,
            SemanticType::Str => Self::String,
            SemanticType::Bytes => Self::BytesView,
            SemanticType::ByteSlot => Self::I8,
            SemanticType::List(element) => Self::ListReference(*element),
            SemanticType::Dict(value) => Self::DictReference(*value),
            SemanticType::Record(id) => Self::PlacePointer(*id),
            SemanticType::Optional(inner) => Self::Optional(Box::new(Self::from(inner.as_ref()))),
            SemanticType::Tuple(items) => Self::Aggregate(items.iter().map(Self::from).collect()),
            SemanticType::Projection(fields) => {
                Self::Aggregate(fields.iter().map(|(_, field)| Self::from(field)).collect())
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeLayout {
    pub size: u64,
    pub alignment: u32,
    pub field_offsets: Vec<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span(pub u32);

#[derive(Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: &'static str,
    pub span: Span,
    pub message: String,
}

impl Diagnostic {
    pub fn new(code: &'static str, span: Span, message: impl Into<String>) -> Self {
        Self {
            code,
            span,
            message: message.into(),
        }
    }

    pub fn located(&self, path: &str, source: &str) -> String {
        let prefix = source.get(..self.span.0 as usize).unwrap_or("");
        let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
        let column = prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1;
        format!("{path}:{line}:{column}: {}: {}", self.code, self.message)
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Diagnostic {}

#[derive(Clone, Copy, Debug)]
pub struct CompileOptions {
    pub language: Language,
    pub bridge_probe: bool,
}

pub fn analyze(
    source: &str,
    path: &str,
    options: CompileOptions,
) -> Result<hir::Program, Diagnostic> {
    hir::lower(&parse_source(source, path)?, options)
}

mod project;
pub use project::{ProjectSources, SourceOrigin};

pub fn analyze_project(
    path: &std::path::Path,
    source: String,
    options: CompileOptions,
) -> Result<(hir::Program, ProjectSources), String> {
    project::analyze(path, source, options)
}

fn parse_source(source: &str, path: &str) -> Result<rustpython_ast::Suite, Diagnostic> {
    verify_string_tokens(source)?;
    parsing::parse_suite(source, path).map_err(|error| {
        Diagnostic::new("SyntaxError", Span(error.offset.into()), error.to_string())
    })
}

fn verify_string_tokens(source: &str) -> Result<(), Diagnostic> {
    use rustpython_parser::{Mode, Tok, lexer};
    if !source
        .as_bytes()
        .windows(2)
        .any(|pair| matches!(pair, b"\\u" | b"\\U"))
    {
        return Ok(());
    }
    for token in lexer::lex(source, Mode::Module) {
        let Ok((
            Tok::String {
                kind,
                triple_quoted,
                ..
            },
            range,
        )) = token
        else {
            continue;
        };
        if kind.is_raw() || kind.is_any_bytes() || kind.is_any_fstring() {
            continue;
        }
        let quote_bytes = if triple_quoted { 3 } else { 1 };
        let start =
            u32::from(range.start()) as usize + u32::from(kind.prefix_len()) as usize + quote_bytes;
        let end = u32::from(range.end()) as usize - quote_bytes;
        let Some(data) = source.as_bytes().get(start..end) else {
            continue;
        };
        let mut cursor = 0;
        while cursor < data.len() {
            if data[cursor] != b'\\' {
                cursor += 1;
                continue;
            }
            let escape = cursor;
            cursor += 2;
            let count = match data.get(escape + 1) {
                Some(b'u') => 4,
                Some(b'U') => 8,
                _ => continue,
            };
            let Some(hex) = data.get(cursor..cursor + count) else {
                continue;
            };
            if let Ok(hex) = std::str::from_utf8(hex)
                && u32::from_str_radix(hex, 16).is_ok_and(|cp| (0xd800..=0xdfff).contains(&cp))
            {
                return Err(Diagnostic::new(
                    "E1631 SurrogateEscape",
                    Span((start + escape) as u32),
                    "native str literals require Unicode scalar values",
                ));
            }
        }
    }
    Ok(())
}
