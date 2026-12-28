use super::*;

fn illegal_control(body: &[p::Stmt], depth: usize) -> Option<&p::Stmt> {
    for statement in body {
        let found = match statement {
            p::Stmt::Return(_) => Some(statement),
            p::Stmt::Break(_) | p::Stmt::Continue(_) if depth == 0 => Some(statement),
            p::Stmt::For(node) => illegal_control(&node.body, depth + 1)
                .or_else(|| illegal_control(&node.orelse, depth)),
            p::Stmt::AsyncFor(node) => illegal_control(&node.body, depth + 1)
                .or_else(|| illegal_control(&node.orelse, depth)),
            p::Stmt::While(node) => illegal_control(&node.body, depth + 1)
                .or_else(|| illegal_control(&node.orelse, depth)),
            p::Stmt::If(node) => {
                illegal_control(&node.body, depth).or_else(|| illegal_control(&node.orelse, depth))
            }
            p::Stmt::With(node) => illegal_control(&node.body, depth),
            p::Stmt::AsyncWith(node) => illegal_control(&node.body, depth),
            p::Stmt::Match(node) => node
                .cases
                .iter()
                .find_map(|case| illegal_control(&case.body, depth)),
            p::Stmt::Try(node) => illegal_control(&node.body, depth)
                .or_else(|| {
                    node.handlers.iter().find_map(|h| {
                        let p::ExceptHandler::ExceptHandler(h) = h;
                        illegal_control(&h.body, depth)
                    })
                })
                .or_else(|| illegal_control(&node.orelse, depth))
                .or_else(|| illegal_control(&node.finalbody, depth)),
            p::Stmt::TryStar(node) => illegal_control(&node.body, depth)
                .or_else(|| {
                    node.handlers.iter().find_map(|h| {
                        let p::ExceptHandler::ExceptHandler(h) = h;
                        illegal_control(&h.body, 0)
                    })
                })
                .or_else(|| illegal_control(&node.orelse, depth))
                .or_else(|| illegal_control(&node.finalbody, depth)),
            // Nested callable/class bodies have their own control context.
            _ => None,
        };
        if found.is_some() {
            return found;
        }
    }
    None
}
impl CompatProgram {
    pub(super) fn validate_star(
        &self,
        node: &p::StmtTryStar,
        function: bool,
        top: bool,
    ) -> Result<(), String> {
        self.validate_suite(&node.body, function, top)?;
        for handler in &node.handlers {
            let p::ExceptHandler::ExceptHandler(handler) = handler;
            let selector = handler.type_.as_ref().ok_or_else(|| {
                self.diagnostic(handler, "except* requires an exception selector")
            })?;
            self.validate_expr(selector)?;
            if let Some(bad) = illegal_control(&handler.body, 0) {
                return Err(self.diagnostic(
                    bad,
                    "'break', 'continue' and 'return' cannot appear in an except* block",
                ));
            }
            self.validate_suite(&handler.body, function, top)?;
        }
        self.validate_star_handler_suspension(node)?;
        self.validate_suite(&node.orelse, function, top)?;
        self.validate_suite(&node.finalbody, function, top)
    }
}
impl Generator {
    pub(super) fn star_statement(
        &mut self,
        node: &p::StmtTryStar,
        scope: &Scope,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(node);
        if !node.finalbody.is_empty() {
            let inner = p::StmtTryStar {
                range: node.range,
                body: node.body.clone(),
                handlers: node.handlers.clone(),
                orelse: node.orelse.clone(),
                finalbody: vec![],
            };
            let outer = p::StmtTry {
                range: node.range,
                body: vec![p::Stmt::TryStar(inner)],
                handlers: vec![],
                orelse: vec![],
                finalbody: node.finalbody.clone(),
            };
            return Ok(self
                .protected_statement(&p::Stmt::Try(outer), scope)?
                .expect("outer finally"));
        }
        let outcome = self.temporary();
        let completed = self.temporary();
        let initial = self.capture_body(&node.body, scope, span)?;
        let mut body = vec![
            b::binding(&outcome, None, Some(self.captured(initial, span)), span),
            b::binding(
                &completed,
                None,
                Some(b::method(b::name(&outcome, span), "is_next", vec![], span)),
                span,
            ),
        ];
        let caught = self.temporary();
        let selection =
            self.captured_star_handlers(&node.handlers, b::name(&caught, span), scope, span)?;
        let eligible = b::try_expr(
            b::method(
                b::name("heap", span),
                "bare_exception_match",
                vec![b::borrow(b::name(&caught, span), span)],
                span,
            ),
            span,
        );
        let assign = b::stmt(b::assign(b::name(&outcome, span), selection, span), span);
        let catch = matched(
            b::method(b::name(&outcome, span), "error", vec![], span),
            vec![
                arm(
                    variant("Some", Some(&caught), span),
                    b::expr(
                        r::ExprKind::If(eligible, b::block(vec![assign], span), None),
                        span,
                    ),
                    span,
                ),
                arm(variant("None", None, span), b::unit(span), span),
            ],
            span,
        );
        body.push(b::stmt(catch, span));
        if !node.orelse.is_empty() {
            let value = self.capture_body(&node.orelse, scope, span)?;
            body.push(b::stmt(
                b::expr(
                    r::ExprKind::If(
                        b::name(&completed, span),
                        b::block(
                            vec![b::stmt(
                                b::assign(
                                    b::name(&outcome, span),
                                    self.captured(value, span),
                                    span,
                                ),
                                span,
                            )],
                            span,
                        ),
                        None,
                    ),
                    span,
                ),
                span,
            ));
        }
        body.push(b::stmt(self.dispatch(&outcome, span), span));
        Ok(vec![b::stmt(b::block_expr(body, None, span), span)])
    }
    pub(in crate::compat_codegen) fn captured_star_handlers(
        &mut self,
        handlers: &[p::ExceptHandler],
        error: Box<r::Expr>,
        scope: &Scope,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let state = self.temporary();
        let mut selection = vec![b::binding(
            &state,
            None,
            Some(b::try_expr(
                b::method(
                    b::name("heap", span),
                    "begin_except_star",
                    vec![error],
                    span,
                ),
                span,
            )),
            span,
        )];
        for handler in handlers {
            let p::ExceptHandler::ExceptHandler(handler) = handler;
            let selector = handler.type_.as_ref().expect("validated selector");
            selection.push(self.frame_line(&**selector));
            let value = self.expression(selector, scope)?;
            let value = self.rooted(value, &mut selection, span);
            let matched_name = self.temporary();
            let selected = b::try_expr(
                b::method(
                    b::name(&state, span),
                    "select",
                    vec![b::name(&value, span)],
                    span,
                ),
                span,
            );
            let mut matched = Vec::new();
            if let Some(name) = &handler.name {
                let value = b::try_expr(
                    b::method(b::name(&matched_name, span), "get", vec![], span),
                    span,
                );
                matched.push(self.store(name.as_str(), value, scope, span));
            }
            let handled = self.temporary();
            let value = self.capture_body(&handler.body, scope, span)?;
            matched.push(b::binding(
                &handled,
                None,
                Some(self.captured(value, span)),
                span,
            ));
            if let Some(name) = &handler.name {
                matched.push(self.clear_name(name.as_str(), scope, span));
            }
            matched.push(b::stmt(
                b::try_expr(
                    b::method(
                        b::name(&state, span),
                        "record_handler",
                        vec![b::name(&handled, span)],
                        span,
                    ),
                    span,
                ),
                span,
            ));
            selection.push(b::stmt(
                super::matched(
                    selected,
                    vec![
                        arm(
                            variant("Some", Some(&matched_name), span),
                            b::block_expr(matched, None, span),
                            span,
                        ),
                        arm(variant("None", None, span), b::unit(span), span),
                    ],
                    span,
                ),
                span,
            ));
        }
        let merged = self.temporary();
        selection.push(b::binding(
            &merged,
            None,
            Some(b::try_expr(
                b::method(b::name(&state, span), "finish", vec![], span),
                span,
            )),
            span,
        ));
        selection.push(b::stmt(self.dispatch(&merged, span), span));
        let selection = self.capture_native(selection, span);
        Ok(self.captured(selection, span))
    }
}
