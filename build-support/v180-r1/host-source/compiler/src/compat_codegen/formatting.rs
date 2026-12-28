use super::*;

impl CompatProgram {
    pub(super) fn validate_formatted_expression(
        &self,
        expression: &p::Expr,
    ) -> Option<Result<(), String>> {
        Some(match expression {
            p::Expr::JoinedStr(node) => node
                .values
                .iter()
                .try_for_each(|value| self.validate_expr(value)),
            p::Expr::FormattedValue(node) => self.validate_expr(&node.value).and_then(|()| {
                node.format_spec
                    .as_ref()
                    .map_or(Ok(()), |spec| self.validate_expr(spec))
            }),
            _ => return None,
        })
    }
}
impl Generator {
    pub(super) fn template_expression(
        &mut self,
        expression: &p::Expr,
        scope: &Scope,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let plans = self.templates.clone();
        let Some(plan) = plans.get(&crate::compat_parser::template_key(expression)) else {
            if matches!(expression, p::Expr::JoinedStr(_))
                && crate::compat_parser::template_prefix_at(&self.source, expression.start().into())
            {
                return Err(
                    "compat-native: Template metadata is absent; f-string lowering is forbidden"
                        .into(),
                );
            }
            return Ok(None);
        };
        let span = self.span(expression);
        if plan.strings.len() != plan.interpolations.len() + 1 {
            return Err("compat-native: inconsistent Template literal metadata".into());
        }
        let mut statements = Vec::new();
        let mut interpolations = Vec::new();
        for interpolation in &plan.interpolations {
            let value = self.expression(&interpolation.value, scope)?;
            let value = self.rooted(value, &mut statements, span);
            let spec = if let Some(spec) = &interpolation.format_spec {
                let value = self.expression(spec, scope)?;
                let value = self.rooted(value, &mut statements, span);
                let name = self.temporary();
                statements.push(b::binding(
                    &name,
                    None,
                    Some(b::try_expr(
                        b::call(
                            &path("string_value"),
                            vec![self.heap_ref(span), b::borrow(b::name(&value, span), span)],
                            span,
                        ),
                        span,
                    )),
                    span,
                ));
                b::borrow(b::name(&name, span), span)
            } else {
                b::lit_str("", span)
            };
            let conversion = if let Some(conversion) = interpolation.conversion {
                let literal = rustc_ast::token::Lit::new(
                    rustc_ast::token::LitKind::Char,
                    Symbol::intern(&conversion.to_string()),
                    None,
                );
                b::call("Some", vec![b::expr(r::ExprKind::Lit(literal), span)], span)
            } else {
                b::name("None", span)
            };
            let name = self.temporary();
            statements.push(b::binding(
                &name,
                None,
                Some(b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "interpolation",
                        vec![
                            b::name(&value, span),
                            b::lit_str(&interpolation.expression, span),
                            conversion,
                            spec,
                        ],
                        span,
                    ),
                    span,
                )),
                span,
            ));
            self.rooted(object(b::name(&name, span), span), &mut statements, span);
            interpolations.push(b::name(&name, span));
        }
        let strings = plan.strings.iter().map(|value| text(value, span)).collect();
        let result = object(
            b::try_expr(
                b::method(
                    b::name("heap", span),
                    "template_literal",
                    vec![vector(strings, span), vector(interpolations, span)],
                    span,
                ),
                span,
            ),
            span,
        );
        Ok(Some(b::block_expr(statements, Some(result), span)))
    }
    pub(super) fn formatted_expression(
        &mut self,
        expression: &p::Expr,
        scope: &Scope,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let span = self.span(expression);
        let mut statements = Vec::new();
        let value = match expression {
            // CPython does not concatenate a single field through an empty
            // exact str. Its __format__ result can itself be a str subclass.
            p::Expr::JoinedStr(node) if node.values.len() == 1 => {
                self.expression(&node.values[0], scope)?
            }
            p::Expr::JoinedStr(node) => {
                let result = self.temporary();
                statements.push(b::binding(
                    &result,
                    None,
                    Some(b::call("String::new", vec![], span)),
                    span,
                ));
                for value in &node.values {
                    let part = if let p::Expr::Constant(constant) = value {
                        if let p::Constant::Str(text) = &constant.value {
                            b::lit_str(text, span)
                        } else {
                            return Err("compat-native: invalid literal f-string component".into());
                        }
                    } else {
                        let part = self.expression(value, scope)?;
                        let part = self.rooted(part, &mut statements, span);
                        let text_name = self.temporary();
                        statements.push(b::binding(
                            &text_name,
                            None,
                            Some(b::method(
                                b::try_expr(
                                    b::method(
                                        b::name("heap", span),
                                        "native_unicode",
                                        vec![b::borrow(b::name(&part, span), span)],
                                        span,
                                    ),
                                    span,
                                ),
                                "expect",
                                vec![b::lit_str("validated formatted Unicode payload", span)],
                                span,
                            )),
                            span,
                        ));
                        b::borrow(b::name(&text_name, span), span)
                    };
                    statements.push(b::stmt(
                        b::method(b::name(&result, span), "push_str", vec![part], span),
                        span,
                    ));
                }
                b::call(&path("Value::from"), vec![b::name(&result, span)], span)
            }
            p::Expr::FormattedValue(node) => {
                let value = self.expression(&node.value, scope)?;
                let value = self.rooted(value, &mut statements, span);
                let converted = b::try_expr(
                    b::call(
                        &path("convert_formatted_value"),
                        vec![
                            self.heap_ref(span),
                            b::name(&value, span),
                            b::lit_int(node.conversion as i8 as i64, span),
                        ],
                        span,
                    ),
                    span,
                );
                let converted = self.rooted(converted, &mut statements, span);
                let spec = if let Some(spec) = &node.format_spec {
                    let value = self.expression(spec, scope)?;
                    let value = self.rooted(value, &mut statements, span);
                    b::borrow(b::name(&value, span), span)
                } else {
                    let value = b::call(&path("Value::from"), vec![b::lit_str("", span)], span);
                    let value = self.rooted(value, &mut statements, span);
                    b::borrow(b::name(&value, span), span)
                };
                b::try_expr(
                    b::call(
                        &path("format_result"),
                        vec![
                            self.heap_ref(span),
                            b::borrow(b::name(&converted, span), span),
                            spec,
                        ],
                        span,
                    ),
                    span,
                )
            }
            _ => return Ok(None),
        };
        Ok(Some(b::block_expr(statements, Some(value), span)))
    }
}
