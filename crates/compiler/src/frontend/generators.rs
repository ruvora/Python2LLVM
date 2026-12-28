use rustpython_ast::{Ranged, Visitor};

use super::{Checker, Scope, Signature, Type, ast};

impl Checker<'_> {
    pub(super) fn exception_attribute_type(
        &self,
        attribute: &ast::ExprAttribute,
        receiver: &Type,
    ) -> Option<Type> {
        if !receiver.is_exception() {
            return None;
        }
        match attribute.attr.as_str() {
            "__cause__" | "__context__" => return Some(Type::union([Type::Error, Type::None])),
            "__traceback__" => return Some(Type::union([Type::Traceback, Type::None])),
            "__suppress_context__" => return Some(Type::Bool),
            _ => {}
        }
        if let Type::ExceptionClass(name) = receiver {
            let info = &self.exception_classes[name];
            if let Some(field) = info.fields.get(attribute.attr.as_str()) {
                return Some(field.clone());
            }
            if let Some(property) = info.properties.get(attribute.attr.as_str()) {
                return Some(property.getter.signature.return_type.clone());
            }
            if let Some(method) = info.methods.get(attribute.attr.as_str()) {
                let skip = usize::from(method.kind != super::MethodKind::Static);
                let result = if method.is_async {
                    Type::Coroutine(Box::new(method.signature.return_type.clone()))
                } else {
                    method.signature.return_type.clone()
                };
                return Some(Type::Function(
                    method.signature.parameters[skip..]
                        .iter()
                        .map(|(_, ty)| ty.clone())
                        .collect(),
                    Box::new(result),
                ));
            }
        }
        if attribute.attr.as_str() == "args" {
            return Some(Type::TupleVar(Box::new(Type::union(
                self.exception_argument_types
                    .iter()
                    .cloned()
                    .chain(
                        self.generator_functions
                            .values()
                            .map(|(_, _, result)| result.clone()),
                    )
                    .chain([Type::Str]),
            ))));
        }
        if matches!(
            attribute.attr.as_str(),
            "name"
                | "obj"
                | "path"
                | "name_from"
                | "msg"
                | "errno"
                | "strerror"
                | "filename"
                | "filename2"
                | "winerror"
                | "characters_written"
                | "encoding"
                | "object"
                | "start"
                | "end"
                | "reason"
        ) {
            return Some(Type::union(
                self.exception_attribute_types
                    .get(attribute.attr.as_str())
                    .into_iter()
                    .flatten()
                    .cloned()
                    .chain([Type::None]),
            ));
        }
        if attribute.attr.as_str() != "value" {
            return None;
        }
        Some(Type::union(
            self.exception_payload_types
                .iter()
                .cloned()
                .chain(
                    self.generator_functions
                        .values()
                        .map(|(_, _, result)| result.clone()),
                )
                .chain([Type::None]),
        ))
    }
    pub(super) fn register_generator(
        &mut self,
        function: &ast::StmtFunctionDef,
        signature: &Signature,
    ) {
        let mut finder = YieldFinder::default();
        for statement in &function.body {
            finder.visit_stmt(statement.clone());
        }
        if !finder.found {
            return;
        }
        let Type::Generator(yielded, sent, returned) = &signature.return_type else {
            self.error(function, "a generator function requires a Generator[Y, S, R], Iterator[Y], or Iterable[Y] return annotation");
            return;
        };
        self.generator_functions.insert(
            function.name.to_string(),
            ((**yielded).clone(), (**sent).clone(), (**returned).clone()),
        );
    }

    pub(super) fn yield_type(&mut self, yielded: &ast::ExprYield, scope: &mut Scope) -> Type {
        let Some((yield_type, send_type, _)) = scope.generator.clone() else {
            self.error(
                yielded,
                "yield is only valid inside an annotated generator function",
            );
            if let Some(value) = &yielded.value {
                self.expression(value, scope, None);
            }
            return Type::None;
        };
        if let Some(value) = &yielded.value {
            let actual = self.expression(value, scope, Some(&yield_type));
            self.require(value, &yield_type, &actual);
        } else if !yield_type.accepts(&Type::None) {
            self.error(
                yielded,
                format!("bare yield produces None, expected {yield_type}"),
            );
        }
        send_type
    }

    pub(super) fn yield_from_type(
        &mut self,
        yielded: &ast::ExprYieldFrom,
        scope: &mut Scope,
    ) -> Type {
        let Some((yield_type, send_type, _)) = scope.generator.clone() else {
            self.error(
                yielded,
                "yield from is only valid inside an annotated generator function",
            );
            self.expression(&yielded.value, scope, None);
            return Type::None;
        };
        let actual = self.expression(&yielded.value, scope, None);
        if let Type::Generator(item, sent, returned) = actual {
            self.require(&yielded.value, &yield_type, &item);
            if *sent != send_type && send_type != Type::None {
                self.error(
                    yielded,
                    format!("yield from send types must agree: outer {send_type}, delegate {sent}"),
                );
            }
            if self.fresh_generator_call(&yielded.value, scope) {
                *returned
            } else {
                Type::union([*returned, Type::None])
            }
        } else if let Some(item) = actual.iterable_element() {
            self.require(&yielded.value, &yield_type, &item);
            Type::None
        } else {
            self.error(
                &*yielded.value,
                format!("{actual} cannot be delegated with yield from"),
            );
            Type::None
        }
    }

    fn fresh_generator_call(&self, expression: &ast::Expr, scope: &Scope) -> bool {
        let ast::Expr::Call(call) = expression else {
            return false;
        };
        match &*call.func {
            ast::Expr::Name(name) => {
                !scope.declared.contains_key(name.id.as_str())
                    && self.generator_functions.contains_key(name.id.as_str())
            }
            ast::Expr::Attribute(attribute) => {
                let receiver = self
                    .expression_types_by_range
                    .get(&(attribute.value.start().into(), attribute.value.end().into()));
                let Some(Type::Class(class) | Type::ClassObject(class)) = receiver else {
                    return false;
                };
                self.classes
                    .values()
                    .filter(|candidate| candidate.mro.contains(class))
                    .all(|candidate| {
                        candidate
                            .methods
                            .get(attribute.attr.as_str())
                            .is_some_and(|method| {
                                self.generator_functions
                                    .contains_key(&format!("{}::{}", method.owner, method.name))
                            })
                    })
            }
            _ => false,
        }
    }

    pub(super) fn generator_builtin_call(
        &mut self,
        name: &str,
        call: &ast::ExprCall,
        expression: &ast::Expr,
        scope: &mut Scope,
    ) -> Option<Type> {
        if !matches!(name, "next" | "iter") {
            return None;
        }
        let arguments = call
            .args
            .iter()
            .map(|argument| self.expression(argument, scope, None))
            .collect::<Vec<_>>();
        for keyword in &call.keywords {
            self.expression(&keyword.value, scope, None);
            self.error(
                &keyword.value,
                "iterator builtins require positional arguments",
            );
        }
        let returned = if name == "iter" {
            self.require_arity(expression, arguments.len(), 1);
            match arguments.first() {
                Some(generator @ Type::Generator(..)) => generator.clone(),
                Some(other) => match other.iterable_element() {
                    Some(item) => {
                        Type::Generator(Box::new(item), Box::new(Type::None), Box::new(Type::None))
                    }
                    None => {
                        self.error(expression, format!("{other} is not iterable"));
                        Type::None
                    }
                },
                None => Type::None,
            }
        } else {
            if !(1..=2).contains(&arguments.len()) {
                self.error(
                    expression,
                    "next requires an iterator and an optional default",
                );
            }
            match arguments.first() {
                Some(Type::Generator(item, _, _)) => arguments.get(1).map_or_else(
                    || (**item).clone(),
                    |default| Type::union([(**item).clone(), default.clone()]),
                ),
                Some(other) => {
                    self.error(
                        expression,
                        format!("next requires an iterator, found {other}"),
                    );
                    Type::None
                }
                None => Type::None,
            }
        };
        self.remember(
            &call.func,
            Type::Function(arguments, Box::new(returned.clone())),
        );
        Some(returned)
    }

    pub(super) fn generator_method_type(
        &mut self,
        receiver: &Type,
        name: &str,
        call: &ast::ExprCall,
        expression: &ast::Expr,
        scope: &mut Scope,
    ) -> Option<Type> {
        let Type::Generator(item, send, _) = receiver else {
            return None;
        };
        let (count, returned) = match name {
            "send" | "throw" => (1, (**item).clone()),
            "close" => (0, Type::None),
            "__next__" => (0, (**item).clone()),
            "__iter__" => (0, receiver.clone()),
            _ => return None,
        };
        self.require_arity(expression, call.args.len() + call.keywords.len(), count);
        let mut arguments = Vec::new();
        for argument in &call.args {
            let actual = self.expression(argument, scope, None);
            if name == "send" && actual != Type::None {
                self.require(argument, send, &actual);
            }
            if name == "throw" && actual != Type::ErrorType {
                self.require(argument, &Type::Error, &actual);
            }
            arguments.push(actual);
        }
        for keyword in &call.keywords {
            self.expression(&keyword.value, scope, None);
            self.error(
                &keyword.value,
                "generator methods require positional arguments",
            );
        }
        self.remember(
            &call.func,
            Type::Function(arguments, Box::new(returned.clone())),
        );
        Some(returned)
    }
}

#[derive(Default)]
struct YieldFinder {
    found: bool,
}

impl Visitor for YieldFinder {
    fn visit_expr_yield(&mut self, _: ast::ExprYield) {
        self.found = true;
    }
    fn visit_expr_yield_from(&mut self, _: ast::ExprYieldFrom) {
        self.found = true;
    }
    fn visit_expr_lambda(&mut self, _: ast::ExprLambda) {}
    fn visit_stmt_function_def(&mut self, _: ast::StmtFunctionDef) {}
    fn visit_stmt_async_function_def(&mut self, _: ast::StmtAsyncFunctionDef) {}
    fn visit_stmt_class_def(&mut self, _: ast::StmtClassDef) {}
}
