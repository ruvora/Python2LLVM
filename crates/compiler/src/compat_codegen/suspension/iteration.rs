//! Synchronous iteration within native resumable callbacks, including an
//! awaited iterable. Values crossing suspension live in traced native slots.
use super::*;

impl Graph {
    pub(super) fn for_statement(
        &mut self,
        node: &p::StmtFor,
        next: usize,
        loops: Option<LoopTargets>,
    ) -> Result<usize, (u32, &'static str)> {
        let awaited = match &*node.iter {
            p::Expr::Await(value) => {
                Self::pure(&value.value)?;
                Some(value)
            }
            value => {
                Self::pure(value)?;
                None
            }
        };
        Self::pure(&node.target)?;
        let outer = self.context;
        let slot = self.slots;
        self.slots += 1;
        let await_slot = awaited.map(|_| {
            let slot = self.slots;
            self.slots += 3;
            slot
        });
        // Iterator storage must be released before the loop's else, enclosing
        // handler/finalizer, or a return. A continue keeps the same iterator.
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
            Block::ForExit {
                slot,
                await_slot,
                range: node.range,
            },
            Context {
                cleanup: outer.cleanup,
                pending: outer.pending + 1,
                ..outer
            },
        );
        self.cleanups[region].entry = exit;
        let active = Context {
            cleanup: Some(region),
            ..outer
        };
        let exhausted = self.suite_in(&node.orelse, next, loops, outer)?;
        let advance = self.push_in(
            Block::Return {
                value: None,
                range: node.range,
            },
            active,
        );
        let body = self.suite_in(
            &node.body,
            advance,
            Some(LoopTargets {
                broken: next,
                continued: advance,
            }),
            active,
        )?;
        self.blocks[advance] = Block::ForNext {
            node: node.clone(),
            slot,
            body,
            exhausted,
        };
        let start = self.push_in(
            Block::ForStart {
                node: node.clone(),
                slot,
                next: advance,
                temporary: await_slot.map(|slot| slot + 2),
            },
            active,
        );
        let Some(node) = awaited else {
            return Ok(start);
        };
        let slot = await_slot.expect("awaited iterable has native slots");
        // Reuse the ordinary await driver and its send/throw/close protocol.
        // Its completion goes straight to iterator acquisition, without a
        // synthetic Python binding or a second evaluation of the iterable.
        let repeat = self.push_in(
            Block::Return {
                value: None,
                range: node.range,
            },
            active,
        );
        self.blocks[repeat] = Block::AwaitDrive {
            node: node.clone(),
            slot,
            next: start,
            repeat,
            initial: false,
            delegated: false,
        };
        let initial = self.push_in(
            Block::AwaitDrive {
                node: node.clone(),
                slot,
                next: start,
                repeat,
                initial: true,
                delegated: false,
            },
            active,
        );
        Ok(self.push_in(
            Block::AwaitStart {
                node: node.clone(),
                slot,
                next: initial,
                delegated: false,
            },
            active,
        ))
    }
}

impl Generator {
    pub(super) fn for_resume_block(
        &mut self,
        block: &Block,
        scope: &Scope,
    ) -> Result<Box<r::Expr>, String> {
        let mut body = Vec::new();
        let expression = match block {
            Block::ForStart {
                node,
                slot,
                next,
                temporary,
            } => {
                let span = self.span(node);
                body.push(self.frame_line(&*node.iter));
                let value = match temporary {
                    Some(slot) => {
                        self.resume_method("resumable_get_temp", vec![size(*slot, span)], span)
                    }
                    None => self.expression(&node.iter, scope)?,
                };
                let value = self.rooted(value, &mut body, span);
                if let Some(slot) = temporary {
                    body.push(b::stmt(
                        self.resume_method("resumable_clear_temp", vec![size(*slot, span)], span),
                        span,
                    ));
                }
                let iterator = self.temporary();
                // .0 is an already-acquired generator-expression iterator.
                let acquire = if matches!(&*node.iter,p::Expr::Name(name) if name.id.as_str()==".0" || eager_comprehensions::iterator_slot(name.id.as_str()).is_some())
                {
                    b::method(
                        b::name("heap", span),
                        "root",
                        vec![b::name(&value, span)],
                        span,
                    )
                } else {
                    b::call(
                        &path("get_iterator"),
                        vec![self.heap_ref(span), b::name(&value, span)],
                        span,
                    )
                };
                body.push(b::binding(
                    &iterator,
                    None,
                    Some(b::try_expr(acquire, span)),
                    span,
                ));
                body.push(b::stmt(
                    self.resume_method(
                        "resumable_set_temp",
                        vec![
                            size(*slot, span),
                            b::try_expr(
                                b::method(b::name(&iterator, span), "get", vec![], span),
                                span,
                            ),
                        ],
                        span,
                    ),
                    span,
                ));
                self.resume_jump(*next, span)
            }
            Block::ForNext {
                node,
                slot,
                body: target,
                exhausted,
            } => {
                let span = self.span(node);
                body.push(self.frame_line(node));
                let iterator =
                    self.resume_method("resumable_get_temp", vec![size(*slot, span)], span);
                let iterator = self.rooted(iterator, &mut body, span);
                let next = self.temporary();
                body.push(b::binding(
                    &next,
                    None,
                    Some(b::try_expr(
                        b::call(
                            &path("iterator_next"),
                            vec![
                                self.heap_ref(span),
                                b::borrow(b::name(&iterator, span), span),
                            ],
                            span,
                        ),
                        span,
                    )),
                    span,
                ));
                body.push(b::stmt(
                    b::expr(
                        r::ExprKind::If(
                            b::method(b::name(&next, span), "is_none", vec![], span),
                            b::block(
                                vec![b::stmt(self.resume_jump(*exhausted, span), span)],
                                span,
                            ),
                            None,
                        ),
                        span,
                    ),
                    span,
                ));
                let value = b::try_expr(
                    b::method(
                        b::method(
                            b::name(&next, span),
                            "expect",
                            vec![b::lit_str("nonempty native iterator item", span)],
                            span,
                        ),
                        "get",
                        vec![],
                        span,
                    ),
                    span,
                );
                body.extend(self.assign_target(&node.target, value, scope)?);
                self.resume_jump(*target, span)
            }
            Block::ForExit {
                slot,
                await_slot,
                range,
            } => {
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
                if let Some(slot) = await_slot {
                    body.push(b::stmt(
                        self.resume_method(
                            "resumable_set_awaiting",
                            vec![b::name("None", span)],
                            span,
                        ),
                        span,
                    ));
                    for index in *slot..*slot + 3 {
                        body.push(b::stmt(
                            self.resume_method(
                                "resumable_clear_temp",
                                vec![size(index, span)],
                                span,
                            ),
                            span,
                        ));
                    }
                }
                returned(
                    b::call(
                        &path("continuation_finish_finally"),
                        vec![self.heap_ref(span), b::name("resumable", span)],
                        span,
                    ),
                    span,
                )
            }
            _ => unreachable!("non synchronous-for continuation block"),
        };
        let span = expression.span;
        Ok(b::block_expr(body, Some(expression), span))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(source: &str) -> Graph {
        let suite = crate::compat_parser::parse_suite(source, "for_await.py").unwrap();
        let p::Stmt::AsyncFunctionDef(node) = &suite.body[0] else {
            panic!("async function fixture");
        };
        Graph::new(&asyncs::async_function(node)).unwrap()
    }

    #[test]
    fn awaited_iterable_uses_traced_completion_without_python_binding() {
        let graph = graph(
            "async def f():\n for x in await acquire():\n  yield x\n else:\n  yield 'empty'\n",
        );
        assert_eq!(graph.slots, 4);
        let (iterator, completion) = graph
            .blocks
            .iter()
            .find_map(|block| match block {
                Block::ForStart {
                    slot,
                    temporary: Some(temporary),
                    ..
                } => Some((*slot, *temporary)),
                _ => None,
            })
            .unwrap();
        let await_slot = graph
            .blocks
            .iter()
            .find_map(|block| match block {
                Block::AwaitStart {
                    slot,
                    delegated: false,
                    ..
                } => Some(*slot),
                _ => None,
            })
            .unwrap();
        assert_eq!(completion, await_slot + 2);
        assert_ne!(iterator, completion);
        assert!(
            graph
                .blocks
                .iter()
                .all(|block| !matches!(block, Block::Resume { targets, .. } if !targets.is_empty()))
        );
    }

    #[test]
    fn iterator_cleanup_encloses_acquisition_and_body_but_not_else() {
        let graph = graph(
            "async def f():\n for x in await acquire():\n  if x: continue\n  break\n else:\n  await empty()\n return 1\n",
        );
        let (index, exhausted, body) = graph
            .blocks
            .iter()
            .enumerate()
            .find_map(|(index, block)| match block {
                Block::ForNext {
                    body, exhausted, ..
                } => Some((index, *exhausted, *body)),
                _ => None,
            })
            .unwrap();
        let region = graph.contexts[index].cleanup.unwrap();
        assert_eq!(graph.contexts[body].cleanup, Some(region));
        assert_ne!(graph.contexts[exhausted].cleanup, Some(region));
        let exit = graph.cleanups[region].entry;
        assert!(matches!(
            graph.blocks[exit],
            Block::ForExit {
                await_slot: Some(_),
                ..
            }
        ));
        assert_eq!(graph.contexts[exit].cleanup, graph.cleanups[region].parent);
        assert_eq!(graph.contexts[exit].pending, 1);
        let start = graph
            .blocks
            .iter()
            .position(|block| matches!(block, Block::ForStart { .. }))
            .unwrap();
        assert_eq!(graph.contexts[start].cleanup, Some(region));
    }
}
