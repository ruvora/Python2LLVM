use super::{Checker, Flow, Scope, Signature, Type, ast};
use rustpython_ast::{Ranged, Visitor};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug)]
pub struct NestedFunctionInfo {
    pub signature: Signature,
    pub unique_name: String,
    pub is_async: bool,
    pub generator: Option<(Type, Type, Type)>,
    pub locals: BTreeMap<String, Type>,
}

impl NestedFunctionInfo {
    pub fn callable_type(&self) -> Type {
        let returned = if self.is_async {
            Type::Coroutine(Box::new(self.signature.return_type.clone()))
        } else {
            self.signature.return_type.clone()
        };
        Type::Function(
            self.signature
                .parameters
                .iter()
                .map(|(_, ty)| ty.clone())
                .collect(),
            Box::new(returned),
        )
    }
}

impl Checker<'_> {
    pub(super) fn prepare_nested_scope(
        &mut self,
        function: &ast::StmtFunctionDef,
        scope: &mut Scope,
    ) {
        let mut declarations = Declarations::default();
        for statement in &function.body {
            declarations.visit_stmt(statement.clone());
        }
        let mut locals = BTreeMap::new();
        for argument in function
            .args
            .posonlyargs
            .iter()
            .chain(&function.args.args)
            .chain(&function.args.kwonlyargs)
        {
            if let Some(ty) = scope.declared.get(argument.def.arg.as_str()) {
                locals.insert(argument.def.arg.to_string(), ty.clone());
            }
        }
        for argument in [&function.args.vararg, &function.args.kwarg]
            .into_iter()
            .flatten()
        {
            if let Some(ty) = scope.declared.get(argument.arg.as_str()) {
                locals.insert(argument.arg.to_string(), ty.clone());
            }
        }
        for annotation in &declarations.annotations {
            if let ast::Expr::Name(name) = &*annotation.target {
                locals.insert(name.id.to_string(), self.annotation(&annotation.annotation));
            }
        }
        for name in &declarations.exceptions {
            locals.insert(name.clone(), Type::Error);
        }
        for nested in &declarations.functions {
            let key = u32::from(nested.start());
            let unique_name = format!("_pyrust_nested_{key}_{}", nested.name);
            let mut normalized = nested.clone();
            normalized.name = unique_name.clone().into();
            let signature = self.function_signature(&normalized);
            self.register_generator(&normalized, &signature);
            let is_async = declarations.asynchronous.contains(&key);
            if is_async {
                self.async_functions.insert(unique_name.clone());
            }
            let info = NestedFunctionInfo {
                signature,
                unique_name: unique_name.clone(),
                is_async,
                generator: self.generator_functions.get(&unique_name).cloned(),
                locals: BTreeMap::new(),
            };
            locals.insert(nested.name.to_string(), info.callable_type());
            self.nested_functions.insert(key, info);
        }
        for name in declarations.globals.iter().chain(&declarations.nonlocals) {
            locals.remove(name);
        }
        for name in &declarations.nonlocals {
            if !scope
                .enclosing_locals
                .iter()
                .rev()
                .any(|parent| parent.contains_key(name))
            {
                self.error(
                    function,
                    format!("nonlocal '{name}' has no binding in an enclosing function"),
                );
            }
            if declarations.globals.contains(name) {
                self.error(
                    function,
                    format!("'{name}' cannot be both global and nonlocal"),
                );
            }
        }
        scope.lexical_types = locals;
    }

    pub(super) fn check_nested_function(
        &mut self,
        function: &ast::StmtFunctionDef,
        scope: &mut Scope,
    ) -> Flow {
        let key = u32::from(function.start());
        let Some(info) = self.nested_functions.get(&key).cloned() else {
            self.error(function, "nested function has no lexical signature");
            return Flow::Next;
        };
        for argument in function
            .args
            .posonlyargs
            .iter()
            .chain(&function.args.args)
            .chain(&function.args.kwonlyargs)
        {
            if let Some(default) = &argument.default {
                let expected = info
                    .signature
                    .parameters
                    .iter()
                    .find(|(name, _)| name == argument.def.arg.as_str())
                    .map(|(_, ty)| ty.clone())
                    .unwrap_or(Type::None);
                let actual = self.expression(default, scope, Some(&expected));
                self.require(default, &expected, &actual);
            }
        }
        if function.args.vararg.is_some()
            || function.args.kwarg.is_some()
            || !function.args.kwonlyargs.is_empty()
            || function
                .args
                .posonlyargs
                .iter()
                .chain(&function.args.args)
                .any(|argument| argument.default.is_some())
        {
            self.error(function,"nested function values currently require fixed positional parameters without defaults");
        }
        self.possible_exception(scope);
        let callable = info.callable_type();
        if let Some(previous) = scope.declared.get(function.name.as_str()).cloned() {
            if !self.accepts(&previous, &callable) {
                self.error(function,format!("nested function '{}' changes its declared type from {previous} to {callable}",function.name));
            }
        }
        scope
            .declared
            .insert(function.name.to_string(), callable.clone());
        scope.current.insert(function.name.to_string(), callable);
        scope.initialized.insert(function.name.to_string());
        let mut enclosing = scope.enclosing_locals.clone();
        enclosing.push(scope.lexical_types.clone());
        let mut nested_scope = Scope {
            declared: self.globals.clone(),
            current: self.globals.clone(),
            initialized: self.globals.keys().cloned().collect(),
            function_result: Some(
                info.generator
                    .as_ref()
                    .map(|(_, _, result)| result.clone())
                    .unwrap_or_else(|| info.signature.return_type.clone()),
            ),
            generator: info.generator.clone(),
            in_async: info.is_async,
            enclosing_locals: enclosing,
            ..Scope::default()
        };
        for parent in &nested_scope.enclosing_locals {
            nested_scope.declared.extend(parent.clone());
            nested_scope.current.extend(parent.clone());
            nested_scope.initialized.extend(parent.keys().cloned());
        }
        let mut declarations = Declarations::default();
        for statement in &function.body {
            declarations.visit_stmt(statement.clone());
        }
        for name in &declarations.assigned {
            if !declarations.globals.contains(name) && !declarations.nonlocals.contains(name) {
                nested_scope.declared.remove(name);
                nested_scope.current.remove(name);
                nested_scope.initialized.remove(name);
            }
        }
        for name in &declarations.globals {
            if let Some(ty) = self.globals.get(name) {
                nested_scope.declared.insert(name.clone(), ty.clone());
                nested_scope.current.insert(name.clone(), ty.clone());
                nested_scope.initialized.insert(name.clone());
            } else {
                self.error(
                    function,
                    format!("global '{name}' has no module declaration"),
                );
            }
        }
        for (name, ty) in &info.signature.parameters {
            if declarations.nonlocals.contains(name) || declarations.globals.contains(name) {
                self.error(
                    function,
                    format!("parameter '{name}' cannot also be nonlocal or global"),
                );
            }
            nested_scope.declared.insert(name.clone(), ty.clone());
            nested_scope.current.insert(name.clone(), ty.clone());
            nested_scope.initialized.insert(name.clone());
        }
        self.prepare_nested_scope(function, &mut nested_scope);
        if let Some(info) = self.nested_functions.get_mut(&key) {
            info.locals = nested_scope.lexical_types.clone();
        }
        let exception_entries = std::mem::take(&mut self.exception_entries);
        let cleanup_entries = std::mem::take(&mut self.cleanup_entries);
        let flow = self.check_block(&function.body, &mut nested_scope);
        self.exception_entries = exception_entries;
        self.cleanup_entries = cleanup_entries;
        if nested_scope.function_result.as_ref() != Some(&Type::None)
            && !matches!(flow, Flow::Return | Flow::Raise | Flow::Diverge)
        {
            self.error(
                function,
                format!(
                    "nested function '{}' may finish without returning {}",
                    function.name,
                    nested_scope.function_result.unwrap()
                ),
            );
        }
        Flow::Next
    }
}

#[derive(Default)]
struct Declarations {
    annotations: Vec<ast::StmtAnnAssign>,
    functions: Vec<ast::StmtFunctionDef>,
    asynchronous: BTreeSet<u32>,
    globals: BTreeSet<String>,
    nonlocals: BTreeSet<String>,
    assigned: BTreeSet<String>,
    exceptions: BTreeSet<String>,
}

impl Visitor for Declarations {
    fn visit_excepthandler_except_handler(&mut self, node: ast::ExceptHandlerExceptHandler) {
        if let Some(name) = &node.name {
            self.exceptions.insert(name.to_string());
            self.assigned.insert(name.to_string());
        }
        self.generic_visit_excepthandler_except_handler(node);
    }
    fn visit_stmt_function_def(&mut self, node: ast::StmtFunctionDef) {
        self.assigned.insert(node.name.to_string());
        self.functions.push(node);
    }
    fn visit_stmt_async_function_def(&mut self, node: ast::StmtAsyncFunctionDef) {
        self.asynchronous.insert(u32::from(node.start()));
        self.assigned.insert(node.name.to_string());
        self.functions.push(ast::StmtFunctionDef {
            range: node.range,
            name: node.name,
            args: node.args,
            body: node.body,
            decorator_list: node.decorator_list,
            returns: node.returns,
            type_comment: node.type_comment,
            type_params: node.type_params,
        });
    }
    fn visit_stmt_ann_assign(&mut self, node: ast::StmtAnnAssign) {
        self.annotations.push(node.clone());
        self.generic_visit_stmt_ann_assign(node);
    }
    fn visit_expr_name(&mut self, node: ast::ExprName) {
        if node.ctx == ast::ExprContext::Store {
            self.assigned.insert(node.id.to_string());
        }
    }
    fn visit_stmt_global(&mut self, node: ast::StmtGlobal) {
        self.globals
            .extend(node.names.into_iter().map(|name| name.to_string()));
    }
    fn visit_stmt_nonlocal(&mut self, node: ast::StmtNonlocal) {
        self.nonlocals
            .extend(node.names.into_iter().map(|name| name.to_string()));
    }
    fn visit_stmt_class_def(&mut self, _: ast::StmtClassDef) {}
    fn visit_expr_lambda(&mut self, _: ast::ExprLambda) {}
}
