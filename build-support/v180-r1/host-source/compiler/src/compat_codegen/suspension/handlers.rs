//! Compiled exception selection and alias cleanup across suspension.
use super::*;
impl Generator {
    pub(super) fn resume_except_block(
        &mut self,
        block: &Block,
        scope: &Scope,
    ) -> Result<Box<r::Expr>, String> {
        let mut body = Vec::new();
        let result = match block {
            Block::ExceptEnter { slot, next, range } => {
                let span = self.span(&Range(*range));
                body.push(b::stmt(
                    b::try_expr(
                        b::call(
                            &path("continuation_enter_handler"),
                            vec![
                                self.heap_ref(span),
                                b::name("resumable", span),
                                size(*slot, span),
                            ],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
                self.resume_jump(*next, span)
            }
            Block::ExceptMatch {
                slot,
                selector,
                yes,
                no,
                range,
            } => {
                let span = self.span(&Range(*range));
                let selector = if let Some(selector) = selector {
                    body.push(self.frame_line(selector));
                    let value = self.expression(selector, scope)?;
                    let name = self.rooted(value, &mut body, span);
                    b::call("Some", vec![b::name(&name, span)], span)
                } else {
                    b::name("None", span)
                };
                let matches = b::try_expr(
                    b::call(
                        &path("continuation_handler_matches"),
                        vec![
                            self.heap_ref(span),
                            b::name("resumable", span),
                            size(*slot, span),
                            selector,
                        ],
                        span,
                    ),
                    span,
                );
                b::expr(
                    r::ExprKind::If(
                        matches,
                        b::block(vec![b::stmt(self.resume_jump(*yes, span), span)], span),
                        Some(self.resume_jump(*no, span)),
                    ),
                    span,
                )
            }
            Block::ExceptBind {
                slot,
                name,
                next,
                range,
            } => {
                let span = self.span(&Range(*range));
                if let Some(name) = name {
                    let value =
                        self.resume_method("resumable_get_temp", vec![size(*slot, span)], span);
                    body.push(self.store(name, value, scope, span));
                }
                self.resume_jump(*next, span)
            }
            Block::ExceptReraise { slot, range } => {
                let span = self.span(&Range(*range));
                returned(
                    b::call(
                        &path("continuation_reraise_handler"),
                        vec![
                            self.heap_ref(span),
                            b::name("resumable", span),
                            size(*slot, span),
                        ],
                        span,
                    ),
                    span,
                )
            }
            Block::ExceptExit { slot, name, range } => {
                let span = self.span(&Range(*range));
                if let Some(name) = name {
                    body.push(self.clear_name(name, scope, span));
                }
                returned(
                    b::call(
                        &path("continuation_finish_handler"),
                        vec![
                            self.heap_ref(span),
                            b::name("resumable", span),
                            size(*slot, span),
                        ],
                        span,
                    ),
                    span,
                )
            }
            _ => unreachable!("native handler block"),
        };
        let span = result.span;
        Ok(b::block_expr(body, Some(result), span))
    }
}
impl Graph {
    pub(super) fn try_except_statement(
        &mut self,
        node: &p::StmtTry,
        next: usize,
        loops: Option<LoopTargets>,
    ) -> Result<usize, (u32, &'static str)> {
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
        let region = self.cleanups.len();
        self.cleanups.push(Cleanup {
            entry: 0,
            parent: outer.cleanup,
            depth: depth + 1,
        });
        let exit = self.push_in(
            Block::ExceptExit {
                slot,
                name: None,
                range: node.range,
            },
            Context {
                pending: outer.pending + 1,
                ..outer
            },
        );
        self.cleanups[region].entry = exit;
        let selecting = Context {
            cleanup: Some(region),
            ..outer
        };
        let mut selected = self.push_in(
            Block::ExceptReraise {
                slot,
                range: node.range,
            },
            selecting,
        );
        for clause in node.handlers.iter().rev() {
            let p::ExceptHandler::ExceptHandler(clause) = clause;
            if let Some(selector) = &clause.type_ {
                Self::pure(selector)?;
            }
            let name = clause.name.as_ref().map(ToString::to_string);
            let region = self.cleanups.len();
            self.cleanups.push(Cleanup {
                entry: 0,
                parent: outer.cleanup,
                depth: depth + 1,
            });
            let exit = self.push_in(
                Block::ExceptExit {
                    slot,
                    name: name.clone(),
                    range: clause.range,
                },
                Context {
                    pending: outer.pending + 1,
                    ..outer
                },
            );
            self.cleanups[region].entry = exit;
            let handling = Context {
                cleanup: Some(region),
                ..outer
            };
            let body = self.suite_in(&clause.body, next, loops, handling)?;
            let bound = self.push_in(
                Block::ExceptBind {
                    slot,
                    name,
                    next: body,
                    range: clause.range,
                },
                handling,
            );
            selected = self.push_in(
                Block::ExceptMatch {
                    slot,
                    selector: clause.type_.as_deref().cloned(),
                    yes: bound,
                    no: selected,
                    range: clause.range,
                },
                selecting,
            );
        }
        let entry = self.push_in(
            Block::ExceptEnter {
                slot,
                next: selected,
                range: node.range,
            },
            selecting,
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
