//! A small, explicitly selected Python subset compiled directly to Rust AST.
//! Values/calls use the dynamic native ABI; no Python source or bytecode executes
//! at runtime. Unsupported syntax is rejected before invoking rustc.
use crate::ast_builder as b;
use p::Ranged;
use rustc_ast::ast as r;
use rustc_span::{BytePos, Ident, Span, Symbol};
use rustpython_parser::ast as p;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
};

// RustPython's generated auxiliary visitors intentionally do not walk cases.
// Every source visitor in this backend must include these expressions/bodies.
macro_rules! walk_match_cases {
    () => {
        fn visit_match_case(&mut self, node: p::MatchCase) {
            self.visit_pattern(node.pattern);
            if let Some(guard) = node.guard {
                self.visit_expr(*guard);
            }
            for statement in node.body {
                self.visit_stmt(statement);
            }
        }
    };
}

mod annotations;
mod anyio_lazy_imports;
mod asyncs;
mod call_expansion;
mod classes;
mod closures;
mod owned_text;
mod comprehensions;
mod control;
mod deletion;
mod formatting;
mod frames;
mod future_annotations;
mod generators;
mod imports;
mod intrinsics;
mod literal_data;
mod operations;
mod owner_annotations;
mod patterns;
mod protected;
mod records;
mod semantic;
mod suspension;
mod suspension_analysis;
mod type_parameters;

const RT: &str = "pyrustc_web_compat_runtime";

#[derive(Clone, Debug)]
pub struct CompatProgram {
    pub source: String,
    pub filename: String,
    pub body: p::Suite,
    pub templates: Arc<crate::compat_parser::TemplatePlans>,
    pub graph: Option<Arc<crate::compat_imports::ModuleGraph>>,
}

impl CompatProgram {
    fn diagnostic(&self, node: &impl Ranged, message: &str) -> String {
        self.at(u32::from(node.start()), message)
    }
    fn at(&self, offset: u32, message: &str) -> String {
        let prefix = &self.source[..(offset as usize).min(self.source.len())];
        crate::frontend::Diagnostic {
            filename: self.filename.clone(),
            offset,
            line: prefix.bytes().filter(|byte| *byte == b'\n').count() + 1,
            column: prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1,
            message: format!("compat-native: {message}"),
        }
        .to_string()
    }
    fn validate_suite(&self, body: &[p::Stmt], function: bool, top: bool) -> Result<(), String> {
        for statement in body {
            match statement {
                p::Stmt::AsyncFunctionDef(node) => {
                    let suspension = suspension_analysis::body_suspension(&node.body);
                    if suspension.first_yield.is_some() {
                        if let Some(offset) = suspension.first_value_return {
                            return Err(self.at(offset, "'return' with value in async generator"));
                        }
                    }
                    self.validate_suite(
                        &[p::Stmt::FunctionDef(asyncs::async_function(node))],
                        function,
                        top,
                    )?;
                }
                p::Stmt::FunctionDef(node) => {
                    self.validate_function_type_parameters(node)?;
                    for decorator in &node.decorator_list {
                        self.validate_expr(decorator)?;
                    }
                    let mut names = BTreeSet::new();
                    for argument in node
                        .args
                        .posonlyargs
                        .iter()
                        .chain(&node.args.args)
                        .chain(&node.args.kwonlyargs)
                    {
                        if !names.insert(argument.def.arg.to_string()) {
                            return Err(self
                                .diagnostic(&argument.def, "parameters must have distinct names"));
                        }
                        if let Some(annotation) = &argument.def.annotation {
                            self.validate_signature_annotation(annotation)?;
                        }
                        if let Some(default) = &argument.default {
                            self.validate_expr(default)?;
                        }
                    }
                    for argument in [&node.args.vararg, &node.args.kwarg].into_iter().flatten() {
                        if !names.insert(argument.arg.to_string()) {
                            return Err(self.diagnostic(
                                &**argument,
                                "variadic parameters must have distinct names",
                            ));
                        }
                        if let Some(annotation) = &argument.annotation {
                            self.validate_signature_annotation(annotation)?;
                        }
                    }
                    if let Some(annotation) = &node.returns {
                        self.validate_signature_annotation(annotation)?;
                    }
                    self.validate_suite(&node.body, true, false)?;
                    if suspension_analysis::body_suspension(&node.body)
                        .first_yield
                        .is_some()
                    {
                        self.validate_resumable(node)?;
                    }
                }
                p::Stmt::ClassDef(node) => self.validate_class(node)?,
                p::Stmt::TypeAlias(node) => self.validate_type_alias(node)?,
                p::Stmt::Import(_) | p::Stmt::ImportFrom(_) if self.graph.is_some() => {
                    self.validate_import(statement, function)?
                }
                p::Stmt::Assign(node) => {
                    for target in &node.targets {
                        self.validate_target(target)?;
                    }
                    self.validate_expr(&node.value)?;
                }
                p::Stmt::AnnAssign(node) => {
                    self.validate_annotation_syntax(&node.annotation)?;
                    self.validate_target(&node.target)?;
                    if let Some(value) = &node.value {
                        self.validate_expr(value)?;
                    }
                    if !function && node.simple && !future_annotations::enabled(&self.body) {
                        self.validate_expr(&node.annotation)?;
                    }
                }
                p::Stmt::AugAssign(node) => {
                    self.validate_augmented(node)?;
                }
                p::Stmt::Return(node) if function => {
                    if let Some(value) = &node.value {
                        self.validate_expr(value)?;
                    }
                }
                p::Stmt::Expr(node) => self.validate_expr(&node.value)?,
                p::Stmt::If(node) => {
                    self.validate_expr(&node.test)?;
                    self.validate_suite(&node.body, function, top)?;
                    self.validate_suite(&node.orelse, function, top)?;
                }
                p::Stmt::Match(node) => self.validate_match(node, function, top)?,
                p::Stmt::Pass(_) => {}
                p::Stmt::Global(_) | p::Stmt::Nonlocal(_) => {}
                _ => self
                    .validate_control(statement, function, top)
                    .or_else(|| self.validate_protected(statement, function, top))
                    .unwrap_or_else(|| {
                        Err(self.diagnostic(
                            statement,
                            "this statement is not supported by the native AOT subset yet",
                        ))
                    })?,
            }
        }
        Ok(())
    }
    fn validate_expr(&self, expression: &p::Expr) -> Result<(), String> {
        if let Some(result) = self.validate_eager_comprehension(expression) {
            return result;
        }
        if let Some(plan) = self
            .templates
            .get(&crate::compat_parser::template_key(expression))
        {
            for interpolation in &plan.interpolations {
                self.validate_expr(&interpolation.value)?;
                if let Some(spec) = &interpolation.format_spec {
                    self.validate_expr(spec)?;
                }
            }
            return Ok(());
        }
        if matches!(expression, p::Expr::JoinedStr(_))
            && crate::compat_parser::template_prefix_at(&self.source, expression.start().into())
        {
            return Err(self.diagnostic(expression, "Template expression metadata is absent; it cannot execute through f-string lowering"));
        }
        match expression {
            p::Expr::Constant(value)
                if matches!(
                    value.value,
                    p::Constant::None
                        | p::Constant::Ellipsis
                        | p::Constant::Bool(_)
                        | p::Constant::Int(_)
                        | p::Constant::Float(_)
                        | p::Constant::Complex { .. }
                        | p::Constant::Str(_)
                        | p::Constant::Bytes(_)
                ) =>
            {
                Ok(())
            }
            p::Expr::Name(_) => Ok(()),
            p::Expr::Yield(node) => match &node.value {
                Some(value) => self.validate_expr(value),
                None => Ok(()),
            },
            p::Expr::YieldFrom(node) => self.validate_expr(&node.value),
            p::Expr::Await(node) => self.validate_expr(&node.value),
            p::Expr::GeneratorExp(node) => self.validate_generator_expression(node),
            p::Expr::Lambda(node) => self.validate_suite(
                &[p::Stmt::FunctionDef(closures::lambda_function(node))],
                false,
                true,
            ),
            p::Expr::Attribute(node) => self.validate_expr(&node.value),
            p::Expr::Call(node) => {
                self.validate_expr(&node.func)?;
                for argument in &node.args {
                    self.validate_expr(match argument {
                        p::Expr::Starred(star) => &star.value,
                        other => other,
                    })?;
                }
                for keyword in &node.keywords {
                    self.validate_expr(&keyword.value)?;
                }
                let mut keywords = BTreeSet::new();
                for keyword in &node.keywords {
                    if keyword
                        .arg
                        .as_ref()
                        .is_some_and(|name| !keywords.insert(name.as_str()))
                    {
                        return Err(self.diagnostic(&keyword.value, "duplicate keyword argument"));
                    }
                }
                Ok(())
            }
            p::Expr::BinOp(node) => {
                self.validate_expr(&node.left)?;
                self.validate_expr(&node.right)
            }
            p::Expr::UnaryOp(node) => self.validate_expr(&node.operand),
            p::Expr::List(node) => {
                for item in &node.elts {
                    self.validate_expr(match item {
                        p::Expr::Starred(node) => &node.value,
                        other => other,
                    })?;
                }
                Ok(())
            }
            p::Expr::Tuple(node) => {
                for item in &node.elts {
                    self.validate_expr(match item {
                        p::Expr::Starred(node) => &node.value,
                        other => other,
                    })?;
                }
                Ok(())
            }
            p::Expr::Set(node) => {
                for item in &node.elts {
                    self.validate_expr(match item {
                        p::Expr::Starred(node) => &node.value,
                        other => other,
                    })?;
                }
                Ok(())
            }
            p::Expr::Dict(node) => {
                for (key, value) in node.keys.iter().zip(&node.values) {
                    if let Some(key) = key {
                        self.validate_expr(key)?;
                    }
                    self.validate_expr(value)?;
                }
                Ok(())
            }
            _ => self
                .validate_formatted_expression(expression)
                .or_else(|| self.validate_extended_expression(expression))
                .unwrap_or_else(|| {
                    Err(self.diagnostic(
                        expression,
                        "this expression is not supported by the native AOT subset yet",
                    ))
                }),
        }
    }
}

pub fn parse(source: &str, filename: &str) -> Result<CompatProgram, String> {
    let parsed = crate::compat_parser::parse_suite(source, filename).map_err(|error| {
        let program = CompatProgram {
            source: source.into(),
            filename: filename.into(),
            body: vec![],
            templates: Default::default(),
            graph: None,
        };
        program.at(u32::from(error.offset), &format!("SyntaxError: {error}"))
    })?;
    let program = CompatProgram {
        source: source.into(),
        filename: filename.into(),
        body: parsed.body,
        templates: parsed.templates,
        graph: None,
    };
    crate::string_literals::validate(&program.body, source)
        .map_err(|(offset, message)| program.at(offset, &message))?;
    program.validate_control_contexts(&program.body)?;
    program.validate_futures(&program.body)?;
    program.validate_suite(&program.body, false, true)?;
    program.validate_lexical_scopes()?;
    Ok(program)
}

pub fn parse_project(
    entry: &Path,
    inventory: Option<&crate::package_sources::SourceInventory>,
) -> Result<CompatProgram, String> {
    parse_project_with_modules(entry, inventory, &[])
}

pub fn parse_project_with_modules(
    entry: &Path,
    inventory: Option<&crate::package_sources::SourceInventory>,
    modules: &[String],
) -> Result<CompatProgram, String> {
    parse_graph(
        crate::compat_imports::load_project_with_modules(entry, inventory, Default::default(), modules).map_err(|errors| {
            errors
                .into_iter()
                .map(|error| error.to_string())
                .collect::<Vec<_>>()
                .join("\n")
        })?,
    )
}

pub fn parse_console_project(
    root: &Path,
    module: &str,
    callable: &str,
    inventory: Option<&crate::package_sources::SourceInventory>,
    modules: &[String],
) -> Result<CompatProgram, String> {
    let graph = crate::compat_imports::load_console_project(root, module, callable, inventory, modules)
        .map_err(|errors| errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))?;
    parse_graph(graph)
}

pub fn parse_graph(graph: crate::compat_imports::ModuleGraph) -> Result<CompatProgram, String> {
    let graph = Arc::new(graph);
    let entry = graph
        .modules
        .get(graph.entry)
        .ok_or("native graph entry is missing")?;
    if graph
        .modules
        .iter()
        .enumerate()
        .any(|(index, module)| index != module.id)
    {
        return Err("native module graph IDs are inconsistent".into());
    }
    let program = CompatProgram {
        source: entry.source.clone(),
        filename: entry.path.to_string_lossy().into_owned(),
        body: entry.body.clone(),
        templates: entry.templates.clone(),
        graph: Some(graph.clone()),
    };
    for module in &graph.modules {
        let view = CompatProgram {
            source: module.source.clone(),
            filename: module.path.to_string_lossy().into_owned(),
            body: module.body.clone(),
            templates: module.templates.clone(),
            graph: Some(graph.clone()),
        };
        crate::string_literals::validate(&module.body, &module.source)
            .map_err(|(offset, message)| view.at(offset, &message))?;
        view.validate_control_contexts(&module.body)?;
        view.validate_futures(&module.body)?;
        view.validate_suite(&module.body, false, true)?;
        view.validate_lexical_suite(
            &module.body,
            &Scope {
                future_annotations: future_annotations::enabled(&module.body),
                ..Default::default()
            },
        )?;
    }
    Ok(program)
}

fn path(name: &str) -> String {
    format!("{RT}::{name}")
}
fn field(value: Box<r::Expr>, name: &str, span: Span) -> Box<r::Expr> {
    b::expr(
        r::ExprKind::Field(value, Ident::new(Symbol::intern(name), span)),
        span,
    )
}
fn vector(values: Vec<Box<r::Expr>>, span: Span) -> Box<r::Expr> {
    if values.len()>128 {
        let capacity=b::expr(r::ExprKind::Cast(b::lit_int(values.len() as i64,span),b::ty_path("usize",vec![],span)),span);
        let mut statements=vec![b::binding("compat_literal_values",None,Some(b::call("Vec::with_capacity",vec![capacity],span)),span)];
        for value in values {statements.push(b::stmt(b::method(b::name("compat_literal_values",span),"push",vec![value],span),span));}
        return b::block_expr(statements,Some(b::name("compat_literal_values",span)),span);
    }
    b::call(
        "Vec::from",
        vec![b::expr(r::ExprKind::Array(values.into()), span)],
        span,
    )
}
fn structure(name: &str, values: Vec<(&str, Box<r::Expr>)>, span: Span) -> Box<r::Expr> {
    struct_expression(&path(name), values, span)
}
fn struct_expression(name: &str, values: Vec<(&str, Box<r::Expr>)>, span: Span) -> Box<r::Expr> {
    b::expr(
        r::ExprKind::Struct(Box::new(r::StructExpr {
            qself: None,
            path: b::path(name, span),
            fields: values
                .into_iter()
                .map(|(name, expr)| r::ExprField {
                    attrs: Default::default(),
                    id: r::DUMMY_NODE_ID,
                    span,
                    ident: Ident::new(Symbol::intern(name), span),
                    expr,
                    is_shorthand: false,
                    is_placeholder: false,
                })
                .collect(),
            rest: r::StructRest::None,
        })),
        span,
    )
}
fn text(value: &str, span: Span) -> Box<r::Expr> {
    b::method(b::lit_str(value, span), "to_owned", vec![], span)
}
fn object(value: Box<r::Expr>, span: Span) -> Box<r::Expr> {
    b::call(&path("Value::Object"), vec![value], span)
}
fn none(span: Span) -> Box<r::Expr> {
    b::name(&path("Value::None"), span)
}
fn result(value: Box<r::Expr>, span: Span) -> Box<r::Expr> {
    b::call("Ok", vec![value], span)
}

#[derive(Default, Clone)]
struct Scope {
    locals: BTreeSet<String>,
    frame_slots: Arc<BTreeMap<String, u32>>,
    function: bool,
    class_body: bool,
    class_name: Option<String>,
    qualname: String,
    globals: BTreeSet<String>,
    nonlocals: BTreeSet<String>,
    freevars: BTreeSet<String>,
    cellvars: BTreeSet<String>,
    visible: BTreeSet<String>,
    annotation_qualifier: bool,
    class_annotation: bool,
    annotation_ids: BTreeMap<u32, u32>,
    future_annotations: bool,
    annotation_templates: Arc<crate::compat_parser::TemplatePlans>,
    inside_function: bool,
    type_parameters: BTreeSet<String>,
    comprehension_owner: Option<comprehensions::BindingOwner>,
}
impl Scope {
    fn local_slot(&self, mangled: &str) -> Option<u32> {
        if !self.locals.contains(mangled) {
            return None;
        }
        self.frame_slots.get(mangled).copied()
    }
    fn mangle(&self, name: &str) -> String {
        if name.starts_with("__") && !name.ends_with("__") && !name.contains('.') {
            if let Some(class) = &self.class_name {
                let class = class.trim_start_matches('_');
                if !class.is_empty() {
                    return format!("_{class}{name}");
                }
            }
        }
        name.to_owned()
    }
    fn qualify(&self, name: &str) -> String {
        if self.qualname.is_empty() {
            name.to_owned()
        } else {
            format!(
                "{}{}{name}",
                self.qualname,
                if self.function && !self.annotation_qualifier {
                    ".<locals>."
                } else {
                    "."
                }
            )
        }
    }
}
fn local_names(body: &[p::Stmt], names: &mut BTreeSet<String>) {
    for statement in body {
        match statement {
            p::Stmt::AnnAssign(node) => control::target_binding_names(&node.target, names),
            p::Stmt::FunctionDef(node) => {
                names.insert(node.name.to_string());
            }
            p::Stmt::AsyncFunctionDef(node) => {
                names.insert(node.name.to_string());
            }
            p::Stmt::ClassDef(node) => {
                names.insert(node.name.to_string());
            }
            p::Stmt::Assign(node) => {
                for target in &node.targets {
                    control::target_binding_names(target, names);
                }
            }
            p::Stmt::AugAssign(node) => {
                if let p::Expr::Name(name) = &*node.target {
                    names.insert(name.id.to_string());
                }
            }
            p::Stmt::If(node) => {
                local_names(&node.body, names);
                local_names(&node.orelse, names);
            }
            p::Stmt::For(node) => {
                control::target_binding_names(&node.target, names);
                local_names(&node.body, names);
                local_names(&node.orelse, names);
            }
            p::Stmt::While(node) => {
                local_names(&node.body, names);
                local_names(&node.orelse, names);
            }
            p::Stmt::Match(node) => {
                for case in &node.cases {
                    let mut bound = Vec::new();
                    patterns::binding_names(&case.pattern, &mut bound);
                    names.extend(bound);
                    local_names(&case.body, names);
                }
            }
            p::Stmt::Try(node) => {
                local_names(&node.body, names);
                local_names(&node.orelse, names);
                local_names(&node.finalbody, names);
                for handler in &node.handlers {
                    let p::ExceptHandler::ExceptHandler(handler) = handler;
                    if let Some(name) = &handler.name {
                        names.insert(name.to_string());
                    }
                    local_names(&handler.body, names);
                }
            }
            p::Stmt::TryStar(node) => {
                local_names(&node.body, names);
                local_names(&node.orelse, names);
                local_names(&node.finalbody, names);
                for handler in &node.handlers {
                    let p::ExceptHandler::ExceptHandler(handler) = handler;
                    if let Some(name) = &handler.name {
                        names.insert(name.to_string());
                    }
                    local_names(&handler.body, names);
                }
            }
            p::Stmt::With(node) => {
                for item in &node.items {
                    if let Some(target) = &item.optional_vars {
                        control::target_binding_names(target, names);
                    }
                }
                local_names(&node.body, names);
            }
            p::Stmt::Import(node) => {
                for alias in &node.names {
                    names.insert(alias.asname.as_ref().map_or_else(
                        || alias.name.split('.').next().unwrap().to_owned(),
                        ToString::to_string,
                    ));
                }
            }
            p::Stmt::ImportFrom(node) => {
                for alias in &node.names {
                    if alias.name.as_str() != "*" {
                        names.insert(alias.asname.as_ref().unwrap_or(&alias.name).to_string());
                    }
                }
            }
            _ => {}
        }
    }
}

struct Generator {
    templates: Arc<crate::compat_parser::TemplatePlans>,
    base: BytePos,
    next: usize,
    loop_stack: Vec<String>,
    protected_loop_depths: Vec<usize>,
    emitted_lambdas: BTreeSet<u32>,
    emitted_generators: BTreeSet<u32>,
    pending_generators: Vec<Box<r::Item>>,
    module_id: usize,
    pinned_collections: bool,
    pinned_dataclasses: bool,
    pinned_typing: bool,
    pinned_typing_inspection: bool,
    import_sites: BTreeMap<u32, crate::compat_imports::ImportKind>,
    graph: Option<Arc<crate::compat_imports::ModuleGraph>>,
    owned_text: Option<owned_text::Module>,
    semantic_functions: crate::semantic_ir::Module,
    native_integer_functions: BTreeSet<String>,
    native_integer_regions: Vec<Box<r::Item>>,
    record_functions: crate::semantic_ir::records::RecordModule,
    native_record_functions: BTreeSet<String>,
    native_record_layouts: BTreeSet<String>,
    native_record_entries: Vec<Box<r::Item>>,
    filename: String,
    source: Arc<str>,
    line_starts: Vec<u32>,
    crlf_positions: Vec<u32>,
    bom_len: u32,
}
impl Generator {
    fn frame_locals(&self, scope: &Scope, extra: Option<&str>, span: Span) -> Box<r::Expr> {
        let slot = |name: &str, captured| b::expr(
            r::ExprKind::Tup(vec![text(name, span), b::lit_bool(captured, span)].into()), span,
        );
        let mut slots: Vec<_> = scope.locals.iter()
            .map(|name| slot(&scope.mangle(name), scope.cellvars.contains(name)))
            .collect();
        if let Some(name) = extra {
            slots.push(slot(name, false));
        }
        b::try_expr(b::method(b::name("heap", span), "locals_storage_layout", vec![vector(slots, span)], span), span)
    }

    fn symbol(&self, kind: &str, offset: u32) -> String {
        format!("compat_{kind}_{}_{offset}", self.module_id)
    }
    fn metadata_module(&self, span: Span) -> Box<r::Expr> {
        let value = b::method(
            b::try_expr(
                b::method(
                    b::name("heap", span),
                    "get_attr",
                    vec![b::name("globals", span), b::lit_str("__name__", span)],
                    span,
                ),
                span,
            ),
            "unwrap_or",
            vec![none(span)],
            span,
        );
        let name = "compat_definition_module";
        let unicode = Box::new(r::Pat {
            id: r::DUMMY_NODE_ID,
            span,
            kind: r::PatKind::TupleStruct(
                None,
                b::path(&path("Value::Unicode"), span),
                vec![*b::pattern(name, false, span)].into(),
            ),
        });
        let wildcard = Box::new(r::Pat {
            id: r::DUMMY_NODE_ID,
            span,
            kind: r::PatKind::Wild,
        });
        let arm = |pat, body| r::Arm {
            attrs: Default::default(),
            pat,
            guard: None,
            body: Some(body),
            span,
            id: r::DUMMY_NODE_ID,
            is_placeholder: false,
        };
        // The typed SDK label is a string; Python's arbitrary __module__ value
        // is retained separately by function_with_globals and the class dict.
        b::expr(
            r::ExprKind::Match(
                value,
                vec![
                    arm(
                        unicode,
                        b::method(b::name(name, span), "to_string", vec![], span),
                    ),
                    arm(wildcard, b::call("String::new", vec![], span)),
                ]
                .into(),
                r::MatchKind::Prefix,
            ),
            span,
        )
    }
    fn span(&self, node: &impl Ranged) -> Span {
        Span::with_root_ctxt(
            self.base + BytePos(self.rust_offset(node.start().into())),
            self.base + BytePos(self.rust_offset(node.end().into())),
        )
    }
    fn temporary(&mut self) -> String {
        let name = format!("compat_tmp_{}", self.next);
        self.next += 1;
        name
    }
    fn heap_ref(&self, span: Span) -> Box<r::Expr> {
        b::borrow(b::name("heap", span), span)
    }
    fn rooted(&mut self, value: Box<r::Expr>, statements: &mut Vec<r::Stmt>, span: Span) -> String {
        let name = self.temporary();
        statements.push(b::binding(&name, None, Some(value), span));
        let root = self.temporary();
        statements.push(b::binding(
            &root,
            None,
            Some(b::try_expr(
                b::method(
                    b::name("heap", span),
                    "root_object",
                    vec![b::borrow(b::name(&name, span), span)],
                    span,
                ),
                span,
            )),
            span,
        ));
        name
    }
    fn load(&self, name: &str, scope: &Scope, span: Span) -> Box<r::Expr> {
        if scope.class_body
            && scope.freevars.contains(&scope.mangle(name))
            && !scope.locals.contains(&scope.mangle(name))
            && !scope.globals.contains(&scope.mangle(name))
        {
            return b::try_expr(
                b::method(
                    b::name("heap", span),
                    "source_load_class_lexical",
                    vec![
                        b::name("namespace", span),
                        b::name("locals", span),
                        b::lit_str(&scope.mangle(name), span),
                    ],
                    span,
                ),
                span,
            );
        }
        if scope.class_annotation && !scope.locals.contains(&scope.mangle(name)) {
            return self.class_annotation_load(name, scope, span);
        }
        if let Some(value) = self.lexical_lookup(name, scope, span) {
            return value;
        }
        let local = false;
        let explicit_global = scope.globals.contains(&scope.mangle(name));
        let name = scope.mangle(name);
        if !local {
            let mut arguments = vec![b::name("globals", span)];
            let method = if !scope.function && !scope.class_body {
                arguments.push(b::method(
                    b::name("module_builtins_snapshot", span),
                    "clone",
                    vec![],
                    span,
                ));
                "source_load_global_with_builtins"
            } else {
                "source_load_global"
            };
            arguments.push(b::lit_str(&name, span));
            let global = b::try_expr(
                b::method(b::name("heap", span), method, arguments, span),
                span,
            );
            if !scope.class_body || explicit_global {
                return global;
            }
            let namespace = b::try_expr(
                b::method(
                    b::name("heap", span),
                    "class_namespace_load",
                    vec![b::name("namespace", span), b::lit_str(&name, span)],
                    span,
                ),
                span,
            );
            let selected = "compat_class_lookup";
            return b::block_expr(
                vec![b::binding(selected, None, Some(namespace), span)],
                Some(b::expr(
                    r::ExprKind::If(
                        b::method(b::name(selected, span), "is_some", vec![], span),
                        b::block(
                            vec![r::Stmt {
                                id: r::DUMMY_NODE_ID,
                                span,
                                kind: r::StmtKind::Expr(b::method(
                                    b::name(selected, span),
                                    "expect",
                                    vec![b::lit_str("existing class name", span)],
                                    span,
                                )),
                            }],
                            span,
                        ),
                        Some(b::block_expr(vec![], Some(global), span)),
                    ),
                    span,
                )),
                span,
            );
        }
        let message = if local {
            format!("local variable '{name}' referenced before assignment")
        } else {
            format!("name '{name}' is not defined")
        };
        let error = b::call(
            &path(if local {
                "RuntimeError::UnboundLocalError"
            } else {
                "RuntimeError::NameError"
            }),
            vec![text(&message, span)],
            span,
        );
        let lookup = b::try_expr(
            b::method(
                b::name("heap", span),
                "get_attr",
                vec![
                    b::name(if local { "locals" } else { "globals" }, span),
                    b::lit_str(&name, span),
                ],
                span,
            ),
            span,
        );
        let lookup = if scope.class_body {
            let namespace = b::try_expr(
                b::method(
                    b::name("heap", span),
                    "class_namespace_load",
                    vec![b::name("namespace", span), b::lit_str(&name, span)],
                    span,
                ),
                span,
            );
            // LOAD_NAME only consults globals after a namespace miss. Besides
            // lookup order, avoid needlessly pinning an unrelated global value.
            let selected = "compat_class_lookup";
            b::block_expr(
                vec![b::binding(selected, None, Some(namespace), span)],
                Some(b::expr(
                    r::ExprKind::If(
                        b::method(b::name(selected, span), "is_some", vec![], span),
                        b::block(
                            vec![r::Stmt {
                                id: r::DUMMY_NODE_ID,
                                span,
                                kind: r::StmtKind::Expr(b::name(selected, span)),
                            }],
                            span,
                        ),
                        Some(b::block_expr(vec![], Some(lookup), span)),
                    ),
                    span,
                )),
                span,
            )
        } else {
            lookup
        };
        b::try_expr(b::method(lookup, "ok_or", vec![error], span), span)
    }
    fn store(&self, name: &str, value: Box<r::Expr>, scope: &Scope, span: Span) -> r::Stmt {
        if scope.class_body && scope.nonlocals.contains(&scope.mangle(name)) {
            return b::stmt(
                b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "locals_set_free",
                        vec![
                            b::name("locals", span),
                            b::lit_str(&scope.mangle(name), span),
                            value,
                        ],
                        span,
                    ),
                    span,
                ),
                span,
            );
        }
        let explicit_global = scope.globals.contains(&scope.mangle(name));
        if scope.function && !scope.globals.contains(&scope.mangle(name)) {
            let mangled = scope.mangle(name);
            if let Some(index) = scope.local_slot(&mangled) {
                return b::stmt(
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "source_store_local_slot",
                            vec![b::name("locals", span), frames::unsigned(index, span), value],
                            span,
                        ),
                        span,
                    ),
                    span,
                );
            }
            if scope.freevars.contains(&scope.mangle(name))
                && !scope.locals.contains(&scope.mangle(name))
            {
                return b::stmt(
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "locals_set_free",
                            vec![
                                b::name("locals", span),
                                b::lit_str(&scope.mangle(name), span),
                                value,
                            ],
                            span,
                        ),
                        span,
                    ),
                    span,
                );
            }
            return b::stmt(
                b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "locals_set",
                        vec![
                            b::name("locals", span),
                            b::call(
                                &path("Value::from"),
                                vec![b::lit_str(&scope.mangle(name), span)],
                                span,
                            ),
                            value,
                        ],
                        span,
                    ),
                    span,
                ),
                span,
            );
        }
        let name = scope.mangle(name);
        if scope.class_body && !explicit_global {
            return b::stmt(
                b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "class_namespace_store",
                        vec![
                            b::name("namespace", span),
                            b::lit_str(&name, span),
                            value,
                        ],
                        span,
                    ),
                    span,
                ),
                span,
            );
        }
        b::stmt(
            b::try_expr(
                b::method(
                    b::name("heap", span),
                    "source_store_global",
                    vec![b::name("globals", span), b::lit_str(&name, span), value],
                    span,
                ),
                span,
            ),
            span,
        )
    }
    /// The pinned collections source constructs one fixed lambda body using
    /// already validated field names. Emit its native constructor call there.
    fn namedtuple_constructor(&mut self, scope: &Scope, span: Span) -> Box<r::Expr> {
        let mut statements = Vec::new();
        let mut arguments = vec![b::name("globals", span)];
        for name in ["code", "namespace", "field_names"] {
            let value = self.load(name, scope, span);
            let rooted = self.rooted(value, &mut statements, span);
            arguments.push(b::name(&rooted, span));
        }
        let constructor = b::try_expr(
            b::method(b::name("heap", span), "source_eval_namedtuple", arguments, span),
            span,
        );
        b::block_expr(statements, Some(constructor), span)
    }

    /// Lower the function factory call in the pinned dataclasses source.
    fn dataclass_functions(
        &mut self,
        node: &p::ExprCall,
        scope: &Scope,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let mut statements = Vec::new();
        let mut arguments = Vec::with_capacity(5);
        for name in ["self", "cls"] {
            let value = self.load(name, scope, span);
            let rooted = self.rooted(value, &mut statements, span);
            arguments.push(b::name(&rooted, span));
        }
        for argument in &node.args {
            let value = self.expression(argument, scope)?;
            let rooted = self.rooted(value, &mut statements, self.span(argument));
            arguments.push(b::name(&rooted, span));
        }
        let factory = b::try_expr(
            b::method(
                b::name("heap", span),
                "source_exec_dataclass_functions",
                arguments,
                span,
            ),
            span,
        );
        Ok(b::block_expr(statements, Some(factory), span))
    }

    fn typing_inspection_check(
        &mut self,
        node: &p::ExprCall,
        scope: &Scope,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let mut statements = Vec::new();
        let mut arguments = vec![b::name("globals", span)];
        for argument in &node.args {
            let value = self.expression(argument, scope)?;
            let rooted = self.rooted(value, &mut statements, self.span(argument));
            arguments.push(b::name(&rooted, span));
        }
        let check = b::try_expr(
            b::method(b::name("heap", span), "source_exec_typing_inspection", arguments, span),
            span,
        );
        Ok(b::block_expr(statements, Some(check), span))
    }

    fn expression(&mut self, expression: &p::Expr, scope: &Scope) -> Result<Box<r::Expr>, String> {
        if let Some(value)=self.literal_data_expression(expression)? {return Ok(value);}
        if let Some(value) = self.eager_comprehension(expression, scope)? {
            return Ok(value);
        }
        if let Some(template) = self.template_expression(expression, scope)? {
            return Ok(template);
        }
        let span = self.span(expression);
        Ok(match expression {
            p::Expr::Await(node) => self.await_expression(node, scope)?,
            p::Expr::GeneratorExp(node) => self.generator_expression(node, scope)?,
            p::Expr::Constant(node) => match &node.value {
                p::Constant::None => none(span),
                p::Constant::Ellipsis => b::call(
                    &path("Value::Object"),
                    vec![b::try_expr(
                        b::method(b::name("heap", span), "ellipsis", vec![], span),
                        span,
                    )],
                    span,
                ),
                p::Constant::Bool(value) => {
                    b::call(&path("Value::Bool"), vec![b::lit_bool(*value, span)], span)
                }
                p::Constant::Int(value) => b::call(
                    &path("Value::Int"),
                    vec![b::method(
                        b::method(b::lit_str(&value.to_string(), span), "parse", vec![], span),
                        "expect",
                        vec![b::lit_str("validated Python integer literal", span)],
                        span,
                    )],
                    span,
                ),
                p::Constant::Float(value) => b::call(
                    &path("Value::Float"),
                    vec![b::lit_float(*value, span)],
                    span,
                ),
                p::Constant::Complex { real, imag } => b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "complex",
                        vec![b::lit_float(*real, span), b::lit_float(*imag, span)],
                        span,
                    ),
                    span,
                ),
                p::Constant::Str(value) => {
                    b::call(&path("Value::from"), vec![b::lit_str(value, span)], span)
                }
                p::Constant::Bytes(value) => {
                    let values = value
                        .iter()
                        .map(|value| {
                            b::expr(
                                r::ExprKind::Cast(
                                    b::lit_int(i64::from(*value), span),
                                    b::ty_path("u8", vec![], span),
                                ),
                                span,
                            )
                        })
                        .collect();
                    b::call(&path("Value::from"), vec![vector(values, span)], span)
                }
                _ => unreachable!("validated literal"),
            },
            p::Expr::Name(node) => {
                if let Some(value) = suspension::operand_expression(self, node.id.as_str(), span) {
                    value
                } else {
                    self.load(node.id.as_str(), scope, span)
                }
            },
            p::Expr::Lambda(node) => b::block_expr(
                self.function_definition(&closures::lambda_function(node), scope, false)?,
                None,
                span,
            ),
            p::Expr::Attribute(node) => {
                let mut statements = Vec::new();
                let receiver = self.expression(&node.value, scope)?;
                let receiver = self.rooted(receiver, &mut statements, span);
                let attribute = self.temporary();
                let value = b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "get_attribute",
                        vec![
                            b::name(&receiver, span),
                            b::lit_str(&scope.mangle(node.attr.as_str()), span),
                        ],
                        span,
                    ),
                    span,
                );
                statements.push(b::binding(&attribute, None, Some(value), span));
                b::block_expr(
                    statements,
                    Some(b::try_expr(
                        b::method(b::name(&attribute, span), "get", vec![], span),
                        span,
                    )),
                    span,
                )
            }
            p::Expr::Call(node)
                if node
                    .args
                    .iter()
                    .any(|value| matches!(value, p::Expr::Starred(_)))
                    || node.keywords.iter().any(|keyword| keyword.arg.is_none()) =>
            {
                self.expanded_call(node, scope)?
            }
            p::Expr::Call(node) => {
                if let Some(value) = self.exact_string_method_expression(node, scope)? {
                    return Ok(value);
                }
                if self.pinned_collections && scope.qualname == "namedtuple"
                    && matches!(&*node.func, p::Expr::Name(name) if name.id.as_str() == "eval")
                    && node.keywords.is_empty()
                    && matches!(&node.args[..], [p::Expr::Name(code), p::Expr::Name(namespace)]
                        if code.id.as_str() == "code" && namespace.id.as_str() == "namespace")
                {
                    return Ok(self.namedtuple_constructor(scope, span));
                }
                if self.pinned_dataclasses
                    && scope.function
                    && scope.qualname == "_FuncBuilder.add_fns_to_class"
                    && matches!(&*node.func, p::Expr::Name(name) if name.id.as_str() == "exec")
                    && node.keywords.is_empty()
                    && matches!(&node.args[..],
                        [p::Expr::Name(txt), p::Expr::Attribute(globals), p::Expr::Name(ns)]
                        if txt.id.as_str() == "txt"
                            && globals.attr.as_str() == "globals"
                            && matches!(&*globals.value,
                                p::Expr::Name(receiver) if receiver.id.as_str() == "self")
                            && ns.id.as_str() == "ns")
                {
                    return self.dataclass_functions(node, scope, span);
                }
                if self.pinned_typing_inspection
                    && scope.function
                    && matches!(scope.qualname.as_str(),
                        "_compile_identity_check_function" | "_compile_isinstance_check_function")
                    && matches!(&*node.func, p::Expr::Name(name) if name.id.as_str() == "exec")
                    && node.keywords.is_empty()
                    && matches!(&node.args[..], [p::Expr::Name(code), p::Expr::Name(globals), p::Expr::Name(locals)]
                        if code.id.as_str() == "func_code"
                            && globals.id.as_str() == "globals_"
                            && locals.id.as_str() == "locals_")
                {
                    return self.typing_inspection_check(node, scope, span);
                }
                if let Some(value) = self.source_intrinsic_call(node, scope)? {
                    return Ok(value);
                }
                let mut statements = Vec::new();
                let value = self.expression(&node.func, scope)?;
                let callee = self.rooted(value, &mut statements, span);
                let arguments = self.temporary();
                statements.push(b::binding(
                    &arguments,
                    None,
                    Some(b::call(&path("CallArgs::default"), vec![], span)),
                    span,
                ));
                for argument in &node.args {
                    let value = self.expression(argument, scope)?;
                    let name = self.rooted(value, &mut statements, self.span(argument));
                    statements.push(b::stmt(
                        b::method(
                            b::name(&arguments, span),
                            "positional",
                            vec![b::name(&name, span)],
                            span,
                        ),
                        span,
                    ));
                }
                for keyword in &node.keywords {
                    let value = self.expression(&keyword.value, scope)?;
                    let name = self.rooted(value, &mut statements, self.span(&keyword.value));
                    statements.push(b::stmt(
                        b::method(
                            b::name(&arguments, span),
                            "keyword",
                            vec![
                                b::lit_str(keyword.arg.as_ref().unwrap().as_str(), span),
                                b::name(&name, span),
                            ],
                            span,
                        ),
                        span,
                    ));
                }
                let returned = self.temporary();
                statements.push(b::binding(
                    &returned,
                    None,
                    Some(b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "call_value",
                            vec![b::name(&callee, span), b::name(&arguments, span)],
                            span,
                        ),
                        span,
                    )),
                    span,
                ));
                b::block_expr(
                    statements,
                    Some(b::try_expr(
                        b::method(b::name(&returned, span), "get", vec![], span),
                        span,
                    )),
                    span,
                )
            }
            p::Expr::BinOp(node) => self.binary_expression(node, scope)?,
            p::Expr::UnaryOp(node) => self.unary_expression(node, scope)?,
            p::Expr::List(node) => self.sequence(&node.elts, "list", scope, span)?,
            p::Expr::Tuple(node) => self.sequence(&node.elts, "tuple", scope, span)?,
            p::Expr::Set(node) => self.sequence(&node.elts, "set_from_values", scope, span)?,
            p::Expr::Dict(node) => self.dictionary_expression(node, scope)?,
            _ => {
                if let Some(formatted) = self.formatted_expression(expression, scope)? {
                    formatted
                } else {
                    self.extended_expression(expression, scope)?
                        .expect("validated expression")
                }
            }
        })
    }
    fn sequence(
        &mut self,
        values: &[p::Expr],
        method: &str,
        scope: &Scope,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        if values
            .iter()
            .any(|value| matches!(value, p::Expr::Starred(_)))
        {
            return self.expanded_sequence(values, method, scope, span);
        }
        let mut statements = Vec::new();
        let mut items = Vec::new();
        for value in values {
            let expression = self.expression(value, scope)?;
            let name = self.rooted(expression, &mut statements, self.span(value));
            items.push(b::name(&name, span));
        }
        Ok(b::block_expr(
            statements,
            Some(object(
                b::try_expr(
                    b::method(
                        b::name("heap", span),
                        method,
                        vec![vector(items, span)],
                        span,
                    ),
                    span,
                ),
                span,
            )),
            span,
        ))
    }
    fn statements(&mut self, body: &[p::Stmt], scope: &Scope) -> Result<Vec<r::Stmt>, String> {
        let mut statements = Vec::new();
        for statement in body {
            let span = self.span(statement);
            statements.push(self.frame_line(statement));
            match statement {
                p::Stmt::Assign(node) => {
                    let expression = self.expression(&node.value, scope)?;
                    let value = self.rooted(expression, &mut statements, span);
                    for target in &node.targets {
                        statements.extend(self.assign_target(
                            target,
                            b::method(b::name(&value, span), "clone", vec![], span),
                            scope,
                        )?);
                    }
                }
                p::Stmt::AugAssign(node) => {
                    statements.extend(self.augmented_statement(node, scope)?)
                }
                p::Stmt::Expr(node) => {
                    let value = match &*node.value {
                        p::Expr::Attribute(attribute) if self.pinned_typing
                            && scope.function && scope.qualname == "_make_forward_ref"
                            && attribute.attr.as_str() == "__forward_code__"
                            && matches!(&*attribute.value, p::Expr::Name(receiver) if receiver.id.as_str() == "forward_ref") => {
                            let mut prelude = Vec::new();
                            let receiver = self.expression(&attribute.value, scope)?;
                            let receiver = self.rooted(receiver, &mut prelude, span);
                            let validation = b::try_expr(b::method(b::name("heap", span), "source_validate_typing_forward_ref", vec![b::name(&receiver, span)], span), span);
                            b::block_expr(prelude, Some(validation), span)
                        }
                        _ => self.expression(&node.value, scope)?,
                    };
                    statements.push(b::stmt(value, span));
                }
                p::Stmt::Return(node) => {
                    let value = match &node.value {
                        Some(value) => self.semantic_return_expression(value, scope)?,
                        None => none(span),
                    };
                    statements.push(b::stmt(
                        b::expr(r::ExprKind::Ret(Some(result(value, span))), span),
                        span,
                    ));
                }
                p::Stmt::If(node) => {
                    let truth = self.condition(&node.test, scope)?;
                    let yes = b::block(self.statements(&node.body, scope)?, span);
                    let no = (!node.orelse.is_empty())
                        .then(|| {
                            self.statements(&node.orelse, scope)
                                .map(|body| b::block_expr(body, None, span))
                        })
                        .transpose()?;
                    statements.push(b::stmt(
                        b::expr(r::ExprKind::If(truth, yes, no), span),
                        span,
                    ));
                }
                p::Stmt::FunctionDef(node) => statements.extend(self.definition(node, scope)?),
                p::Stmt::Match(node) => statements.extend(self.match_statement(node, scope)?),
                p::Stmt::AsyncFunctionDef(node) => {
                    statements.extend(self.function_definition_with_kind(
                        &asyncs::async_function(node),
                        scope,
                        true,
                        "async",
                    )?)
                }
                p::Stmt::AnnAssign(node) => {
                    statements.extend(self.annotated_assignment(node, scope)?)
                }
                p::Stmt::ClassDef(node) => statements.extend(self.class_definition(node, scope)?),
                p::Stmt::TypeAlias(node) => statements.extend(self.type_alias_definition(node, scope)?),
                p::Stmt::Import(_) | p::Stmt::ImportFrom(_) => {
                    statements.extend(self.import_statement(statement, scope)?)
                }
                p::Stmt::Pass(_) => {}
                p::Stmt::Global(_) | p::Stmt::Nonlocal(_) => {}
                p::Stmt::Try(node) => {
                    statements.extend(self.anyio_lazy_imports(node, scope)?);
                    statements.extend(self.protected_statement(statement, scope)?.expect("validated try"));
                }
                _ => statements.extend(
                    if let Some(code) = self.control_statement(statement, scope)? {
                        code
                    } else {
                        self.protected_statement(statement, scope)?
                            .expect("validated statement")
                    },
                ),
            }
        }
        Ok(statements)
    }
    fn definition(
        &mut self,
        node: &p::StmtFunctionDef,
        scope: &Scope,
    ) -> Result<Vec<r::Stmt>, String> {
        self.function_definition(node, scope, true)
    }
    fn function_definition(
        &mut self,
        node: &p::StmtFunctionDef,
        scope: &Scope,
        binding: bool,
    ) -> Result<Vec<r::Stmt>, String> {
        self.function_definition_with_kind(
            node,
            scope,
            binding,
            suspension_analysis::sync_factory_kind(node),
        )
    }
    fn function_definition_with_kind(
        &mut self,
        node: &p::StmtFunctionDef,
        scope: &Scope,
        binding: bool,
        kind: &str,
    ) -> Result<Vec<r::Stmt>, String> {
        if !node.type_params.is_empty() && !type_parameters::is_factory(node) {
            return self.generic_function_definition(node, scope, binding, kind);
        }
        let span = self.span(node);
        let mut statements = Vec::new();
        let decorators = self.evaluated_decorators(&node.decorator_list, scope, &mut statements)?;
        let mut parameters = Vec::new();
        for (arguments, kind) in [
            (&node.args.posonlyargs, "PositionalOnly"),
            (&node.args.args, "PositionalOrKeyword"),
            (&node.args.kwonlyargs, "KeywordOnly"),
        ] {
            for argument in arguments {
                let mut values = vec![
                    b::lit_str(&scope.mangle(argument.def.arg.as_str()), span),
                    b::name(&path(&format!("ParameterKind::{kind}")), span),
                ];
                let constructor = if let Some(default) = &argument.default {
                    let expression = self.expression(default, scope)?;
                    let name = self.rooted(expression, &mut statements, self.span(&**default));
                    values.push(b::name(&name, span));
                    "Parameter::defaulted"
                } else {
                    "Parameter::required"
                };
                parameters.push(b::call(&path(constructor), values, span));
            }
        }
        let variadic = |argument: &Option<Box<p::Arg>>| {
            argument.as_ref().map_or_else(
                || b::name("None", span),
                |argument| {
                    b::call(
                        "Some",
                        vec![text(&scope.mangle(argument.arg.as_str()), span)],
                        span,
                    )
                },
            )
        };
        let signature = structure(
            "Signature",
            vec![
                ("parameters", vector(parameters, span)),
                ("varargs", variadic(&node.args.vararg)),
                ("varkw", variadic(&node.args.kwarg)),
            ],
            span,
        );
        let metadata = structure(
            "FunctionMetadata",
            vec![
                ("name", text(node.name.as_str(), span)),
                ("qualname", text(&scope.qualify(node.name.as_str()), span)),
                ("module", self.metadata_module(span)),
                ("signature", signature),
                ("annotations", vector(vec![], span)),
                ("wrapped", b::name("None", span)),
            ],
            span,
        );
        let (environment, closure) = self.closure_creation(node, scope, &mut statements, span);
        let function = structure(
            "NativeFunction",
            vec![
                (
                    "code",
                    b::name(&self.symbol(kind, u32::from(node.start())), span),
                ),
                ("environment", environment),
                ("metadata", metadata),
            ],
            span,
        );
        let name = self.temporary();
        statements.push(b::binding(
            &name,
            None,
            Some(b::try_expr(
                b::method(
                    b::name("heap", span),
                    "source_function",
                    vec![function, b::name("globals", span), closure],
                    span,
                ),
                span,
            )),
            span,
        ));
        statements.push(self.attach_code(
            b::name(&name, span),
            self.function_code_with_kind(node, scope, kind),
            span,
        ));
        if matches!(kind, "fn" | "generator" | "async") {
            self.attach_annotations(node, scope, b::name(&name, span), &mut statements, span)?;
        }
        if let Some(p::Stmt::Expr(p::StmtExpr { value, .. })) = node.body.first() {
            if let p::Expr::Constant(p::ExprConstant {
                value: p::Constant::Str(doc),
                ..
            }) = &**value
            {
                statements.push(b::stmt(
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "set_attribute",
                            vec![
                                object(b::name(&name, span), span),
                                b::lit_str("__doc__", span),
                                b::call(&path("Value::from"), vec![b::lit_str(doc, span)], span),
                            ],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
            }
        }
        let value = self.decorated_value(
            object(b::name(&name, span), span),
            decorators,
            &mut statements,
            span,
        );
        if binding {
            statements.push(self.store(node.name.as_str(), value, scope, span));
        } else {
            statements.push(r::Stmt {
                id: r::DUMMY_NODE_ID,
                span,
                kind: r::StmtKind::Expr(value),
            });
        }
        Ok(statements)
    }
    fn function(
        &mut self,
        node: &p::StmtFunctionDef,
        definition_scope: &Scope,
    ) -> Result<Box<r::Item>, String> {
        self.function_with_kind(
            node,
            definition_scope,
            suspension_analysis::sync_factory_kind(node),
        )
    }
    fn function_with_kind(
        &mut self,
        node: &p::StmtFunctionDef,
        definition_scope: &Scope,
        kind: &str,
    ) -> Result<Box<r::Item>, String> {
        let span = self.span(node);
        let scope = self.function_scope(node, definition_scope);
        let annotation_thunk = annotations::is_thunk(node);
        let arguments = node
            .args
            .posonlyargs
            .iter()
            .chain(&node.args.args)
            .chain(&node.args.kwonlyargs)
            .collect::<Vec<_>>();
        let mut body = vec![
            b::binding(
                "globals",
                None,
                Some(b::method(
                    b::name("environment", span),
                    "expect",
                    vec![b::lit_str("compiled function module environment", span)],
                    span,
                )),
                span,
            ),
            b::binding(
                "locals",
                None,
                Some(b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "module",
                        vec![b::lit_str("<locals>", span)],
                        span,
                    ),
                    span,
                )),
                span,
            ),
        ];
        // A closure uses a traced (globals, cells) environment. A function
        // without free variables keeps the direct module environment.
        if !scope.freevars.is_empty() {
            body[0] = b::binding(
                "closure_parts",
                None,
                Some(b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "closure_parts",
                        vec![b::method(
                            b::name("environment", span),
                            "expect",
                            vec![b::lit_str("compiled closure environment", span)],
                            span,
                        )],
                        span,
                    ),
                    span,
                )),
                span,
            );
            body.insert(
                1,
                b::binding(
                    "globals",
                    None,
                    Some(field(b::name("closure_parts", span), "0", span)),
                    span,
                ),
            );
        }
        let locals_index = body.len() - 1;
        body[locals_index] = b::binding(
            "locals",
            None,
            Some(self.frame_locals(&scope, annotation_thunk.then_some("format"), span)),
            span,
        );
        if !scope.freevars.is_empty() {
            body.push(b::binding(
                "closure_cells",
                None,
                Some(b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "tuple_items",
                        vec![field(b::name("closure_parts", span), "1", span)],
                        span,
                    ),
                    span,
                )),
                span,
            ));
            for (index, name) in scope.freevars.iter().enumerate() {
                let index = b::expr(
                    r::ExprKind::Cast(
                        b::lit_int(index as i64, span),
                        b::ty_path("usize", vec![], span),
                    ),
                    span,
                );
                let value = b::expr(
                    r::ExprKind::Index(b::name("closure_cells", span), index, span),
                    span,
                );
                let handle = b::method(
                    b::method(value, "object", vec![], span),
                    "expect",
                    vec![b::lit_str("validated closure cell", span)],
                    span,
                );
                body.push(b::stmt(
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "locals_bind_free_cell",
                            vec![
                                b::name("locals", span),
                                b::lit_str(&scope.mangle(name), span),
                                handle,
                            ],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
            }
        }
        if !arguments.is_empty() && !annotation_thunk {
            body.push(b::binding(
                "bound_parameters",
                None,
                Some(b::method(
                    field(b::name("arguments", span), "parameters", span),
                    "into_iter",
                    vec![],
                    span,
                )),
                span,
            ));
        }
        for argument in arguments {
            if annotation_thunk {
                let format = b::method(
                    b::method(
                        b::method(b::name("arguments", span), "get", vec![b::lit_str("format", span)], span),
                        "expect", vec![b::lit_str("bound annotation format", span)], span,
                    ),
                    "clone", vec![], span,
                );
                body.push(b::stmt(b::try_expr(b::method(
                    b::name("heap", span), "locals_set",
                    vec![
                        b::name("locals", span),
                        b::call(&path("Value::from"), vec![b::lit_str("format", span)], span),
                        format,
                    ],
                    span,
                ), span), span));
                continue;
            }
            let value = field(
                b::method(
                    b::method(
                        b::name("bound_parameters", span),
                        "next",
                        vec![],
                        span,
                    ),
                    "expect",
                    vec![b::lit_str("bound parameter", span)],
                    span,
                ),
                "1",
                span,
            );
            body.push(self.store(argument.def.arg.as_str(), value, &scope, span));
        }
        if let Some(argument) = &node.args.vararg {
            let values = field(b::name("arguments", span), "varargs", span);
            let tuple = b::try_expr(
                b::method(b::name("heap", span), "tuple", vec![values], span),
                span,
            );
            body.push(self.store(argument.arg.as_str(), object(tuple, span), &scope, span));
        }
        if let Some(argument) = &node.args.kwarg {
            body.push(b::binding(
                "keyword_values",
                None,
                Some(b::try_expr(
                    b::method(b::name("heap", span), "dict", vec![], span),
                    span,
                )),
                span,
            ));
            let key = b::call(
                &path("Value::from"),
                vec![field(b::name("pair", span), "0", span)],
                span,
            );
            let value = field(b::name("pair", span), "1", span);
            let insert = b::stmt(
                b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "dict_set",
                        vec![b::name("keyword_values", span), key, value],
                        span,
                    ),
                    span,
                ),
                span,
            );
            body.push(b::stmt(
                b::expr(
                    r::ExprKind::ForLoop(Box::new(r::ForLoop {
                        pat: b::pattern("pair", false, span),
                        iter: field(b::name("arguments", span), "varkw", span),
                        body: b::block(vec![insert], span),
                        label: None,
                        kind: r::ForLoopKind::For,
                    })),
                    span,
                ),
                span,
            ));
            body.push(self.store(
                argument.arg.as_str(),
                object(b::name("keyword_values", span), span),
                &scope,
                span,
            ));
        }
        if kind == "generator" {
            body.push(r::Stmt {
                id: r::DUMMY_NODE_ID,
                span,
                kind: r::StmtKind::Expr(self.resumable_factory_result(
                    node,
                    definition_scope,
                    kind,
                    span,
                )?),
            });
        } else if kind == "async" {
            body.push(r::Stmt {
                id: r::DUMMY_NODE_ID,
                span,
                kind: r::StmtKind::Expr(
                    if suspension_analysis::body_suspension(&node.body)
                        .first_yield
                        .is_some()
                    {
                        self.resumable_factory_result(node, definition_scope, "asyncgen", span)?
                    } else if suspension::use_resumable_async(node, None) {
                        self.resumable_factory_result(node, definition_scope, kind, span)?
                    } else {
                        self.async_factory_result(node, definition_scope, span)
                    },
                ),
            });
        } else {
            body.push(self.frame_entry(
                self.function_code_with_kind(node, definition_scope, kind),
                u32::from(node.start()),
                &scope,
                span,
            ));
            if let Some(entry) = self.semantic_counted_loop(node, &scope, span) {
                body.push(entry);
            }
            if type_parameters::is_factory(node) {
                body.extend(self.generic_parameter_body(node, &scope)?);
            } else if type_parameters::is_bound(node) {
                body.extend(self.type_bound_body(node, &scope)?);
            } else if annotations::is_thunk(node) {
                body.extend(self.annotation_body(node, &scope)?);
            } else if let Some(entry) = self.record_reduction_entry(node, &scope, span) {
                // The record initializer uses ordinary Python semantics and is
                // evaluated once, including when the speculative suffix misses.
                body.extend(self.statements(&node.body[..1], &scope)?);
                body.push(entry);
                body.extend(self.statements(&node.body[1..], &scope)?);
            } else {
                body.extend(self.statements(&node.body, &scope)?);
            }
            body.push(r::Stmt {
                id: r::DUMMY_NODE_ID,
                span,
                kind: r::StmtKind::Expr(result(none(span), span)),
            });
        }
        if kind == "fn" {
            if let Some(entry) = self.owned_text_entry(node, &scope, span) {
                body.insert(0, entry);
            }
            if let Some(entry) = self.record_entry(node, &scope, span) {
                body.insert(0, entry);
            }
        }
        let heap_type = Box::new(r::Ty {
            id: r::DUMMY_NODE_ID,
            kind: r::TyKind::Ref(
                None,
                b::ty_path(&path("Heap"), vec![], span),
                r::Mutability::Mut,
            ),
            span,
        });
        Ok(b::function(
            &self.symbol(kind, u32::from(node.start())),
            vec![
                ("heap".into(), heap_type),
                (
                    "environment".into(),
                    b::ty_path(
                        "Option",
                        vec![b::ty_path(&path("ObjectHandle"), vec![], span)],
                        span,
                    ),
                ),
                (
                    "arguments".into(),
                    b::ty_path(&path("BoundCall"), vec![], span),
                ),
            ],
            b::ty_path(
                &path("RuntimeResult"),
                vec![b::ty_path(&path("Value"), vec![], span)],
                span,
            ),
            b::block(body, span),
            span,
        ))
    }
}

pub fn items(program: &CompatProgram, base: BytePos) -> Result<Vec<Box<r::Item>>, String> {
    let entry = program.graph.as_ref().map_or(0, |graph| graph.entry);
    items_with_sources(program, &BTreeMap::from([(entry, base)]))
}

#[derive(Clone)]
pub enum ProjectEmission {
    Entire,
    Modules(BTreeSet<usize>),
    Entrypoint(BTreeMap<usize, String>),
}

pub fn items_with_sources_emission(
    program: &CompatProgram,
    bases: &BTreeMap<usize, BytePos>,
    emission: &ProjectEmission,
) -> Result<Vec<Box<r::Item>>, String> {
    imports::project_items_emission(program, bases, emission)
}

pub fn items_with_sources(
    program: &CompatProgram,
    bases: &BTreeMap<usize, BytePos>,
) -> Result<Vec<Box<r::Item>>, String> {
    imports::project_items(program, bases)
}
