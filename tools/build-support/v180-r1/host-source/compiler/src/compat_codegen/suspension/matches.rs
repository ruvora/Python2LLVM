//! Match selection is native straight-line Rust. Only the subject crosses
//! selection blocks; its slot is cleared before the selected case body.
use super::*;

impl Graph {
    pub(super) fn match_resumable_statement(
        &mut self,
        node: &p::StmtMatch,
        next: usize,
        loops: Option<LoopTargets>,
    ) -> Result<usize, (u32, &'static str)> {
        Self::pure(&node.subject)?;
        let outer = self.context;
        let slot = self.slots;
        self.slots += 1;
        let region = self.cleanups.len();
        let depth = outer
            .cleanup
            .map_or(1, |parent| self.cleanups[parent].depth + 1);
        self.cleanups.push(Cleanup {
            entry: 0,
            parent: outer.cleanup,
            depth,
        });
        let exit = self.push_in(
            Block::MatchExit {
                slot,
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
        let mut selected = next;
        for case in node.cases.iter().rev() {
            if let Some(guard) = &case.guard {
                Self::pure(guard)?;
            }
            // A case's continuation belongs to the enclosing cleanup scope.
            // Leaving selection clears the subject slot before body/yield/await.
            // Native-frame temporary pins retain their existing lifetime.
            let body = self.suite_in(&case.body, next, loops, outer)?;
            selected = self.push_in(
                Block::MatchCase {
                    pattern: case.pattern.clone(),
                    guard: case.guard.as_deref().cloned(),
                    slot,
                    yes: body,
                    no: selected,
                },
                selecting,
            );
        }
        Ok(self.push_in(
            Block::MatchStart {
                subject: (*node.subject).clone(),
                slot,
                next: selected,
            },
            selecting,
        ))
    }
}

impl Generator {
    pub(super) fn match_resume_block(
        &mut self,
        block: &Block,
        scope: &Scope,
    ) -> Result<Box<r::Expr>, String> {
        let mut body = Vec::new();
        let result = match block {
            Block::MatchStart {
                subject,
                slot,
                next,
            } => {
                let span = self.span(subject);
                body.push(self.frame_line(subject));
                let value = self.expression(subject, scope)?;
                let value = self.rooted(value, &mut body, span);
                body.push(b::stmt(
                    self.resume_method(
                        "resumable_set_temp",
                        vec![size(*slot, span), b::name(&value, span)],
                        span,
                    ),
                    span,
                ));
                self.resume_jump(*next, span)
            }
            Block::MatchCase {
                pattern,
                guard,
                slot,
                yes,
                no,
            } => {
                let span = self.span(pattern);
                body.push(self.frame_line(pattern));
                let value = self.resume_method("resumable_get_temp", vec![size(*slot, span)], span);
                let subject = self.rooted(value, &mut body, span);
                let mut names = Vec::new();
                patterns::binding_names(pattern, &mut names);
                let captures = names
                    .iter()
                    .map(|name| {
                        let capture = self.guard_value(none(span), &mut body, span);
                        (name.clone(), capture)
                    })
                    .collect::<BTreeMap<_, _>>();
                let condition = self.pattern_condition(pattern, &subject, scope, &captures)?;
                let mut matched = Vec::new();
                for name in names {
                    matched.push(self.store(
                        &name,
                        self.guard_get(&captures[&name], span),
                        scope,
                        span,
                    ));
                }
                let chosen = if let Some(guard) = guard {
                    matched.push(self.frame_line(guard));
                    let condition = self.condition(guard, scope)?;
                    b::expr(
                        r::ExprKind::If(
                            condition,
                            b::block(vec![b::stmt(self.resume_jump(*yes, span), span)], span),
                            Some(self.resume_jump(*no, span)),
                        ),
                        span,
                    )
                } else {
                    self.resume_jump(*yes, span)
                };
                matched.push(b::stmt(chosen, span));
                b::expr(
                    r::ExprKind::If(
                        condition,
                        b::block(matched, span),
                        Some(self.resume_jump(*no, span)),
                    ),
                    span,
                )
            }
            Block::MatchExit { slot, range } => {
                let span = self.span(&Range(*range));
                body.push(b::stmt(
                    b::try_expr(
                        b::call(
                            &path("continuation_enter_finally"),
                            vec![self.heap_ref(span), b::name("resumable", span)],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
                body.push(b::stmt(
                    self.resume_method("resumable_clear_temp", vec![size(*slot, span)], span),
                    span,
                ));
                returned(
                    b::call(
                        &path("continuation_finish_finally"),
                        vec![self.heap_ref(span), b::name("resumable", span)],
                        span,
                    ),
                    span,
                )
            }
            _ => unreachable!("non-match native continuation"),
        };
        let span = result.span;
        Ok(b::block_expr(body, Some(result), span))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn match_bodies_leave_selection_cleanup_before_suspending() {
        let suite = crate::compat_parser::parse_suite(
            "def f(x):\n match x:\n  case None:\n   yield 1\n  case str(s) if s:\n   yield from s\n  case _:\n   return 2\n", "match.py",
        ).unwrap();
        let p::Stmt::FunctionDef(node) = &suite.body[0] else {
            panic!("function")
        };
        let graph = Graph::new(node).unwrap();
        assert_eq!(graph.slots, 4);
        let cases: Vec<_> = graph
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(i, b)| {
                if let Block::MatchCase { yes, .. } = b {
                    Some((i, *yes))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(cases.len(), 3);
        for (selection, body) in cases {
            assert!(graph.contexts[selection].cleanup.is_some());
            assert!(graph.contexts[body].cleanup.is_none());
        }
    }
}
