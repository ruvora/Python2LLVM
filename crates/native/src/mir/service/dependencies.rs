//! Compile the resolved dependency schedule to typed direct calls and locals.

use super::binding::BindingProgram;
use super::{handoff, materialize, request_frame::Frame, state};
use crate::hir::service::{Cache, CallSignature, Response, Route, Service, StateLifetime, Symbol};
use crate::{CompileOptions, DictValue, Language, SemanticType as Ty, Span, hir, parse_source};
use rustpython_parser::Parse;
use rustpython_parser::ast::{
    self as py, Ranged,
    fold::{self, Fold},
    text_size::TextRange,
};
use std::collections::{BTreeMap, BTreeSet};

const REQUEST_STATE: Ty = Ty::Dict(DictValue::StrInt);
const MODULE: &str = "_svcModule";
const APPLICATION: &str = "_svcApplication";

fn name(range: TextRange, id: &str) -> py::Expr {
    py::Expr::Name(py::ExprName {
        range,
        id: id.into(),
        ctx: py::ExprContext::Load,
    })
}

struct RequestAccess<'a> {
    context: &'a BTreeSet<String>,
    sites: &'a BTreeSet<(usize, usize)>,
    file: &'a str,
    source: &'a str,
    storage: BTreeMap<(usize, usize, usize, usize), (&'a str, &'a str, &'a Symbol)>,
}

impl RequestAccess<'_> {
    fn request_state(&self, expr: &py::Expr) -> Option<py::Expr> {
        let py::Expr::Attribute(state) = expr else {
            return None;
        };
        let py::Expr::Name(request) = &*state.value else {
            return None;
        };
        (state.attr.as_str() == "state" && self.context.contains(request.id.as_str()))
            .then(|| name(request.range, request.id.as_str()))
    }
}

impl Fold<TextRange> for RequestAccess<'_> {
    type TargetU = TextRange;
    type Error = String;
    type UserContext = ();

    fn will_map_user(&mut self, _: &TextRange) {}
    fn map_user(&mut self, range: TextRange, _: ()) -> Result<TextRange, String> {
        Ok(range)
    }

    fn fold_expr(&mut self, expr: py::Expr) -> Result<py::Expr, String> {
        if matches!(&expr, py::Expr::Name(value) if value.ctx == py::ExprContext::Load)
            || matches!(&expr, py::Expr::Attribute(value) if value.ctx == py::ExprContext::Load)
        {
            let site = super::location_at(self.file, self.source, usize::from(expr.start()));
            let end = usize::from(expr.end());
            let until = &self.source[..end];
            let end_line = until.bytes().filter(|&byte| byte == b'\n').count() + 1;
            let end_column = until.rsplit('\n').next().unwrap_or("").len();
            if let Some(&(owner, field, _)) =
                self.storage
                    .get(&(site.line, site.column, end_line, end_column))
            {
                let range = expr.range();
                return Ok(py::Expr::Attribute(py::ExprAttribute {
                    range,
                    value: Box::new(name(range, owner)),
                    attr: field.into(),
                    ctx: py::ExprContext::Load,
                }));
            }
        }
        match &expr {
            py::Expr::Call(call)
                if let py::Expr::Name(callee) = &*call.func
                    && callee.id.as_str() == "getattr"
                    && call.keywords.is_empty()
                    && let [state, key @ py::Expr::Constant(key_value), default] =
                        call.args.as_slice()
                    && matches!(key_value.value, py::Constant::Str(_))
                    && let Some(receiver) = self.request_state(state) =>
            {
                let site = super::location_at(self.file, self.source, usize::from(call.start()));
                if !self.sites.contains(&(site.line, site.column)) {
                    return Err(format!("{site}: unresolved request state getattr"));
                }
                let target = py::Expr::Attribute(py::ExprAttribute {
                    range: call.range,
                    value: Box::new(receiver),
                    attr: "get".into(),
                    ctx: py::ExprContext::Load,
                });
                return Ok(py::Expr::Call(py::ExprCall {
                    range: call.range,
                    func: Box::new(target),
                    args: vec![key.clone(), self.fold_expr(default.clone())?],
                    keywords: Vec::new(),
                }));
            }
            py::Expr::Attribute(field) if let Some(receiver) = self.request_state(&field.value) => {
                if field.ctx != py::ExprContext::Store {
                    return Err(format!(
                        "{}: request state reads require a declared default",
                        self.file
                    ));
                }
                let key = py::Expr::Constant(py::ExprConstant {
                    range: field.range,
                    value: py::Constant::Str(field.attr.to_string()),
                    kind: None,
                });
                return Ok(py::Expr::Subscript(py::ExprSubscript {
                    range: field.range,
                    value: Box::new(receiver),
                    slice: Box::new(key),
                    ctx: field.ctx,
                }));
            }
            py::Expr::Name(value) if self.context.contains(value.id.as_str()) => {
                return Err(format!("{}: unsupported Request context use", self.file));
            }
            _ => {}
        }
        fold::fold_expr(self, expr)
    }
}

struct Callable<'a> {
    signature: &'a CallSignature,
    name: String,
    params: Vec<Ty>,
    result: Ty,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResourcePhase {
    Ordinary,
    Direct,
    Acquire,
    Cleanup,
}

fn split_resource_body(
    body: &mut Vec<py::Stmt>,
    phase: ResourcePhase,
    location: &super::Location,
) -> Result<(), String> {
    let error = || format!("{location}: invalid Native yield dependency shape");
    let tail = body.pop().ok_or_else(error)?;
    let (yield_stmt, mut cleanup) = match tail {
        py::Stmt::Try(mut node)
            if node.body.len() == 1 && node.handlers.is_empty()
                && node.orelse.is_empty() && !node.finalbody.is_empty() =>
        {
            (node.body.pop().unwrap(), node.finalbody)
        }
        other => (other, Vec::new()),
    };
    let py::Stmt::Expr(yield_stmt) = yield_stmt else {
        return Err(error());
    };
    let py::Expr::Yield(yielded) = *yield_stmt.value else {
        return Err(error());
    };
    if yielded.value.as_deref().is_some_and(|value| {
        !matches!(value, py::Expr::Name(_) | py::Expr::Constant(_))
    }) {
        return Err(error());
    }
    if phase == ResourcePhase::Cleanup {
        cleanup.push(py::Stmt::Return(py::StmtReturn { range: yielded.range, value: None }));
        *body = cleanup;
    } else {
        body.push(py::Stmt::Return(py::StmtReturn { range: yielded.range, value: yielded.value }));
    }
    Ok(())
}

fn lower_callable<'a>(
    service: &Service,
    signature: &'a CallSignature,
    callable: usize,
    ids: &BTreeMap<&Symbol, usize>,
    helpers: &BTreeMap<&Symbol, usize>,
    records: &mut Vec<hir::Record>,
    response: Option<&Response>,
    path_captures: &BTreeSet<String>,
    classes: state::Classes,
    state_slots: &BTreeMap<&Symbol, (StateLifetime, usize)>,
    constructors: &mut BTreeSet<usize>,
    http: &mut Vec<(u16, String)>,
    phase: ResourcePhase,
) -> Result<(Callable<'a>, py::Stmt), String> {
    let lifespan = service.lifespan.as_ref().filter(|life| {
        signature.symbol == life.start || signature.symbol == life.stop
    });
    let source_symbol = lifespan.map_or(&signature.symbol, |life| &life.source);
    let location = &source_symbol.source;
    let text = service
        .sources
        .get(&location.file)
        .ok_or("missing dependency source")?;
    let source_name = source_symbol
        .name
        .split_once(':')
        .map(|(_, name)| name)
        .ok_or("invalid dependency symbol")?;
    let suite =
        parse_source(text, &location.file).map_err(|error| error.located(&location.file, text))?;
    let def = suite
        .into_iter()
        .find_map(|stmt| {
            let def = match stmt {
                py::Stmt::FunctionDef(def) => def,
                py::Stmt::AsyncFunctionDef(def) => py::StmtFunctionDef {
                    range: def.range,
                    name: def.name,
                    args: def.args,
                    body: def.body,
                    decorator_list: def.decorator_list,
                    returns: def.returns,
                    type_comment: def.type_comment,
                    type_params: def.type_params,
                },
                _ => return None,
            };
            (def.name.as_str() == source_name
                && super::location_at(&location.file, text, usize::from(def.start())) == *location)
                .then_some(def)
        })
        .ok_or_else(|| format!("{location}: expected original top-level dependency or endpoint"))?;

    let mut def = def;
    let direct = phase == ResourcePhase::Direct;
    if direct && (!def.decorator_list.is_empty() || def.args.args.iter().any(|arg| arg.default.is_some())) {
        return Err(format!("{location}: direct helpers require undecorated declarations without defaults"));
    }
    if lifespan.is_some() {
        if def.args.posonlyargs.len() + def.args.args.len() != 1 {
            return Err(format!("{location}: invalid Native lifespan signature"));
        }
        def.args.posonlyargs.clear();
        def.args.args.clear();
    }
    if matches!(phase, ResourcePhase::Acquire | ResourcePhase::Cleanup) {
        split_resource_body(&mut def.body, phase, location)?;
    }
    if !def.args.posonlyargs.is_empty()
        || !def.args.kwonlyargs.is_empty()
        || def.args.vararg.is_some()
        || def.args.kwarg.is_some()
        || def.args.args.len() != signature.inputs.len()
    {
        return Err(format!(
            "{location}: unsupported Native dependency signature"
        ));
    }
    let mut params = Vec::new();
    let mut context = BTreeSet::new();
    for (ast, input) in def.args.args.iter_mut().zip(&signature.inputs) {
        let param = &input.parameter;
        if ast.def.arg.as_str() != param.name {
            return Err(format!(
                "{}: dependency parameter disagrees with source",
                param.source
            ));
        }
        let ty = param
            .type_ref
            .as_ref()
            .ok_or_else(|| format!("{}: unresolved dependency argument type", param.source))?;
        let ty = match input.source.as_str() {
            "context" if ty.name.as_deref() == Some("fastapi.Request") => {
                context.insert(param.name.clone());
                REQUEST_STATE
            }
            "direct" if direct && ty.kind == "bytes" => Ty::Bytes,
            "direct" if direct => materialize::lower_type(ty, ids, &param.source)?,
            "depends" => materialize::lower_type(ty, ids, &param.source)?,
            "path" if response.is_none() && path_captures.contains(&param.name) => Ty::Str,
            "path" | "query" | "header" | "cookie" | "body" if response.is_some() => {
                materialize::lower_type(ty, ids, &param.source)?
            }
            _ => {
                return Err(format!(
                    "{}: Native dependency needs a lowered input for {}",
                    param.source, input.source
                ));
            }
        };
        ast.default = None;
        ast.def.annotation = Some(Box::new(
            py::Expr::parse(&handoff::annotation(&ty, records), "<service type>")
                .map_err(|error| error.to_string())?,
        ));
        params.push(ty);
    }
    let sites = service
        .state
        .calls
        .iter()
        .filter(|call| call.name == "request state getattr" && call.function == signature.symbol)
        .map(|call| (call.source.line, call.source.column))
        .collect();
    let mut storage = BTreeMap::new();
    for access in service
        .state
        .accesses
        .iter()
        .filter(|access| access.origin && access.function == signature.symbol)
    {
        let (scope, index) = state_slots
            .get(&access.storage)
            .ok_or_else(|| format!("{}: unresolved shared state read", access.source))?;
        let (owner, class) = match scope {
            StateLifetime::Module => (MODULE, classes.module),
            StateLifetime::Application => (APPLICATION, classes.application),
        };
        let field = &records[class.ok_or("missing Native shared state class")?].fields[*index].0;
        let site = (
            access.source.line,
            access.source.column,
            access.syntax_end.0,
            access.syntax_end.1,
        );
        let value = (owner, field.as_str(), &access.storage);
        if storage
            .insert(site, value)
            .is_some_and(|previous| previous.2 != &access.storage)
        {
            return Err(format!("{}: ambiguous shared state read", access.source));
        }
    }
    let mut rewrite = RequestAccess {
        context: &context,
        sites: &sites,
        file: &location.file,
        source: text,
        storage,
    };
    def.body = def
        .body
        .into_iter()
        .map(|stmt| rewrite.fold_stmt(stmt))
        .collect::<Result<_, _>>()?;
    def.body = super::source_calls::rewrite(
        def.body,
        service,
        &signature.symbol,
        text,
        ids,
        helpers,
        records,
        constructors,
        http,
    )?;
    let variants = response
        .map(|response| {
            super::objects::lower_alternatives(
                &mut def.body,
                response,
                text,
                ids,
                &service.models,
                records,
                constructors,
            )
        })
        .transpose()?
        .unwrap_or(false);
    let object = response
        .filter(|_| !variants)
        .map(|response| {
            super::objects::lower(
                &mut def.body,
                response,
                ids,
                &service.models,
                records,
                constructors,
            )
        })
        .transpose()?
        .flatten();
    let result = if variants {
        def.returns = Some(Box::new(name(def.range, "bytes")));
        Ty::Bytes
    } else if let Some(class) = object {
        def.returns = Some(Box::new(name(def.range, &records[class].name)));
        Ty::Record(class)
    } else {
        let result = match (phase, signature.return_type.as_ref(), response) {
            (ResourcePhase::Cleanup, _, _) => Ty::None,
            (_, Some(result), _) if direct && result.kind == "bytes" => Ty::Bytes,
            (_, Some(result), _) => super::scalar(&result.kind)
                .map(Ok)
                .unwrap_or_else(|| materialize::lower_type(result, ids, location))?,
            (_, None, Some(response)) => super::objects::inferred_type(response, ids)?,
            (_, None, None) => {
                return Err(format!("{location}: unresolved dependency return contract"));
            }
        };
        def.returns = Some(Box::new(
            py::Expr::parse(&handoff::annotation(&result, records), "<service type>")
                .map_err(|error| error.to_string())?,
        ));
        result
    };
    for (name, class) in [(MODULE, classes.module), (APPLICATION, classes.application)] {
        if let Some(class) = class {
            let ty = Ty::Record(class);
            let args = py::Stmt::parse(
                &format!("def f({name}: {}): pass", handoff::annotation(&ty, records)),
                "<state argument>",
            )
            .map_err(|error| error.to_string())?;
            let py::Stmt::FunctionDef(mut args) = args else {
                unreachable!("static argument template")
            };
            def.args.args.push(args.args.args.pop().unwrap());
            params.push(ty);
        }
    }
    let name = format!("_ServiceCallable{callable}");
    def.name = name.as_str().into();
    def.decorator_list.clear();
    let definition = if signature.asynchronous
        && (lifespan.is_some() || matches!(phase, ResourcePhase::Ordinary | ResourcePhase::Direct))
    {
        py::Stmt::AsyncFunctionDef(py::StmtAsyncFunctionDef {
            range: def.range, name: def.name, args: def.args, body: def.body,
            decorator_list: def.decorator_list, returns: def.returns,
            type_comment: def.type_comment, type_params: def.type_params,
        })
    } else {
        py::Stmt::FunctionDef(def)
    };
    Ok((
        Callable {
            signature,
            name,
            params,
            result,
        },
        definition,
    ))
}

fn expression(ty: Ty, kind: hir::Expr) -> hir::Expression {
    hir::Expression {
        ty,
        kind,
        span: Span(0),
    }
}

fn call(function: usize, result: Ty, args: Vec<hir::Expression>) -> hir::Expression {
    expression(
        result,
        hir::Expr::Call {
            function,
            args: hir::CallArguments {
                parameter_order: Some((0..args.len()).collect()),
                source_order: args,
            },
        },
    )
}

struct Schedule {
    locals: Vec<Ty>,
    body: Vec<hir::Statement>,
    request: Option<hir::LocalId>,
    frame: Option<hir::LocalId>,
    state: Vec<hir::LocalId>,
    results: BTreeMap<Vec<usize>, BTreeMap<String, hir::LocalId>>,
    finalizers: Vec<(usize, hir::Expression)>,
}

impl Schedule {
    fn new(leaves: Vec<Ty>, needs_context: bool, classes: state::Classes, frame: Option<&Frame>) -> Self {
        let mut plan = Self {
            locals: leaves,
            body: Vec::new(),
            request: None,
            frame: None,
            state: Vec::new(),
            results: BTreeMap::new(),
            finalizers: Vec::new(),
        };
        for class in [classes.module, classes.application].into_iter().flatten() {
            plan.state.push(hir::LocalId(plan.locals.len()));
            plan.locals.push(Ty::Record(class));
        }
        if let Some(frame) = frame {
            let local = hir::LocalId(plan.locals.len());
            plan.locals.push(Ty::Record(frame.class));
            plan.frame = Some(local);
            plan.request = frame.context(local).map(|context| plan.save(context));
        } else if needs_context {
            plan.request = Some(plan.save(expression(REQUEST_STATE, hir::Expr::Dict(Vec::new()))));
        }
        plan
    }

    fn save(&mut self, value: hir::Expression) -> hir::LocalId {
        let local = hir::LocalId(self.locals.len());
        self.locals.push(value.ty.clone());
        self.body.push(hir::Statement::Assign(local, value));
        local
    }

    fn record_list(&mut self, class: usize, record: &hir::Record, columns: &[hir::LocalId]) -> hir::LocalId {
        let ty = Ty::List(crate::ListElement::Record(class));
        let result = self.save(expression(ty.clone(), hir::Expr::List(Vec::new())));
        let index = hir::LocalId(self.locals.len());
        self.locals.push(Ty::Int);
        let read = |slot, ty| expression(ty, hir::Expr::Read(slot));
        let first = read(columns[0], self.locals[columns[0].0].clone());
        let bound = expression(Ty::Int, hir::Expr::ListLength(Box::new(first)));
        let source_order: Vec<_> = columns.iter().zip(&record.params).map(|(&column, ty)| {
            expression(ty.clone(), hir::Expr::ListIndex(
                Box::new(read(column, self.locals[column.0].clone())),
                Box::new(read(index, Ty::Int)),
            ))
        }).collect::<Vec<_>>();
        let row = expression(Ty::Record(class), hir::Expr::Record {
            class, args: hir::CallArguments { parameter_order: Some((0..source_order.len()).collect()), source_order },
        });
        self.body.push(hir::Statement::For {
            target: index, stop: bound, otherwise: Vec::new(),
            body: vec![hir::Statement::Evaluate(expression(Ty::None, hir::Expr::ListAppend(
                Box::new(read(result, ty)), Box::new(row),
            )))],
        });
        result
    }

    fn resolve_dependencies(
        &mut self,
        cache: &Cache,
        targets: &BTreeMap<&Symbol, usize>,
        callables: &[Callable<'_>],
        captures: &BTreeMap<String, hir::LocalId>,
        cleanups: &BTreeMap<usize, usize>,
        frame: Option<&Frame>,
    ) -> Result<(), String> {
        let mut slots = vec![None::<hir::LocalId>; cache.slots.len()];
        let mut seen = BTreeSet::new();
        for usage in &cache.uses {
            let occurrence = &usage.occurrence;
            let path = &occurrence.path;
            let slot = cache
                .slots
                .get(usage.slot)
                .ok_or("invalid native dependency slot")?;
            if path.is_empty() || !seen.insert(path) || slot.key.target != occurrence.target {
                return Err(format!(
                    "{}: invalid dependency occurrence",
                    occurrence.source
                ));
            }
            let target = *targets
                .get(&occurrence.target)
                .ok_or("missing native dependency target")?;
            let callable = &callables[target];
            let acquires_resource = !occurrence.scope.is_empty();
            if slot.return_type.as_ref() != callable.signature.return_type.as_ref()
                || !slot.key.security_scopes.is_empty()
                || slot.key.scope != occurrence.scope
                || !matches!(occurrence.scope.as_str(), "" | "function" | "request")
                || acquires_resource != cleanups.contains_key(&target)
            {
                return Err(format!(
                    "{}: incompatible typed dependency cache slot",
                    occurrence.source
                ));
            }
            let saved = slots[usage.slot].filter(|_| occurrence.use_cache);
            let value = if let Some(local) = saved {
                // Its children have already been evaluated, even on a cache hit.
                local
            } else {
                let arguments = self.call_arguments(callable, path, captures)?;
                let local = self.save(call(target, callable.result.clone(), arguments));
                if let Some(&cleanup) = cleanups.get(&target) {
                    let arguments = self.call_arguments(callable, path, captures)?;
                    if occurrence.scope == "function" {
                        self.finalizers.push((self.body.len(), call(cleanup, Ty::None, arguments)));
                    } else {
                        let frame = frame.ok_or("missing Native request resource plan")?;
                        let owner = self.frame.ok_or("missing Native request resource owner")?;
                        self.body.extend(frame.acquire(
                            owner, path, arguments.into_iter().take(callable.signature.inputs.len()),
                        )?);
                    }
                }
                slots[usage.slot].get_or_insert(local);
                local
            };
            self.results.remove(path);
            if let Some(parameter) = &occurrence.argument {
                let parent = path[..path.len() - 1].to_vec();
                if seen.contains(&parent)
                    || self
                        .results
                        .entry(parent)
                        .or_default()
                        .insert(parameter.clone(), value)
                        .is_some()
                {
                    return Err(format!(
                        "{}: dependency child must precede its unique parent argument",
                        occurrence.source
                    ));
                }
            }
        }
        if self.results.keys().any(|path| !path.is_empty()) {
            return Err(format!(
                "{}: dependency path has no receiving call", cache.endpoint.source,
            ));
        }
        Ok(())
    }

    fn with_finalizers(&mut self) -> Vec<hir::Statement> {
        while let Some((start, cleanup)) = self.finalizers.pop() {
            let body = self.body.split_off(start);
            self.body.push(hir::Statement::Try {
                body,
                handlers: Vec::new(),
                otherwise: Vec::new(),
                finally: vec![hir::Statement::Evaluate(cleanup)],
                span: Span(0),
            });
        }
        std::mem::take(&mut self.body)
    }

    fn call_arguments(
        &self,
        callable: &Callable<'_>,
        path: &[usize],
        direct: &BTreeMap<String, hir::LocalId>,
    ) -> Result<Vec<hir::Expression>, String> {
        let mut arguments = callable
            .signature
            .inputs
            .iter()
            .zip(&callable.params)
            .map(|(input, ty)| {
                let parameter = &input.parameter;
                let local = match input.source.as_str() {
                    "context" => self.request,
                    "depends" => self
                        .results
                        .get(path)
                        .and_then(|returned| returned.get(&parameter.name))
                        .copied(),
                    _ => direct.get(&parameter.name).copied(),
                }
                .filter(|local| self.locals.get(local.0) == Some(ty))
                .ok_or_else(|| {
                    format!(
                        "{}: dependency argument {} has no compatible Native value",
                        parameter.source, parameter.name
                    )
                })?;
                Ok(expression(ty.clone(), hir::Expr::Read(local)))
            })
            .collect::<Result<Vec<_>, String>>()?;
        arguments.extend(
            self.state
                .iter()
                .map(|&local| expression(self.locals[local.0].clone(), hir::Expr::Read(local))),
        );
        Ok(arguments)
    }
}

pub(super) fn lower(service: &Service, route: &Route) -> Result<handoff::NativeEntry, String> {
    let boundary = &route.boundary;
    let site = &boundary.endpoint.source;
    let effects = &route.effects;
    let cache = &effects.cache;
    if let Some(obligation) = effects.obligations.first() {
        return Err(format!(
            "{}: unresolved service effect {} ({})",
            obligation.source, obligation.kind, obligation.description
        ));
    }
    // Worker entry and exit are reference scheduling effects. Only an
    // explicit checkpoint in the resolved async graph creates a Native frame.
    let suspends = effects.suspensions.iter().any(|site| site["kind"].as_str() == Some("suspend"));
    if suspends && service.concurrency == crate::hir::service::Concurrency::Sequential
        && (!effects.reads.is_empty() || !effects.writes.is_empty())
    {
        return Err(format!("{site}: suspending Native execution cannot share sequential state"));
    }
    let mut callables = Vec::new();
    let mut suite = Vec::new();
    let mut constructors = BTreeSet::new();
    let mut http = Vec::new();
    let mut path_captures = BTreeSet::new();
    for signature in cache
        .signatures
        .iter()
        .filter(|signature| signature.symbol != boundary.endpoint)
    {
        for argument in signature
            .inputs
            .iter()
            .filter(|argument| argument.source == "path")
        {
            let parameter = &argument.parameter;
            let implicit = format!("{{{}}}", parameter.name);
            let explicit = format!("{{{}:str}}", parameter.name);
            let capture = route
                .path
                .split('/')
                .any(|segment| segment == implicit || segment == explicit);
            if !capture
                || !parameter
                    .metadata
                    .get("binding")
                    .is_none_or(serde_json::Value::is_null)
                || !parameter
                    .type_ref
                    .as_ref()
                    .is_some_and(|ty| ty.kind == "str" && ty.constraints.is_empty())
            {
                return Err(format!(
                    "{}: provider path argument requires a lowered binding",
                    parameter.source
                ));
            }
            path_captures.insert(parameter.name.clone());
        }
    }
    let state::StateProgram {
        symbols,
        mut records,
        functions: factories,
        classes,
        slots,
    } = state::program(service)?;
    let ids = symbols
        .iter()
        .copied()
        .enumerate()
        .map(|(index, symbol)| (symbol, index))
        .collect::<BTreeMap<_, _>>();
    let direct = super::source_calls::helpers(service, &cache.signatures)?;
    let helpers = direct.iter().enumerate().map(|(index, signature)| (&signature.symbol, index))
        .collect::<BTreeMap<_, _>>();
    for (index, signature) in direct.into_iter().enumerate() {
        let (callable, ast) = lower_callable(
            service, signature, index, &ids, &helpers, &mut records, None, &BTreeSet::new(),
            state::Classes::default(), &BTreeMap::new(), &mut constructors, &mut http,
            ResourcePhase::Direct,
        )?;
        callables.push(callable);
        suite.push(ast);
    }
    let offset = helpers.len();
    let targets: BTreeMap<_, _> = cache
        .signatures
        .iter()
        .enumerate()
        .map(|(index, signature)| (&signature.symbol, index + offset))
        .collect();
    let resources: BTreeSet<_> = cache.uses.iter()
        .filter(|usage| !usage.occurrence.scope.is_empty())
        .map(|usage| &usage.occurrence.target)
        .collect();
    let mut cleanups = BTreeMap::new();
    let mut cleanup_defs = Vec::new();
    for (index, signature) in cache.signatures.iter().enumerate() {
        let index = index + offset;
        let function = service
            .functions
            .iter()
            .find(|function| function.flow.symbol == signature.symbol)
            .ok_or("missing verified effects for native dependency")?;
        let lifespan_phase = service.lifespan.as_ref().and_then(|life| {
            if signature.symbol == life.start {
                Some(ResourcePhase::Acquire)
            } else if signature.symbol == life.stop {
                Some(ResourcePhase::Cleanup)
            } else {
                None
            }
        });
        // App phases are exclusive. Their state remains owned through the wait.
        if function.may_suspend && lifespan_phase.is_none()
            && (!function.reads.is_empty() || !function.writes.is_empty())
        {
            return Err(format!(
                "{}: a suspending Native body cannot borrow shared service state",
                signature.symbol.source,
            ));
        }
        if (function.may_suspend && (!signature.asynchronous || signature.symbol != boundary.endpoint))
            || !function.obligations.is_empty()
            || (!signature.asynchronous && !effects.serial_sync.contains(&signature.symbol))
        {
            return Err(format!(
                "{}: dependency lacks a non-suspending execution proof",
                signature.symbol.source
            ));
        }
        let phase = if let Some(phase) = lifespan_phase {
            phase
        } else if resources.contains(&signature.symbol) {
            ResourcePhase::Acquire
        } else {
            ResourcePhase::Ordinary
        };
        let (callable, ast) = lower_callable(
            service,
            signature,
            index,
            &ids,
            &helpers,
            &mut records,
            (signature.symbol == boundary.endpoint).then_some(&boundary.response),
            &path_captures,
            classes,
            &slots,
            &mut constructors,
            &mut http,
            phase,
        )?;
        if suspends && (!function.reads.is_empty() || !function.writes.is_empty())
            && !matches!(callable.result, Ty::None | Ty::Bool | Ty::Int | Ty::Float)
        {
            return Err(format!(
                "{}: a suspending Native request cannot retain a reference from a shared-state dependency",
                signature.symbol.source,
            ));
        }
        callables.push(callable);
        suite.push(ast);
        if phase == ResourcePhase::Acquire && lifespan_phase.is_none() {
            let id = offset + cache.signatures.len() + cleanup_defs.len();
            let cleanup = lower_callable(
                service, signature, id, &ids, &helpers, &mut records, None, &path_captures, classes,
                &slots, &mut constructors, &mut http, ResourcePhase::Cleanup,
            )?;
            cleanups.insert(index, id);
            cleanup_defs.push(cleanup);
        }
    }
    for (callable, ast) in cleanup_defs {
        callables.push(callable);
        suite.push(ast);
    }
    let endpoint = *targets
        .get(&boundary.endpoint)
        .ok_or("missing endpoint in native dependency graph")?;
    let handler = &callables[endpoint];

    let mut leaves = Vec::new();
    let mut inputs = Vec::new();
    let mut materialize = Vec::new();
    for arg in &boundary.arguments {
        if !matches!(arg.source.as_str(), "context" | "depends") {
            let ty = arg
                .type_ref
                .as_ref()
                .ok_or("missing bound request argument type")?;
            let ty = materialize::lower_type(ty, &ids, &arg.declared_at)?;
            if service.postgres_compatibility && let Ty::List(crate::ListElement::Record(class)) = ty {
                let mut columns = Vec::new();
                let mut fields = Vec::new();
                for field in &records[class].params {
                    let leaf = crate::ListElement::from_type(field).filter(|item| {
                        matches!(item, crate::ListElement::Str | crate::ListElement::Int
                            | crate::ListElement::Float | crate::ListElement::Bool)
                    }).ok_or("record list handoff requires scalar columns")?;
                    let column = Ty::List(leaf);
                    columns.push(hir::LocalId(leaves.len()));
                    fields.push(leaf);
                    leaves.push(column);
                }
                if columns.is_empty() { return Err("record list handoff needs at least one field".into()); }
                inputs.push(handoff::Input::RecordColumns { symbol: symbols[class].clone(), fields });
                materialize.push((arg.name.clone(), Ok((class, columns))));
            } else {
                let (input, value) = handoff::construct(&ty, &symbols, &records, &mut leaves, Span(0))?;
                materialize.push((arg.name.clone(), Err(value)));
                inputs.push(input);
            }
        }
    }
    let needs_context = callables
        .iter()
        .any(|f| f.signature.inputs.iter().any(|arg| arg.source == "context"));
    let mut request = None;
    for usage in cache.uses.iter().filter(|usage| usage.occurrence.scope == "request") {
        let occurrence = &usage.occurrence;
        let target = targets[&occurrence.target];
        let callable = &callables[target];
        let frame = request.get_or_insert_with(|| Frame::new(records.len(), needs_context.then_some(REQUEST_STATE)));
        frame.add(
            &occurrence.path,
            callable.signature.inputs.iter().zip(callable.params.iter().cloned())
                .map(|(input, ty)| (input.source == "context", ty)),
            cleanups[&target],
        ).map_err(|error| format!("{}: {error}", occurrence.source))?;
    }
    let captures = path_captures
        .into_iter()
        .map(|name| {
            let local = hir::LocalId(leaves.len());
            leaves.push(Ty::Str);
            (name, local)
        })
        .collect::<BTreeMap<_, _>>();
    let state_params = classes.exports().count() + usize::from(request.is_some());
    let mut schedule = Schedule::new(leaves.clone(), needs_context, classes, request.as_ref());
    let entry_params = schedule.locals[..leaves.len() + state_params].to_vec();
    schedule.resolve_dependencies(cache, &targets, &callables, &captures, &cleanups, request.as_ref())?;
    let direct = materialize
        .into_iter()
        .map(|(name, value)| (name, match value {
            Ok((class, columns)) => schedule.record_list(class, &records[class], &columns),
            Err(value) => schedule.save(value),
        }))
        .collect();
    let dependencies_on_invalid = !inputs.is_empty() && !cache.uses.is_empty();
    let invalid_entry = if dependencies_on_invalid {
        // The dependency schedule has its own entry with only captured path
        // inputs. Validation failures never materialize endpoint arguments.
        let paths = captures.keys().cloned().enumerate()
            .map(|(index, name)| (name, hir::LocalId(index)))
            .collect::<BTreeMap<_, _>>();
        let mut invalid = Schedule::new(vec![Ty::Str; paths.len()], needs_context, classes, request.as_ref());
        let params = invalid.locals[..paths.len() + state_params].to_vec();
        invalid.resolve_dependencies(cache, &targets, &callables, &paths, &cleanups, request.as_ref())?;
        invalid.body.push(hir::Statement::Return(expression(
            Ty::None, hir::Expr::Constant(hir::Constant::None),
        )));
        let body = invalid.with_finalizers();
        Some(hir::Function {
            name: handoff::DEPENDENCIES_ADAPTER.into(),
            params,
            locals: invalid.locals,
            result: Ty::None,
            body,
            recurrent_records: Vec::new(),
        })
    } else {
        None
    };
    let arguments = schedule.call_arguments(handler, &[], &direct)?;
    let value = call(endpoint, handler.result.clone(), arguments);
    let request_class = request.as_ref().map(|frame| frame.class);
    if let Some(frame) = &request {
        records.push(frame.record());
    }
    let mut program = hir::lower_with_service_records(
        &suite,
        CompileOptions {
            language: Language::Native,
            bridge_probe: false,
        },
        records,
        &constructors,
        http.len(),
    )
    .map_err(|error| format!("{site}: {error}"))?;
    for (callable, function) in callables.iter().zip(&program.functions) {
        if callable.name != function.name
            || callable.params != function.params
            || callable.result != function.result
        {
            return Err(format!(
                "{site}: incompatible Native dependency function signature"
            ));
        }
    }
    let model_lookup: BTreeMap<_, _> = service
        .models
        .iter()
        .map(|model| (&model.symbol, model))
        .collect();
    let schemas = symbols
        .iter()
        .map(|symbol| model_lookup[symbol])
        .collect::<Vec<_>>();
    let result = super::projection::lower(
        &mut schedule.body,
        &mut schedule.locals,
        value,
        &boundary.response,
        &ids,
        &schemas,
        &mut program.records,
    )?;
    let body = schedule.with_finalizers();
    program.functions.push(hir::Function {
        name: handoff::ADAPTER.into(),
        params: entry_params,
        locals: schedule.locals,
        result: result.clone(),
        body,
        recurrent_records: Vec::new(),
    });
    program.functions.extend(invalid_entry);
    program.functions.extend(factories);
    if let Some(frame) = request {
        let functions = frame.lower(classes, program.functions.len());
        program.functions.extend(functions);
    }
    let exports = std::iter::once(handoff::ADAPTER)
        .chain(dependencies_on_invalid.then_some(handoff::DEPENDENCIES_ADAPTER))
        .chain(classes.exports())
        .chain(request_class.into_iter().flat_map(|_| [handoff::REQUEST_FACTORY, handoff::REQUEST_CLEANUP]))
        .collect::<Vec<_>>();
    let verified = super::super::lower_with_exports(program, &exports)
        .map_err(|error| format!("{site}: {error}"))?;
    let suspension_targets = super::super::suspension::transitive(&verified.functions);
    let operations = verified.functions.iter().enumerate()
        .filter(|(id, _)| verified.live_functions.contains(id))
        .flat_map(|(_, function)| &function.blocks)
        .filter_map(|block| match block.end.as_ref() {
            Some(crate::mir::Term::Try { operation: crate::mir::Fallible::ServiceAwait(operation, _), .. }) => Some(operation),
            _ => None,
        });
    let external_io = operations.clone().next().is_some();
    let http_client = operations.clone().any(|operation| matches!(operation, hir::ServiceOperation::Http(_)));
    if http_client && service.lifespan.as_ref().is_some_and(|life| boundary.endpoint == life.start || boundary.endpoint == life.stop) {
        return Err(format!("{site}: Native HTTPX contexts require a request endpoint"));
    }
    let postgresql = operations.clone().any(|operation| matches!(operation, hir::ServiceOperation::Postgres(_)));
    use hir::PostgresOperation as Pg;
    let postgres_rows = operations.clone().any(|operation| matches!(operation,
        hir::ServiceOperation::Postgres(Pg::OpenLiteral | Pg::FetchRows | Pg::FetchRow | Pg::RowCount
            | Pg::RowInt | Pg::RowText | Pg::DropRows | Pg::ExecuteSchema
            | Pg::FetchValueInt | Pg::FetchValueBool | Pg::FetchValueText)));
    if postgres_rows && !service.postgres_compatibility {
        return Err(format!("{site}: PostgreSQL compatibility operations require a Python compatibility plan"));
    }
    if postgresql && service.lifespan.is_none() {
        return Err(format!("{site}: Native PostgreSQL requires an application lifespan"));
    }
    for operation in operations {
        let hir::ServiceOperation::Postgres(operation) = operation else { continue };
        let valid = match operation {
            hir::PostgresOperation::Open | hir::PostgresOperation::OpenLiteral | hir::PostgresOperation::ExecuteSchema => service.lifespan.as_ref().is_some_and(|life| boundary.endpoint == life.start),
            hir::PostgresOperation::Close => service.lifespan.as_ref().is_some_and(|life| boundary.endpoint == life.stop),
            _ => true,
        };
        if !valid {
            return Err(format!("{site}: PostgreSQL pool or schema operation requires its matching lifespan phase"));
        }
    }
    for (index, function) in verified.functions.iter().enumerate() {
        if function.name == handoff::ADAPTER && suspension_targets.contains(&index) != suspends {
            return Err(format!("{site}: route effects disagree with VerifiedMir suspension"));
        }
        if function.name != handoff::ADAPTER && exports.contains(&function.name.as_str())
            && suspension_targets.contains(&index)
        {
            return Err(format!("{site}: service setup and cleanup must complete without suspension"));
        }
    }
    Ok(handoff::NativeEntry {
        verified,
        endpoint: handler.name.clone(),
        state: classes,
        request: request_class,
        runtime: handoff::RuntimeEntry {
            result,
            binding: BindingProgram::lower(boundary)?,
            inputs,
            path_captures: captures.into_keys().collect(),
            state: (classes.module.is_some(), classes.application.is_some()),
            concurrency: service.concurrency,
            response_status: boundary.response.status,
            http,
            initial_yields: 0,
            coroutine: suspends,
            external_io,
            http_client,
            postgresql,
            postgres_rows,
            dependencies_on_invalid,
            request_cleanup: request_class.is_some(),
        },
    })
}
