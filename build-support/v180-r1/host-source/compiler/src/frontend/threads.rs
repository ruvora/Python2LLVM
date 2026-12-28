use super::{Checker, Scope, Type, ast};

impl Checker<'_> {
    pub(super) fn thread_builtin_call(
        &mut self,
        name: &str,
        call: &ast::ExprCall,
        expression: &ast::Expr,
        scope: &mut Scope,
        expected: Option<&Type>,
    ) -> Option<Type> {
        let name = name.strip_prefix("_pyrust_concurrent_")?;
        match name {
            "Queue" => {
                if call.args.len() > 1 || !call.keywords.is_empty() {
                    self.error(expression, "Queue accepts zero or one integer capacity");
                }
                for argument in &call.args {
                    let actual = self.expression(argument, scope, Some(&Type::Int));
                    self.require(argument, &Type::Int, &actual);
                }
                let result = match expected {
                    Some(Type::Queue(item)) => Type::Queue(item.clone()),
                    _ => {
                        self.error(
                            expression,
                            "Queue() requires an explicit Queue[element] type context",
                        );
                        Type::None
                    }
                };
                self.remember(&call.func, Type::Function(vec![], Box::new(result.clone())));
                Some(result)
            }
            "spawn" => {
                let Some(worker) = call.args.first() else {
                    self.error(expression, "spawn requires a worker function");
                    return Some(Type::None);
                };
                let lambda_context = if matches!(worker, ast::Expr::Lambda(_)) {
                    if let Some(Type::Thread(result)) = expected {
                        let parameters = call
                            .args
                            .iter()
                            .skip(1)
                            .map(|argument| self.expression(argument, scope, None))
                            .collect();
                        Some(Type::Function(parameters, result.clone()))
                    } else {
                        None
                    }
                } else {
                    None
                };
                let worker_type = self.expression(worker, scope, lambda_context.as_ref());
                let Type::Function(parameters, result) = worker_type else {
                    self.error(worker, "thread worker must have a declared Callable type");
                    return Some(Type::None);
                };
                let named = match worker {
                    ast::Expr::Name(worker_name)
                        if !scope.declared.contains_key(worker_name.id.as_str()) =>
                    {
                        self.functions
                            .get(worker_name.id.as_str())
                            .cloned()
                            .map(|signature| (worker_name.id.to_string(), signature))
                    }
                    _ => None,
                };
                let (name, parameters) = if let Some((name, signature)) = named {
                    (Some(name), signature.parameters)
                } else {
                    (
                        None,
                        parameters
                            .into_iter()
                            .enumerate()
                            .map(|(index, ty)| (format!("argument{}", index + 1), ty))
                            .collect(),
                    )
                };
                let result = *result;
                for (_, parameter) in &parameters {
                    if !parameter.is_thread_safe_in(&self.classes) {
                        self.error(worker,format!("thread parameter type {parameter} cannot cross a native thread boundary"));
                    }
                }
                if !result.is_thread_safe_in(&self.classes) {
                    self.error(
                        worker,
                        format!(
                            "thread result type {result} cannot cross a native thread boundary"
                        ),
                    );
                }
                let arguments = ast::ExprCall {
                    range: call.range,
                    func: Box::new(worker.clone()),
                    args: call.args.iter().skip(1).cloned().collect(),
                    keywords: call.keywords.clone(),
                };
                self.check_arguments(&arguments, &parameters, scope, name.as_deref());
                for argument in call
                    .args
                    .iter()
                    .skip(1)
                    .chain(call.keywords.iter().map(|keyword| &keyword.value))
                {
                    if matches!(argument, ast::Expr::Starred(_))
                        || call.keywords.iter().any(|keyword| {
                            keyword.arg.is_none() && std::ptr::eq(&keyword.value, argument)
                        })
                    {
                        continue;
                    }
                    if let Some(actual) = self
                        .expression_types_by_range
                        .get(&(argument.start().into(), argument.end().into()))
                    {
                        if !actual.is_thread_safe_in(&self.classes) {
                            self.error(argument, format!("thread argument type {actual} cannot cross a native thread boundary"));
                        }
                    }
                }
                let returned = Type::Thread(Box::new(result));
                self.remember(
                    &call.func,
                    Type::Function(vec![], Box::new(returned.clone())),
                );
                Some(returned)
            }
            _ => None,
        }
    }

    pub(super) fn thread_method_type(
        &mut self,
        receiver: &Type,
        name: &str,
        call: &ast::ExprCall,
        expression: &ast::Expr,
        scope: &mut Scope,
    ) -> Option<Type> {
        let (parameters, result) = match (receiver, name) {
            (Type::Thread(result), "join") => (Vec::new(), (**result).clone()),
            (Type::Queue(item), "send") => (vec![("value".into(), (**item).clone())], Type::None),
            (Type::Queue(item), "recv") => (Vec::new(), (**item).clone()),
            (Type::Queue(_), "close") => (Vec::new(), Type::None),
            _ => return None,
        };
        self.check_arguments(call, &parameters, scope, None);
        self.remember(
            &call.func,
            Type::Function(
                parameters.into_iter().map(|(_, ty)| ty).collect(),
                Box::new(result.clone()),
            ),
        );
        let _ = expression;
        Some(result)
    }
}

use rustpython_parser::ast::Ranged;
