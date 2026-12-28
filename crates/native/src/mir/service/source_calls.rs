//! Resolve source call sites with compiler-owned model and exception contracts.

use crate::hir::{
    self,
    service::{Service, StateCall, Symbol},
};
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
                && matches!(
                    call.name.as_str(),
                    "model constructor" | "fastapi.HTTPException"
                )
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
        let Some(site) = self
            .site(call)
            .filter(|site| site.name == "model constructor")
        else {
            return fold::fold_expr(self, expr);
        };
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
