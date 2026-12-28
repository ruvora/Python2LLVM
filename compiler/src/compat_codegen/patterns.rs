//! Static lowering of value, singleton, OR, capture and class match patterns.
use super::*;
mod collections;

fn index(value: usize, span: Span) -> Box<r::Expr> {
    b::expr(
        r::ExprKind::Cast(
            b::lit_int(value as i64, span),
            b::ty_path("usize", vec![], span),
        ),
        span,
    )
}

pub(super) fn binding_names(pattern: &p::Pattern, output: &mut Vec<String>) {
    match pattern {
        p::Pattern::MatchAs(node) => {
            if let Some(pattern) = &node.pattern {
                binding_names(pattern, output);
            }
            if let Some(name) = &node.name {
                output.push(name.to_string());
            }
        }
        p::Pattern::MatchOr(node) => {
            if let Some(pattern) = node.patterns.first() {
                binding_names(pattern, output);
            }
        }
        p::Pattern::MatchClass(node) => {
            for pattern in node.patterns.iter().chain(&node.kwd_patterns) {
                binding_names(pattern, output);
            }
        }
        p::Pattern::MatchSequence(node) => {
            for pattern in &node.patterns {
                binding_names(pattern, output);
            }
        }
        p::Pattern::MatchStar(node) => {
            if let Some(name) = &node.name {
                output.push(name.to_string());
            }
        }
        p::Pattern::MatchMapping(node) => {
            for pattern in &node.patterns {
                binding_names(pattern, output);
            }
            if let Some(name) = &node.rest {
                output.push(name.to_string());
            }
        }
        _ => {}
    }
}

impl Generator {
    pub(super) fn pattern_condition(
        &mut self,
        pattern: &p::Pattern,
        subject: &str,
        scope: &Scope,
        captures: &BTreeMap<String, String>,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(pattern);
        Ok(match pattern {
            p::Pattern::MatchSequence(node) => {
                self.sequence_pattern_condition(node, subject, scope, captures)?
            }
            p::Pattern::MatchMapping(node) => {
                self.mapping_pattern_condition(node, subject, scope, captures)?
            }
            p::Pattern::MatchStar(node) => {
                if let Some(name) = &node.name {
                    b::block_expr(
                        vec![b::stmt(
                            b::try_expr(
                                b::method(
                                    b::name(&captures[name.as_str()], span),
                                    "set",
                                    vec![b::method(b::name(subject, span), "clone", vec![], span)],
                                    span,
                                ),
                                span,
                            ),
                            span,
                        )],
                        Some(b::lit_bool(true, span)),
                        span,
                    )
                } else {
                    b::lit_bool(true, span)
                }
            }
            p::Pattern::MatchValue(node) => {
                let value = self.expression(&node.value, scope)?;
                let mut statements = Vec::new();
                let value = self.rooted(value, &mut statements, span);
                let compared = b::try_expr(
                    b::call(
                        &path("compare_values"),
                        vec![
                            self.heap_ref(span),
                            b::method(b::name(subject, span), "clone", vec![], span),
                            b::name(&value, span),
                            b::name(&path("Comparison::Equal"), span),
                        ],
                        span,
                    ),
                    span,
                );
                let compared = self.rooted(compared, &mut statements, span);
                b::block_expr(
                    statements,
                    Some(self.truth(b::name(&compared, span), span)),
                    span,
                )
            }
            p::Pattern::MatchSingleton(node) => {
                let value = self.expression(
                    &p::Expr::Constant(p::ExprConstant {
                        range: node.range,
                        value: node.value.clone(),
                        kind: None,
                    }),
                    scope,
                )?;
                let compared = b::try_expr(
                    b::call(
                        &path("compare_values"),
                        vec![
                            self.heap_ref(span),
                            b::method(b::name(subject, span), "clone", vec![], span),
                            value,
                            b::name(&path("Comparison::Is"), span),
                        ],
                        span,
                    ),
                    span,
                );
                self.truth(compared, span)
            }
            p::Pattern::MatchAs(node) => {
                let condition = match &node.pattern {
                    Some(pattern) => self.pattern_condition(pattern, subject, scope, captures)?,
                    None => b::lit_bool(true, span),
                };
                if let Some(name) = &node.name {
                    let assigned = b::stmt(
                        b::try_expr(
                            b::method(
                                b::name(&captures[name.as_str()], span),
                                "set",
                                vec![b::method(b::name(subject, span), "clone", vec![], span)],
                                span,
                            ),
                            span,
                        ),
                        span,
                    );
                    b::expr(
                        r::ExprKind::If(
                            condition,
                            b::block(
                                vec![
                                    assigned,
                                    r::Stmt {
                                        id: r::DUMMY_NODE_ID,
                                        span,
                                        kind: r::StmtKind::Expr(b::lit_bool(true, span)),
                                    },
                                ],
                                span,
                            ),
                            Some(b::block_expr(vec![], Some(b::lit_bool(false, span)), span)),
                        ),
                        span,
                    )
                } else {
                    condition
                }
            }
            p::Pattern::MatchOr(node) => {
                let mut result = b::lit_bool(false, span);
                for pattern in &node.patterns {
                    let next = self.pattern_condition(pattern, subject, scope, captures)?;
                    result = b::binary(r::BinOpKind::Or, result, next, span);
                }
                result
            }
            p::Pattern::MatchClass(node) => {
                let mut statements = Vec::new();
                let class = self.expression(&node.cls, scope)?;
                let class = self.rooted(class, &mut statements, span);
                let extracted = self.temporary();
                let call = b::try_expr(
                    b::call(
                        &path("match_class_values"),
                        vec![
                            self.heap_ref(span),
                            b::method(b::name(subject, span), "clone", vec![], span),
                            b::name(&class, span),
                            index(node.patterns.len(), span),
                            b::borrow(
                                vector(
                                    node.kwd_attrs
                                        .iter()
                                        .map(|name| b::lit_str(name.as_str(), span))
                                        .collect(),
                                    span,
                                ),
                                span,
                            ),
                        ],
                        span,
                    ),
                    span,
                );
                statements.push(b::binding(&extracted, None, Some(call), span));
                let present = b::method(b::name(&extracted, span), "is_some", vec![], span);
                let data = self.temporary();
                let mut branch = vec![b::binding(
                    &data,
                    None,
                    Some(b::method(
                        b::name(&extracted, span),
                        "expect",
                        vec![b::lit_str("matched class fields", span)],
                        span,
                    )),
                    span,
                )];
                let mut condition = b::lit_bool(true, span);
                for (position, pattern) in
                    node.patterns.iter().chain(&node.kwd_patterns).enumerate()
                {
                    let mut nested = Vec::new();
                    let value = b::try_expr(
                        b::method(
                            b::name(&data, span),
                            "value",
                            vec![index(position, span)],
                            span,
                        ),
                        span,
                    );
                    let value = self.rooted(value, &mut nested, span);
                    let next = self.pattern_condition(pattern, &value, scope, captures)?;
                    condition = b::binary(
                        r::BinOpKind::And,
                        condition,
                        b::block_expr(nested, Some(next), span),
                        span,
                    );
                }
                branch.push(r::Stmt {
                    id: r::DUMMY_NODE_ID,
                    span,
                    kind: r::StmtKind::Expr(condition),
                });
                let result = b::expr(
                    r::ExprKind::If(
                        present,
                        b::block(branch, span),
                        Some(b::block_expr(vec![], Some(b::lit_bool(false, span)), span)),
                    ),
                    span,
                );
                b::block_expr(statements, Some(result), span)
            }
        })
    }
    pub(super) fn match_statement(
        &mut self,
        node: &p::StmtMatch,
        scope: &Scope,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(node);
        let mut output = Vec::new();
        let subject = self.expression(&node.subject, scope)?;
        let subject = self.rooted(subject, &mut output, span);
        let matched = self.temporary();
        output.push(b::binding(
            &matched,
            None,
            Some(b::lit_bool(false, span)),
            span,
        ));
        for case in &node.cases {
            let mut names = Vec::new();
            binding_names(&case.pattern, &mut names);
            let captures = names
                .iter()
                .map(|name| {
                    let guard = self.guard_value(none(span), &mut output, span);
                    (name.clone(), guard)
                })
                .collect::<BTreeMap<_, _>>();
            let condition = self.pattern_condition(&case.pattern, &subject, scope, &captures)?;
            let condition =
                b::block_expr(vec![self.frame_line(&case.pattern)], Some(condition), span);
            let condition = b::binary(
                r::BinOpKind::And,
                b::expr(
                    r::ExprKind::Unary(r::UnOp::Not, b::name(&matched, span)),
                    span,
                ),
                condition,
                span,
            );
            let mut branch = vec![self.frame_line(&case.pattern)];
            for name in names {
                branch.push(self.store(&name, self.guard_get(&captures[&name], span), scope, span));
            }
            let mut body = vec![b::stmt(
                b::assign(b::name(&matched, span), b::lit_bool(true, span), span),
                span,
            )];
            body.extend(self.statements(&case.body, scope)?);
            if let Some(guard) = &case.guard {
                let guard = self.condition(guard, scope)?;
                branch.push(b::stmt(
                    b::expr(r::ExprKind::If(guard, b::block(body, span), None), span),
                    span,
                ));
            } else {
                branch.extend(body);
            }
            output.push(b::stmt(
                b::expr(
                    r::ExprKind::If(condition, b::block(branch, span), None),
                    span,
                ),
                span,
            ));
        }
        Ok(output)
    }
}

impl CompatProgram {
    fn validate_pattern(&self, pattern: &p::Pattern) -> Result<bool, String> {
        Ok(match pattern {
            p::Pattern::MatchSequence(node) => return self.validate_sequence_pattern(node),
            p::Pattern::MatchMapping(node) => return self.validate_mapping_pattern(node),
            p::Pattern::MatchStar(_) => false,
            p::Pattern::MatchValue(node) => {
                self.validate_expr(&node.value)?;
                false
            }
            p::Pattern::MatchSingleton(_) => false,
            p::Pattern::MatchClass(node) => {
                self.validate_expr(&node.cls)?;
                let mut keywords = BTreeSet::new();
                for keyword in &node.kwd_attrs {
                    if !keywords.insert(keyword.as_str()) {
                        return Err(self.diagnostic(node, "attribute repeated in class pattern"));
                    }
                }
                let mut bound = BTreeSet::new();
                for pattern in node.patterns.iter().chain(&node.kwd_patterns) {
                    self.validate_pattern(pattern)?;
                    let mut names = Vec::new();
                    binding_names(pattern, &mut names);
                    for name in names {
                        if !bound.insert(name) {
                            return Err(self.diagnostic(pattern, "duplicate name in match pattern"));
                        }
                    }
                }
                false
            }
            p::Pattern::MatchAs(node) => {
                let irrefutable = node
                    .pattern
                    .as_deref()
                    .map(|p| self.validate_pattern(p))
                    .transpose()?
                    .unwrap_or(true);
                if let Some(name) = &node.name {
                    let mut names = Vec::new();
                    if let Some(pattern) = &node.pattern {
                        binding_names(pattern, &mut names);
                    }
                    if names.iter().any(|other| other == name.as_str()) {
                        return Err(self.diagnostic(node, "duplicate name in match pattern"));
                    }
                }
                irrefutable
            }
            p::Pattern::MatchOr(node) => {
                let mut names = None;
                let mut irrefutable = false;
                for pattern in &node.patterns {
                    if irrefutable {
                        return Err(self.diagnostic(
                            pattern,
                            "irrefutable alternative makes remaining patterns unreachable",
                        ));
                    }
                    irrefutable = self.validate_pattern(pattern)?;
                    let mut current = Vec::new();
                    binding_names(pattern, &mut current);
                    let current = current.into_iter().collect::<BTreeSet<_>>();
                    if names.as_ref().is_some_and(|names| names != &current) {
                        return Err(
                            self.diagnostic(pattern, "alternative patterns bind different names")
                        );
                    }
                    names = Some(current);
                }
                irrefutable
            }
        })
    }
    pub(super) fn validate_match(
        &self,
        node: &p::StmtMatch,
        function: bool,
        top: bool,
    ) -> Result<(), String> {
        self.validate_expr(&node.subject)?;
        for (index, case) in node.cases.iter().enumerate() {
            if self.validate_pattern(&case.pattern)?
                && case.guard.is_none()
                && index + 1 < node.cases.len()
            {
                return Err(self.diagnostic(
                    &case.pattern,
                    "irrefutable case makes remaining cases unreachable",
                ));
            }
            if let Some(guard) = &case.guard {
                self.validate_expr(guard)?;
            }
            self.validate_suite(&case.body, function, top)?;
        }
        Ok(())
    }
}
