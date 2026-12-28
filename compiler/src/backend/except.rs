use super::{Lowering, b, p, r};
use rustc_ast::mut_visit::{self, MutVisitor};
use rustc_span::{Ident, Span, Symbol};

impl Lowering<'_> {
    pub(super) fn ensure_exception_defined(
        &self,
        name: &str,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let info = self
            .program
            .exception_classes
            .get(name)
            .ok_or("custom exception metadata is missing")?;
        let slot = self.global_slot(&info.flag, span)?;
        Ok(b::try_expr(
            b::call(
                "pyrustc_runtime::ensure_function_defined",
                vec![b::borrow(slot, span), b::lit_str(&info.display_name, span)],
                span,
            ),
            span,
        ))
    }

    pub(super) fn custom_exception_type(
        &self,
        name: &str,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let info = self
            .program
            .exception_classes
            .get(name)
            .ok_or("custom exception metadata is missing")?;
        let values = info
            .mro
            .iter()
            .map(|name| b::lit_str(name, span))
            .collect::<Vec<_>>();
        let mro = b::borrow(b::expr(r::ExprKind::Array(values.into()), span), span);
        let value = b::call(
            "pyrustc_runtime::ExceptionType::custom",
            vec![
                b::name(
                    &format!("pyrustc_runtime::ErrorKind::{}", info.base_kind),
                    span,
                ),
                b::lit_str(&info.name, span),
                b::lit_str(&info.display_name, span),
                mro,
            ],
            span,
        );
        let value = if let Some(epoch) = self.module_epoch_for_symbol(name, span)? {
            b::method(
                value,
                "with_module_epoch",
                vec![b::call("Some", vec![epoch], span)],
                span,
            )
        } else {
            value
        };
        Ok(b::block_expr(
            vec![b::stmt(self.ensure_exception_defined(name, span)?, span)],
            Some(value),
            span,
        ))
    }

    pub(super) fn custom_exception_call(
        &mut self,
        call: &p::ExprCall,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Name(name) = &*call.func else {
            return Ok(None);
        };
        let Some(info) = self
            .program
            .exception_classes
            .get(name.id.as_str())
            .cloned()
        else {
            return Ok(None);
        };
        let span = self.span(call);
        let mut statements = vec![b::stmt(
            self.ensure_exception_defined(&info.name, span)?,
            span,
        )];
        let mut evaluated = self.evaluate_call_arguments(call)?;
        statements.append(&mut evaluated.statements);
        let kind = b::name(
            &format!("pyrustc_runtime::ErrorKind::{}", info.base_kind),
            span,
        );
        let error = if info.methods.contains_key("__init__") {
            b::try_expr(
                b::call(
                    "pyrustc_runtime::allocate_subclass_exception",
                    vec![
                        kind,
                        self.exception_values(&evaluated, span, true)?,
                        b::lit_bool(true, span),
                    ],
                    span,
                ),
                span,
            )
        } else {
            b::try_expr(
                b::call(
                    "pyrustc_runtime::construct_subclass_exception",
                    vec![
                        kind,
                        self.exception_values(&evaluated, span, true)?,
                        self.exception_keyword_values(&evaluated, span)?,
                    ],
                    span,
                ),
                span,
            )
        };
        let values = info
            .mro
            .iter()
            .map(|name| b::lit_str(name, span))
            .collect::<Vec<_>>();
        let mro = b::borrow(b::expr(r::ExprKind::Array(values.into()), span), span);
        let error = b::method(
            error,
            "with_custom_class",
            vec![
                b::lit_str(&info.name, span),
                b::lit_str(&info.display_name, span),
                mro,
            ],
            span,
        );
        let error = if let Some(epoch) = self.module_epoch_for_symbol(&info.name, span)? {
            b::method(
                error,
                "with_custom_epoch",
                vec![b::call("Some", vec![epoch], span)],
                span,
            )
        } else {
            error
        };
        let error = self.finish_exception_instance(&info.name, error, &evaluated, span)?;
        Ok(Some(b::block_expr(statements, Some(error), span)))
    }

    pub(super) fn exception_statement(
        &mut self,
        statement: &p::Stmt,
    ) -> Result<Option<Vec<r::Stmt>>, String> {
        let span = self.span(statement);
        let statements = match statement {
            p::Stmt::ClassDef(class)
                if self
                    .program
                    .exception_classes
                    .contains_key(class.name.as_str()) =>
            {
                let info = self.program.exception_classes[class.name.as_str()].clone();
                let mut statements = Vec::new();
                for base in &info.bases {
                    if self.program.exception_classes.contains_key(base) {
                        statements.push(b::stmt(self.ensure_exception_defined(base, span)?, span));
                    }
                }
                statements.extend(self.exception_definition_values(&info.name, span)?);
                statements.push(b::stmt(
                    b::try_expr(
                        b::method(
                            self.global_slot(&info.flag, span)?,
                            "set",
                            vec![b::lit_bool(true, span)],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
                statements
            }
            p::Stmt::Try(attempt) => self.lower_try(attempt)?,
            p::Stmt::Raise(raised) => {
                let mut error = match &raised.exc {
                    Some(exception) => self.exception_value(exception)?,
                    None => {
                        let error_name = self.temporary();
                        match_expression(
                            b::call("pyrustc_runtime::active_exception", vec![], span),
                            vec![
                                arm(
                                    variant_pattern("Some", Some(&error_name), span),
                                    b::name(&error_name, span),
                                    span,
                                ),
                                arm(
                                    path_pattern("None", span),
                                    b::call(
                                        "pyrustc_runtime::PyError::runtime",
                                        vec![b::lit_str("no active exception to reraise", span)],
                                        span,
                                    ),
                                    span,
                                ),
                            ],
                            span,
                        )
                    }
                };
                if let Some(cause) = &raised.cause {
                    let cause = if matches!(&**cause, p::Expr::Constant(value) if matches!(value.value, p::Constant::None))
                    {
                        b::name("None", span)
                    } else {
                        b::call("Some", vec![self.exception_value(cause)?], span)
                    };
                    error = b::method(error, "with_cause", vec![cause], span);
                }
                vec![b::stmt(
                    b::expr(
                        r::ExprKind::Ret(Some(b::call(
                            "Err",
                            vec![contextual_error(error, span)],
                            span,
                        ))),
                        span,
                    ),
                    span,
                )]
            }
            p::Stmt::Assert(assertion) => {
                let condition = self.truth(&assertion.test)?;
                let message = match &assertion.msg {
                    Some(message) => {
                        let value = self.expression(message)?;
                        b::try_expr(
                            b::call(
                                "pyrustc_runtime::str_value",
                                vec![b::borrow(value, span)],
                                span,
                            ),
                            span,
                        )
                    }
                    None => b::call("String::new", vec![], span),
                };
                let error = b::call(
                    "pyrustc_runtime::PyError::new",
                    vec![
                        b::name("pyrustc_runtime::ErrorKind::AssertionError", span),
                        message,
                    ],
                    span,
                );
                let raised = b::expr(
                    r::ExprKind::Ret(Some(b::call(
                        "Err",
                        vec![contextual_error(error, span)],
                        span,
                    ))),
                    span,
                );
                let condition = b::expr(r::ExprKind::Unary(r::UnOp::Not, condition), span);
                vec![b::stmt(
                    b::expr(
                        r::ExprKind::If(
                            condition,
                            b::block(vec![b::stmt(raised, span)], span),
                            None,
                        ),
                        span,
                    ),
                    span,
                )]
            }
            _ => return Ok(None),
        };
        Ok(Some(statements))
    }

    fn exception_value(&mut self, expression: &p::Expr) -> Result<Box<r::Expr>, String> {
        if let p::Expr::Name(name) = expression {
            if self
                .program
                .exception_classes
                .contains_key(name.id.as_str())
            {
                let call = p::ExprCall {
                    range: name.range,
                    func: Box::new(expression.clone()),
                    args: Vec::new(),
                    keywords: Vec::new(),
                };
                return self
                    .custom_exception_call(&call)?
                    .ok_or("custom exception constructor is missing".into());
            }
            if crate::frontend::is_exception_type_name(name.id.as_str()) {
                let kind = match name.id.as_str() {
                    "OSError" | "EnvironmentError" | "WindowsError" => "IOError",
                    name => name,
                };
                let span = self.span(expression);
                return Ok(b::call(
                    "pyrustc_runtime::PyError::new",
                    vec![
                        b::name(&format!("pyrustc_runtime::ErrorKind::{kind}"), span),
                        b::call("String::new", vec![], span),
                    ],
                    span,
                ));
            }
        }
        self.expression(expression)
    }

    pub(super) fn flow_result_type(&self, span: Span) -> Result<Box<r::Ty>, String> {
        let result = self.native_type(&self.return_type, span)?;
        let flow = b::ty_path("pyrustc_runtime::Flow", vec![result], span);
        Ok(b::ty_path("pyrustc_runtime::PyResult", vec![flow], span))
    }

    pub(super) fn capture_flow(
        &mut self,
        statements: &[p::Stmt],
        prefix: Vec<r::Stmt>,
        active_error: Option<Box<r::Expr>>,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        self.protected_loop_depths.push(self.loops.len());
        let lowered = self.statements(statements);
        self.protected_loop_depths.pop();
        let mut body = prefix;
        body.extend(lowered?);
        self.capture_native_flow(body, active_error, span)
    }

    pub(super) fn capture_native_flow(
        &mut self,
        statements: Vec<r::Stmt>,
        active_error: Option<Box<r::Expr>>,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let mut body = Vec::new();
        if let Some(active_error) = active_error {
            let guard = self.temporary();
            body.push(b::binding(
                &guard,
                None,
                Some(b::call(
                    "pyrustc_runtime::enter_exception",
                    vec![active_error],
                    span,
                )),
                span,
            ));
        }
        body.extend(statements);
        let label = label(&self.temporary(), span);
        let mut visitor = FlowCapture {
            label,
            loop_depth: 0,
        };
        let mut block = b::block(body, span);
        visitor.visit_block(&mut block);
        block.stmts.push(r::Stmt {
            id: r::DUMMY_NODE_ID,
            kind: r::StmtKind::Expr(next_outcome(span)),
            span,
        });
        Ok(b::expr(r::ExprKind::Block(block, Some(label)), span))
    }

    fn lower_try(&mut self, attempt: &p::StmtTry) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(attempt);
        let outcome = self.temporary();
        let body_completed = self.temporary();
        let body = self.capture_flow(&attempt.body, Vec::new(), None, span)?;
        let mut statements = self.traced_binding(
            &outcome,
            Some(self.flow_result_type(span)?),
            body,
            &super::Type::Error,
            span,
        )?;
        statements.push(b::binding(
            &body_completed,
            None,
            Some(is_next(&outcome, span)),
            span,
        ));
        if !attempt.handlers.is_empty() {
            let caught = self.temporary();
            let mut chain = b::call(
                "Err",
                vec![b::method(b::name(&caught, span), "clone", vec![], span)],
                span,
            );
            for handler in attempt.handlers.iter().rev() {
                let p::ExceptHandler::ExceptHandler(handler) = handler;
                let condition = match &handler.type_ {
                    None => b::lit_bool(true, span),
                    Some(selector) => self.exception_matches(selector, &caught)?,
                };
                let mut prefix = Vec::new();
                if let Some(name) = &handler.name {
                    let target = p::Expr::Name(p::ExprName {
                        range: handler.range,
                        id: name.clone(),
                        ctx: p::ExprContext::Store,
                    });
                    let copied = b::method(b::name(&caught, span), "clone", vec![], span);
                    prefix.push(b::stmt(self.store(&target, copied)?, span));
                }
                let active = b::call(
                    "Some",
                    vec![b::method(b::name(&caught, span), "clone", vec![], span)],
                    span,
                );
                let captured = self.capture_flow(&handler.body, prefix, Some(active), span)?;
                let handler_outcome = self.temporary();
                let mut handler_statements = self.traced_binding(
                    &handler_outcome,
                    Some(self.flow_result_type(span)?),
                    captured,
                    &super::Type::Error,
                    span,
                )?;
                let result = if let Some(name) = &handler.name {
                    if self.variables.contains_key(name.as_str())
                        && !self.cells.contains(name.as_str())
                    {
                        handler_statements.push(b::stmt(
                            b::assign(
                                b::name(&format!("py_v_{name}"), span),
                                b::name("None", span),
                                span,
                            ),
                            span,
                        ));
                        b::name(&handler_outcome, span)
                    } else {
                        let slot = if self.cells.contains(name.as_str()) {
                            b::name(&format!("py_v_{name}"), span)
                        } else {
                            self.global_slot(name.as_str(), span)?
                        };
                        let cleared = b::method(slot, "clear", vec![], span);
                        let clearing_error = self.temporary();
                        match_expression(
                            cleared,
                            vec![
                                arm(
                                    variant_pattern("Ok", Some("_"), span),
                                    b::name(&handler_outcome, span),
                                    span,
                                ),
                                arm(
                                    variant_pattern("Err", Some(&clearing_error), span),
                                    b::call("Err", vec![b::name(&clearing_error, span)], span),
                                    span,
                                ),
                            ],
                            span,
                        )
                    }
                } else {
                    b::name(&handler_outcome, span)
                };
                let handler_block = b::block_expr(handler_statements, Some(result), span);
                chain = b::expr(
                    r::ExprKind::If(
                        condition,
                        b::block(
                            vec![r::Stmt {
                                id: r::DUMMY_NODE_ID,
                                kind: r::StmtKind::Expr(handler_block),
                                span,
                            }],
                            span,
                        ),
                        Some(chain),
                    ),
                    span,
                );
            }
            let other = self.temporary();
            let handled = match_expression(
                b::name(&outcome, span),
                vec![
                    arm(variant_pattern("Err", Some(&caught), span), chain, span),
                    arm(b::pattern(&other, false, span), b::name(&other, span), span),
                ],
                span,
            );
            statements.push(b::stmt(
                b::assign(b::name(&outcome, span), handled, span),
                span,
            ));
            statements.extend(self.refresh_traced_binding(&outcome, &super::Type::Error, span));
        }
        if !attempt.orelse.is_empty() {
            let normal = self.capture_flow(&attempt.orelse, Vec::new(), None, span)?;
            let mut normal_statements = vec![b::stmt(
                b::assign(b::name(&outcome, span), normal, span),
                span,
            )];
            normal_statements.extend(self.refresh_traced_binding(
                &outcome,
                &super::Type::Error,
                span,
            ));
            statements.push(b::stmt(
                b::expr(
                    r::ExprKind::If(
                        b::name(&body_completed, span),
                        b::block(normal_statements, span),
                        None,
                    ),
                    span,
                ),
                span,
            ));
        }
        if !attempt.finalbody.is_empty() {
            let pending_error = self.temporary();
            let active_error = match_expression(
                b::borrow(b::name(&outcome, span), span),
                vec![
                    arm(
                        variant_pattern("Err", Some(&pending_error), span),
                        b::call(
                            "Some",
                            vec![b::method(
                                b::name(&pending_error, span),
                                "clone",
                                vec![],
                                span,
                            )],
                            span,
                        ),
                        span,
                    ),
                    arm(
                        wildcard(span),
                        b::call("pyrustc_runtime::active_exception", vec![], span),
                        span,
                    ),
                ],
                span,
            );
            let final_body =
                self.capture_flow(&attempt.finalbody, Vec::new(), Some(active_error), span)?;
            let final_outcome = self.temporary();
            statements.extend(self.traced_binding(
                &final_outcome,
                Some(self.flow_result_type(span)?),
                final_body,
                &super::Type::Error,
                span,
            )?);
            let overrides = b::expr(
                r::ExprKind::Unary(r::UnOp::Not, is_next(&final_outcome, span)),
                span,
            );
            let assignment = b::stmt(
                b::assign(b::name(&outcome, span), b::name(&final_outcome, span), span),
                span,
            );
            statements.push(b::stmt(
                b::expr(
                    r::ExprKind::If(overrides, b::block(vec![assignment], span), None),
                    span,
                ),
                span,
            ));
        }
        statements.push(b::stmt(self.dispatch_flow(&outcome, span), span));
        Ok(vec![b::stmt(b::block_expr(statements, None, span), span)])
    }

    fn exception_matches(&self, selector: &p::Expr, error: &str) -> Result<Box<r::Expr>, String> {
        let span = self.span(selector);
        match selector {
            p::Expr::Name(name) => {
                let matched = b::method(
                    b::name(error, span),
                    "matches",
                    vec![b::lit_str(name.id.as_str(), span)],
                    span,
                );
                if self
                    .program
                    .exception_classes
                    .contains_key(name.id.as_str())
                {
                    Ok(b::block_expr(
                        vec![b::stmt(
                            self.ensure_exception_defined(name.id.as_str(), span)?,
                            span,
                        )],
                        Some(matched),
                        span,
                    ))
                } else {
                    Ok(matched)
                }
            }
            p::Expr::Tuple(tuple) => {
                let mut condition = b::lit_bool(false, span);
                let mut statements = Vec::new();
                for (index, item) in tuple.elts.iter().enumerate() {
                    let item = self.exception_matches(item, error)?;
                    let name = format!(
                        "py_except_selector_{}_{}",
                        u32::from(tuple.range.start()),
                        index
                    );
                    statements.push(b::binding(&name, None, Some(item), span));
                    condition = b::binary(r::BinOpKind::Or, condition, b::name(&name, span), span);
                }
                Ok(b::block_expr(statements, Some(condition), span))
            }
            _ => Err(self.error(selector, "exception selector must be a known type or tuple")),
        }
    }

    pub(super) fn dispatch_flow(&mut self, outcome: &str, span: Span) -> Box<r::Expr> {
        let returned = self.temporary();
        let error = self.temporary();
        let return_value = b::expr(
            r::ExprKind::Ret(Some(b::call("Ok", vec![b::name(&returned, span)], span))),
            span,
        );
        let return_error = b::expr(
            r::ExprKind::Ret(Some(b::call("Err", vec![b::name(&error, span)], span))),
            span,
        );
        let (broken, continued) = if self.loops.is_empty() {
            let invalid = || {
                b::expr(
                    r::ExprKind::Ret(Some(b::call(
                        "Err",
                        vec![b::call(
                            "pyrustc_runtime::PyError::runtime",
                            vec![b::lit_str(
                                "invalid loop control escaped protected code",
                                span,
                            )],
                            span,
                        )],
                        span,
                    ))),
                    span,
                )
            };
            (invalid(), invalid())
        } else {
            let mut broken = Vec::new();
            if self
                .protected_loop_depths
                .last()
                .is_none_or(|depth| self.loops.len() > *depth)
            {
                if let Some(Some(flag)) = self.loops.last() {
                    broken.push(b::stmt(
                        b::assign(b::name(flag, span), b::lit_bool(false, span), span),
                        span,
                    ));
                }
            }
            broken.push(b::stmt(b::expr(r::ExprKind::Break(None, None), span), span));
            (
                b::block_expr(broken, None, span),
                b::expr(r::ExprKind::Continue(None), span),
            )
        };
        match_expression(
            b::name(outcome, span),
            vec![
                arm(nested_flow_pattern("Next", None, span), b::unit(span), span),
                arm(
                    nested_flow_pattern("Return", Some(&returned), span),
                    return_value,
                    span,
                ),
                arm(nested_flow_pattern("Break", None, span), broken, span),
                arm(nested_flow_pattern("Continue", None, span), continued, span),
                arm(
                    variant_pattern("Err", Some(&error), span),
                    return_error,
                    span,
                ),
            ],
            span,
        )
    }
}

struct FlowCapture {
    label: r::Label,
    loop_depth: usize,
}

impl MutVisitor for FlowCapture {
    fn visit_expr(&mut self, expression: &mut r::Expr) {
        if matches!(
            expression.kind,
            r::ExprKind::Closure(_) | r::ExprKind::Gen(..)
        ) {
            return;
        }
        let is_loop = matches!(
            expression.kind,
            r::ExprKind::While(..) | r::ExprKind::ForLoop(_) | r::ExprKind::Loop(..)
        );
        if is_loop {
            self.loop_depth += 1;
        }
        mut_visit::walk_expr(self, expression);
        if is_loop {
            self.loop_depth -= 1;
        }
        let span = expression.span;
        let replacement = match &expression.kind {
            r::ExprKind::Try(value) => {
                let success = "py_captured_value";
                let error = "py_captured_error";
                Some(match_expression(
                    value.clone(),
                    vec![
                        arm(
                            variant_pattern("Ok", Some(success), span),
                            b::name(success, span),
                            span,
                        ),
                        arm(
                            variant_pattern("Err", Some(error), span),
                            break_label(
                                self.label,
                                b::call(
                                    "Err",
                                    vec![contextual_error(b::name(error, span), span)],
                                    span,
                                ),
                                span,
                            ),
                            span,
                        ),
                    ],
                    span,
                ))
            }
            r::ExprKind::Ret(value) => {
                let value = value
                    .clone()
                    .unwrap_or_else(|| b::call("Ok", vec![b::unit(span)], span));
                let returned = "py_captured_return";
                let error = "py_captured_return_error";
                Some(match_expression(
                    value,
                    vec![
                        arm(
                            variant_pattern("Ok", Some(returned), span),
                            break_label(
                                self.label,
                                b::call(
                                    "Ok",
                                    vec![b::call(
                                        "pyrustc_runtime::Flow::Return",
                                        vec![b::name(returned, span)],
                                        span,
                                    )],
                                    span,
                                ),
                                span,
                            ),
                            span,
                        ),
                        arm(
                            variant_pattern("Err", Some(error), span),
                            break_label(
                                self.label,
                                b::call(
                                    "Err",
                                    vec![contextual_error(b::name(error, span), span)],
                                    span,
                                ),
                                span,
                            ),
                            span,
                        ),
                    ],
                    span,
                ))
            }
            r::ExprKind::Break(None, None) if self.loop_depth == 0 => Some(break_label(
                self.label,
                b::call(
                    "Ok",
                    vec![b::name("pyrustc_runtime::Flow::Break", span)],
                    span,
                ),
                span,
            )),
            r::ExprKind::Continue(None) if self.loop_depth == 0 => Some(break_label(
                self.label,
                b::call(
                    "Ok",
                    vec![b::name("pyrustc_runtime::Flow::Continue", span)],
                    span,
                ),
                span,
            )),
            _ => None,
        };
        if let Some(replacement) = replacement {
            *expression = *replacement;
        }
    }
}

fn label(name: &str, span: Span) -> r::Label {
    r::Label {
        ident: Ident::new(Symbol::intern(&format!("'{name}")), span),
    }
}

fn break_label(label: r::Label, value: Box<r::Expr>, span: Span) -> Box<r::Expr> {
    b::expr(r::ExprKind::Break(Some(label), Some(value)), span)
}

fn next_outcome(span: Span) -> Box<r::Expr> {
    b::call(
        "Ok",
        vec![b::name("pyrustc_runtime::Flow::Next", span)],
        span,
    )
}

fn is_next(name: &str, span: Span) -> Box<r::Expr> {
    b::call(
        "pyrustc_runtime::outcome_is_next",
        vec![b::borrow(b::name(name, span), span)],
        span,
    )
}

fn pattern(kind: r::PatKind, span: Span) -> Box<r::Pat> {
    Box::new(r::Pat {
        id: r::DUMMY_NODE_ID,
        kind,
        span,
    })
}
fn wildcard(span: Span) -> Box<r::Pat> {
    pattern(r::PatKind::Wild, span)
}
fn path_pattern(path: &str, span: Span) -> Box<r::Pat> {
    pattern(r::PatKind::Path(None, b::path(path, span)), span)
}

fn variant_pattern(path: &str, name: Option<&str>, span: Span) -> Box<r::Pat> {
    match name {
        Some(name) => {
            let field = if name == "_" {
                wildcard(span)
            } else {
                b::pattern(name, false, span)
            };
            pattern(
                r::PatKind::TupleStruct(None, b::path(path, span), vec![*field].into()),
                span,
            )
        }
        None => path_pattern(path, span),
    }
}

fn nested_flow_pattern(variant: &str, name: Option<&str>, span: Span) -> Box<r::Pat> {
    let flow = variant_pattern(&format!("pyrustc_runtime::Flow::{variant}"), name, span);
    pattern(
        r::PatKind::TupleStruct(None, b::path("Ok", span), vec![*flow].into()),
        span,
    )
}

fn arm(pat: Box<r::Pat>, body: Box<r::Expr>, span: Span) -> r::Arm {
    r::Arm {
        attrs: Default::default(),
        pat,
        guard: None,
        body: Some(body),
        span,
        id: r::DUMMY_NODE_ID,
        is_placeholder: false,
    }
}

fn match_expression(value: Box<r::Expr>, arms: Vec<r::Arm>, span: Span) -> Box<r::Expr> {
    b::expr(
        r::ExprKind::Match(value, arms.into(), r::MatchKind::Prefix),
        span,
    )
}

fn contextual_error(error: Box<r::Expr>, span: Span) -> Box<r::Expr> {
    let error_name = "py_context_error";
    let active = "py_context_active";
    let selected = match_expression(
        b::call("pyrustc_runtime::active_exception", vec![], span),
        vec![
            arm(
                variant_pattern("Some", Some(active), span),
                b::method(
                    b::name(error_name, span),
                    "during",
                    vec![b::name(active, span)],
                    span,
                ),
                span,
            ),
            arm(path_pattern("None", span), b::name(error_name, span), span),
        ],
        span,
    );
    b::block_expr(
        vec![b::binding(
            error_name,
            Some(b::ty_path("pyrustc_runtime::PyError", vec![], span)),
            Some(error),
            span,
        )],
        Some(selected),
        span,
    )
}
