//! CPS try-body exception groups, with nonsuspending AOT handler blocks.
//! The temporary rooted handler state is never stored across a suspension.
use super::*;
fn handler_suspension(node: &p::StmtTryStar) -> Option<(u32, &'static str)> {
    for clause in &node.handlers {
        let p::ExceptHandler::ExceptHandler(clause) = clause;
        if let Some(selector) = &clause.type_ {
            if Suspends::expression(selector) {
                return Some((u32::from(selector.start()), "suspension in an except* selector requires persistent handler continuation state"));
            }
        }
        if let Some(statement) = clause
            .body
            .iter()
            .find(|statement| Suspends::statement(statement))
        {
            return Some((u32::from(statement.start()), "suspension inside an except* handler requires persistent handler continuation state"));
        }
    }
    None
}
impl CompatProgram {
    pub(in crate::compat_codegen) fn validate_star_handler_suspension(
        &self,
        node: &p::StmtTryStar,
    ) -> Result<(), String> {
        match handler_suspension(node) {
            Some((offset, message)) => Err(self.at(offset, message)),
            None => Ok(()),
        }
    }
}
impl Graph {
    pub(super) fn try_star_body(
        &mut self,
        node: &p::StmtTryStar,
        next: usize,
        loops: Option<LoopTargets>,
    ) -> Result<usize, (u32, &'static str)> {
        if let Some(error) = handler_suspension(node) {
            return Err(error);
        }
        let outer = self.context;
        let slot = self.slots;
        self.slots += 1;
        let handler = self.handlers.len();
        let depth = outer.cleanup.map_or(0, |index| self.cleanups[index].depth);
        self.handlers.push(Handler {
            entry: 0,
            slot,
            depth,
        });
        let entry = self.push_in(
            Block::ExceptStar {
                handlers: node.handlers.clone(),
                slot,
                next,
                range: node.range,
            },
            outer,
        );
        self.handlers[handler].entry = entry;
        let normal = self.suite_in(&node.orelse, next, loops, outer)?;
        self.suite_in(
            &node.body,
            normal,
            loops,
            Context {
                handler: Some(handler),
                ..outer
            },
        )
    }
}
impl Generator {
    pub(super) fn star_resume_block(
        &mut self,
        block: &Block,
        scope: &Scope,
    ) -> Result<Box<r::Expr>, String> {
        let Block::ExceptStar {
            handlers,
            slot,
            next,
            range,
        } = block
        else {
            unreachable!()
        };
        let span = self.span(&Range(*range));
        let mut body = Vec::new();
        let saved = self.temporary();
        body.push(b::binding(
            &saved,
            None,
            Some(self.resume_method("resumable_get_temp", vec![size(*slot, span)], span)),
            span,
        ));
        let handle = b::try_expr(
            b::method(
                b::method(b::name(&saved, span), "object", vec![], span),
                "ok_or",
                vec![b::call(
                    &path("RuntimeError::Unsupported"),
                    vec![b::lit_str(
                        "native except* handler has no saved exception",
                        span,
                    )],
                    span,
                )],
                span,
            ),
            span,
        );
        let error = b::call(&path("RuntimeError::Raised"), vec![handle], span);
        let handled = self.captured_star_handlers(handlers, error, scope, span)?;
        let outcome = self.temporary();
        body.push(b::binding(&outcome, None, Some(handled), span));
        // The CapturedFlow owns any outgoing error before the original slot is
        // released. This executes for internal capability errors as well.
        body.push(b::stmt(
            self.resume_method("resumable_clear_temp", vec![size(*slot, span)], span),
            span,
        ));
        let normal = variant("Ok", Some(variant(&path("Flow::Next"), None, span)), span);
        let unexpected = variant(
            "Ok",
            Some(b::pattern("compat_star_control", false, span)),
            span,
        );
        let error = variant(
            "Err",
            Some(b::pattern("compat_star_error", false, span)),
            span,
        );
        let result = b::expr(
            r::ExprKind::Match(
                field(b::name(&outcome, span), "outcome", span),
                vec![
                    arm(normal, self.resume_jump(*next, span), span),
                    arm(
                        error,
                        returned(
                            b::call("Err", vec![b::name("compat_star_error", span)], span),
                            span,
                        ),
                        span,
                    ),
                    arm(
                        unexpected,
                        returned(
                            b::call(
                                "Err",
                                vec![b::call(
                                    &path("RuntimeError::Unsupported"),
                                    vec![b::lit_str(
                                        "control flow escaped an except* handler",
                                        span,
                                    )],
                                    span,
                                )],
                                span,
                            ),
                            span,
                        ),
                        span,
                    ),
                ]
                .into(),
                r::MatchKind::Prefix,
            ),
            span,
        );
        Ok(b::block_expr(body, Some(result), span))
    }
}
