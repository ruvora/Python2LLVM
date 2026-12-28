use super::{Checker, Flow, Scope, Type, ast};

impl Checker<'_> {
    pub(super) fn check_async_for(
        &mut self,
        repeated: &ast::StmtAsyncFor,
        scope: &mut Scope,
    ) -> Flow {
        if !scope.in_async {
            self.error(repeated, "async for requires an async function");
        }
        let iterable = self.expression(&repeated.iter, scope, None);
        let mut element = None;
        if let Type::Class(class_name) = &iterable {
            let class = self.classes[class_name].clone();
            if let Some(method) = class.methods.get("__aiter__") {
                if method.signature.parameters.len() != 1 {
                    self.error(&method.definition, "__aiter__ requires only its receiver");
                }
                match super::method_result(method) {
                    Type::Class(iterator_name) => {
                        if let Some(next) = self.classes[&iterator_name].methods.get("__anext__").cloned() {
                            if next.signature.parameters.len() != 1 { self.error(&next.definition,"__anext__ requires only its receiver"); }
                            match super::method_result(&next) {
                                Type::Coroutine(item) | Type::Task(item) => element=Some(*item),
                                other => self.error(&next.definition,format!("__anext__ must return an awaitable, found {other}")),
                            }
                        } else { self.error(&*repeated.iter,format!("class '{iterator_name}' has no __anext__ method")); }
                    }
                    other => self.error(&method.definition,format!("__aiter__ must synchronously return an async iterator class, found {other}")),
                }
            } else {
                self.error(
                    &*repeated.iter,
                    format!("class '{class_name}' has no __aiter__ method"),
                );
            }
        } else {
            self.error(
                &*repeated.iter,
                format!("{iterable} is not an asynchronous iterable"),
            );
        }
        self.possible_exception(scope);
        let mut body_scope = scope.clone();
        body_scope.loop_depth += 1;
        if let Some(element) = element {
            self.assign(&repeated.target, &element, &mut body_scope);
        }
        self.possible_exception(&body_scope);
        self.check_block(&repeated.body, &mut body_scope);
        self.merge_declarations(scope, &body_scope);
        let mut else_scope = scope.clone();
        self.check_block(&repeated.orelse, &mut else_scope);
        self.merge_declarations(scope, &else_scope);
        scope.current = scope.declared.clone();
        Flow::Next
    }

    pub(super) fn register_async(&mut self, function: &ast::StmtAsyncFunctionDef) {
        let normalized = normalize_async(function);
        let name = function.name.to_string();
        if self.functions.contains_key(&name) {
            self.error(function, format!("function {name:?} is already defined"));
            return;
        }
        let signature = self.function_signature(&normalized);
        self.functions.insert(name.clone(), signature);
        self.async_functions.insert(name);
    }

    pub(super) fn check_async_function(
        &mut self,
        function: &ast::StmtAsyncFunctionDef,
        scope: &mut Scope,
    ) -> Flow {
        self.check_statement(&ast::Stmt::FunctionDef(normalize_async(function)), scope)
    }

    pub(super) fn await_type(&mut self, awaited: &ast::ExprAwait, scope: &mut Scope) -> Type {
        if !scope.in_async {
            self.error(awaited, "await is only valid inside an async function");
        }
        match self.expression(&awaited.value, scope, None) {
            Type::Coroutine(result) | Type::Task(result) => *result,
            other => {
                self.error(
                    awaited,
                    format!("{other} is not an awaitable coroutine or task"),
                );
                Type::None
            }
        }
    }

    pub(super) fn async_builtin_call(
        &mut self,
        name: &str,
        call: &ast::ExprCall,
        expression: &ast::Expr,
        scope: &mut Scope,
    ) -> Option<Type> {
        let kind = name.strip_prefix("_pyrust_asyncio_")?;
        if kind == "gather" {
            return Some(self.gather_type(call, expression, scope));
        }
        if !matches!(kind, "run" | "create_task" | "sleep" | "yield_now") {
            return None;
        }
        let mut arguments = Vec::new();
        for argument in &call.args {
            arguments.push(self.expression(argument, scope, None));
        }
        for keyword in &call.keywords {
            self.expression(&keyword.value, scope, None);
            self.error(
                &keyword.value,
                "native async functions require positional arguments",
            );
        }
        let expected_count = usize::from(kind != "yield_now");
        self.require_arity(expression, arguments.len(), expected_count);
        let result = match kind {
            "run" | "create_task" => match arguments.first() {
                Some(Type::Coroutine(result)) if kind == "run" => (**result).clone(),
                Some(Type::Coroutine(result)) => Type::Task(result.clone()),
                Some(other) => {
                    self.error(
                        expression,
                        format!("asyncio.{kind} requires a coroutine, found {other}"),
                    );
                    Type::None
                }
                None => Type::None,
            },
            "sleep" => {
                if let Some(actual) = arguments.first() {
                    if !actual.is_numeric() {
                        self.error(
                            expression,
                            format!("asyncio.sleep requires a numeric duration, found {actual}"),
                        );
                    }
                }
                Type::Coroutine(Box::new(Type::None))
            }
            "yield_now" => Type::Coroutine(Box::new(Type::None)),
            _ => unreachable!(),
        };
        self.remember(
            &call.func,
            Type::Function(arguments, Box::new(result.clone())),
        );
        Some(result)
    }

    fn gather_type(
        &mut self,
        call: &ast::ExprCall,
        expression: &ast::Expr,
        scope: &mut Scope,
    ) -> Type {
        let mut arguments = Vec::new();
        let mut results = Vec::new();
        for argument in &call.args {
            let actual = self.expression(argument, scope, None);
            match &actual {
                Type::Coroutine(item) | Type::Task(item) => results.push((**item).clone()),
                other => self.error(
                    argument,
                    format!("asyncio.gather requires awaitables, found {other}"),
                ),
            }
            arguments.push(actual);
        }
        let mut exceptions = false;
        for keyword in &call.keywords {
            let actual = self.expression(&keyword.value, scope, Some(&Type::Bool));
            if keyword
                .arg
                .as_ref()
                .is_some_and(|name| name.as_str() == "return_exceptions")
            {
                self.require(&keyword.value, &Type::Bool, &actual);
                exceptions = !matches!(&keyword.value,ast::Expr::Constant(value) if value.value==ast::Constant::Bool(false));
            } else {
                self.error(
                    &keyword.value,
                    "asyncio.gather only accepts return_exceptions as a keyword",
                );
            }
        }
        if results.is_empty() {
            results.push(Type::None);
        }
        if exceptions {
            results.push(Type::Error);
        }
        let returned = Type::Task(Box::new(Type::List(Box::new(Type::union(results)))));
        self.remember(
            &call.func,
            Type::Function(arguments, Box::new(returned.clone())),
        );
        let _ = expression;
        returned
    }

    pub(super) fn task_method_type(
        &mut self,
        receiver: &Type,
        name: &str,
        call: &ast::ExprCall,
        expression: &ast::Expr,
        scope: &mut Scope,
    ) -> Option<Type> {
        let Type::Task(result) = receiver else {
            return None;
        };
        let returned = match name {
            "cancel" | "is_done" | "is_cancelled" | "done" | "cancelled" => Type::Bool,
            "result" => (**result).clone(),
            "join" => receiver.clone(),
            _ => return None,
        };
        for argument in &call.args {
            self.expression(argument, scope, None);
        }
        for keyword in &call.keywords {
            self.expression(&keyword.value, scope, None);
        }
        self.require_arity(expression, call.args.len() + call.keywords.len(), 0);
        self.remember(
            &call.func,
            Type::Function(Vec::new(), Box::new(returned.clone())),
        );
        Some(returned)
    }
}

fn normalize_async(function: &ast::StmtAsyncFunctionDef) -> ast::StmtFunctionDef {
    ast::StmtFunctionDef {
        range: function.range,
        name: function.name.clone(),
        args: function.args.clone(),
        body: function.body.clone(),
        decorator_list: function.decorator_list.clone(),
        returns: function.returns.clone(),
        type_comment: function.type_comment.clone(),
        type_params: function.type_params.clone(),
    }
}
