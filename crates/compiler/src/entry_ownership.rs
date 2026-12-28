//! Scalar module bindings with no observer outside entry execution can use
//! ordinary native locals. Shared/imported/captured bindings keep Global slots.
use crate::{frontend::Program, types::Type};
use rustpython_ast::Visitor;
use rustpython_parser::ast as p;
use std::collections::{BTreeMap, BTreeSet};

/// Recover a user binding through the loader's recorded symbol map, rather
/// than treating the spelling of an internal-looking name as provenance.
fn user_binding<'a>(program: &'a Program, generated: &'a str) -> Option<&'a str> {
    match &program.source_map {
        Some(map) => {
            let [file] = map.files() else {
                return None;
            };
            file.symbols
                .iter()
                .find_map(|(original, name)| (name == generated).then_some(original.as_str()))
        }
        None => Some(generated),
    }
}

/// Native locals must also satisfy Rust's definite-initialization rules.
/// Module slots intentionally allow delayed definition, so any uncertain read
/// stays on Global instead of changing a runtime NameError into a Rust error.
#[derive(Default)]
struct InitializedReads {
    unsafe_names: BTreeSet<String>,
    unsupported: bool,
}
impl InitializedReads {
    fn expression(&mut self, expression: &p::Expr, initialized: &BTreeSet<String>) {
        struct Loads<'a> {
            initialized: &'a BTreeSet<String>,
            unsafe_names: &'a mut BTreeSet<String>,
        }
        impl Visitor for Loads<'_> {
            fn visit_expr_name(&mut self, node: p::ExprName) {
                if node.ctx == p::ExprContext::Load && !self.initialized.contains(node.id.as_str())
                {
                    self.unsafe_names.insert(node.id.to_string());
                }
            }
        }
        Loads {
            initialized,
            unsafe_names: &mut self.unsafe_names,
        }
        .visit_expr(expression.clone());
    }

    fn store(target: &p::Expr, initialized: &mut BTreeSet<String>) {
        match target {
            p::Expr::Name(name) => {
                initialized.insert(name.id.to_string());
            }
            p::Expr::Tuple(tuple) => {
                for item in &tuple.elts {
                    Self::store(item, initialized);
                }
            }
            p::Expr::List(list) => {
                for item in &list.elts {
                    Self::store(item, initialized);
                }
            }
            _ => {}
        }
    }

    fn suite(&mut self, body: &[p::Stmt], initialized: &mut BTreeSet<String>) {
        for statement in body {
            match statement {
                p::Stmt::AnnAssign(node) => {
                    if let Some(value) = &node.value {
                        self.expression(value, initialized);
                        self.expression(&node.target, initialized);
                        Self::store(&node.target, initialized);
                    }
                }
                p::Stmt::Assign(node) => {
                    self.expression(&node.value, initialized);
                    for target in &node.targets {
                        self.expression(target, initialized);
                        Self::store(target, initialized);
                    }
                }
                p::Stmt::AugAssign(node) => {
                    // The parser marks this target Store, but += reads its
                    // previous value before evaluating and storing the result.
                    if let p::Expr::Name(name) = &*node.target
                        && !initialized.contains(name.id.as_str())
                    {
                        self.unsafe_names.insert(name.id.to_string());
                    }
                    self.expression(&node.target, initialized);
                    self.expression(&node.value, initialized);
                    Self::store(&node.target, initialized);
                }
                p::Stmt::Expr(node) => self.expression(&node.value, initialized),
                p::Stmt::If(node) => {
                    self.expression(&node.test, initialized);
                    let mut yes = initialized.clone();
                    let mut no = initialized.clone();
                    self.suite(&node.body, &mut yes);
                    self.suite(&node.orelse, &mut no);
                    *initialized = yes.intersection(&no).cloned().collect();
                }
                p::Stmt::For(node) => {
                    self.expression(&node.iter, initialized);
                    let mut inside = initialized.clone();
                    self.expression(&node.target, initialized);
                    Self::store(&node.target, &mut inside);
                    self.suite(&node.body, &mut inside);
                    // An empty iterable leaves the target and body-only
                    // assignments undefined. Break may skip the else suite.
                    let mut otherwise = initialized.clone();
                    self.suite(&node.orelse, &mut otherwise);
                    *initialized = initialized.intersection(&otherwise).cloned().collect();
                }
                p::Stmt::While(node) => {
                    self.expression(&node.test, initialized);
                    let mut inside = initialized.clone();
                    self.suite(&node.body, &mut inside);
                    let mut otherwise = initialized.clone();
                    self.suite(&node.orelse, &mut otherwise);
                    *initialized = initialized.intersection(&otherwise).cloned().collect();
                }
                p::Stmt::Assert(node) => {
                    self.expression(&node.test, initialized);
                    if let Some(message) = &node.msg {
                        self.expression(message, initialized);
                    }
                }
                p::Stmt::Raise(node) => {
                    if let Some(error) = &node.exc {
                        self.expression(error, initialized);
                    }
                    if let Some(cause) = &node.cause {
                        self.expression(cause, initialized);
                    }
                }
                p::Stmt::FunctionDef(_)
                | p::Stmt::AsyncFunctionDef(_)
                | p::Stmt::ClassDef(_)
                | p::Stmt::Import(_)
                | p::Stmt::ImportFrom(_)
                | p::Stmt::Global(_)
                | p::Stmt::Nonlocal(_)
                | p::Stmt::Pass(_)
                | p::Stmt::Break(_)
                | p::Stmt::Continue(_) => {}
                // In particular, don't reason through deletion, suspension,
                // protected cleanup, or unimplemented control-flow forms.
                _ => self.unsupported = true,
            }
        }
    }
}

fn reads_global_slot(name: &str) -> bool {
    matches!(
        name,
        "_pyrust_import_value" | "_pyrust_module_get" | "_pyrust_check_import_symbol"
    )
}

/// Loader helpers encode a Global slot in metadata instead of an ExprName.
/// Visit every scope, including immediate entry calls, to keep those slots
/// available to imports and to delayed observers such as worker closures.
#[derive(Default)]
struct HiddenGlobals {
    names: BTreeSet<String>,
    unsupported: bool,
}
impl Visitor for HiddenGlobals {
    fn visit_expr_call(&mut self, node: p::ExprCall) {
        if matches!(&*node.func, p::Expr::Name(name) if reads_global_slot(name.id.as_str())) {
            let strings = node
                .args
                .iter()
                .map(|argument| match argument {
                    p::Expr::Constant(value) => match &value.value {
                        p::Constant::Str(value) => Some(value.as_str()),
                        _ => None,
                    },
                    _ => None,
                })
                .collect::<Option<Vec<_>>>();
            match strings.as_deref() {
                Some([source, _, _]) if node.keywords.is_empty() => {
                    self.names.insert((*source).to_owned());
                }
                _ => self.unsupported = true,
            }
            // The known direct callee is safe; a helper used as an ordinary
            // value below is not, since its eventual slot cannot be resolved.
            for argument in node.args {
                self.visit_expr(argument);
            }
            for keyword in node.keywords {
                self.visit_expr(keyword.value);
            }
        } else {
            self.generic_visit_expr_call(node);
        }
    }

    fn visit_expr_name(&mut self, node: p::ExprName) {
        if reads_global_slot(node.id.as_str()) {
            self.unsupported = true;
        }
    }
}

pub fn report(program: &Program) -> BTreeMap<String, Type> {
    if !program.module_initializers.is_empty()
        || program
            .source_map
            .as_ref()
            .is_some_and(|map| map.files().len() > 1)
        || !program.sdk.functions.is_empty()
        || !program.sdk.types.is_empty()
    {
        return BTreeMap::new();
    }
    let mut hidden = HiddenGlobals::default();
    for statement in &program.body {
        hidden.visit_stmt(statement.clone());
    }
    if hidden.unsupported {
        return BTreeMap::new();
    }
    #[derive(Default)]
    struct Names(BTreeSet<String>);
    impl Visitor for Names {
        fn visit_expr_name(&mut self, name: p::ExprName) {
            self.0.insert(name.id.to_string());
        }
    }
    #[derive(Default)]
    struct Observers {
        names: Names,
        protected: bool,
    }
    impl Visitor for Observers {
        fn visit_stmt_function_def(&mut self, node: p::StmtFunctionDef) {
            self.names.visit_stmt_function_def(node);
        }
        fn visit_stmt_async_function_def(&mut self, node: p::StmtAsyncFunctionDef) {
            self.names.visit_stmt_async_function_def(node);
        }
        fn visit_stmt_class_def(&mut self, node: p::StmtClassDef) {
            self.names.visit_stmt_class_def(node);
        }
        fn visit_expr_lambda(&mut self, node: p::ExprLambda) {
            self.names.visit_expr_lambda(node);
        }
        fn visit_expr_generator_exp(&mut self, node: p::ExprGeneratorExp) {
            self.names.visit_expr_generator_exp(node);
        }
        fn visit_stmt_try(&mut self, _: p::StmtTry) {
            self.protected = true;
        }
        fn visit_stmt_try_star(&mut self, _: p::StmtTryStar) {
            self.protected = true;
        }
        fn visit_stmt_with(&mut self, _: p::StmtWith) {
            self.protected = true;
        }
        fn visit_stmt_async_with(&mut self, _: p::StmtAsyncWith) {
            self.protected = true;
        }
        fn visit_expr_named_expr(&mut self, _: p::ExprNamedExpr) {
            self.protected = true;
        }
    }
    let mut observers = Observers::default();
    for statement in &program.body {
        observers.visit_stmt(statement.clone());
    }
    if observers.protected {
        return BTreeMap::new();
    }
    let mut reads = InitializedReads::default();
    reads.suite(&program.body, &mut BTreeSet::new());
    if reads.unsupported {
        return BTreeMap::new();
    }
    program
        .globals
        .iter()
        .filter(|(name, ty)| {
            user_binding(program, name).is_some_and(|original| !original.starts_with('_'))
                && !observers.names.0.contains(*name)
                && !hidden.names.contains(*name)
                && !reads.unsafe_names.contains(*name)
                && matches!(
                    ty,
                    Type::Int | Type::Float | Type::Bool | Type::None | Type::Str | Type::Range
                )
        })
        .map(|(name, ty)| (name.clone(), ty.clone()))
        .collect()
}
