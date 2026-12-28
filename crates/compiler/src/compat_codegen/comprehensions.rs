//! PEP 709 inlined eager comprehensions. Rust loops execute inside the existing
//! source frame; a scoped locals guard restores shadowed bindings on all exits.
use super::*;
use rustpython_ast::Visitor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BindingOwner {
    Module,
    Function,
    Class,
}
pub(super) fn binding_owner(scope: &Scope) -> BindingOwner {
    scope.comprehension_owner.unwrap_or(if scope.class_body {
        BindingOwner::Class
    } else if scope.function {
        BindingOwner::Function
    } else {
        BindingOwner::Module
    })
}
pub(super) fn iterable_assignment(expression: &p::Expr) -> Option<u32> {
    #[derive(Default)]
    struct Assignment {
        found: Option<u32>,
    }
    impl Visitor for Assignment {
        fn visit_expr_named_expr(&mut self, node: p::ExprNamedExpr) {
            self.found.get_or_insert(node.start().into());
        }
        fn visit_keyword(&mut self, node: p::Keyword) {
            self.visit_expr(node.value);
        }
        fn visit_comprehension(&mut self, node: p::Comprehension) {
            self.visit_expr(node.iter);
            self.visit_expr(node.target);
            for filter in node.ifs {
                self.visit_expr(filter);
            }
        }
        fn visit_expr_lambda(&mut self, node: p::ExprLambda) {
            for arg in node
                .args
                .posonlyargs
                .into_iter()
                .chain(node.args.args)
                .chain(node.args.kwonlyargs)
            {
                if let Some(value) = arg.default {
                    self.visit_expr(*value);
                }
            }
            self.visit_expr(*node.body);
        }
    }
    let mut found = Assignment::default();
    found.visit_expr(expression.clone());
    found.found
}
pub(super) fn walrus_targets(expression: &p::Expr) -> BTreeSet<String> {
    #[derive(Default)]
    struct Targets {
        names: BTreeSet<String>,
    }
    impl Visitor for Targets {
        fn visit_expr_named_expr(&mut self, node: p::ExprNamedExpr) {
            if let p::Expr::Name(name) = &*node.target {
                self.names.insert(name.id.to_string());
            }
            self.visit_expr(*node.value);
        }
        fn visit_expr_lambda(&mut self, node: p::ExprLambda) {
            for arg in node
                .args
                .posonlyargs
                .into_iter()
                .chain(node.args.args)
                .chain(node.args.kwonlyargs)
            {
                if let Some(value) = arg.default {
                    self.visit_expr(*value);
                }
            }
        }
        fn visit_keyword(&mut self, node: p::Keyword) {
            self.visit_expr(node.value);
        }
        fn visit_comprehension(&mut self, node: p::Comprehension) {
            self.visit_expr(node.iter);
            self.visit_expr(node.target);
            for filter in node.ifs {
                self.visit_expr(filter);
            }
        }
    }
    let mut targets = Targets::default();
    targets.visit_expr(expression.clone());
    targets.names
}
impl Generator {
    pub(super) fn named_expression_store(
        &self,
        name: &str,
        value: Box<r::Expr>,
        scope: &Scope,
        span: Span,
    ) -> r::Stmt {
        if scope.comprehension_owner == Some(BindingOwner::Module) {
            let mut global = scope.clone();
            global.function = false;
            global.class_body = false;
            self.store(name, value, &global, span)
        } else {
            self.store(name, value, scope, span)
        }
    }
}

pub(super) fn parts(
    expression: &p::Expr,
) -> Option<(
    &[p::Comprehension],
    &p::Expr,
    Option<&p::Expr>,
    &'static str,
)> {
    match expression {
        p::Expr::ListComp(node) => Some((&node.generators, &node.elt, None, "list")),
        p::Expr::SetComp(node) => Some((&node.generators, &node.elt, None, "set_from_values")),
        p::Expr::DictComp(node) => Some((&node.generators, &node.value, Some(&node.key), "dict")),
        _ => None,
    }
}
pub(super) fn target_names(expression: &p::Expr, parent: &Scope) -> BTreeSet<String> {
    let (generators, _, _, _) = parts(expression).expect("eager comprehension");
    let mut targets = BTreeSet::new();
    for part in generators {
        control::target_binding_names(&part.target, &mut targets);
    }
    targets
        .into_iter()
        .map(|name| parent.mangle(&name))
        .collect()
}

pub(super) fn lexical_scope(expression: &p::Expr, parent: &Scope) -> Scope {
    let targets = target_names(expression, parent);
    let mut scope = parent.clone();
    scope.comprehension_owner = Some(binding_owner(parent));
    scope.function = true;
    scope.class_body = false;
    if parent.class_body {
        scope.locals.clear();
        scope.globals.clear();
        for name in ["__class__", "__classdict__", "__conditional_annotations__"] {
            scope.freevars.remove(name);
            if !targets.contains(name) {
                scope.globals.insert(name.into());
            }
        }
    }
    scope.annotation_qualifier = parent.annotation_qualifier || !parent.function;
    scope.locals.extend(targets.iter().cloned());
    scope.visible.extend(targets.iter().cloned());
    scope.globals.retain(|name| !targets.contains(name));
    scope.nonlocals.retain(|name| !targets.contains(name));
    scope.freevars.retain(|name| !targets.contains(name));
    if scope.comprehension_owner == Some(BindingOwner::Module) {
        for name in walrus_targets(expression) {
            let name = parent.mangle(&name);
            scope.locals.remove(&name);
            scope.freevars.remove(&name);
            scope.globals.insert(name);
        }
    }
    scope
}

pub(super) fn inner_body(expression: &p::Expr) -> p::Suite {
    let (generators, element, key, _) = parts(expression).expect("eager comprehension");
    let mut expressions = Vec::new();
    for (index, part) in generators.iter().enumerate() {
        if index != 0 {
            expressions.push(part.iter.clone());
        }
        expressions.push(part.target.clone());
        expressions.extend(part.ifs.iter().cloned());
    }
    if let Some(key) = key {
        expressions.push(key.clone());
    }
    expressions.push(element.clone());
    expressions
        .into_iter()
        .map(|value| {
            p::Stmt::Expr(p::StmtExpr {
                range: value.range(),
                value: Box::new(value),
            })
        })
        .collect()
}

impl CompatProgram {
    pub(super) fn validate_eager_comprehension(
        &self,
        expression: &p::Expr,
    ) -> Option<Result<(), String>> {
        let (generators, element, key, _) = parts(expression)?;
        Some((|| {
            if generators.is_empty() {
                return Err(self.diagnostic(
                    expression,
                    "an eager comprehension requires an iteration clause",
                ));
            }
            for part in generators {
                self.validate_target(&part.target)?;
                self.validate_expr(&part.iter)?;
                for filter in &part.ifs {
                    self.validate_expr(filter)?;
                }
            }
            for part in generators {
                if let Some(offset) = iterable_assignment(&part.iter) {
                    return Err(self.at(
                    offset,
                    "assignment expression cannot be used in a comprehension iterable expression",
                ));
                }
            }
            self.validate_expr(element)?;
            if let Some(key) = key {
                self.validate_expr(key)?;
            }
            Ok(())
        })())
    }
}
impl Generator {
    pub(super) fn eager_comprehension(
        &mut self,
        expression: &p::Expr,
        parent: &Scope,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let Some((generators, element, key, method)) = parts(expression) else {
            return Ok(None);
        };
        let span = self.span(expression);
        let scope = closures::resolved_comprehension(expression, parent)
            .expect("comprehension lexical scope was validated");
        let targets = target_names(expression, parent);
        // Static callbacks use the comprehension's actual cells. They remain
        // ordinary AOT functions; PEP 709 creates no extra Python frame.
        let outer_loops = std::mem::take(&mut self.loop_stack);
        let outer_protected = std::mem::take(&mut self.protected_loop_depths);
        let mut nested = Vec::new();
        let result = self.lambda_items(&inner_body(expression), &scope, &mut nested);
        self.loop_stack = outer_loops;
        self.protected_loop_depths = outer_protected;
        result?;
        self.pending_generators.extend(nested);
        let mut statements = Vec::new();
        let iterable = self.expression(&generators[0].iter, parent)?;
        let iterable = self.rooted(iterable, &mut statements, self.span(&generators[0].iter));
        let iterator = self.temporary();
        statements.push(b::binding(
            &iterator,
            None,
            Some(b::try_expr(
                b::call(
                    &path("get_iterator"),
                    vec![self.heap_ref(span), b::name(&iterable, span)],
                    span,
                ),
                span,
            )),
            span,
        ));
        let guard = self.temporary();
        let parent_locals = if parent.function
            || (parent.class_body && (!parent.freevars.is_empty() || !parent.cellvars.is_empty()))
        {
            b::call("Some", vec![b::name("locals", span)], span)
        } else {
            b::name("None", span)
        };
        statements.push(b::binding(
            &guard,
            None,
            Some(b::try_expr(
                b::method(
                    b::name("heap", span),
                    "begin_comprehension",
                    vec![
                        parent_locals,
                        vector(targets.iter().map(|name| text(name, span)).collect(), span),
                    ],
                    span,
                ),
                span,
            )),
            span,
        ));
        statements.push(b::binding(
            "locals",
            None,
            Some(b::method(b::name(&guard, span), "locals", vec![], span)),
            span,
        ));
        let output = self.temporary();
        let arguments = if method == "dict" {
            vec![]
        } else {
            vec![vector(vec![], span)]
        };
        statements.push(b::binding(
            &output,
            None,
            Some(b::try_expr(
                b::method(b::name("heap", span), method, arguments, span),
                span,
            )),
            span,
        ));
        self.rooted(object(b::name(&output, span), span), &mut statements, span);
        statements.push(self.comprehension_loop(
            generators, 0, &iterator, element, key, method, &output, &scope,
        )?);
        Ok(Some(b::block_expr(
            statements,
            Some(object(b::name(&output, span), span)),
            span,
        )))
    }
    fn comprehension_loop(
        &mut self,
        generators: &[p::Comprehension],
        level: usize,
        iterator: &str,
        element: &p::Expr,
        key: Option<&p::Expr>,
        method: &str,
        output: &str,
        scope: &Scope,
    ) -> Result<r::Stmt, String> {
        let part = &generators[level];
        let span = self.span(&part.iter);
        let next = self.temporary();
        let mut body = vec![
            self.frame_line(&part.iter),
            b::binding(
                &next,
                None,
                Some(b::try_expr(
                    b::call(
                        &path("iterator_next"),
                        vec![
                            self.heap_ref(span),
                            b::borrow(self.guard_get(iterator, span), span),
                        ],
                        span,
                    ),
                    span,
                )),
                span,
            ),
        ];
        body.push(b::stmt(
            b::expr(
                r::ExprKind::If(
                    b::method(b::name(&next, span), "is_none", vec![], span),
                    b::block(
                        vec![b::stmt(b::expr(r::ExprKind::Break(None, None), span), span)],
                        span,
                    ),
                    None,
                ),
                span,
            ),
            span,
        ));
        let value = b::try_expr(
            b::method(
                b::method(
                    b::name(&next, span),
                    "expect",
                    vec![b::lit_str("checked comprehension iterator result", span)],
                    span,
                ),
                "get",
                vec![],
                span,
            ),
            span,
        );
        body.extend(self.assign_target(&part.target, value, scope)?);
        for filter in &part.ifs {
            body.push(self.frame_line(filter));
            let condition = self.condition(filter, scope)?;
            body.push(b::stmt(
                b::expr(
                    r::ExprKind::If(
                        b::expr(r::ExprKind::Unary(r::UnOp::Not, condition), span),
                        b::block(
                            vec![b::stmt(b::expr(r::ExprKind::Continue(None), span), span)],
                            span,
                        ),
                        None,
                    ),
                    span,
                ),
                span,
            ));
        }
        if level + 1 < generators.len() {
            let iterable = self.expression(&generators[level + 1].iter, scope)?;
            let iterable = self.rooted(iterable, &mut body, span);
            let inner = self.temporary();
            body.push(b::binding(
                &inner,
                None,
                Some(b::try_expr(
                    b::call(
                        &path("get_iterator"),
                        vec![self.heap_ref(span), b::name(&iterable, span)],
                        span,
                    ),
                    span,
                )),
                span,
            ));
            body.push(self.comprehension_loop(
                generators,
                level + 1,
                &inner,
                element,
                key,
                method,
                output,
                scope,
            )?);
        } else {
            let mut arguments = vec![b::name(output, span)];
            if let Some(key) = key {
                body.push(self.frame_line(key));
                let value = self.expression(key, scope)?;
                let value = self.rooted(value, &mut body, self.span(key));
                arguments.push(b::name(&value, span));
            }
            body.push(self.frame_line(element));
            let value = self.expression(element, scope)?;
            let value = self.rooted(value, &mut body, self.span(element));
            arguments.push(b::name(&value, span));
            body.push(b::stmt(
                b::try_expr(
                    b::method(
                        b::name("heap", span),
                        match method {
                            "list" => "list_append",
                            "dict" => "dict_set",
                            _ => "set_add",
                        },
                        arguments,
                        span,
                    ),
                    span,
                ),
                span,
            ));
        }
        Ok(b::stmt(
            b::expr(r::ExprKind::Loop(b::block(body, span), None, span), span),
            span,
        ))
    }
}
