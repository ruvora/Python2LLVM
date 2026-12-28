//! Collection-pattern branches remain statically compiled Rust. Runtime
//! helpers own only extraction values and their temporary tracing roots.
use super::*;

fn wildcard(pattern: &p::Pattern) -> bool {
    matches!(pattern, p::Pattern::MatchAs(node) if node.pattern.is_none() && node.name.is_none())
        || matches!(pattern, p::Pattern::MatchStar(node) if node.name.is_none())
}

impl Generator {
    pub(super) fn sequence_pattern_condition(
        &mut self,
        node: &p::PatternMatchSequence,
        subject: &str,
        scope: &Scope,
        captures: &BTreeMap<String, String>,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(node);
        let star = node
            .patterns
            .iter()
            .position(|pattern| matches!(pattern, p::Pattern::MatchStar(_)));
        let star_argument = star.map_or_else(
            || b::name("None", span),
            |star| b::call("Some", vec![index(star, span)], span),
        );
        let star_wildcard = star.is_some_and(|star| wildcard(&node.patterns[star]));
        let extracted = self.temporary();
        let data = self.temporary();
        let mut body = vec![b::binding(
            &extracted,
            None,
            Some(b::try_expr(
                b::call(
                    &path("match_sequence_values"),
                    vec![
                        self.heap_ref(span),
                        b::method(b::name(subject, span), "clone", vec![], span),
                        index(node.patterns.len(), span),
                        star_argument,
                        b::lit_bool(star_wildcard, span),
                        b::lit_bool(node.patterns.iter().all(wildcard), span),
                    ],
                    span,
                ),
                span,
            )),
            span,
        )];
        let mut matched = vec![b::binding(
            &data,
            None,
            Some(b::method(
                b::name(&extracted, span),
                "expect",
                vec![b::lit_str("matched sequence", span)],
                span,
            )),
            span,
        )];
        let mut condition = b::lit_bool(true, span);
        for (position, pattern) in node.patterns.iter().enumerate() {
            if wildcard(pattern) {
                continue;
            }
            let mut part = Vec::new();
            let value = b::try_expr(
                b::method(
                    b::name(&data, span),
                    "value",
                    vec![self.heap_ref(span), index(position, span)],
                    span,
                ),
                span,
            );
            let value = self.rooted(value, &mut part, span);
            let test = self.pattern_condition(pattern, &value, scope, captures)?;
            condition = b::binary(
                r::BinOpKind::And,
                condition,
                b::block_expr(part, Some(test), span),
                span,
            );
        }
        matched.push(r::Stmt {
            id: r::DUMMY_NODE_ID,
            span,
            kind: r::StmtKind::Expr(condition),
        });
        let result = b::expr(
            r::ExprKind::If(
                b::method(b::name(&extracted, span), "is_some", vec![], span),
                b::block(matched, span),
                Some(b::lit_bool(false, span)),
            ),
            span,
        );
        Ok(b::block_expr(std::mem::take(&mut body), Some(result), span))
    }

    pub(super) fn mapping_pattern_condition(
        &mut self,
        node: &p::PatternMatchMapping,
        subject: &str,
        scope: &Scope,
        captures: &BTreeMap<String, String>,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(node);
        let started = self.temporary();
        let plan = self.temporary();
        let extracted = self.temporary();
        let data = self.temporary();
        let body = vec![b::binding(
            &started,
            None,
            Some(b::try_expr(
                b::call(
                    &path("match_mapping_start"),
                    vec![
                        self.heap_ref(span),
                        b::method(b::name(subject, span), "clone", vec![], span),
                        index(node.keys.len(), span),
                    ],
                    span,
                ),
                span,
            )),
            span,
        )];
        let mut recognized = vec![b::binding(
            &plan,
            None,
            Some(b::method(
                b::name(&started, span),
                "expect",
                vec![b::lit_str("matched mapping", span)],
                span,
            )),
            span,
        )];
        let mut keys = Vec::new();
        for key in &node.keys {
            let value = self.expression(key, scope)?;
            let value = self.rooted(value, &mut recognized, self.span(key));
            keys.push(b::name(&value, span));
        }
        recognized.push(b::binding(
            &extracted,
            None,
            Some(b::try_expr(
                b::method(
                    b::name(&plan, span),
                    "extract",
                    vec![self.heap_ref(span), vector(keys, span)],
                    span,
                ),
                span,
            )),
            span,
        ));
        let mut matched = vec![b::binding(
            &data,
            None,
            Some(b::method(
                b::name(&extracted, span),
                "expect",
                vec![b::lit_str("matched mapping values", span)],
                span,
            )),
            span,
        )];
        let mut condition = b::lit_bool(true, span);
        for (position, pattern) in node.patterns.iter().enumerate() {
            let mut part = Vec::new();
            let value = b::try_expr(
                b::method(
                    b::name(&data, span),
                    "value",
                    vec![index(position, span)],
                    span,
                ),
                span,
            );
            let value = self.rooted(value, &mut part, span);
            let test = self.pattern_condition(pattern, &value, scope, captures)?;
            condition = b::binary(
                r::BinOpKind::And,
                condition,
                b::block_expr(part, Some(test), span),
                span,
            );
        }
        if let Some(name) = &node.rest {
            let rest = self.temporary();
            let success = vec![
                b::binding(
                    &rest,
                    None,
                    Some(b::try_expr(
                        b::method(
                            b::name(&data, span),
                            "rest",
                            vec![self.heap_ref(span)],
                            span,
                        ),
                        span,
                    )),
                    span,
                ),
                b::stmt(
                    b::try_expr(
                        b::method(
                            b::name(&captures[name.as_str()], span),
                            "set",
                            vec![self.guard_get(&rest, span)],
                            span,
                        ),
                        span,
                    ),
                    span,
                ),
                r::Stmt {
                    id: r::DUMMY_NODE_ID,
                    span,
                    kind: r::StmtKind::Expr(b::lit_bool(true, span)),
                },
            ];
            condition = b::expr(
                r::ExprKind::If(
                    condition,
                    b::block(success, span),
                    Some(b::lit_bool(false, span)),
                ),
                span,
            );
        }
        matched.push(r::Stmt {
            id: r::DUMMY_NODE_ID,
            span,
            kind: r::StmtKind::Expr(condition),
        });
        recognized.push(r::Stmt {
            id: r::DUMMY_NODE_ID,
            span,
            kind: r::StmtKind::Expr(b::expr(
                r::ExprKind::If(
                    b::method(b::name(&extracted, span), "is_some", vec![], span),
                    b::block(matched, span),
                    Some(b::lit_bool(false, span)),
                ),
                span,
            )),
        });
        let result = b::expr(
            r::ExprKind::If(
                b::method(b::name(&started, span), "is_some", vec![], span),
                b::block(recognized, span),
                Some(b::lit_bool(false, span)),
            ),
            span,
        );
        Ok(b::block_expr(body, Some(result), span))
    }
}

fn literal_key(expression: &p::Expr) -> Option<p::Constant> {
    match expression {
        p::Expr::Constant(node) => Some(node.value.clone()),
        p::Expr::UnaryOp(node) if node.op == p::UnaryOp::USub => {
            match literal_key(&node.operand)? {
                p::Constant::Int(value) => Some(p::Constant::Int(-value)),
                p::Constant::Float(value) => Some(p::Constant::Float(-value)),
                _ => None,
            }
        }
        _ => None,
    }
}
fn keys_equal(left: &p::Constant, right: &p::Constant) -> bool {
    use p::Constant as C;
    match (left, right) {
        (C::Int(integer), C::Bool(boolean)) | (C::Bool(boolean), C::Int(integer)) => {
            integer.to_string() == if *boolean { "1" } else { "0" }
        }
        (C::Float(float), C::Bool(boolean)) | (C::Bool(boolean), C::Float(float)) => {
            *float == if *boolean { 1.0 } else { 0.0 }
        }
        (C::Int(integer), C::Float(float)) | (C::Float(float), C::Int(integer)) => {
            float.is_finite()
                && float.fract() == 0.0
                && integer.to_string()
                    == if *float == 0.0 {
                        "0".into()
                    } else {
                        format!("{float:.0}")
                    }
        }
        _ => left == right,
    }
}
impl CompatProgram {
    fn validate_collection_bindings<'a>(
        &self,
        patterns: impl IntoIterator<Item = &'a p::Pattern>,
        rest: Option<&p::Identifier>,
        node: &impl Ranged,
    ) -> Result<(), String> {
        let mut seen = BTreeSet::new();
        for pattern in patterns {
            self.validate_pattern(pattern)?;
            let mut names = Vec::new();
            binding_names(pattern, &mut names);
            for name in names {
                if !seen.insert(name) {
                    return Err(self.diagnostic(pattern, "duplicate name in match pattern"));
                }
            }
        }
        if rest.is_some_and(|name| !seen.insert(name.to_string())) {
            return Err(self.diagnostic(node, "duplicate name in match pattern"));
        }
        Ok(())
    }
    pub(super) fn validate_sequence_pattern(
        &self,
        node: &p::PatternMatchSequence,
    ) -> Result<bool, String> {
        if node
            .patterns
            .iter()
            .filter(|pattern| matches!(pattern, p::Pattern::MatchStar(_)))
            .count()
            > 1
        {
            return Err(self.diagnostic(node, "multiple starred names in sequence pattern"));
        }
        self.validate_collection_bindings(&node.patterns, None, node)?;
        Ok(false)
    }
    pub(super) fn validate_mapping_pattern(
        &self,
        node: &p::PatternMatchMapping,
    ) -> Result<bool, String> {
        for (position, key) in node.keys.iter().enumerate() {
            self.validate_expr(key)?;
            if let Some(value) = literal_key(key) {
                if node.keys[..position]
                    .iter()
                    .filter_map(literal_key)
                    .any(|prior| keys_equal(&prior, &value))
                {
                    return Err(self.diagnostic(key, "mapping pattern checks duplicate key"));
                }
            }
        }
        self.validate_collection_bindings(&node.patterns, node.rest.as_ref(), node)?;
        Ok(false)
    }
}
