//! Resolve source call sites with compiler-owned model and exception contracts.

use crate::hir::{
    self,
    service::{CallSignature, Service, StateCall, Symbol},
};
use rustpython_parser::Parse;
use rustpython_parser::ast::{
    self as py, Ranged,
    fold::{self, Fold},
    text_size::TextRange,
};
use std::collections::{BTreeMap, BTreeSet};

struct ConstructorSites<'a> {
    service: &'a Service,
    source: &'a str,
    file: &'a str,
    sites: BTreeMap<(usize, usize, usize, usize), &'a StateCall>,
    ids: &'a BTreeMap<&'a Symbol, usize>,
    helpers: &'a BTreeMap<&'a Symbol, usize>,
    records: &'a [hir::Record],
    enabled: &'a mut BTreeSet<usize>,
    http: &'a mut Vec<(u16, String)>,
}

pub(super) fn rewrite(
    body: Vec<py::Stmt>,
    service: &Service,
    function: &Symbol,
    source: &str,
    ids: &BTreeMap<&Symbol, usize>,
    helpers: &BTreeMap<&Symbol, usize>,
    records: &[hir::Record],
    enabled: &mut BTreeSet<usize>,
    http: &mut Vec<(u16, String)>,
) -> Result<Vec<py::Stmt>, String> {
    let sites = service
        .state
        .calls
        .iter()
        .filter(|call| {
            call.function == *function
                && (matches!(call.kind.as_str(), "project" | "checkpoint" | "external_io") || matches!(
                    call.name.as_str(),
                    "model constructor" | "fastapi.HTTPException" | "base64.b64encode"
                ))
        })
        .map(|call| {
            (
                (
                    call.source.line,
                    call.source.column,
                    call.syntax_end.0,
                    call.syntax_end.1,
                ),
                call,
            )
        })
        .collect();
    let mut rewriter = ConstructorSites {
        service,
        source,
        file: &function.source.file,
        sites,
        ids,
        helpers,
        records,
        enabled,
        http,
    };
    body.into_iter()
        .map(|stmt| rewriter.fold_stmt(stmt))
        .collect()
}

impl ConstructorSites<'_> {
    fn site(&self, call: &py::ExprCall) -> Option<&StateCall> {
        let start = super::location_at(self.file, self.source, usize::from(call.start()));
        let end = &self.source[..usize::from(call.end())];
        let line = end.bytes().filter(|byte| *byte == b'\n').count() + 1;
        let column = end.rsplit('\n').next().unwrap_or("").len();
        self.sites
            .get(&(start.line, start.column, line, column))
            .copied()
    }
}

impl Fold<TextRange> for ConstructorSites<'_> {
    type TargetU = TextRange;
    type Error = String;
    type UserContext = ();

    fn will_map_user(&mut self, _: &TextRange) {}
    fn map_user(&mut self, range: TextRange, _: ()) -> Result<TextRange, String> {
        Ok(range)
    }

    fn fold_stmt(&mut self, stmt: py::Stmt) -> Result<py::Stmt, String> {
        let stmt = if let py::Stmt::AnnAssign(mut assignment) = stmt {
            let source = super::location_at(self.file, self.source, usize::from(assignment.annotation.start()));
            if let Some(annotation) = self.service.local_annotations.iter().find(|item| item.source == source) {
                let ty = super::materialize::lower_type(&annotation.type_ref, self.ids, &source)?;
                assignment.annotation = Box::new(py::Expr::parse(
                    &super::handoff::annotation(&ty, self.records), "<Native local annotation>",
                ).map_err(|error| error.to_string())?);
            }
            py::Stmt::AnnAssign(assignment)
        } else {
            stmt
        };
        let py::Stmt::Raise(mut raise) = stmt else {
            return fold::fold_stmt(self, stmt);
        };
        if let Some(py::Expr::Call(call)) = raise.exc.as_deref()
            && let Some(site) = self.site(call)
            && site.name == "fastapi.HTTPException"
        {
            let location = &site.source;
            if raise.cause.is_some() {
                return Err(format!(
                    "{location}: HTTPException with an explicit cause is unsupported"
                ));
            }
            let (status, detail) = http_exception(call)
                .ok_or_else(|| format!("{location}: Native HTTPException requires a literal error status and string detail"))?;
            let index = self.http.len();
            self.http.push((status, detail));
            raise.exc = Some(Box::new(py::Expr::Name(py::ExprName {
                range: call.range,
                id: format!("<service-http:{index}>").into(),
                ctx: py::ExprContext::Load,
            })));
            return Ok(py::Stmt::Raise(raise));
        }
        fold::fold_stmt(self, py::Stmt::Raise(raise))
    }

    fn fold_expr(&mut self, expr: py::Expr) -> Result<py::Expr, String> {
        let py::Expr::Call(call) = &expr else {
            return fold::fold_expr(self, expr);
        };
        // Synthetic model constructors are reachable only through resolved call
        // sites. A source call spelling one of their names cannot bypass checks.
        let location = super::location_at(self.file, self.source, usize::from(call.start()));
        let fail = |reason| format!("{location}: {reason}");
        if let py::Expr::Name(name) = call.func.as_ref()
            && self
                .records
                .iter()
                .any(|record| record.name == name.id.as_str())
        {
            return Err(fail("source uses a reserved Native model constructor name"));
        }
        let Some(site) = self.site(call) else {
            return fold::fold_expr(self, expr);
        };
        if site.kind == "checkpoint" && site.name == "asyncio.sleep" {
            let mut checkpoint = call.clone();
            checkpoint.args.clear();
            checkpoint.func = Box::new(py::Expr::Name(py::ExprName {
                range: call.func.range(),
                id: "<service-checkpoint>".into(),
                ctx: py::ExprContext::Load,
            }));
            return Ok(py::Expr::Call(checkpoint));
        }
        if site.kind == "external_io" {
            let mut awaitable = call.clone();
            let target: String = match site.name.as_str() {
                "asyncio.sleep" => {
                    awaitable.args.push(py::Expr::Constant(py::ExprConstant {
                        range: call.range,
                        value: py::Constant::Float(hir::ServiceOperation::MAX_SECONDS),
                        kind: None,
                    }));
                    "<service-timer>".into()
                }
                "pyrustc_io.sleep" => "<service-timer>".into(),
                "pyrustc_io.tcp_exchange" => "<service-tcp-exchange>".into(),
                name if name.starts_with("pyrustc_http.") => {
                    let operation = name.trim_start_matches("pyrustc_http.");
                    if hir::HttpOperation::from_name(operation).is_none() {
                        return Err(fail("unknown Native HTTP operation"));
                    }
                    format!("<service-http-{operation}>")
                }
                name if name.starts_with("pyrustc_pg.") => {
                    let operation = name.trim_start_matches("pyrustc_pg.");
                    if hir::PostgresOperation::from_name(operation).is_none() {
                        return Err(fail("unknown Native PostgreSQL operation"));
                    }
                    format!("<service-postgres-{operation}>")
                }
                _ => return Err(fail("unknown Native service operation")),
            };
            awaitable.func = Box::new(py::Expr::Name(py::ExprName {
                range: call.func.range(), id: target.into(), ctx: py::ExprContext::Load,
            }));
            return fold::fold_expr(self, py::Expr::Call(awaitable));
        }
        let direct = if site.kind == "project" {
            let index = site.target.as_ref().and_then(|target| self.helpers.get(target))
                .ok_or_else(|| fail("call has no verified helper"))?;
            Some(format!("_ServiceCallable{index}"))
        } else if site.name == "base64.b64encode" {
            Some("<service-base64-encode>".into())
        } else {
            None
        };
        if let Some(target) = direct {
            let mut call = call.clone();
            call.func = Box::new(py::Expr::Name(py::ExprName {
                range: call.func.range(),
                id: target.into(),
                ctx: py::ExprContext::Load,
            }));
            return fold::fold_expr(self, py::Expr::Call(call));
        }
        if site.name != "model constructor" {
            return fold::fold_expr(self, expr);
        }
        let model = site
            .target
            .as_ref()
            .and_then(|symbol| {
                self.service
                    .models
                    .iter()
                    .find(|model| model.symbol == *symbol)
            })
            .ok_or_else(|| fail("missing constructor model declaration"))?;
        let class = *self
            .ids
            .get(&model.symbol)
            .ok_or_else(|| fail("missing constructor layout"))?;
        if !call.args.is_empty()
            || call.keywords.len() != model.fields.len()
            || model.fields.iter().any(|field| {
                let mut ty = &field.type_ref;
                if ty.kind == "optional"
                    && let [item] = ty.arguments.as_slice()
                {
                    ty = item;
                }
                !field.type_ref.constraints.is_empty()
                    || !ty.constraints.is_empty()
                    || !matches!(ty.kind.as_str(), "i64" | "bool" | "f64" | "str")
                    || field
                        .validation_alias
                        .as_ref()
                        .is_some_and(|alias| alias != &field.name)
            })
        {
            return Err(fail(
                "model construction requires exact scalar fields supplied by name",
            ));
        }
        let target = self.records[class].name.clone();
        let mut call = call.clone();
        call.keywords = call
            .keywords
            .into_iter()
            .map(|keyword| self.fold_keyword(keyword))
            .collect::<Result<_, _>>()?;
        call.func = Box::new(py::Expr::Name(py::ExprName {
            range: call.func.range(),
            id: target.into(),
            ctx: py::ExprContext::Load,
        }));
        self.enabled.insert(class);
        Ok(py::Expr::Call(call))
    }
}

pub(super) fn helpers<'a>(
    service: &'a Service,
    roots: &[CallSignature],
) -> Result<Vec<&'a CallSignature>, String> {
    let mut edges = BTreeMap::<&Symbol, Vec<&Symbol>>::new();
    for site in service.state.calls.iter().filter(|site| site.kind == "project") {
        let target = site.target.as_ref().ok_or_else(|| format!("{}: unresolved direct call", site.source))?;
        edges.entry(&site.function).or_default().push(target);
    }
    let signatures: BTreeMap<_, _> = service.direct_helpers.iter()
        .map(|helper| (&helper.symbol, helper)).collect();
    let effects: BTreeMap<_, _> = service.functions.iter()
        .map(|function| (&function.flow.symbol, function)).collect();
    let mut pending = roots.iter().filter_map(|signature| edges.get(&signature.symbol))
        .flat_map(|targets| targets.iter().map(|target| (*target, false))).collect::<Vec<_>>();
    let mut active = BTreeSet::new();
    let mut finished = BTreeSet::new();
    let mut ordered = Vec::new();
    while let Some((symbol, returning)) = pending.pop() {
        if returning {
            active.remove(symbol);
            finished.insert(symbol);
            ordered.push(signatures[symbol]);
        } else if !finished.contains(symbol) {
            let fail = || format!("{}: direct call requires an acyclic helper with verified effects", symbol.source);
            let signature = signatures.get(symbol).ok_or_else(fail)?;
            let effect = effects.get(symbol).ok_or_else(fail)?;
            if signature.asynchronous != effect.flow.asynchronous
                || (!signature.asynchronous && effect.may_suspend)
                || !effect.reads.is_empty() || !effect.writes.is_empty()
                || !effect.obligations.is_empty() || !active.insert(symbol)
            {
                return Err(fail());
            }
            pending.push((symbol, true));
            pending.extend(edges.get(symbol).into_iter().flatten().map(|target| (*target, false)));
        }
    }
    Ok(ordered)
}

fn http_exception(call: &py::ExprCall) -> Option<(u16, String)> {
    if call.args.len() > 2 {
        return None;
    }
    let mut status = call.args.first();
    let mut detail = call.args.get(1);
    for keyword in &call.keywords {
        match keyword.arg.as_ref()?.as_str() {
            "status_code" if status.is_none() => status = Some(&keyword.value),
            "detail" if detail.is_none() => detail = Some(&keyword.value),
            _ => return None,
        }
    }
    let py::Expr::Constant(status) = status? else {
        return None;
    };
    let py::Constant::Int(status) = &status.value else {
        return None;
    };
    let status: u16 = status.to_string().parse().ok()?;
    if !(400..=599).contains(&status) {
        return None;
    }
    let py::Expr::Constant(detail) = detail? else {
        return None;
    };
    let py::Constant::Str(detail) = &detail.value else {
        return None;
    };
    Some((status, detail.clone()))
}
