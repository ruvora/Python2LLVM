use super::*;
use rustc_ast::mut_visit::{self, MutVisitor};
#[path="protected/groups.rs"]
mod groups;

fn pat(kind: r::PatKind, span: Span) -> Box<r::Pat> {
    Box::new(r::Pat {
        id: r::DUMMY_NODE_ID,
        kind,
        span,
    })
}
pub(super) fn variant(name: &str, value: Option<&str>, span: Span) -> Box<r::Pat> {
    match value {
        Some(value) => pat(
            r::PatKind::TupleStruct(
                None,
                b::path(name, span),
                vec![*b::pattern(value, false, span)].into(),
            ),
            span,
        ),
        None => pat(r::PatKind::Path(None, b::path(name, span)), span),
    }
}
pub(super) fn arm(pattern: Box<r::Pat>, body: Box<r::Expr>, span: Span) -> r::Arm {
    r::Arm {
        attrs: Default::default(),
        pat: pattern,
        guard: None,
        body: Some(body),
        span,
        id: r::DUMMY_NODE_ID,
        is_placeholder: false,
    }
}
fn matched(value: Box<r::Expr>, arms: Vec<r::Arm>, span: Span) -> Box<r::Expr> {
    b::expr(
        r::ExprKind::Match(value, arms.into(), r::MatchKind::Prefix),
        span,
    )
}
fn label(name: &str, span: Span) -> r::Label {
    r::Label {
        ident: Ident::new(Symbol::intern(&format!("'{name}")), span),
    }
}
fn break_to(label: r::Label, value: Box<r::Expr>, span: Span) -> Box<r::Expr> {
    b::expr(r::ExprKind::Break(Some(label), Some(value)), span)
}
fn contextual(value: Box<r::Expr>, span: Span) -> Box<r::Expr> {
    b::method(b::name("heap", span), "contextual_error", vec![value], span)
}

struct Capture {
    label: r::Label,
    loops: usize,
}
impl MutVisitor for Capture {
    fn visit_expr(&mut self, node: &mut r::Expr) {
        if matches!(node.kind, r::ExprKind::Closure(_) | r::ExprKind::Gen(..)) {
            return;
        }
        let loop_node = matches!(
            node.kind,
            r::ExprKind::While(..) | r::ExprKind::ForLoop(_) | r::ExprKind::Loop(..)
        );
        if loop_node {
            self.loops += 1;
        }
        mut_visit::walk_expr(self, node);
        if loop_node {
            self.loops -= 1;
        }
        let span = node.span;
        let replacement = match &node.kind {
            r::ExprKind::Try(value) => Some(matched(
                value.clone(),
                vec![
                    arm(
                        variant("Ok", Some("compat_capture_value"), span),
                        b::name("compat_capture_value", span),
                        span,
                    ),
                    arm(
                        variant("Err", Some("compat_capture_error"), span),
                        break_to(
                            self.label,
                            b::call(
                                "Err",
                                vec![contextual(b::name("compat_capture_error", span), span)],
                                span,
                            ),
                            span,
                        ),
                        span,
                    ),
                ],
                span,
            )),
            r::ExprKind::Ret(value) => Some(matched(
                value.clone().unwrap_or_else(|| result(none(span), span)),
                vec![
                    arm(
                        variant("Ok", Some("compat_capture_return"), span),
                        break_to(
                            self.label,
                            result(
                                b::call(
                                    &path("Flow::Return"),
                                    vec![b::name("compat_capture_return", span)],
                                    span,
                                ),
                                span,
                            ),
                            span,
                        ),
                        span,
                    ),
                    arm(
                        variant("Err", Some("compat_capture_error"), span),
                        break_to(
                            self.label,
                            b::call(
                                "Err",
                                vec![contextual(b::name("compat_capture_error", span), span)],
                                span,
                            ),
                            span,
                        ),
                        span,
                    ),
                ],
                span,
            )),
            r::ExprKind::Break(None, None) if self.loops == 0 => Some(break_to(
                self.label,
                result(b::name(&path("Flow::Break"), span), span),
                span,
            )),
            r::ExprKind::Continue(None) if self.loops == 0 => Some(break_to(
                self.label,
                result(b::name(&path("Flow::Continue"), span), span),
                span,
            )),
            _ => None,
        };
        if let Some(replacement) = replacement {
            *node = *replacement;
        }
    }
}
impl CompatProgram {
    pub(super) fn validate_protected(
        &self,
        node: &p::Stmt,
        function: bool,
        top: bool,
    ) -> Option<Result<(), String>> {
        if let p::Stmt::TryStar(node)=node{return Some(self.validate_star(node,function,top));}
        if let p::Stmt::AsyncWith(node) = node {
            return self.validate_protected(
                &p::Stmt::With(asyncs::async_with(node)),
                function,
                top,
            );
        }
        Some((||{match node {
            p::Stmt::Raise(node)=>{if let Some(value)=&node.exc{self.validate_expr(value)?;}if let Some(value)=&node.cause{self.validate_expr(value)?;}},
            p::Stmt::With(node)=>{
                for item in &node.items {self.validate_expr(&item.context_expr)?;if let Some(target)=&item.optional_vars{self.validate_target(target)?;}}
                self.validate_suite(&node.body,function,top)?;
            },
            p::Stmt::Try(node)=>{
                self.validate_suite(&node.body,function,top)?;
                for handler in &node.handlers {
                    let p::ExceptHandler::ExceptHandler(handler)=handler;
                    if let Some(selector)=&handler.type_{self.validate_expr(selector)?;}
                    self.validate_suite(&handler.body,function,top)?;
                }
                if node.handlers.iter().enumerate().any(|(index,handler)|matches!(handler,p::ExceptHandler::ExceptHandler(h) if h.type_.is_none() && index+1<node.handlers.len())) {
                    return Err(self.diagnostic(node,"a bare except must be the last handler"));
                }
                self.validate_suite(&node.orelse,function,top)?;self.validate_suite(&node.finalbody,function,top)?;
            },
            _=>return Err(self.diagnostic(node,"not a protected statement")),
        }Ok(())})()).filter(|_|matches!(node,p::Stmt::Raise(_)|p::Stmt::Try(_)|p::Stmt::With(_)))
    }
}
impl Generator {
    fn with_items(
        &mut self,
        node: &p::StmtWith,
        index: usize,
        scope: &Scope,
        asynchronous: bool,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(node);
        let item = &node.items[index];
        let mut output = vec![self.frame_line(&item.context_expr)];
        let manager = self.expression(&item.context_expr, scope)?;
        let manager = self.rooted(manager, &mut output, span);
        let entry = self.temporary();
        output.push(b::binding(
            &entry,
            None,
            Some(b::try_expr(
                b::call(
                    &path(if asynchronous {
                        "enter_async_context"
                    } else {
                        "enter_context"
                    }),
                    vec![self.heap_ref(span), b::name(&manager, span)],
                    span,
                ),
                span,
            )),
            span,
        ));
        self.protected_loop_depths.push(self.loop_stack.len());
        let body = (|| {
            let mut body = Vec::new();
            if let Some(target) = &item.optional_vars {
                let value = b::try_expr(
                    b::method(b::name(&entry, span), "entered_value", vec![], span),
                    span,
                );
                body.extend(self.assign_target(target, value, scope)?);
            }
            if index + 1 < node.items.len() {
                body.extend(self.with_items(node, index + 1, scope, asynchronous)?);
            } else {
                body.extend(self.statements(&node.body, scope)?);
            }
            Ok::<_, String>(body)
        })();
        self.protected_loop_depths.pop();
        let capture = self.capture_native(body?, span);
        let pending = self.temporary();
        output.push(b::binding(
            &pending,
            None,
            Some(self.captured(capture, span)),
            span,
        ));
        output.push(self.frame_line(node));
        let completed = self.temporary();
        output.push(b::binding(
            &completed,
            None,
            Some(b::try_expr(
                b::call(
                    &path(if asynchronous {
                        "complete_async_context"
                    } else {
                        "complete_context"
                    }),
                    vec![
                        self.heap_ref(span),
                        b::borrow(b::name(&entry, span), span),
                        b::name(&pending, span),
                    ],
                    span,
                ),
                span,
            )),
            span,
        ));
        output.push(b::stmt(self.dispatch(&completed, span), span));
        Ok(output)
    }
    pub(super) fn clear_name(&self, name: &str, scope: &Scope, span: Span) -> r::Stmt {
        if scope.class_body && scope.nonlocals.contains(&scope.mangle(name)) {
            return b::stmt(
                b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "locals_remove_free",
                        vec![
                            b::name("locals", span),
                            b::lit_str(&scope.mangle(name), span),
                        ],
                        span,
                    ),
                    span,
                ),
                span,
            );
        }
        if scope.function && !scope.globals.contains(&scope.mangle(name)) {
            if scope.freevars.contains(&scope.mangle(name))
                && !scope.locals.contains(&scope.mangle(name))
            {
                return b::stmt(
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "locals_remove_free",
                            vec![
                                b::name("locals", span),
                                b::lit_str(&scope.mangle(name), span),
                            ],
                            span,
                        ),
                        span,
                    ),
                    span,
                );
            }
            return b::stmt(
                b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "locals_remove",
                        vec![
                            b::name("locals", span),
                            b::borrow(
                                b::call(
                                    &path("Value::from"),
                                    vec![b::lit_str(&scope.mangle(name), span)],
                                    span,
                                ),
                                span,
                            ),
                        ],
                        span,
                    ),
                    span,
                ),
                span,
            );
        }
        let namespace = if scope.class_body && !scope.globals.contains(&scope.mangle(name)) {
            "namespace"
        } else {
            "globals"
        };
        b::stmt(
            b::try_expr(
                b::method(
                    b::name("heap", span),
                    if namespace == "globals" {
                        "source_clear_global"
                    } else {
                        "class_namespace_clear"
                    },
                    vec![
                        b::name(namespace, span),
                        b::lit_str(&scope.mangle(name), span),
                    ],
                    span,
                ),
                span,
            ),
            span,
        )
    }
    fn capture_native(&mut self, body: Vec<r::Stmt>, span: Span) -> Box<r::Expr> {
        let label = label(&self.temporary(), span);
        let mut capture = Capture { label, loops: 0 };
        let mut body = b::block(body, span);
        capture.visit_block(&mut body);
        body.stmts.push(r::Stmt {
            id: r::DUMMY_NODE_ID,
            span,
            kind: r::StmtKind::Expr(result(b::name(&path("Flow::Next"), span), span)),
        });
        b::expr(r::ExprKind::Block(body, Some(label)), span)
    }
    pub(super) fn capture_body(
        &mut self,
        body: &[p::Stmt],
        scope: &Scope,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        self.protected_loop_depths.push(self.loop_stack.len());
        let body = self.statements(body, scope);
        self.protected_loop_depths.pop();
        Ok(self.capture_native(body?, span))
    }
    fn captured(&self, value: Box<r::Expr>, span: Span) -> Box<r::Expr> {
        b::block_expr(
            vec![b::binding("compat_capture_result", None, Some(value), span)],
            Some(b::try_expr(
                b::call(
                    &path("CapturedFlow::new"),
                    vec![self.heap_ref(span), b::name("compat_capture_result", span)],
                    span,
                ),
                span,
            )),
            span,
        )
    }
    fn dispatch(&self, name: &str, span: Span) -> Box<r::Expr> {
        let is_protected = self
            .protected_loop_depths
            .last()
            .is_some_and(|depth| self.loop_stack.len() <= *depth);
        let invalid = || {
            b::expr(
                r::ExprKind::Ret(Some(b::call(
                    "Err",
                    vec![b::call(
                        &path("RuntimeError::RuntimeError"),
                        vec![text("invalid loop control escaped protected code", span)],
                        span,
                    )],
                    span,
                ))),
                span,
            )
        };
        let broken = if let Some(flag) = self.loop_stack.last() {
            let mut body = Vec::new();
            if !is_protected {
                body.push(b::stmt(
                    b::assign(b::name(flag, span), b::lit_bool(true, span), span),
                    span,
                ));
            }
            body.push(b::stmt(b::expr(r::ExprKind::Break(None, None), span), span));
            b::block_expr(body, None, span)
        } else {
            invalid()
        };
        let continued = if self.loop_stack.is_empty() {
            invalid()
        } else {
            b::expr(r::ExprKind::Continue(None), span)
        };
        let flow_variant = |name: &str, value: Option<&str>| {
            pat(
                r::PatKind::TupleStruct(
                    None,
                    b::path("Ok", span),
                    vec![*variant(&path(&format!("Flow::{name}")), value, span)].into(),
                ),
                span,
            )
        };
        matched(
            field(b::name(name, span), "outcome", span),
            vec![
                arm(flow_variant("Next", None), b::unit(span), span),
                arm(
                    flow_variant("Return", Some("compat_flow_value")),
                    b::expr(
                        r::ExprKind::Ret(Some(result(b::name("compat_flow_value", span), span))),
                        span,
                    ),
                    span,
                ),
                arm(flow_variant("Break", None), broken, span),
                arm(flow_variant("Continue", None), continued, span),
                arm(
                    variant("Err", Some("compat_flow_error"), span),
                    b::expr(
                        r::ExprKind::Ret(Some(b::call(
                            "Err",
                            vec![contextual(b::name("compat_flow_error", span), span)],
                            span,
                        ))),
                        span,
                    ),
                    span,
                ),
            ],
            span,
        )
    }
    pub(super) fn protected_statement(
        &mut self,
        node: &p::Stmt,
        scope: &Scope,
    ) -> Result<Option<Vec<r::Stmt>>, String> {
        let span = self.span(node);
        if let p::Stmt::TryStar(node)=node{return self.star_statement(node,scope).map(Some);}
        if let p::Stmt::AsyncWith(with) = node {
            let with = asyncs::async_with(with);
            let body = self.with_items(&with, 0, scope, true)?;
            return Ok(Some(vec![b::stmt(b::block_expr(body, None, span), span)]));
        }
        if let p::Stmt::With(with) = node {
            let body = self.with_items(with, 0, scope, false)?;
            return Ok(Some(vec![b::stmt(b::block_expr(body, None, span), span)]));
        }
        if let p::Stmt::Raise(node) = node {
            let mut output = Vec::new();
            let error = if let Some(value) = &node.exc {
                let value = self.expression(value, scope)?;
                let value = self.rooted(value, &mut output, span);
                let cause = if let Some(cause) = &node.cause {
                    let cause = self.expression(cause, scope)?;
                    let cause = self.rooted(cause, &mut output, span);
                    b::call("Some", vec![b::name(&cause, span)], span)
                } else {
                    b::name("None", span)
                };
                b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "raised_value",
                        vec![b::name(&value, span), cause],
                        span,
                    ),
                    span,
                )
            } else {
                b::try_expr(
                    b::method(b::name("heap", span), "reraise", vec![], span),
                    span,
                )
            };
            output.push(b::stmt(
                b::expr(
                    r::ExprKind::Ret(Some(b::call("Err", vec![error], span))),
                    span,
                ),
                span,
            ));
            return Ok(Some(output));
        }
        let p::Stmt::Try(attempt) = node else {
            return Ok(None);
        };
        let outcome = self.temporary();
        let completed = self.temporary();
        let initial = self.capture_body(&attempt.body, scope, span)?;
        let mut body = vec![
            b::binding(&outcome, None, Some(self.captured(initial, span)), span),
            b::binding(
                &completed,
                None,
                Some(b::method(b::name(&outcome, span), "is_next", vec![], span)),
                span,
            ),
        ];
        if !attempt.handlers.is_empty() {
            let caught = self.temporary();
            let error_option = b::method(b::name(&outcome, span), "error", vec![], span);
            let mut handlers = Vec::new();
            let context = self.temporary();
            handlers.push(b::binding(
                &context,
                None,
                Some(b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "enter_flow_exception",
                        vec![b::borrow(b::name(&outcome, span), span)],
                        span,
                    ),
                    span,
                )),
                span,
            ));
            let handled = self.temporary();
            let mut selection = vec![b::binding(
                &handled,
                None,
                Some(b::lit_bool(false, span)),
                span,
            )];
            self.protected_loop_depths.push(self.loop_stack.len());
            for handler in &attempt.handlers {
                let p::ExceptHandler::ExceptHandler(handler) = handler;
                let mut select = Vec::new();
                let condition = if let Some(selector) = &handler.type_ {
                    let selector = self.expression(selector, scope)?;
                    let selector = self.rooted(selector, &mut select, span);
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "matches_exception",
                            vec![
                                b::borrow(b::name(&caught, span), span),
                                b::borrow(b::name(&selector, span), span),
                            ],
                            span,
                        ),
                        span,
                    )
                } else {
                    b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "bare_exception_match",
                            vec![b::borrow(b::name(&caught, span), span)],
                            span,
                        ),
                        span,
                    )
                };
                let mut matched_body = vec![b::stmt(
                    b::assign(b::name(&handled, span), b::lit_bool(true, span), span),
                    span,
                )];
                if let Some(name) = &handler.name {
                    let value = b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "exception_value",
                            vec![b::borrow(b::name(&caught, span), span)],
                            span,
                        ),
                        span,
                    );
                    matched_body.push(self.store(name.as_str(), value, scope, span));
                }
                let handler_outcome = self.temporary();
                let handler_result = self.capture_body(&handler.body, scope, span)?;
                matched_body.push(b::binding(
                    &handler_outcome,
                    None,
                    Some(self.captured(handler_result, span)),
                    span,
                ));
                if let Some(name) = &handler.name {
                    if scope.class_body && !scope.globals.contains(&scope.mangle(name)) && !scope.nonlocals.contains(&scope.mangle(name)) {
                        matched_body.push(b::stmt(b::try_expr(b::method(b::name("heap",span),"finish_class_handler_cleanup",vec![b::borrow(b::name(&context,span),span),b::borrow(b::name(&handler_outcome,span),span)],span),span),span));
                    }
                    matched_body.push(self.clear_name(name.as_str(), scope, span));
                }
                matched_body.push(b::stmt(self.dispatch(&handler_outcome, span), span));
                select.push(b::stmt(
                    b::expr(
                        r::ExprKind::If(condition, b::block(matched_body, span), None),
                        span,
                    ),
                    span,
                ));
                selection.push(b::stmt(
                    b::expr(
                        r::ExprKind::If(
                            b::expr(
                                r::ExprKind::Unary(r::UnOp::Not, b::name(&handled, span)),
                                span,
                            ),
                            b::block(select, span),
                            None,
                        ),
                        span,
                    ),
                    span,
                ));
            }
            self.protected_loop_depths.pop();
            selection.push(b::stmt(
                b::expr(
                    r::ExprKind::If(
                        b::expr(
                            r::ExprKind::Unary(r::UnOp::Not, b::name(&handled, span)),
                            span,
                        ),
                        b::block(
                            vec![b::stmt(
                                b::expr(
                                    r::ExprKind::Ret(Some(b::call(
                                        "Err",
                                        vec![b::method(
                                            b::name(&caught, span),
                                            "clone",
                                            vec![],
                                            span,
                                        )],
                                        span,
                                    ))),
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
            let selected = self.capture_native(selection, span);
            handlers.push(b::stmt(
                b::assign(b::name(&outcome, span), self.captured(selected, span), span),
                span,
            ));
            let eligible = b::try_expr(
                b::method(
                    b::name("heap", span),
                    "bare_exception_match",
                    vec![b::borrow(b::name(&caught, span), span)],
                    span,
                ),
                span,
            );
            let catch = matched(
                error_option,
                vec![
                    arm(
                        variant("Some", Some(&caught), span),
                        b::expr(
                            r::ExprKind::If(eligible, b::block(handlers, span), None),
                            span,
                        ),
                        span,
                    ),
                    arm(variant("None", None, span), b::unit(span), span),
                ],
                span,
            );
            body.push(b::stmt(catch, span));
        }
        if !attempt.orelse.is_empty() {
            let value = self.capture_body(&attempt.orelse, scope, span)?;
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
        if !attempt.finalbody.is_empty() {
            let context = self.temporary();
            body.push(b::binding(
                &context,
                None,
                Some(b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "enter_flow_exception",
                        vec![b::borrow(b::name(&outcome, span), span)],
                        span,
                    ),
                    span,
                )),
                span,
            ));
            let finalized = self.temporary();
            let value = self.capture_body(&attempt.finalbody, scope, span)?;
            body.push(b::binding(
                &finalized,
                None,
                Some(self.captured(value, span)),
                span,
            ));
            let replaces = b::binary(
                r::BinOpKind::And,
                b::expr(
                    r::ExprKind::Unary(
                        r::UnOp::Not,
                        b::method(b::name(&finalized, span), "is_next", vec![], span),
                    ),
                    span,
                ),
                b::expr(
                    r::ExprKind::Unary(
                        r::UnOp::Not,
                        b::method(b::name(&outcome, span), "is_internal_failure", vec![], span),
                    ),
                    span,
                ),
                span,
            );
            body.push(b::stmt(
                b::expr(
                    r::ExprKind::If(
                        replaces,
                        b::block(
                            vec![b::stmt(
                                b::assign(b::name(&outcome, span), b::name(&finalized, span), span),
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
            body.push(b::stmt(
                b::call("drop", vec![b::name(&context, span)], span),
                span,
            ));
        }
        body.push(b::stmt(self.dispatch(&outcome, span), span));
        Ok(Some(vec![b::stmt(b::block_expr(body, None, span), span)]))
    }
}
