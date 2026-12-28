//! Conservative place-based escape analysis. A local list can use stack-owned
//! storage only when every observation stays inside the current function.
use crate::{frontend::Program, types::Type};
use rustpython_ast::Visitor;
use rustpython_parser::ast as p;
use std::collections::{BTreeMap, BTreeSet};
mod effects;
mod strict;
pub(crate) use effects::call_parameters;
pub use effects::{FunctionEffects, ParamEffects, summaries};
pub use strict::enforce as enforce_strict;

pub fn report(program: &Program) -> BTreeMap<String, BTreeSet<String>> {
    struct Variables<'a> {
        program: &'a Program,
        variables: BTreeMap<String, Type>,
    }
    impl Visitor for Variables<'_> {
        fn visit_stmt_ann_assign(&mut self, node: p::StmtAnnAssign) {
            if let p::Expr::Name(name) = &*node.target {
                if let Some(ty) = self.program.expression_type(&node.target) {
                    self.variables.insert(name.id.to_string(), ty.clone());
                }
            }
        }
        fn visit_stmt_function_def(&mut self, _: p::StmtFunctionDef) {}
        fn visit_stmt_async_function_def(&mut self, _: p::StmtAsyncFunctionDef) {}
    }
    let mut result = BTreeMap::new();
    let mut declarations = Vec::new();
    crate::modules::module_declarations(&program.body, &mut declarations);
    for statement in &declarations {
        if let p::Stmt::FunctionDef(function) = statement {
            let mut variables = Variables {
                program,
                variables: program.functions[function.name.as_str()]
                    .parameters
                    .iter()
                    .cloned()
                    .collect(),
            };
            for statement in &function.body {
                variables.visit_stmt(statement.clone());
            }
            let selected = if program
                .generator_functions
                .contains_key(function.name.as_str())
            {
                BTreeSet::new()
            } else if let Some(transfers) = program.ownership_transfers.get(function.name.as_str()) {
                owned_lists_with_transfers(&function.body, &variables.variables, program, transfers)
            } else {
                owned_lists(&function.body, &variables.variables, program)
            };
            if !selected.is_empty() {
                result.insert(function.name.to_string(), selected);
            }
        }
    }
    result
}

/// NaN identities are observable as keys and through container equality or
/// membership. Pure numeric programs need no per-result identity allocation.
pub fn needs_nan_identity(program: &Program) -> bool {
    if !program.sdk.functions.is_empty() || !program.sdk.types.is_empty() {
        return true;
    }
    fn contains_float(ty: &Type) -> bool {
        match ty {
            Type::Float => true,
            Type::List(item) | Type::Set(item) | Type::TupleVar(item) | Type::DictView(_, item) => {
                contains_float(item)
            }
            Type::Tuple(items) | Type::Union(items) => items.iter().any(contains_float),
            Type::Dict(key, value) => contains_float(key) || contains_float(value),
            Type::Generator(item, _, _) => contains_float(item),
            _ => false,
        }
    }
    struct Observations<'a> {
        program: &'a Program,
        needed: bool,
    }
    impl Visitor for Observations<'_> {
        fn visit_expr(&mut self, node: p::Expr) {
            if let Some(ty) = self.program.expression_type(&node) {
                self.needed |= match ty {
                    Type::Dict(key, _) => contains_float(key),
                    Type::Set(item) => contains_float(item),
                    _ => false,
                };
            }
            self.generic_visit_expr(node);
        }
        fn visit_expr_compare(&mut self, node: p::ExprCompare) {
            for expression in std::iter::once(node.left.as_ref()).chain(node.comparators.iter()) {
                if let Some(ty) = self.program.expression_type(expression) {
                    if !ty.is_numeric() {
                        self.needed |= contains_float(ty);
                    }
                }
            }
            self.generic_visit_expr_compare(node);
        }
        fn visit_expr_call(&mut self, node: p::ExprCall) {
            if let p::Expr::Attribute(attribute) = &*node.func {
                if matches!(attribute.attr.as_str(), "count" | "index" | "contains")
                    && self
                        .program
                        .expression_type(&attribute.value)
                        .is_some_and(|ty| matches!(ty,Type::List(item) if contains_float(item)))
                {
                    self.needed = true;
                }
            }
            self.generic_visit_expr_call(node);
        }
    }
    let mut analysis = Observations {
        program,
        needed: false,
    };
    for statement in &program.body {
        analysis.visit_stmt(statement.clone());
    }
    for module in program.module_initializers.values() {
        for statement in &module.body {
            analysis.visit_stmt(statement.clone());
        }
    }
    analysis.needed
}

pub fn owned_lists(
    body: &[p::Stmt],
    variables: &BTreeMap<String, Type>,
    program: &Program,
) -> BTreeSet<String> {
    owned_lists_with_transfers(body, variables, program, &BTreeSet::new())
}

pub(crate) fn owned_lists_with_transfers(
    body: &[p::Stmt],
    variables: &BTreeMap<String, Type>,
    program: &Program,
    transfers: &BTreeSet<String>,
) -> BTreeSet<String> {
    let candidates = variables
        .iter()
        .filter_map(|(name, ty)| match ty {
            Type::List(item)
                if matches!(
                    item.as_ref(),
                    Type::Int | Type::Float | Type::Bool | Type::Str | Type::None
                ) =>
            {
                Some(name.clone())
            }
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    let mut checker = Escapes {
        candidates,
        rejected: BTreeSet::new(),
        initialized: BTreeSet::new(),
        program,
        variables,
        transfers,
        protected: false,
        effects: summaries(program),
    };
    for statement in body {
        checker.visit_stmt(statement.clone());
    }
    if checker.protected {
        return BTreeSet::new();
    }
    checker
        .candidates
        .intersection(&checker.initialized)
        .filter(|name| !checker.rejected.contains(*name))
        .cloned()
        .collect()
}

struct Escapes<'a> {
    candidates: BTreeSet<String>,
    rejected: BTreeSet<String>,
    initialized: BTreeSet<String>,
    program: &'a Program,
    variables: &'a BTreeMap<String, Type>,
    transfers: &'a BTreeSet<String>,
    protected: bool,
    effects: BTreeMap<String, FunctionEffects>,
}
impl Escapes<'_> {
    fn direct(&self, expression: &p::Expr) -> bool {
        matches!(expression, p::Expr::Name(name) if self.candidates.contains(name.id.as_str()))
    }
}

pub fn owned_maps(
    body: &[p::Stmt],
    variables: &BTreeMap<String, Type>,
    program: &Program,
) -> BTreeSet<String> {
    fn scalar(ty: &Type) -> bool {
        matches!(
            ty,
            Type::Int | Type::Float | Type::Bool | Type::Str | Type::None
        )
    }
    struct Maps<'a> {
        candidates: BTreeSet<String>,
        initialized: BTreeSet<String>,
        rejected: BTreeSet<String>,
        variables: &'a BTreeMap<String, Type>,
        program: &'a Program,
        protected: bool,
    }
    impl Maps<'_> {
        fn direct(&self, e: &p::Expr) -> Option<&str> {
            if let p::Expr::Name(n) = e {
                self.candidates.get(n.id.as_str()).map(String::as_str)
            } else {
                None
            }
        }
        fn builtin(&self, name: &str) -> bool {
            !self.variables.contains_key(name)
                && !self.program.functions.contains_key(name)
                && !self.program.globals.contains_key(name)
                && !self.program.classes.contains_key(name)
                && !self.program.exception_classes.contains_key(name)
                && !self.program.sdk.functions.contains_key(name)
                && self.program.sdk.type_for_symbol(name).is_none()
        }

        fn fresh(&self, name: &str, expression: &p::Expr) -> bool {
            match (self.variables.get(name), expression) {
                (Some(Type::Dict(..)), p::Expr::Dict(dict)) => {
                    dict.keys.iter().all(Option::is_some)
                }
                (Some(Type::Set(_)), p::Expr::Set(set)) => {
                    !set.elts.iter().any(|item| matches!(item, p::Expr::Starred(_)))
                }
                (Some(Type::Set(_)), p::Expr::Call(call)) => {
                    matches!(&*call.func, p::Expr::Name(name) if name.id.as_str() == "set" && self.builtin("set"))
                        && call.args.is_empty() && call.keywords.is_empty()
                }
                _ => false,
            }
        }

        fn initialize(&mut self, name: String, expression: p::Expr) {
            if self.fresh(&name, &expression) {
                self.initialized.insert(name);
            } else {
                self.rejected.insert(name);
            }
            self.visit_expr(expression);
        }
    }
    impl Visitor for Maps<'_> {
        fn visit_expr_name(&mut self, n: p::ExprName) {
            if self.candidates.contains(n.id.as_str()) {
                self.rejected.insert(n.id.to_string());
            }
        }
        fn visit_stmt_ann_assign(&mut self, n: p::StmtAnnAssign) {
            if let p::Expr::Name(name) = &*n.target {
                if self.candidates.contains(name.id.as_str()) {
                    if let Some(v) = n.value {
                        self.initialize(name.id.to_string(), *v);
                    }
                    return;
                }
            }
            self.generic_visit_stmt_ann_assign(n);
        }
        fn visit_stmt_assign(&mut self, n: p::StmtAssign) {
            if let [target] = n.targets.as_slice()
                && let Some(name) = self.direct(target).map(str::to_owned)
            {
                self.initialize(name, *n.value);
            } else {
                self.generic_visit_stmt_assign(n);
            }
        }
        fn visit_expr_subscript(&mut self, n: p::ExprSubscript) {
            if self.direct(&n.value).is_none() {
                self.visit_expr(*n.value);
            }
            self.visit_expr(*n.slice);
        }
        fn visit_expr_compare(&mut self, n: p::ExprCompare) {
            if n.ops.len() == 1
                && matches!(n.ops[0], p::CmpOp::In | p::CmpOp::NotIn)
                && self.direct(&n.comparators[0]).is_some()
            {
                self.visit_expr(*n.left);
            } else {
                self.generic_visit_expr_compare(n);
            }
        }
        fn visit_expr_call(&mut self, n: p::ExprCall) {
            let observing = matches!(&*n.func,p::Expr::Name(f) if matches!(f.id.as_str(),"len"|"bool"|"print"|"str"|"repr")&&self.builtin(f.id.as_str()));
            let local_method = if let p::Expr::Attribute(a) = &*n.func {
                if let Some(name) = self.direct(&a.value) {
                    match self.variables.get(name) {
                        Some(Type::Dict(..)) => matches!(a.attr.as_str(), "get" | "pop" | "clear"),
                        Some(Type::Set(_)) => {
                            matches!(a.attr.as_str(), "add" | "discard" | "remove" | "clear")
                        }
                        _ => false,
                    }
                } else {
                    false
                }
            } else {
                false
            };
            if !local_method {
                self.visit_expr(*n.func);
            }
            for arg in n.args {
                if !observing || self.direct(&arg).is_none() {
                    self.visit_expr(arg);
                }
            }
            for kw in n.keywords {
                self.visit_expr(kw.value);
            }
        }
        fn visit_stmt_for(&mut self, n: p::StmtFor) {
            let view = matches!(&*n.iter,p::Expr::Call(c) if c.args.is_empty()&&c.keywords.is_empty()&&matches!(&*c.func,p::Expr::Attribute(a) if self.direct(&a.value).is_some_and(|name|matches!(self.variables.get(name),Some(Type::Dict(..))))&&matches!(a.attr.as_str(),"keys"|"values"|"items")));
            if self.direct(&n.iter).is_none() && !view {
                self.visit_expr(*n.iter);
            }
            self.visit_expr(*n.target);
            for s in n.body.into_iter().chain(n.orelse) {
                self.visit_stmt(s);
            }
        }
        fn visit_stmt_function_def(&mut self, _: p::StmtFunctionDef) {
            self.protected = true;
        }
        fn visit_stmt_async_function_def(&mut self, _: p::StmtAsyncFunctionDef) {
            self.protected = true;
        }
        fn visit_expr_lambda(&mut self, _: p::ExprLambda) {
            self.protected = true;
        }
        fn visit_expr_await(&mut self, _: p::ExprAwait) {
            self.protected = true;
        }
        fn visit_expr_yield(&mut self, _: p::ExprYield) {
            self.protected = true;
        }
        fn visit_expr_yield_from(&mut self, _: p::ExprYieldFrom) {
            self.protected = true;
        }
        fn visit_stmt_try(&mut self, _: p::StmtTry) {
            self.protected = true;
        }
        fn visit_stmt_with(&mut self, _: p::StmtWith) {
            self.protected = true;
        }
        fn visit_stmt_async_with(&mut self, _: p::StmtAsyncWith) {
            self.protected = true;
        }
        fn visit_stmt_class_def(&mut self, _: p::StmtClassDef) {
            self.protected = true;
        }
    }
    let candidates = variables
        .iter()
        .filter(|(_, ty)| match ty {
            Type::Dict(k, v) => scalar(k) && scalar(v),
            Type::Set(t) => scalar(t),
            _ => false,
        })
        .map(|(name, _)| name.clone())
        .collect();
    let mut checker = Maps {
        candidates,
        initialized: BTreeSet::new(),
        rejected: BTreeSet::new(),
        variables,
        program,
        protected: false,
    };
    for s in body {
        checker.visit_stmt(s.clone());
    }
    if checker.protected {
        return BTreeSet::new();
    }
    checker
        .candidates
        .intersection(&checker.initialized)
        .filter(|name| !checker.rejected.contains(*name))
        .cloned()
        .collect()
}

pub fn owned_map_report(program: &Program) -> BTreeMap<String, BTreeSet<String>> {
    struct Locals<'a> {
        program: &'a Program,
        variables: BTreeMap<String, Type>,
    }
    impl Visitor for Locals<'_> {
        fn visit_stmt_ann_assign(&mut self, n: p::StmtAnnAssign) {
            if let p::Expr::Name(name) = &*n.target {
                if let Some(ty) = self.program.expression_type(&n.target) {
                    self.variables.insert(name.id.to_string(), ty.clone());
                }
            }
        }
        fn visit_stmt_function_def(&mut self, _: p::StmtFunctionDef) {}
        fn visit_stmt_async_function_def(&mut self, _: p::StmtAsyncFunctionDef) {}
    }
    let mut declarations = Vec::new();
    crate::modules::module_declarations(&program.body, &mut declarations);
    let mut result = BTreeMap::new();
    for statement in declarations {
        let p::Stmt::FunctionDef(f) = statement else {
            continue;
        };
        if program.generator_functions.contains_key(f.name.as_str())
            || program.async_functions.contains(f.name.as_str())
        {
            continue;
        }
        let signature = &program.functions[f.name.as_str()];
        let mut locals = Locals {
            program,
            variables: signature.parameters.iter().cloned().collect(),
        };
        for statement in &f.body {
            locals.visit_stmt(statement.clone());
        }
        let selected = owned_maps(&f.body, &locals.variables, program)
            .into_iter()
            .filter(|name| {
                !signature
                    .parameters
                    .iter()
                    .any(|(parameter, _)| parameter == name)
            })
            .collect::<BTreeSet<_>>();
        if !selected.is_empty() {
            result.insert(f.name.to_string(), selected);
        }
    }
    result
}
impl Visitor for Escapes<'_> {
    fn visit_expr_name(&mut self, name: p::ExprName) {
        if self.candidates.contains(name.id.as_str()) {
            self.rejected.insert(name.id.to_string());
        }
    }
    fn visit_stmt_return(&mut self, node: p::StmtReturn) {
        if let Some(value) = node.value {
            if !matches!(&*value, p::Expr::Name(name) if self.transfers.contains(name.id.as_str())) {
                self.visit_expr(*value);
            }
        }
    }
    fn visit_stmt_ann_assign(&mut self, node: p::StmtAnnAssign) {
        if let p::Expr::Name(name) = &*node.target {
            if self.candidates.contains(name.id.as_str()) {
                let initialization = match node.value.as_deref() {
                    Some(p::Expr::List(_)) => true,
                    Some(p::Expr::BinOp(binary)) if binary.op == p::Operator::Mult => {
                        matches!(&*binary.left, p::Expr::List(_))
                            && self.program.expression_type(&binary.right) == Some(&Type::Int)
                            || matches!(&*binary.right, p::Expr::List(_))
                                && self.program.expression_type(&binary.left) == Some(&Type::Int)
                    }
                    _ => false,
                };
                if !initialization || !self.initialized.insert(name.id.to_string()) {
                    self.rejected.insert(name.id.to_string());
                }
                if let Some(value) = node.value {
                    self.visit_expr(*value);
                }
                return;
            }
        }
        self.generic_visit_stmt_ann_assign(node);
    }
    fn visit_expr_subscript(&mut self, node: p::ExprSubscript) {
        if !self.direct(&node.value) {
            self.visit_expr(*node.value);
        }
        self.visit_expr(*node.slice);
    }
    fn visit_expr_call(&mut self, node: p::ExprCall) {
        if let p::Expr::Name(function) = &*node.func {
            let name = function.id.as_str();
            if !self.variables.contains_key(name) && !self.program.globals.contains_key(name) {
                if let Some(bound) = effects::call_parameters(self.program, name, &node) {
                    if let Some(summary) = self.effects.get(name).cloned() {
                        for (argument, parameter) in bound {
                            if self.direct(argument)
                                && summary.borrowed_parameters.contains(&parameter)
                            {
                                continue;
                            }
                            self.visit_expr(argument.clone());
                        }
                        return;
                    }
                }
            }
        }
        let observing = matches!(&*node.func, p::Expr::Name(name) if (matches!(name.id.as_str(), "len"|"print"|"str"|"repr"|"bool"|"sum") || matches!(name.id.as_str(),"min"|"max")&&node.args.len()==1) && !self.program.functions.contains_key(name.id.as_str()) && !self.program.globals.contains_key(name.id.as_str()) && !self.program.classes.contains_key(name.id.as_str()) && !self.program.exception_classes.contains_key(name.id.as_str()) && !self.variables.contains_key(name.id.as_str()));
        let local_method = matches!(&*node.func, p::Expr::Attribute(a) if self.direct(&a.value) && matches!(a.attr.as_str(), "append"|"pop"|"clear"));
        if !local_method {
            self.visit_expr(*node.func);
        }
        for argument in node.args {
            if !observing || !self.direct(&argument) {
                self.visit_expr(argument);
            }
        }
        for keyword in node.keywords {
            self.visit_expr(keyword.value);
        }
    }
    fn visit_stmt_for(&mut self, node: p::StmtFor) {
        if !self.direct(&node.iter) {
            self.visit_expr(*node.iter);
        }
        self.visit_expr(*node.target);
        for statement in node.body.into_iter().chain(node.orelse) {
            self.visit_stmt(statement);
        }
    }
    fn visit_stmt_function_def(&mut self, _: p::StmtFunctionDef) {
        self.protected = true;
    }
    fn visit_stmt_async_function_def(&mut self, _: p::StmtAsyncFunctionDef) {
        self.protected = true;
    }
    fn visit_expr_lambda(&mut self, _: p::ExprLambda) {
        self.protected = true;
    }
    fn visit_expr_yield(&mut self, _: p::ExprYield) {
        self.protected = true;
    }
    fn visit_expr_yield_from(&mut self, _: p::ExprYieldFrom) {
        self.protected = true;
    }
    fn visit_expr_await(&mut self, _: p::ExprAwait) {
        self.protected = true;
    }
    fn visit_stmt_try(&mut self, _: p::StmtTry) {
        self.protected = true;
    }
    fn visit_stmt_with(&mut self, _: p::StmtWith) {
        self.protected = true;
    }
    fn visit_stmt_async_with(&mut self, _: p::StmtAsyncWith) {
        self.protected = true;
    }
}
