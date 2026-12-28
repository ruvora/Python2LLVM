use super::*;

impl CompatProgram {
    pub(super) fn validate_extended_expression(
        &self,
        expression: &p::Expr,
    ) -> Option<Result<(), String>> {
        Some((|| {
            match expression {
                p::Expr::Compare(node) => {
                    self.validate_expr(&node.left)?;
                    for value in &node.comparators {
                        self.validate_expr(value)?;
                    }
                }
                p::Expr::BoolOp(node) => {
                    for value in &node.values {
                        self.validate_expr(value)?;
                    }
                }
                p::Expr::IfExp(node) => {
                    self.validate_expr(&node.test)?;
                    self.validate_expr(&node.body)?;
                    self.validate_expr(&node.orelse)?;
                }
                p::Expr::NamedExpr(node) => {
                    if !matches!(&*node.target, p::Expr::Name(_)) {
                        return Err(
                            self.diagnostic(node, "assignment expressions require a name target")
                        );
                    }
                    self.validate_expr(&node.value)?;
                }
                p::Expr::Subscript(node) => {
                    self.validate_expr(&node.value)?;
                    match &*node.slice {
                        p::Expr::Slice(slice) => {
                            for value in [&slice.lower, &slice.upper, &slice.step]
                                .into_iter()
                                .flatten()
                            {
                                self.validate_expr(value)?;
                            }
                        }
                        value => self.validate_expr(value)?,
                    }
                }
                _ => return Err(self.diagnostic(expression, "not an extended expression")),
            }
            Ok(())
        })())
        .filter(|_| {
            matches!(
                expression,
                p::Expr::Compare(_)
                    | p::Expr::BoolOp(_)
                    | p::Expr::IfExp(_)
                    | p::Expr::NamedExpr(_)
                    | p::Expr::Subscript(_)
            )
        })
    }
}

fn comparison(op: p::CmpOp) -> &'static str {
    match op {
        p::CmpOp::Eq => "Equal",
        p::CmpOp::NotEq => "NotEqual",
        p::CmpOp::Lt => "Less",
        p::CmpOp::LtE => "LessEqual",
        p::CmpOp::Gt => "Greater",
        p::CmpOp::GtE => "GreaterEqual",
        p::CmpOp::Is => "Is",
        p::CmpOp::IsNot => "IsNot",
        p::CmpOp::In => "In",
        p::CmpOp::NotIn => "NotIn",
    }
}
pub(super) fn binary_operator_name(operator: p::Operator) -> &'static str {
    match operator {
        p::Operator::Add => "Add",
        p::Operator::Sub => "Subtract",
        p::Operator::Mult => "Multiply",
        p::Operator::Div => "TrueDivide",
        p::Operator::FloorDiv => "FloorDivide",
        p::Operator::Mod => "Modulo",
        p::Operator::Pow => "Power",
        p::Operator::LShift => "LeftShift",
        p::Operator::RShift => "RightShift",
        p::Operator::BitOr => "BitOr",
        p::Operator::BitXor => "BitXor",
        p::Operator::BitAnd => "BitAnd",
        p::Operator::MatMult => "MatrixMultiply",
    }
}
impl Generator {
    pub(super) fn exact_string_method_expression(
        &mut self,
        node: &p::ExprCall,
        scope: &Scope,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Attribute(callee) = &*node.func else {
            return Ok(None);
        };
        if !node.keywords.is_empty() {
            return Ok(None);
        }
        let span = self.span(node);
        let method = |name: &str| path(&format!("ExactStringMethod::{name}"));
        let operation = match (callee.attr.as_str(), node.args.as_slice()) {
            ("strip", []) => b::name(&method("Strip"), span),
            ("lstrip", []) => b::name(&method("LeftStrip"), span),
            ("rstrip", []) => b::name(&method("RightStrip"), span),
            (name @ ("startswith" | "endswith"), [p::Expr::Constant(argument)]) => {
                let p::Constant::Str(text) = &argument.value else {
                    return Ok(None);
                };
                let variant = if name == "startswith" { "StartsWith" } else { "EndsWith" };
                b::call(&method(variant), vec![b::lit_str(text, span)], span)
            }
            _ => return Ok(None),
        };
        let receiver = self.expression(&callee.value, scope)?;
        let name = self.temporary();
        let call = b::call(
            &path("call_exact_string_method"),
            vec![b::name("heap", span), b::name(&name, span), operation],
            span,
        );
        Ok(Some(b::block_expr(
            vec![b::binding(&name, None, Some(receiver), span)],
            Some(b::try_expr(call, span)),
            span,
        )))
    }

    pub(super) fn binary_expression(
        &mut self,
        node: &p::ExprBinOp,
        scope: &Scope,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(node);
        let mut statements = Vec::new();
        let left = self.expression(&node.left, scope)?;
        let left = self.rooted(left, &mut statements, span);
        let right = self.expression(&node.right, scope)?;
        let right = self.rooted(right, &mut statements, span);
        let operator = binary_operator_name(node.op);
        let operation = || b::name(&path(&format!("BinaryOperator::{operator}")), span);
        let fallback = b::block_expr(
            statements,
            Some(b::try_expr(
                b::call(
                    &path("binary_operation"),
                    vec![
                        self.heap_ref(span),
                        b::name(&left, span),
                        b::name(&right, span),
                        operation(),
                    ],
                    span,
                ),
                span,
            )),
            span,
        );
        let (p::Expr::Name(left), p::Expr::Name(right)) = (&*node.left, &*node.right) else {
            return Ok(fallback);
        };
        if !matches!(node.op, p::Operator::Add | p::Operator::Sub | p::Operator::Mult) {
            return Ok(fallback);
        }
        let (Some(left), Some(right)) = (
            scope.local_slot(&scope.mangle(left.id.as_str())),
            scope.local_slot(&scope.mangle(right.id.as_str())),
        ) else {
            return Ok(fallback);
        };
        let guarded = b::try_expr(b::method(
            b::name("heap", span), "source_try_integer_slots",
            vec![b::name("locals", span), frames::unsigned(left, span), frames::unsigned(right, span), operation()],
            span,
        ), span);
        Ok(b::expr(
            r::ExprKind::Match(
                guarded,
                vec![
                    protected::arm(
                        protected::variant("Some", Some("integer_result"), span),
                        b::name("integer_result", span), span,
                    ),
                    protected::arm(protected::variant("None", None, span), fallback, span),
                ].into(),
                r::MatchKind::Prefix,
            ),
            span,
        ))
    }
    pub(super) fn unary_expression(
        &mut self,
        node: &p::ExprUnaryOp,
        scope: &Scope,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(node);
        let mut statements = Vec::new();
        let expression = self.expression(&node.operand, scope)?;
        let name = self.rooted(expression, &mut statements, span);
        let result = if node.op == p::UnaryOp::Not {
            b::call(
                &path("Value::Bool"),
                vec![b::expr(
                    r::ExprKind::Unary(r::UnOp::Not, self.truth(b::name(&name, span), span)),
                    span,
                )],
                span,
            )
        } else {
            let method = match node.op {
                p::UnaryOp::USub => "negate",
                p::UnaryOp::UAdd => "positive",
                p::UnaryOp::Invert => "invert",
                _ => unreachable!(),
            };
            b::try_expr(
                b::call(
                    &path(method),
                    vec![self.heap_ref(span), b::name(&name, span)],
                    span,
                ),
                span,
            )
        };
        Ok(b::block_expr(statements, Some(result), span))
    }
    pub(super) fn guard_value(
        &mut self,
        value: Box<r::Expr>,
        statements: &mut Vec<r::Stmt>,
        span: Span,
    ) -> String {
        let evaluated = self.temporary();
        statements.push(b::binding(&evaluated, None, Some(value), span));
        let name = self.temporary();
        statements.push(b::binding(
            &name,
            None,
            Some(b::try_expr(
                b::method(
                    b::name("heap", span),
                    "root",
                    vec![b::name(&evaluated, span)],
                    span,
                ),
                span,
            )),
            span,
        ));
        name
    }
    pub(super) fn guard_get(&self, name: &str, span: Span) -> Box<r::Expr> {
        b::try_expr(b::method(b::name(name, span), "get", vec![], span), span)
    }
    pub(super) fn truth(&self, value: Box<r::Expr>, span: Span) -> Box<r::Expr> {
        b::try_expr(
            b::call(
                &path("truthy"),
                vec![self.heap_ref(span), b::borrow(value, span)],
                span,
            ),
            span,
        )
    }
    fn compare_call(
        &self,
        left: Box<r::Expr>,
        right: Box<r::Expr>,
        op: p::CmpOp,
        span: Span,
    ) -> Box<r::Expr> {
        b::try_expr(
            b::call(
                &path("compare_values"),
                vec![
                    self.heap_ref(span),
                    left,
                    right,
                    b::name(&path(&format!("Comparison::{}", comparison(op))), span),
                ],
                span,
            ),
            span,
        )
    }
    /// Condition contexts preserve CPython's short-circuit behavior without
    /// truth-testing the first false comparison/operand a second time.
    pub(super) fn condition(
        &mut self,
        expression: &p::Expr,
        scope: &Scope,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(expression);
        match expression {
            p::Expr::BoolOp(node) => {
                let mut values = node.values.iter();
                let mut result =
                    self.condition(values.next().expect("nonempty boolean expression"), scope)?;
                for value in values {
                    let next = self.condition(value, scope)?;
                    result = b::binary(
                        if node.op == p::BoolOp::And {
                            r::BinOpKind::And
                        } else {
                            r::BinOpKind::Or
                        },
                        result,
                        next,
                        span,
                    );
                }
                Ok(result)
            }
            p::Expr::UnaryOp(node) if node.op == p::UnaryOp::Not => Ok(b::expr(
                r::ExprKind::Unary(r::UnOp::Not, self.condition(&node.operand, scope)?),
                span,
            )),
            p::Expr::Compare(node) => self.comparison_expression(node, scope, true),
            _ => {
                let value = self.expression(expression, scope)?;
                let mut statements = Vec::new();
                let name = self.rooted(value, &mut statements, span);
                Ok(b::block_expr(
                    statements,
                    Some(self.truth(b::name(&name, span), span)),
                    span,
                ))
            }
        }
    }
    fn comparison_expression(
        &mut self,
        node: &p::ExprCompare,
        scope: &Scope,
        condition: bool,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(node);
        if let ([op @ (p::CmpOp::Eq | p::CmpOp::NotEq)], [p::Expr::Constant(constant)]) =
            (node.ops.as_slice(), node.comparators.as_slice())
            && let p::Constant::Str(text) = &constant.value
        {
            let left = self.expression(&node.left, scope)?;
            let name = self.temporary();
            let helper = if condition { "test_string_literal" } else { "compare_string_literal" };
            let compared = b::call(
                &path(helper),
                vec![
                    self.heap_ref(span),
                    b::name(&name, span),
                    b::lit_str(text, span),
                    b::lit_bool(*op == p::CmpOp::NotEq, span),
                ],
                span,
            );
            return Ok(b::block_expr(
                vec![b::binding(&name, None, Some(left), span)],
                Some(b::try_expr(compared, span)),
                span,
            ));
        }
        let mut statements = Vec::new();
        let left = self.expression(&node.left, scope)?;
        let previous = self.guard_value(left, &mut statements, span);
        let result = self.guard_value(
            b::call(&path("Value::Bool"), vec![b::lit_bool(true, span)], span),
            &mut statements,
            span,
        );
        let active = self.temporary();
        statements.push(b::binding(
            &active,
            None,
            Some(b::lit_bool(true, span)),
            span,
        ));
        for (index, (op, right)) in node.ops.iter().zip(&node.comparators).enumerate() {
            let mut branch = Vec::new();
            let value = self.expression(right, scope)?;
            let current = self.guard_value(value, &mut branch, span);
            let compared = self.compare_call(
                self.guard_get(&previous, span),
                self.guard_get(&current, span),
                *op,
                span,
            );
            branch.push(b::stmt(
                b::try_expr(
                    b::method(b::name(&result, span), "set", vec![compared], span),
                    span,
                ),
                span,
            ));
            if condition || index + 1 < node.ops.len() {
                branch.push(b::stmt(
                    b::expr(
                        r::ExprKind::Assign(
                            b::name(&active, span),
                            self.truth(self.guard_get(&result, span), span),
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
            }
            branch.push(b::stmt(
                b::try_expr(
                    b::method(
                        b::name(&previous, span),
                        "set",
                        vec![self.guard_get(&current, span)],
                        span,
                    ),
                    span,
                ),
                span,
            ));
            statements.push(b::stmt(
                b::expr(
                    r::ExprKind::If(b::name(&active, span), b::block(branch, span), None),
                    span,
                ),
                span,
            ));
        }
        Ok(b::block_expr(
            statements,
            Some(if condition {
                b::name(&active, span)
            } else {
                self.guard_get(&result, span)
            }),
            span,
        ))
    }
    pub(super) fn extended_expression(
        &mut self,
        expression: &p::Expr,
        scope: &Scope,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let span = self.span(expression);
        Ok(Some(match expression {
            p::Expr::NamedExpr(node) => {
                let p::Expr::Name(target) = &*node.target else {
                    unreachable!("validated assignment expression target")
                };
                let mut statements = Vec::new();
                let value = self.expression(&node.value, scope)?;
                let value = self.rooted(value, &mut statements, span);
                statements.push(self.named_expression_store(
                    target.id.as_str(),
                    b::method(b::name(&value, span), "clone", vec![], span),
                    scope,
                    span,
                ));
                b::block_expr(statements, Some(b::name(&value, span)), span)
            }
            p::Expr::Compare(node) => self.comparison_expression(node, scope, false)?,
            p::Expr::BoolOp(node) => {
                let mut statements = Vec::new();
                let mut values = node.values.iter();
                let first =
                    self.expression(values.next().expect("nonempty boolean expression"), scope)?;
                let result = self.guard_value(first, &mut statements, span);
                for value in values {
                    let test = self.truth(self.guard_get(&result, span), span);
                    let test = if node.op == p::BoolOp::Or {
                        b::expr(r::ExprKind::Unary(r::UnOp::Not, test), span)
                    } else {
                        test
                    };
                    let next = self.expression(value, scope)?;
                    let update = b::stmt(
                        b::try_expr(
                            b::method(b::name(&result, span), "set", vec![next], span),
                            span,
                        ),
                        span,
                    );
                    statements.push(b::stmt(
                        b::expr(
                            r::ExprKind::If(test, b::block(vec![update], span), None),
                            span,
                        ),
                        span,
                    ));
                }
                b::block_expr(statements, Some(self.guard_get(&result, span)), span)
            }
            p::Expr::IfExp(node) => {
                let test = self.condition(&node.test, scope)?;
                let yes = self.expression(&node.body, scope)?;
                let no = self.expression(&node.orelse, scope)?;
                b::expr(
                    r::ExprKind::If(
                        test,
                        b::block(
                            vec![r::Stmt {
                                id: r::DUMMY_NODE_ID,
                                span,
                                kind: r::StmtKind::Expr(yes),
                            }],
                            span,
                        ),
                        Some(b::block_expr(vec![], Some(no), span)),
                    ),
                    span,
                )
            }
            p::Expr::Subscript(node) => {
                let mut statements = Vec::new();
                let receiver = self.expression(&node.value, scope)?;
                let receiver = self.rooted(receiver, &mut statements, span);
                let call = if let p::Expr::Slice(slice) = &*node.slice {
                    let mut bounds = Vec::new();
                    for part in [&slice.lower, &slice.upper, &slice.step] {
                        bounds.push(if let Some(part) = part {
                            let value = self.expression(part, scope)?;
                            let name = self.rooted(value, &mut statements, span);
                            b::call("Some", vec![b::name(&name, span)], span)
                        } else {
                            b::name("None", span)
                        });
                    }
                    let mut args = vec![self.heap_ref(span), b::name(&receiver, span)];
                    args.extend(bounds);
                    b::call(&path("get_slice"), args, span)
                } else {
                    let index = self.expression(&node.slice, scope)?;
                    let index = self.rooted(index, &mut statements, span);
                    b::call(
                        &path("get_item"),
                        vec![
                            self.heap_ref(span),
                            b::name(&receiver, span),
                            b::name(&index, span),
                        ],
                        span,
                    )
                };
                b::block_expr(statements, Some(b::try_expr(call, span)), span)
            }
            _ => return Ok(None),
        }))
    }
}
