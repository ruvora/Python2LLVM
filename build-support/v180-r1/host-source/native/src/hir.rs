//! Resolve Python bindings and effects before choosing machine instructions.
use crate::{
    CompileOptions, Diagnostic, DictValue, Language, ListElement, SemanticType as Ty, Span,
};
use rustpython_parser::ast::{self as py, Ranged};
use std::collections::{BTreeMap, BTreeSet};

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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LocalId(pub usize);

#[derive(Clone, Debug)]
pub struct Expression {
    pub ty: Ty,
    pub span: Span,
    pub kind: Expr,
}

#[derive(Clone, Debug)]
pub enum Expr {
    Constant(Constant),
    String(String),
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
        args: Vec<Expression>,
    },
    Record {
        class: usize,
        args: Vec<Expression>,
    },
    Field(Box<Expression>, usize),
    Aggregate(Vec<Expression>),
    Index(Box<Expression>, usize),
    Input,
    Print(Box<Expression>),
    Bridge {
        value: Box<Expression>,
        stale: bool,
    },
    Raise(Fault),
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
    },
    ForList {
        target: LocalId,
        list: Expression,
        body: Vec<Self>,
    },
    ForDict {
        target: LocalId,
        dict: Expression,
        body: Vec<Self>,
    },
    Break,
    Continue,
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
    params: Vec<Ty>,
    result: Ty,
}

struct Module {
    options: CompileOptions,
    signatures: BTreeMap<String, Signature>,
    records: Vec<Record>,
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

fn collect_bindings(body: &[py::Stmt], names: &mut BTreeSet<String>) {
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
            py::Stmt::For(stmt) => {
                target_names(&stmt.target, names);
                collect_bindings(&stmt.body, names);
                collect_bindings(&stmt.orelse, names);
            }
            py::Stmt::FunctionDef(def) => {
                names.insert(def.name.to_string());
            }
            py::Stmt::ClassDef(def) => {
                names.insert(def.name.to_string());
            }
            _ => {}
        }
    }
}

fn positional(args: &py::Arguments, node: &impl Ranged) -> Result<Vec<py::Arg>, Diagnostic> {
    if !args.kwonlyargs.is_empty()
        || args.vararg.is_some()
        || args.kwarg.is_some()
        || args
            .posonlyargs
            .iter()
            .chain(&args.args)
            .any(|arg| arg.default.is_some())
    {
        return Err(unsupported(
            node,
            "only fixed positional arguments without defaults are supported",
        ));
    }
    Ok(args
        .posonlyargs
        .iter()
        .chain(&args.args)
        .map(|arg| arg.def.clone())
        .collect())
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
    ) -> Result<(Vec<String>, Vec<Ty>, Ty), Diagnostic> {
        if !function.decorator_list.is_empty() || !function.type_params.is_empty() {
            return Err(unsupported(
                function,
                "decorators and type parameters are unsupported",
            ));
        }
        let mut names = Vec::new();
        let mut types = Vec::new();
        for arg in positional(&function.args, function)? {
            let annotation = arg.annotation.as_ref().ok_or_else(|| {
                unsupported(&arg, "parameter requires a supported type annotation")
            })?;
            if annotation_shadowed(annotation, bindings) {
                return Err(unsupported(
                    &**annotation,
                    "annotation refers to a rebound builtin",
                ));
            }
            types.push(self.annotation(annotation)?);
            names.push(arg.arg.to_string());
        }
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
        Ok((names, types, returns))
    }

    fn record(
        &self,
        class: &py::StmtClassDef,
        bindings: &BTreeSet<String>,
    ) -> Result<Record, Diagnostic> {
        if !class.bases.is_empty()
            || !class.keywords.is_empty()
            || !class.decorator_list.is_empty()
            || !class.type_params.is_empty()
        {
            return Err(unsupported(
                class,
                "a native record requires a closed class without bases or decorators",
            ));
        }
        let mut fields = Vec::new();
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
                _ => {
                    return Err(unsupported(
                        stmt,
                        "only annotated fields and one plain constructor are supported",
                    ));
                }
            }
        }
        let init =
            constructor.ok_or_else(|| unsupported(class, "missing native record constructor"))?;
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
        let args = positional(&init.args, init)?;
        let owner = args
            .first()
            .ok_or_else(|| unsupported(init, "constructor needs a receiver"))?;
        let params = args[1..]
            .iter()
            .map(|arg| {
                let annotation = arg
                    .annotation
                    .as_deref()
                    .ok_or_else(|| unsupported(arg, "constructor parameter requires a type"))?;
                let ty = self.annotation(annotation)?;
                if !record_parameter_type(&ty)
                    || annotation_shadowed(annotation, bindings)
                {
                    return Err(unsupported(
                        arg,
                        "constructor parameters must have supported exact field types",
                    ));
                }
                Ok(ty)
            })
            .collect::<Result<Vec<_>, Diagnostic>>()?;
        let mut initializers = Vec::new();
        let mut assigned = BTreeSet::new();
        for stmt in &init.body {
            let py::Stmt::Assign(assign) = stmt else {
                return Err(unsupported(stmt, "constructor may only initialize fields"));
            };
            let [py::Expr::Attribute(field)] = assign.targets.as_slice() else {
                return Err(unsupported(stmt, "expected one receiver field"));
            };
            if !matches!(&*field.value, py::Expr::Name(name) if name.id == owner.arg) {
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
                let index = args[1..]
                    .iter()
                    .position(|arg| arg.arg == value.id)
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
        Ok(Record {
            name: class.name.to_string(),
            fields,
            params,
            initializers,
        })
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
    locals: Vec<Ty>,
    result: Ty,
    loops: Vec<BTreeSet<LocalId>>,
    recurrent_records: Vec<(usize, Span)>,
    entry: bool,
    narrowed: std::cell::RefCell<BTreeMap<OptionalPlace, (usize, Ty)>>,
    next_optional_guard: usize,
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
            locals: Vec::new(),
            result,
            loops: Vec::new(),
            recurrent_records: Vec::new(),
            entry,
            narrowed: Default::default(),
            next_optional_guard: 0,
        }
    }

    fn slot(&mut self, name: &str, ty: &Ty, at: Span) -> Result<LocalId, Diagnostic> {
        if let Some(&id) = self.slots.get(name) {
            if &self.locals[id.0] != ty {
                return Err(mismatch(at, &self.locals[id.0], ty));
            }
            return Ok(id);
        }
        let id = LocalId(self.locals.len());
        self.locals.push(ty.clone());
        self.slots.insert(name.into(), id);
        Ok(id)
    }

    fn read_raw(&self, name: &py::ExprName) -> Result<Expression, Diagnostic> {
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

    fn call(&self, module: &Module, call: &py::ExprCall) -> Result<Expression, Diagnostic> {
        if let py::Expr::Attribute(method) = &*call.func {
            return self.list_method(module, call, method);
        }
        let py::Expr::Name(name) = &*call.func else {
            return Err(unsupported(call, "only direct calls are supported"));
        };
        let target = name.id.as_str();
        let at = span(call);
        if !call.keywords.is_empty() {
            return Err(unsupported(call, "keyword arguments are unsupported"));
        }
        if !self.entry && self.bindings.contains(target) {
            return Err(Diagnostic::new(
                "E1602 DynamicBinding",
                at,
                "a local value shadows the direct target",
            ));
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
            let class = module.records.iter().position(|class| class.name == target);
            let mut args = call
                .args
                .iter()
                .enumerate()
                .map(|(index, arg)| {
                    let expected = module
                        .signatures
                        .get(target)
                        .and_then(|sig| sig.params.get(index))
                        .or_else(|| class.and_then(|id| module.records[id].params.get(index))
                            .filter(|ty| ty.container_field_layout().is_some() || ty.optional_payload().is_some()));
                    self.expr_with_expected_type(module, arg, expected)
                })
                .collect::<Result<Vec<_>, _>>()?;
            if self.builtin(target) && target == "print" {
                if args.len() != 1 || !matches!(args[0].ty, Ty::Int | Ty::Bool | Ty::None | Ty::Str)
                {
                    return Err(unsupported(
                        call,
                        "print accepts one int, bool, str, or None",
                    ));
                }
                (Ty::None, Expr::Print(Box::new(args.remove(0))))
            } else if self.builtin(target) && target == "len" {
                match args.as_slice() {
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
                    "__pyrustc_bridge_roundtrip" | "__pyrustc_bridge_stale"
                )
            {
                check_args(at, &[Ty::Int], &args)?;
                (
                    Ty::Int,
                    Expr::Bridge {
                        value: Box::new(args.remove(0)),
                        stale: target.ends_with("stale"),
                    },
                )
            } else if let Some(function) = module.signatures.get(target) {
                check_args(at, &function.params, &args)?;
                self.forget_field_guards();
                (
                    function.result.clone(),
                    Expr::Call {
                        function: function.id,
                        args,
                    },
                )
            } else if let Some(class) = class {
                check_args(at, &module.records[class].params, &args)?;
                (Ty::Record(class), Expr::Record { class, args })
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
    ) -> Result<Expression, Diagnostic> {
        let list = self.expr(module, &method.value)?;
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
        Ok((body, live))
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
            py::Stmt::If(node) => {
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
            py::Stmt::For(node) if node.orelse.is_empty() => {
                self.narrowed.get_mut().clear();
                let py::Expr::Name(target) = &*node.target else {
                    return Err(unsupported(node, "for target must be a local name"));
                };
                if !matches!(&*node.iter, py::Expr::Call(call) if matches!(&*call.func, py::Expr::Name(name) if name.id.as_str() == "range"))
                {
                    let list = self.expr(module, &node.iter)?;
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
                    self.loops.push(self.initialized.clone());
                    self.initialized.insert(id);
                    let (body, _) = self.block(module, &node.body)?;
                    self.initialized = self.loops.pop().unwrap();
                    self.narrowed.get_mut().clear();
                    return Ok((
                        Some(if matches!(list.ty, Ty::Dict(_)) {
                            Statement::ForDict {
                                target: id,
                                dict: list,
                                body,
                            }
                        } else {
                            Statement::ForList {
                                target: id,
                                list,
                                body,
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
                self.loops.push(self.initialized.clone());
                self.initialized.insert(id);
                let (body, _) = self.block(module, &node.body)?;
                self.initialized = self.loops.pop().unwrap();
                self.narrowed.get_mut().clear();
                Statement::For {
                    target: id,
                    stop,
                    body,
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
                        "native str slice step must be 1, None, or a literal zero error",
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
                "string index requires an exact int or bool",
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
    if left != right {
        return Err(mismatch(at, left, right));
    }
    if op.comparison() && matches!(left, Ty::Int | Ty::Float | Ty::Bool | Ty::Str) {
        return Ok(Ty::Bool);
    }
    match (op, left) {
        (Binary::Add, Ty::Str) => Ok(Ty::Str),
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

pub fn lower(suite: &[py::Stmt], options: CompileOptions) -> Result<Program, Diagnostic> {
    let mut globals = BTreeSet::new();
    collect_bindings(suite, &mut globals);
    let mut writes = BTreeSet::new();
    for stmt in suite
        .iter()
        .filter(|stmt| !matches!(stmt, py::Stmt::FunctionDef(_) | py::Stmt::ClassDef(_)))
    {
        collect_bindings(std::slice::from_ref(stmt), &mut writes);
    }
    let mut module = Module {
        options,
        signatures: BTreeMap::new(),
        records: Vec::new(),
    };
    let mut entry = Body::new(BTreeSet::new(), globals.clone(), Ty::None, true);
    let mut entry_body = Vec::new();
    let mut functions = Vec::new();
    let mut defs = BTreeSet::new();
    for stmt in suite {
        match stmt {
            py::Stmt::FunctionDef(def) => {
                if writes.contains(def.name.as_str()) || !defs.insert(def.name.to_string()) {
                    return Err(unsupported(def, "module definitions cannot be rebound"));
                }
                let (names, params, result) = module.signature(def, &globals)?;
                let mut bindings = names.iter().cloned().collect();
                collect_bindings(&def.body, &mut bindings);
                let mut body = Body::new(bindings, globals.clone(), result.clone(), false);
                for (name, ty) in names.iter().zip(&params) {
                    if body.slots.contains_key(name) {
                        return Err(unsupported(def, "duplicate parameter"));
                    }
                    let id = body.slot(name, ty, span(def))?;
                    body.initialized.insert(id);
                }
                let (mut statements, live) = body.block(&module, &def.body)?;
                if live {
                    if result != Ty::None {
                        return Err(unsupported(
                            def,
                            "a typed function must return on every reachable path",
                        ));
                    }
                    statements.push(Statement::Return(constant(span(def), Constant::None)));
                }
                let id = functions.len();
                functions.push(Function {
                    name: def.name.to_string(),
                    params: params.clone(),
                    result: result.clone(),
                    locals: body.locals,
                    body: statements,
                    recurrent_records: body.recurrent_records,
                });
                module
                    .signatures
                    .insert(def.name.to_string(), Signature { id, params, result });
            }
            py::Stmt::ClassDef(class) => {
                if writes.contains(class.name.as_str()) || !defs.insert(class.name.to_string()) {
                    return Err(unsupported(class, "module definitions cannot be rebound"));
                }
                module.records.push(module.record(class, &globals)?);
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
