use crate::{frontend::Program, types::Type};
use rustpython_ast::Visitor;
use rustpython_parser::ast as p;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParamEffects {
    pub read: bool,
    pub write: bool,
    pub returns: bool,
    pub stores: bool,
    pub captures: bool,
    pub escapes: bool,
}
impl ParamEffects {
    fn merge(&mut self, other: &Self) {
        self.read |= other.read;
        self.write |= other.write;
        self.returns |= other.returns;
        self.stores |= other.stores;
        self.captures |= other.captures;
        self.escapes |= other.escapes;
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FunctionEffects {
    pub parameters: BTreeMap<String, ParamEffects>,
    pub borrowed_parameters: BTreeSet<String>,
}
pub(crate) fn scalar_list(ty: &Type) -> bool {
    matches!(ty, Type::List(item) if matches!(item.as_ref(), Type::Int|Type::Float|Type::Bool|Type::Str|Type::None))
}

/// Bind only statically explicit arguments. Pack expansion and callable values
/// retain the existing shared ABI rather than guessing their effects.
pub(crate) fn call_parameters<'a>(
    program: &Program,
    function: &str,
    call: &'a p::ExprCall,
) -> Option<Vec<(&'a p::Expr, String)>> {
    let signature = program.functions.get(function)?;
    let layout = program.call_layouts.get(function);
    let positional = layout
        .map(|layout| layout.positional.clone())
        .unwrap_or_else(|| {
            signature
                .parameters
                .iter()
                .map(|(name, _)| name.clone())
                .collect()
        });
    let mut result = Vec::new();
    for (index, argument) in call.args.iter().enumerate() {
        if matches!(argument, p::Expr::Starred(_)) {
            return None;
        }
        let parameter = positional
            .get(index)
            .or_else(|| layout.and_then(|layout| layout.vararg.as_ref()))?
            .clone();
        result.push((argument, parameter));
    }
    for keyword in &call.keywords {
        let name = keyword.arg.as_ref()?.as_str();
        let parameter = if signature
            .parameters
            .iter()
            .any(|(parameter, _)| parameter == name)
        {
            name.to_owned()
        } else {
            layout.and_then(|layout| layout.kwarg.clone())?
        };
        result.push((&keyword.value, parameter));
    }
    Some(result)
}

#[derive(Clone)]
struct Edge {
    caller_parameter: String,
    callee: String,
    callee_parameter: String,
}
#[derive(Default)]
struct Names(BTreeSet<String>);
impl Visitor for Names {
    fn visit_expr_name(&mut self, node: p::ExprName) {
        if node.ctx == p::ExprContext::Store {
            self.0.insert(node.id.to_string());
        }
    }
    fn visit_stmt_function_def(&mut self, node: p::StmtFunctionDef) {
        self.0.insert(node.name.to_string());
    }
    fn visit_stmt_async_function_def(&mut self, node: p::StmtAsyncFunctionDef) {
        self.0.insert(node.name.to_string());
    }
}

pub fn summaries(program: &Program) -> BTreeMap<String, FunctionEffects> {
    let mut declarations = Vec::new();
    crate::modules::module_declarations(&program.body, &mut declarations);
    let mut all = BTreeMap::new();
    let mut calls = BTreeMap::new();
    let mut unsupported = BTreeSet::new();
    for statement in declarations {
        let (name, body) = match statement {
            p::Stmt::FunctionDef(function) => (function.name.to_string(), function.body),
            p::Stmt::AsyncFunctionDef(function) => (function.name.to_string(), function.body),
            _ => continue,
        };
        let Some(signature) = program.functions.get(&name) else {
            continue;
        };
        let parameters = signature
            .parameters
            .iter()
            .filter(|(_, ty)| scalar_list(ty))
            .map(|(name, _)| (name.clone(), ParamEffects::default()))
            .collect();
        let mut locals = Names(
            signature
                .parameters
                .iter()
                .map(|(name, _)| name.clone())
                .collect(),
        );
        for statement in &body {
            locals.visit_stmt(statement.clone());
        }
        let mut scan = Scan {
            program,
            effects: FunctionEffects {
                parameters,
                borrowed_parameters: BTreeSet::new(),
            },
            edges: Vec::new(),
            locals: locals.0,
            mode: Mode::Read,
            nested: 0,
            retaining: 0,
            opaque_call: 0,
            unsupported: false,
        };
        for statement in body {
            scan.visit_stmt(statement);
        }
        if program.async_functions.contains(&name)
            || program.generator_functions.contains_key(&name)
        {
            for effect in scan.effects.parameters.values_mut() {
                effect.captures = true;
                effect.stores = true;
                effect.escapes = true;
            }
            scan.unsupported = true;
        }
        if scan.unsupported {
            unsupported.insert(name.clone());
        }
        calls.insert(name.clone(), scan.edges);
        all.insert(name, scan.effects);
    }
    // This finite boolean lattice converges for recursive SCCs without relying
    // on declaration order. Unknown/opaque callees remain escaping.
    loop {
        let previous = all.clone();
        for (function, edges) in &calls {
            for edge in edges {
                let inherited = previous
                    .get(&edge.callee)
                    .and_then(|function| function.parameters.get(&edge.callee_parameter));
                let target = all
                    .get_mut(function)
                    .unwrap()
                    .parameters
                    .get_mut(&edge.caller_parameter)
                    .unwrap();
                if let Some(inherited) = inherited {
                    target.merge(inherited);
                } else {
                    target.escapes = true;
                    target.stores = true;
                }
                if unsupported.contains(&edge.callee) {
                    target.escapes = true;
                }
            }
        }
        if previous == all {
            break;
        }
    }
    for (name, function) in &mut all {
        if !unsupported.contains(name) {
            function.borrowed_parameters = function
                .parameters
                .iter()
                .filter(|(_, effect)| !effect.escapes)
                .map(|(name, _)| name.clone())
                .collect();
        }
    }
    all
}

#[derive(Clone, Copy)]
enum Mode {
    Read,
    Store,
    Return,
}
struct Scan<'a> {
    program: &'a Program,
    effects: FunctionEffects,
    edges: Vec<Edge>,
    locals: BTreeSet<String>,
    mode: Mode,
    nested: usize,
    retaining: usize,
    opaque_call: usize,
    unsupported: bool,
}
impl Scan<'_> {
    fn parameter(&self, node: &p::Expr) -> Option<String> {
        match node {
            p::Expr::Name(name) if self.effects.parameters.contains_key(name.id.as_str()) => {
                Some(name.id.to_string())
            }
            _ => None,
        }
    }
    fn touch(&mut self, name: &str, write: bool) {
        let effect = self.effects.parameters.get_mut(name).unwrap();
        if write {
            effect.write = true;
        } else {
            effect.read = true;
        }
        if self.nested > 0 {
            effect.captures = true;
            effect.stores = true;
            effect.escapes = true;
        }
    }
    fn opaque(&mut self, name: &str) {
        self.touch(name, false);
        let effect = self.effects.parameters.get_mut(name).unwrap();
        effect.escapes = true;
        if self.retaining > 0 {
            effect.stores = true;
        }
        if self.opaque_call > 0 {
            effect.write = true;
        }
        match self.mode {
            Mode::Store => effect.stores = true,
            Mode::Return => effect.returns = true,
            Mode::Read => {}
        }
    }
}
impl Visitor for Scan<'_> {
    fn visit_expr_name(&mut self, node: p::ExprName) {
        if self.effects.parameters.contains_key(node.id.as_str()) {
            self.opaque(node.id.as_str());
        }
    }
    fn visit_expr_subscript(&mut self, node: p::ExprSubscript) {
        if let Some(name) = self.parameter(&node.value) {
            self.touch(&name, node.ctx == p::ExprContext::Store);
        } else {
            self.visit_expr(*node.value);
        }
        self.visit_expr(*node.slice);
    }
    fn visit_expr_call(&mut self, node: p::ExprCall) {
        if let p::Expr::Attribute(attribute) = &*node.func {
            if let Some(name) = self.parameter(&attribute.value) {
                if matches!(attribute.attr.as_str(), "append" | "pop" | "clear") {
                    self.touch(&name, true);
                    for value in node.args {
                        self.visit_expr(value);
                    }
                    for keyword in node.keywords {
                        self.visit_expr(keyword.value);
                    }
                    return;
                }
            }
        }
        if let p::Expr::Name(function) = &*node.func {
            let function = function.id.as_str();
            let static_name =
                !self.locals.contains(function) && !self.program.globals.contains_key(function);
            let observer = matches!(function, "len" | "print" | "str" | "repr" | "bool" | "sum")
                || matches!(function, "min" | "max") && node.args.len() == 1;
            if static_name
                && observer
                && !self.program.functions.contains_key(function)
                && !self.program.classes.contains_key(function)
                && !self.program.exception_classes.contains_key(function)
            {
                for value in node.args {
                    if let Some(name) = self.parameter(&value) {
                        self.touch(&name, false);
                    } else {
                        self.visit_expr(value);
                    }
                }
                for keyword in node.keywords {
                    self.visit_expr(keyword.value);
                }
                return;
            }
            if static_name && self.program.functions.contains_key(function) {
                if let Some(bound) = call_parameters(self.program, function, &node) {
                    for (argument, parameter) in bound {
                        if let Some(name) = self.parameter(argument) {
                            if self.nested > 0 {
                                self.opaque(&name);
                            } else {
                                self.edges.push(Edge {
                                    caller_parameter: name,
                                    callee: function.into(),
                                    callee_parameter: parameter,
                                });
                            }
                        } else {
                            self.visit_expr(argument.clone());
                        }
                    }
                    return;
                }
            }
        }
        self.retaining += 1;
        self.opaque_call += 1;
        self.generic_visit_expr_call(node);
        self.opaque_call -= 1;
        self.retaining -= 1;
    }
    fn visit_stmt_return(&mut self, node: p::StmtReturn) {
        let previous = self.mode;
        self.mode = Mode::Return;
        if let Some(value) = node.value {
            self.visit_expr(*value);
        }
        self.mode = previous;
    }
    fn visit_stmt_for(&mut self, node: p::StmtFor) {
        if let Some(name) = self.parameter(&node.iter) {
            self.touch(&name, false);
        } else {
            self.visit_expr(*node.iter);
        }
        self.visit_expr(*node.target);
        for statement in node.body.into_iter().chain(node.orelse) {
            self.visit_stmt(statement);
        }
    }
    fn visit_expr_list(&mut self, node: p::ExprList) {
        self.retaining += 1;
        self.generic_visit_expr_list(node);
        self.retaining -= 1;
    }
    fn visit_expr_tuple(&mut self, node: p::ExprTuple) {
        self.retaining += 1;
        self.generic_visit_expr_tuple(node);
        self.retaining -= 1;
    }
    fn visit_expr_dict(&mut self, node: p::ExprDict) {
        self.retaining += 1;
        self.generic_visit_expr_dict(node);
        self.retaining -= 1;
    }
    fn visit_expr_set(&mut self, node: p::ExprSet) {
        self.retaining += 1;
        self.generic_visit_expr_set(node);
        self.retaining -= 1;
    }
    fn visit_stmt_assign(&mut self, node: p::StmtAssign) {
        let previous = self.mode;
        self.mode = Mode::Store;
        self.generic_visit_stmt_assign(node);
        self.mode = previous;
    }
    fn visit_stmt_ann_assign(&mut self, node: p::StmtAnnAssign) {
        let previous = self.mode;
        self.mode = Mode::Store;
        self.generic_visit_stmt_ann_assign(node);
        self.mode = previous;
    }
    fn visit_expr_lambda(&mut self, node: p::ExprLambda) {
        self.nested += 1;
        self.unsupported = true;
        self.generic_visit_expr_lambda(node);
        self.nested -= 1;
    }
    fn visit_stmt_function_def(&mut self, node: p::StmtFunctionDef) {
        self.nested += 1;
        self.unsupported = true;
        self.generic_visit_stmt_function_def(node);
        self.nested -= 1;
    }
    fn visit_stmt_async_function_def(&mut self, node: p::StmtAsyncFunctionDef) {
        self.nested += 1;
        self.unsupported = true;
        self.generic_visit_stmt_async_function_def(node);
        self.nested -= 1;
    }
    fn visit_stmt_try(&mut self, node: p::StmtTry) {
        self.unsupported = true;
        self.generic_visit_stmt_try(node);
    }
    fn visit_stmt_with(&mut self, node: p::StmtWith) {
        self.unsupported = true;
        self.generic_visit_stmt_with(node);
    }
    fn visit_stmt_async_with(&mut self, node: p::StmtAsyncWith) {
        self.unsupported = true;
        self.generic_visit_stmt_async_with(node);
    }
}
