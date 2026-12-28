//! Prove a short read phase of a freshly allocated scalar list quiescent.
//!
//! Every escape must be a direct argument to a checked, non-retaining worker.
//! The exact handles of all such workers must have successfully joined before
//! the loop. Unknown aliases and control-flow merges keep ordinary iteration.
use crate::{frontend::Program, types::Type};
use rustpython_ast::{Ranged, Visitor};
use rustpython_parser::ast as p;
use std::collections::{BTreeMap, BTreeSet};

fn scalar(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Int | Type::Float | Type::Bool | Type::Str | Type::None
    )
}

fn scalar_list(ty: &Type) -> bool {
    matches!(ty, Type::List(item) if scalar(item))
}

#[derive(Default)]
struct Names(BTreeSet<String>);
impl Visitor for Names {
    fn visit_expr_name(&mut self, node: p::ExprName) {
        self.0.insert(node.id.to_string());
    }
}
fn names(expression: &p::Expr) -> BTreeSet<String> {
    let mut result = Names::default();
    result.visit_expr(expression.clone());
    result.0
}

#[derive(Default)]
struct Bindings {
    locals: BTreeSet<String>,
    globals: BTreeSet<String>,
}
impl Visitor for Bindings {
    fn visit_expr_name(&mut self, node: p::ExprName) {
        if node.ctx != p::ExprContext::Load {
            self.locals.insert(node.id.to_string());
        }
    }
    fn visit_stmt_global(&mut self, node: p::StmtGlobal) {
        self.globals
            .extend(node.names.into_iter().map(|n| n.to_string()));
    }
    fn visit_stmt_function_def(&mut self, _: p::StmtFunctionDef) {}
}

#[derive(Default)]
struct Closed {
    depth: usize,
    open: bool,
    definitions: BTreeMap<String, usize>,
    writes: BTreeSet<String>,
}
impl Visitor for Closed {
    fn visit_stmt_function_def(&mut self, node: p::StmtFunctionDef) {
        self.open |= self.depth != 0;
        *self.definitions.entry(node.name.to_string()).or_default() += 1;
        self.depth += 1;
        self.generic_visit_stmt_function_def(node);
        self.depth -= 1;
    }
    fn visit_expr_name(&mut self, node: p::ExprName) {
        if node.ctx != p::ExprContext::Load {
            self.writes.insert(node.id.to_string());
        }
    }
    fn visit_expr_lambda(&mut self, _: p::ExprLambda) {
        self.open = true;
    }
    fn visit_expr_generator_exp(&mut self, _: p::ExprGeneratorExp) {
        self.open = true;
    }
    fn visit_stmt_class_def(&mut self, _: p::StmtClassDef) {
        self.open = true;
    }
    fn visit_stmt_async_function_def(&mut self, _: p::StmtAsyncFunctionDef) {
        self.open = true;
    }
}

#[derive(Clone, Default)]
struct Candidate {
    pending: BTreeSet<String>,
    shared: bool,
    batch_blocked: bool,
    append_spawns: BTreeMap<u32, AppendBatchSpawn>,
}

/// A direct spawn in a closed append phase with no intermediate observers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppendBatchSpawn {
    pub worker: String,
    pub list_parameter: usize,
}
#[derive(Default)]
struct State {
    lists: BTreeMap<String, Candidate>,
}
impl State {
    fn uses(&mut self, expression: &p::Expr) {
        let used = names(expression);
        self.lists
            .retain(|name, list| !used.contains(name) && list.pending.is_disjoint(&used));
    }
    fn overwrite(&mut self, name: &str) {
        self.lists.remove(name);
        self.lists.retain(|_, list| !list.pending.contains(name));
    }
}

fn contains_call(expression: &p::Expr) -> bool {
    #[derive(Default)]
    struct Calls(bool);
    impl Visitor for Calls {
        fn visit_expr_call(&mut self, _: p::ExprCall) {
            self.0 = true;
        }
    }
    let mut calls = Calls::default();
    calls.visit_expr(expression.clone());
    calls.0
}

struct Analysis<'a> {
    program: &'a Program,
    workers: BTreeMap<String, usize>,
    global_touches: BTreeSet<String>,
    loops: BTreeMap<u32, String>,
    batch_workers: BTreeSet<String>,
    append_spawns: BTreeMap<u32, AppendBatchSpawn>,
}
struct Scope {
    local: BTreeSet<String>,
    global: BTreeSet<String>,
    module: bool,
}

impl Analysis<'_> {
    fn builtin(&self, name: &str, scope: &Scope) -> bool {
        !scope.local.contains(name)
            && !self.program.globals.contains_key(name)
            && !self.program.functions.contains_key(name)
            && !self.program.classes.contains_key(name)
            && !self.program.exception_classes.contains_key(name)
    }

    fn pure(&self, e: &p::Expr, scope: &Scope) -> bool {
        if !self.program.expression_type(e).is_some_and(scalar) {
            return false;
        }
        match e {
            p::Expr::Name(_) | p::Expr::Constant(_) => true,
            p::Expr::BinOp(n) => self.pure(&n.left, scope) && self.pure(&n.right, scope),
            p::Expr::UnaryOp(n) => self.pure(&n.operand, scope),
            p::Expr::BoolOp(n) => n.values.iter().all(|e| self.pure(e, scope)),
            p::Expr::Compare(n) => {
                self.pure(&n.left, scope) && n.comparators.iter().all(|e| self.pure(e, scope))
            }
            p::Expr::IfExp(n) => {
                self.pure(&n.test, scope)
                    && self.pure(&n.body, scope)
                    && self.pure(&n.orelse, scope)
            }
            _ => false,
        }
    }

    fn scalar_target(&self, e: &p::Expr) -> bool {
        matches!(e, p::Expr::Name(_)) && self.program.expression_type(e).is_some_and(scalar)
    }

    fn range(&self, e: &p::Expr, scope: &Scope) -> bool {
        let p::Expr::Call(call) = e else {
            return false;
        };
        matches!(&*call.func,p::Expr::Name(n) if n.id.as_str()=="range")
            && self.builtin("range", scope)
            && call.keywords.is_empty()
            && (1..=3).contains(&call.args.len())
            && call.args.iter().all(|e| self.pure(e, scope))
    }

    // Calls are excluded while the guard is held. The worker checker has one
    // extra operation: appending a scalar to its sole list parameter.
    fn body(&self, body: &[p::Stmt], scope: &Scope, worker: Option<&str>) -> bool {
        body.iter().all(|statement| match statement {
            p::Stmt::AnnAssign(n) => {
                self.scalar_target(&n.target)
                    && n.value.as_ref().is_none_or(|e| self.pure(e, scope))
            }
            p::Stmt::Assign(n) => {
                n.targets.iter().all(|e| self.scalar_target(e)) && self.pure(&n.value, scope)
            }
            p::Stmt::AugAssign(n) => self.scalar_target(&n.target) && self.pure(&n.value, scope),
            p::Stmt::Expr(n) => {
                if self.pure(&n.value, scope) {
                    return true;
                }
                let Some(worker) = worker else {
                    return false;
                };
                let p::Expr::Call(call) = &*n.value else {
                    return false;
                };
                let p::Expr::Attribute(a) = &*call.func else {
                    return false;
                };
                a.attr.as_str() == "append"
                    && matches!(&*a.value,p::Expr::Name(n) if n.id.as_str()==worker)
                    && call.args.len() == 1
                    && call.keywords.is_empty()
                    && self.pure(&call.args[0], scope)
            }
            p::Stmt::For(n) => {
                self.scalar_target(&n.target)
                    && self.range(&n.iter, scope)
                    && self.body(&n.body, scope, worker)
                    && self.body(&n.orelse, scope, worker)
            }
            p::Stmt::While(n) => {
                self.pure(&n.test, scope)
                    && self.body(&n.body, scope, worker)
                    && self.body(&n.orelse, scope, worker)
            }
            p::Stmt::If(n) => {
                self.pure(&n.test, scope)
                    && self.body(&n.body, scope, worker)
                    && self.body(&n.orelse, scope, worker)
            }
            p::Stmt::Return(n) => n.value.as_ref().is_none_or(|e| {
                if worker.is_some() {
                    matches!(&**e,p::Expr::Constant(c) if c.value==p::Constant::None)
                } else {
                    self.pure(e, scope)
                }
            }),
            p::Stmt::Pass(_) | p::Stmt::Break(_) | p::Stmt::Continue(_) => true,
            _ => false,
        })
    }

    fn fresh(&self, expression: &p::Expr, scope: &Scope) -> bool {
        matches!(expression,p::Expr::List(n) if n.elts.iter().all(|e| self.pure(e,scope)))
    }

    fn spawn_call<'b>(&self, expression: &'b p::Expr, scope: &Scope) -> Option<&'b p::ExprCall> {
        let expression = if let p::Expr::Subscript(subscript) = expression {
            let p::Expr::Tuple(tuple) = &*subscript.value else {
                return None;
            };
            if tuple.elts.len() != 2
                || !matches!(&*subscript.slice,p::Expr::Constant(c) if matches!(&c.value,p::Constant::Int(v) if v.to_string()=="1"))
            {
                return None;
            }
            let p::Expr::Call(guard) = &tuple.elts[0] else {
                return None;
            };
            if !matches!(&*guard.func,p::Expr::Name(n) if n.id.as_str()=="_pyrust_alias_epoch_guard")
                || !self.builtin("_pyrust_alias_epoch_guard", scope)
                || guard.args.len() != 1
                || !guard.keywords.is_empty()
                || !matches!(&guard.args[0], p::Expr::Name(_))
                || !self
                    .program
                    .expression_type(&guard.args[0])
                    .is_some_and(|t| *t == Type::ModuleEpoch)
            {
                return None;
            }
            // The real spawn expression is still lowered normally. In
            // particular its native-import epoch guard remains before args.
            &tuple.elts[1]
        } else {
            expression
        };
        let p::Expr::Call(call) = expression else {
            return None;
        };
        (matches!(&*call.func,p::Expr::Name(n) if n.id.as_str()=="_pyrust_concurrent_spawn")
            && self.builtin("_pyrust_concurrent_spawn", scope))
        .then_some(call)
    }

    fn assignment(
        &self,
        target: &p::Expr,
        value: Option<&p::Expr>,
        state: &mut State,
        scope: &Scope,
    ) {
        let p::Expr::Name(target) = target else {
            // Index and attribute target evaluation can itself invoke helpers
            // which rebind a handle; do not retain any fact across that store.
            state.lists.clear();
            return;
        };
        let name = target.id.as_str();
        state.overwrite(name);
        let Some(value) = value else {
            return;
        };
        if let Some(call) = self.spawn_call(value, scope)
            && call.keywords.is_empty()
            && let Some(p::Expr::Name(function)) = call.args.first()
            && !scope.local.contains(function.id.as_str())
            && let Some(index) = self.workers.get(function.id.as_str())
            && let Some(p::Expr::Name(argument)) = call.args.get(index + 1)
        {
            let signature = &self.program.functions[function.id.as_str()];
            if call.args.len() == signature.parameters.len() + 1
                && call
                    .args
                    .iter()
                    .skip(1)
                    .enumerate()
                    .all(|(i, e)| i == *index || self.pure(e, scope))
            {
                if let Some(list) = state.lists.get_mut(argument.id.as_str()) {
                    list.pending.insert(name.to_owned());
                    list.shared = true;
                    if self.batch_workers.contains(function.id.as_str()) {
                        list.append_spawns.insert(
                            call.start().into(),
                            AppendBatchSpawn {
                                worker: function.id.to_string(),
                                list_parameter: *index,
                            },
                        );
                    } else {
                        list.batch_blocked = true;
                    }
                }
                return;
            }
        }
        if contains_call(value) {
            // A helper can rebind a module-level handle or list without an
            // explicit argument. Only the checked spawn/join paths cross calls.
            state.lists.clear();
        } else {
            state.uses(value);
        }
        if self
            .program
            .expression_type(&p::Expr::Name(target.clone()))
            .is_some_and(scalar_list)
            && self.fresh(value, scope)
            && (!(scope.module || scope.global.contains(name))
                || !self.global_touches.contains(name))
        {
            state.lists.insert(name.to_owned(), Candidate::default());
        }
    }

    fn suite(&mut self, body: &[p::Stmt], scope: &Scope) {
        let mut state = State::default();
        for statement in body {
            match statement {
                p::Stmt::AnnAssign(n) => {
                    self.assignment(&n.target, n.value.as_deref(), &mut state, scope)
                }
                p::Stmt::Assign(n) if n.targets.len() == 1 => {
                    self.assignment(&n.targets[0], Some(&n.value), &mut state, scope)
                }
                p::Stmt::Expr(n) => {
                    if let p::Expr::Call(call) = &*n.value
                        && call.args.is_empty()
                        && call.keywords.is_empty()
                        && let p::Expr::Attribute(attribute) = &*call.func
                        && attribute.attr.as_str() == "join"
                        && let p::Expr::Name(handle) = &*attribute.value
                        && self
                            .program
                            .expression_type(&attribute.value)
                            .is_some_and(|t| matches!(t, Type::Thread(_)))
                    {
                        for list in state.lists.values_mut() {
                            list.pending.remove(handle.id.as_str());
                        }
                    } else if contains_call(&n.value) {
                        state.lists.clear();
                    } else {
                        state.uses(&n.value);
                    }
                }
                p::Stmt::For(n) => {
                    if let p::Expr::Name(source) = &*n.iter
                        && state
                            .lists
                            .get(source.id.as_str())
                            .is_some_and(|list| list.shared && list.pending.is_empty())
                        && self.scalar_target(&n.target)
                        && self.body(&n.body, scope, None)
                    {
                        self.loops.insert(n.start().into(), source.id.to_string());
                        let list = &state.lists[source.id.as_str()];
                        if !list.batch_blocked {
                            self.append_spawns.extend(list.append_spawns.clone());
                        }
                    }
                    // Each nested suite starts from a fresh allocation proof;
                    // facts are never carried across unknown loop/branch exits.
                    self.suite(&n.body, scope);
                    self.suite(&n.orelse, scope);
                    state = State::default();
                }
                p::Stmt::If(n) => {
                    self.suite(&n.body, scope);
                    self.suite(&n.orelse, scope);
                    state = State::default();
                }
                p::Stmt::While(n) => {
                    self.suite(&n.body, scope);
                    self.suite(&n.orelse, scope);
                    state = State::default();
                }
                p::Stmt::Pass(_) => {}
                // All other statements can have hidden evaluation, protected
                // cleanup, rebinding, or escape effects. Do not infer through.
                _ => state = State::default(),
            }
        }
    }
}

/// For-loop source offsets whose fresh scalar list has no remaining writers.
fn analyze(program: &Program) -> (BTreeMap<u32, String>, BTreeMap<u32, AppendBatchSpawn>) {
    if !program.module_initializers.is_empty()
        || program
            .source_map
            .as_ref()
            .is_some_and(|s| s.files().len() > 1)
        || !program.sdk.functions.is_empty()
        || !program.sdk.types.is_empty()
        || !program.classes.is_empty()
        || !program.async_functions.is_empty()
        || !program.generator_functions.is_empty()
        || !program.generic_instances.is_empty()
    {
        return (BTreeMap::new(), BTreeMap::new());
    }
    let mut closed = Closed::default();
    for statement in &program.body {
        closed.visit_stmt(statement.clone());
    }
    if closed.open {
        return (BTreeMap::new(), BTreeMap::new());
    }
    let mut declarations = Vec::new();
    crate::modules::module_declarations(&program.body, &mut declarations);
    let mut definitions = Vec::new();
    let mut global_touches = BTreeSet::new();
    for statement in declarations {
        let p::Stmt::FunctionDef(function) = statement else {
            continue;
        };
        let mut scope = Bindings::default();
        if let Some(signature) = program.functions.get(function.name.as_str()) {
            scope
                .locals
                .extend(signature.parameters.iter().map(|(n, _)| n.clone()));
        }
        let mut touched = Names::default();
        for s in &function.body {
            scope.visit_stmt(s.clone());
            touched.visit_stmt(s.clone());
        }
        for name in &scope.globals {
            scope.locals.remove(name);
        }
        global_touches.extend(touched.0.into_iter().filter(|n| {
            !scope.locals.contains(n) && program.globals.get(n).is_some_and(scalar_list)
        }));
        definitions.push((
            function,
            Scope {
                local: scope.locals,
                global: scope.globals,
                module: false,
            },
        ));
    }
    let mut analysis = Analysis {
        program,
        workers: BTreeMap::new(),
        global_touches,
        loops: BTreeMap::new(),
        batch_workers: BTreeSet::new(),
        append_spawns: BTreeMap::new(),
    };
    for (function, scope) in &definitions {
        let Some(signature) = program.functions.get(function.name.as_str()) else {
            continue;
        };
        let lists = signature
            .parameters
            .iter()
            .enumerate()
            .filter(|(_, (_, t))| scalar_list(t))
            .collect::<Vec<_>>();
        if lists.len() == 1
            && signature.return_type == Type::None
            && signature
                .parameters
                .iter()
                .all(|(_, t)| scalar(t) || scalar_list(t))
            && function.decorator_list.is_empty()
            && function.type_params.is_empty()
            && function
                .args
                .posonlyargs
                .iter()
                .chain(&function.args.args)
                .chain(&function.args.kwonlyargs)
                .all(|a| a.default.is_none())
            && function.args.vararg.is_none()
            && function.args.kwarg.is_none()
            && closed.definitions.get(function.name.as_str()) == Some(&1)
            && !closed.writes.contains(function.name.as_str())
            && analysis.body(&function.body, scope, Some(&lists[0].1.0))
        {
            analysis
                .workers
                .insert(function.name.to_string(), lists[0].0);
            if batch_worker(program, function, signature, scope, lists[0].0) {
                analysis.batch_workers.insert(function.name.to_string());
            }
        }
    }
    for (function, scope) in definitions {
        analysis.suite(&function.body, &scope);
    }
    let mut module = Bindings::default();
    for statement in &program.body {
        module.visit_stmt(statement.clone());
    }
    analysis.suite(
        &program.body,
        &Scope {
            local: module.locals,
            global: BTreeSet::new(),
            module: true,
        },
    );
    (analysis.loops, analysis.append_spawns)
}

/// For-loop source offsets whose fresh scalar list has no remaining writers.
pub fn report(program: &Program) -> BTreeMap<u32, String> {
    analyze(program).0
}

/// Only append-only, finite writers whose complete list phase has no observer.
/// Each worker keeps its append order. Running one complete worker before the
/// next is one already-legal interleaving of this closed phase; no source-level
/// callback, wait, alias or intermediate read may observe its boundaries.
pub fn append_batches(program: &Program) -> BTreeMap<u32, AppendBatchSpawn> {
    analyze(program).1
}

fn batch_worker(
    program: &Program,
    function: &p::StmtFunctionDef,
    signature: &crate::frontend::Signature,
    scope: &Scope,
    list_index: usize,
) -> bool {
    if !matches!(&signature.parameters[list_index].1, Type::List(item) if item.as_ref() == &Type::Int)
        || signature
            .parameters
            .iter()
            .enumerate()
            .any(|(index, (_, ty))| {
                index != list_index && !matches!(ty, Type::Int | Type::Bool | Type::None)
            })
        || !scope.global.is_empty()
    {
        return false;
    }
    struct LocalOnly<'a> {
        program: &'a Program,
        locals: &'a BTreeSet<String>,
        builtin_range: bool,
        rejected: bool,
    }
    impl Visitor for LocalOnly<'_> {
        fn visit_stmt_ann_assign(&mut self, node: p::StmtAnnAssign) {
            // Type annotations are checked statically, not worker operations.
            self.visit_expr(*node.target);
            if let Some(value) = node.value {
                self.visit_expr(*value);
            }
        }
        fn visit_expr_name(&mut self, node: p::ExprName) {
            if node.ctx == p::ExprContext::Load
                && !self.locals.contains(node.id.as_str())
                && !(node.id.as_str() == "range" && self.builtin_range)
            {
                self.rejected = true;
            }
        }
        fn visit_expr(&mut self, node: p::Expr) {
            if self
                .program
                .expression_type(&node)
                .is_some_and(|ty| matches!(ty, Type::Float | Type::Str))
            {
                self.rejected = true;
            }
            self.generic_visit_expr(node);
        }
        fn visit_stmt_while(&mut self, _: p::StmtWhile) {
            self.rejected = true;
        }
    }
    let mut checker = LocalOnly {
        program,
        locals: &scope.local,
        builtin_range: !program.globals.contains_key("range")
            && !program.functions.contains_key("range")
            && !program.classes.contains_key("range")
            && !program.exception_classes.contains_key("range"),
        rejected: false,
    };
    for statement in &function.body {
        checker.visit_stmt(statement.clone());
    }
    !checker.rejected
}
