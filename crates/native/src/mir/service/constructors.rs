//! Resolve original model calls to compiler constructors after checking their contract.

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
}

pub(super) fn rewrite(
    body: Vec<py::Stmt>,
    service: &Service,
    function: &Symbol,
    source: &str,
    ids: &BTreeMap<&Symbol, usize>,
    records: &[hir::Record],
    enabled: &mut BTreeSet<usize>,
) -> Result<Vec<py::Stmt>, String> {
    let sites = service
        .state
        .calls
        .iter()
        .filter(|call| call.function == *function && call.name == "model constructor")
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
    };
    body.into_iter()
        .map(|stmt| rewriter.fold_stmt(stmt))
        .collect()
}

impl Fold<TextRange> for ConstructorSites<'_> {
    type TargetU = TextRange;
    type Error = String;
    type UserContext = ();

    fn will_map_user(&mut self, _: &TextRange) {}
    fn map_user(&mut self, range: TextRange, _: ()) -> Result<TextRange, String> {
        Ok(range)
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
        let end = &self.source[..usize::from(call.end())];
        let end_line = end.bytes().filter(|byte| *byte == b'\n').count() + 1;
        let end_column = end.rsplit('\n').next().unwrap_or("").len();
        let Some(site) = self
            .sites
            .get(&(location.line, location.column, end_line, end_column))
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
