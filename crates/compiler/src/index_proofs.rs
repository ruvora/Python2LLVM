//! Prove nonnegative scalar-list indices without assuming an input value.
//!
//! Arithmetic still uses the original checked lowering: if a nonnegative
//! addition/multiplication overflows, it raises before reaching the access.
//! This proof removes negative-index normalization, never the bounds check.
use crate::{frontend::Program, types::Type};
use rustpython_ast::Visitor;
use rustpython_parser::ast::{self as p, Ranged};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Restrictions(bool);
impl Visitor for Restrictions {
    fn visit_stmt_function_def(&mut self, _: p::StmtFunctionDef) {
        self.0 = true;
    }
    fn visit_stmt_async_function_def(&mut self, _: p::StmtAsyncFunctionDef) {
        self.0 = true;
    }
    fn visit_stmt_class_def(&mut self, _: p::StmtClassDef) {
        self.0 = true;
    }
    fn visit_expr_lambda(&mut self, _: p::ExprLambda) {
        self.0 = true;
    }
    fn visit_expr_named_expr(&mut self, _: p::ExprNamedExpr) {
        self.0 = true;
    }
    fn visit_expr_list_comp(&mut self, _: p::ExprListComp) {
        self.0 = true;
    }
    fn visit_expr_set_comp(&mut self, _: p::ExprSetComp) {
        self.0 = true;
    }
    fn visit_expr_dict_comp(&mut self, _: p::ExprDictComp) {
        self.0 = true;
    }
    fn visit_expr_generator_exp(&mut self, _: p::ExprGeneratorExp) {
        self.0 = true;
    }
    fn visit_expr_await(&mut self, _: p::ExprAwait) {
        self.0 = true;
    }
    fn visit_expr_yield(&mut self, _: p::ExprYield) {
        self.0 = true;
    }
    fn visit_expr_yield_from(&mut self, _: p::ExprYieldFrom) {
        self.0 = true;
    }
    fn visit_stmt_try(&mut self, _: p::StmtTry) {
        self.0 = true;
    }
    fn visit_stmt_try_star(&mut self, _: p::StmtTryStar) {
        self.0 = true;
    }
    fn visit_stmt_with(&mut self, _: p::StmtWith) {
        self.0 = true;
    }
    fn visit_stmt_async_with(&mut self, _: p::StmtAsyncWith) {
        self.0 = true;
    }
    fn visit_stmt_async_for(&mut self, _: p::StmtAsyncFor) {
        self.0 = true;
    }
    fn visit_stmt_nonlocal(&mut self, _: p::StmtNonlocal) {
        self.0 = true;
    }
    fn visit_stmt_import(&mut self, _: p::StmtImport) {
        self.0 = true;
    }
    fn visit_stmt_import_from(&mut self, _: p::StmtImportFrom) {
        self.0 = true;
    }
}

#[derive(Default)]
struct Writes(BTreeSet<String>);
impl Visitor for Writes {
    fn visit_expr_name(&mut self, node: p::ExprName) {
        if node.ctx != p::ExprContext::Load {
            self.0.insert(node.id.to_string());
        }
    }
}
fn writes(body: &[p::Stmt]) -> BTreeSet<String> {
    let mut result = Writes::default();
    for statement in body {
        result.visit_stmt(statement.clone());
    }
    result.0
}

fn positive_integer(expression: &p::Expr) -> Option<i64> {
    let p::Expr::Constant(value) = expression else {
        return None;
    };
    let p::Constant::Int(value) = &value.value else {
        return None;
    };
    value
        .to_string()
        .parse::<i64>()
        .ok()
        .filter(|value| *value >= 0)
}
fn nonnegative(expression: &p::Expr, facts: &BTreeSet<String>) -> bool {
    match expression {
        p::Expr::Name(name) => facts.contains(name.id.as_str()),
        p::Expr::Constant(_) => positive_integer(expression).is_some(),
        p::Expr::BinOp(binary) if matches!(binary.op, p::Operator::Add | p::Operator::Mult) => {
            nonnegative(&binary.left, facts) && nonnegative(&binary.right, facts)
        }
        p::Expr::UnaryOp(unary) if unary.op == p::UnaryOp::UAdd => {
            nonnegative(&unary.operand, facts)
        }
        _ => false,
    }
}

struct Proof<'a> {
    program: &'a Program,
    variables: &'a BTreeMap<String, Type>,
    eligible: BTreeSet<String>,
    range_builtin: bool,
    selected: BTreeSet<u32>,
}
impl Proof<'_> {
    fn expression(&mut self, expression: &p::Expr, facts: &BTreeSet<String>) {
        struct Subscripts<'a, 'b> {
            proof: &'a mut Proof<'b>,
            facts: &'a BTreeSet<String>,
        }
        impl Visitor for Subscripts<'_, '_> {
            fn visit_expr_subscript(&mut self, node: p::ExprSubscript) {
                if let p::Expr::Name(name) = &*node.value
                    && matches!(
                        self.proof.variables.get(name.id.as_str()),
                        Some(Type::List(_))
                    )
                    && self.proof.program.expression_type(&node.slice) == Some(&Type::Int)
                    && nonnegative(&node.slice, self.facts)
                {
                    self.proof.selected.insert(u32::from(node.start()));
                }
                self.generic_visit_expr_subscript(node);
            }
        }
        Subscripts { proof: self, facts }.visit_expr(expression.clone());
    }
    fn assign(&self, target: &p::Expr, known: bool, facts: &mut BTreeSet<String>) {
        let mut written = Writes::default();
        written.visit_expr(target.clone());
        for name in written.0 {
            facts.remove(&name);
        }
        if known
            && let p::Expr::Name(name) = target
            && self.eligible.contains(name.id.as_str())
        {
            facts.insert(name.id.to_string());
        }
    }
    fn range(&self, expression: &p::Expr, facts: &BTreeSet<String>) -> Option<Option<String>> {
        if !self.range_builtin {
            return None;
        }
        let p::Expr::Call(call) = expression else {
            return None;
        };
        let p::Expr::Name(function) = &*call.func else {
            return None;
        };
        if function.id.as_str() != "range" || !call.keywords.is_empty() {
            return None;
        }
        let (start, stop) = match call.args.as_slice() {
            [stop] => (None, stop),
            [start, stop] => (Some(start), stop),
            [start, stop, step] if positive_integer(step).is_some_and(|step| step > 0) => {
                (Some(start), stop)
            }
            _ => return None,
        };
        if !start.is_none_or(|start| nonnegative(start, facts)) {
            return None;
        }
        // A positive-step range starting at >=0 has only nonnegative outputs.
        // If it yields, its original stop is also >0. The body may rebind that
        // name; its fact is usable only when it is not written across iterations.
        Some(match stop {
            p::Expr::Name(name) if self.eligible.contains(name.id.as_str()) => {
                Some(name.id.to_string())
            }
            _ => None,
        })
    }
    fn statements(&mut self, body: &[p::Stmt], facts: &mut BTreeSet<String>) {
        for statement in body {
            match statement {
                p::Stmt::AnnAssign(node) => {
                    if let Some(value) = &node.value {
                        self.expression(value, facts);
                        let known = nonnegative(value, facts);
                        self.expression(&node.target, facts);
                        self.assign(&node.target, known, facts);
                    }
                }
                p::Stmt::Assign(node) => {
                    self.expression(&node.value, facts);
                    let known = nonnegative(&node.value, facts);
                    for target in &node.targets {
                        self.expression(target, facts);
                        self.assign(target, known, facts);
                    }
                }
                p::Stmt::AugAssign(node) => {
                    self.expression(&node.target, facts);
                    self.expression(&node.value, facts);
                    let known = matches!(node.op, p::Operator::Add | p::Operator::Mult)
                        && nonnegative(&node.target, facts)
                        && nonnegative(&node.value, facts);
                    self.assign(&node.target, known, facts);
                }
                p::Stmt::Expr(node) => self.expression(&node.value, facts),
                p::Stmt::Return(node) => {
                    if let Some(value) = &node.value {
                        self.expression(value, facts);
                    }
                }
                p::Stmt::If(node) => {
                    self.expression(&node.test, facts);
                    let mut yes = facts.clone();
                    let mut no = facts.clone();
                    self.statements(&node.body, &mut yes);
                    self.statements(&node.orelse, &mut no);
                    *facts = yes.intersection(&no).cloned().collect();
                }
                p::Stmt::For(node) => {
                    self.expression(&node.iter, facts);
                    let induction = self.range(&node.iter, facts);
                    let mutated = writes(&node.body);
                    let mut body_facts =
                        facts.difference(&mutated).cloned().collect::<BTreeSet<_>>();
                    self.assign(&node.target, false, &mut body_facts);
                    if let Some(stop) = induction {
                        self.assign(&node.target, true, &mut body_facts);
                        if let Some(stop) = stop
                            && !mutated.contains(&stop)
                        {
                            body_facts.insert(stop);
                        }
                    }
                    self.statements(&node.body, &mut body_facts);
                    // The loop can execute zero times; neither its target nor
                    // a value assigned only in its body gains a fact afterward.
                    for name in mutated {
                        facts.remove(&name);
                    }
                    self.assign(&node.target, false, facts);
                    let mut otherwise = facts.clone();
                    self.statements(&node.orelse, &mut otherwise);
                    *facts = facts.intersection(&otherwise).cloned().collect();
                }
                p::Stmt::While(node) => {
                    let mutated = writes(&node.body);
                    let mut inside = facts.difference(&mutated).cloned().collect();
                    self.expression(&node.test, &inside);
                    self.statements(&node.body, &mut inside);
                    for name in mutated {
                        facts.remove(&name);
                    }
                    let mut otherwise = facts.clone();
                    self.statements(&node.orelse, &mut otherwise);
                    *facts = facts.intersection(&otherwise).cloned().collect();
                }
                p::Stmt::Delete(node) => {
                    for target in &node.targets {
                        self.expression(target, facts);
                        self.assign(target, false, facts);
                    }
                }
                p::Stmt::Assert(node) => {
                    self.expression(&node.test, facts);
                    if let Some(message) = &node.msg {
                        self.expression(message, facts);
                    }
                }
                p::Stmt::Pass(_)
                | p::Stmt::Break(_)
                | p::Stmt::Continue(_)
                | p::Stmt::Global(_)
                | p::Stmt::Import(_)
                | p::Stmt::ImportFrom(_) => {}
                _ => facts.clear(),
            }
        }
    }
}

pub fn nonnegative_subscripts(
    body: &[p::Stmt],
    variables: &BTreeMap<String, Type>,
    excluded: &BTreeSet<String>,
    program: &Program,
) -> BTreeSet<u32> {
    let mut restriction = Restrictions::default();
    for statement in body {
        restriction.visit_stmt(statement.clone());
    }
    if restriction.0 {
        return BTreeSet::new();
    }
    let eligible = variables
        .iter()
        .filter_map(|(name, ty)| {
            (*ty == Type::Int && !excluded.contains(name) && !program.globals.contains_key(name))
                .then(|| name.clone())
        })
        .collect();
    let range_builtin = !variables.contains_key("range")
        && !program.globals.contains_key("range")
        && !program.functions.contains_key("range")
        && !program.classes.contains_key("range")
        && !program.exception_classes.contains_key("range")
        && !program.sdk.functions.contains_key("range")
        && program.sdk.type_for_symbol("range").is_none();
    let mut proof = Proof {
        program,
        variables,
        eligible,
        range_builtin,
        selected: BTreeSet::new(),
    };
    proof.statements(body, &mut BTreeSet::new());
    proof.selected
}
