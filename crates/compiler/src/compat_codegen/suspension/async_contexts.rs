//! Async context acquisition, suspension and cleanup compiled as native labels.
//! A partial entry owns only values; __aexit__ becomes responsible after the
//! enter await succeeds, through a transfer between equal-depth regions.
use super::*;

impl Graph {
    pub(super) fn async_with_items(
        &mut self,
        node: &p::StmtWith,
        index: usize,
        next: usize,
        loops: Option<LoopTargets>,
    ) -> Result<usize, (u32, &'static str)> {
        if index == node.items.len() {
            return self.suite(&node.body, next, loops);
        }
        let item = &node.items[index];
        Self::pure(&item.context_expr)?;
        if let Some(target) = &item.optional_vars {
            Self::pure(target)?;
        }
        let outer = self.context;
        let slot = self.slots;
        self.slots += 5;
        let depth = outer
            .cleanup
            .map_or(1, |parent| self.cleanups[parent].depth + 1);
        let partial = self.cleanups.len();
        self.cleanups.push(Cleanup {
            entry: 0,
            parent: outer.cleanup,
            depth,
        });
        let full = self.cleanups.len();
        self.cleanups.push(Cleanup {
            entry: 0,
            parent: outer.cleanup,
            depth,
        });
        let exiting = Context {
            cleanup: outer.cleanup,
            pending: outer.pending + 1,
            ..outer
        };
        let partial_exit = self.push_in(
            Block::AsyncWithPartialExit {
                slot,
                range: node.range,
            },
            exiting,
        );
        self.cleanups[partial].entry = partial_exit;
        let exit_repeat = self.push_in(
            Block::Return {
                value: None,
                range: node.range,
            },
            exiting,
        );
        self.blocks[exit_repeat] = Block::AsyncWithDrive {
            slot,
            next,
            repeat: exit_repeat,
            initial: false,
            entering: false,
            range: node.range,
        };
        let exit_initial = self.push_in(
            Block::AsyncWithDrive {
                slot,
                next,
                repeat: exit_repeat,
                initial: true,
                entering: false,
                range: node.range,
            },
            exiting,
        );
        let full_exit = self.push_in(
            Block::AsyncWithExit {
                slot,
                next: exit_initial,
                range: node.range,
            },
            exiting,
        );
        self.cleanups[full].entry = full_exit;
        let entered = Context {
            cleanup: Some(full),
            ..outer
        };
        let saved = self.context;
        self.context = entered;
        let inner = self.async_with_items(node, index + 1, next, loops);
        self.context = saved;
        let inner = inner?;
        let binding = self.push_in(
            Block::ContextBind {
                target: item.optional_vars.as_deref().cloned(),
                slot,
                next: inner,
                range: node.range,
            },
            entered,
        );
        let partial_context = Context {
            cleanup: Some(partial),
            ..outer
        };
        let enter_repeat = self.push_in(
            Block::Return {
                value: None,
                range: node.range,
            },
            partial_context,
        );
        self.blocks[enter_repeat] = Block::AsyncWithDrive {
            slot,
            next: binding,
            repeat: enter_repeat,
            initial: false,
            entering: true,
            range: node.range,
        };
        let enter_initial = self.push_in(
            Block::AsyncWithDrive {
                slot,
                next: binding,
                repeat: enter_repeat,
                initial: true,
                entering: true,
                range: node.range,
            },
            partial_context,
        );
        Ok(self.push_in(
            Block::AsyncWithStart {
                value: item.context_expr.clone(),
                slot,
                next: enter_initial,
            },
            outer,
        ))
    }
}

impl Generator {
    fn async_context_clear_await(&self, slot: usize, body: &mut Vec<r::Stmt>, span: Span) {
        body.push(b::stmt(
            self.resume_method("resumable_set_awaiting", vec![b::name("None", span)], span),
            span,
        ));
        for index in [slot + 3, slot + 4] {
            body.push(b::stmt(
                self.resume_method("resumable_clear_temp", vec![size(index, span)], span),
                span,
            ));
        }
    }
    fn async_context_store_pair(
        &mut self,
        acquired: &str,
        slot: usize,
        body: &mut Vec<r::Stmt>,
        span: Span,
    ) {
        let value = b::try_expr(
            b::method(
                field(b::name(acquired, span), "awaitable", span),
                "get",
                vec![],
                span,
            ),
            span,
        );
        let value = self.rooted(value, body, span);
        let iterator = b::try_expr(
            b::method(
                field(b::name(acquired, span), "iterator", span),
                "get",
                vec![],
                span,
            ),
            span,
        );
        let iterator = self.rooted(iterator, body, span);
        body.push(b::stmt(
            self.resume_method(
                "resumable_set_temp",
                vec![
                    size(slot + 3, span),
                    b::method(b::name(&iterator, span), "clone", vec![], span),
                ],
                span,
            ),
            span,
        ));
        let is_coroutine = b::binary(
            r::BinOpKind::Eq,
            b::try_expr(
                b::method(
                    b::name("heap", span),
                    "type_of",
                    vec![b::borrow(b::name(&value, span), span)],
                    span,
                ),
                span,
            ),
            b::try_expr(
                b::method(
                    b::name("heap", span),
                    "builtin_type",
                    vec![b::name(&path("BuiltinType::Coroutine"), span)],
                    span,
                ),
                span,
            ),
            span,
        );
        let owner = b::expr(
            r::ExprKind::If(
                is_coroutine,
                b::block(
                    vec![r::Stmt {
                        id: r::DUMMY_NODE_ID,
                        span,
                        kind: r::StmtKind::Expr(b::name(&value, span)),
                    }],
                    span,
                ),
                Some(b::name(&iterator, span)),
            ),
            span,
        );
        let owner = self.rooted(owner, body, span);
        body.push(b::stmt(
            self.resume_method(
                "resumable_set_temp",
                vec![size(slot + 4, span), b::name(&owner, span)],
                span,
            ),
            span,
        ));
    }
    pub(super) fn async_context_resume_block(
        &mut self,
        block: &Block,
        scope: &Scope,
        input: &str,
    ) -> Result<Box<r::Expr>, String> {
        let mut body = Vec::new();
        let expression = match block {
            Block::AsyncWithStart { value, slot, next } => {
                let span = self.span(value);
                body.push(self.frame_line(value));
                let value = self.expression(value, scope)?;
                let value = self.rooted(value, &mut body, span);
                let acquired = self.temporary();
                body.push(b::binding(
                    &acquired,
                    None,
                    Some(b::try_expr(
                        b::call(
                            &path("acquire_async_context_enter"),
                            vec![self.heap_ref(span), b::name(&value, span)],
                            span,
                        ),
                        span,
                    )),
                    span,
                ));
                for (offset, name) in [(0, "manager"), (1, "exit")] {
                    let value = b::try_expr(
                        b::method(
                            field(b::name(&acquired, span), name, span),
                            "get",
                            vec![],
                            span,
                        ),
                        span,
                    );
                    body.push(b::stmt(
                        self.resume_method(
                            "resumable_set_temp",
                            vec![size(*slot + offset, span), value],
                            span,
                        ),
                        span,
                    ));
                }
                body.push(b::stmt(
                    self.resume_method(
                        "resumable_set_temp",
                        vec![size(*slot + 2, span), none(span)],
                        span,
                    ),
                    span,
                ));
                self.async_context_store_pair(&acquired, *slot, &mut body, span);
                self.resume_jump(*next, span)
            }
            Block::AsyncWithExit { slot, next, range } => {
                let span = self.span(&Range(*range));
                body.push(self.frame_line(&Range(*range)));
                let mut failed = Vec::new();
                self.async_context_clear_await(*slot, &mut failed, span);
                let acquired = b::call(
                    &path("acquire_async_context_exit"),
                    vec![
                        self.heap_ref(span),
                        b::name("resumable", span),
                        size(*slot, span),
                    ],
                    span,
                );
                let acquired = b::expr(
                    r::ExprKind::Match(
                        acquired,
                        vec![
                            arm(
                                variant(
                                    "Ok",
                                    Some(b::pattern("compat_async_context_acquired", false, span)),
                                    span,
                                ),
                                b::name("compat_async_context_acquired", span),
                                span,
                            ),
                            arm(
                                variant(
                                    "Err",
                                    Some(b::pattern("compat_async_context_error", false, span)),
                                    span,
                                ),
                                b::block_expr(
                                    failed,
                                    Some(returned(
                                        b::call(
                                            "Err",
                                            vec![b::name("compat_async_context_error", span)],
                                            span,
                                        ),
                                        span,
                                    )),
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
                let name = self.temporary();
                body.push(b::binding(&name, None, Some(acquired), span));
                self.async_context_store_pair(&name, *slot, &mut body, span);
                self.resume_jump(*next, span)
            }
            Block::AsyncWithDrive {
                slot,
                next,
                repeat,
                initial,
                entering,
                range,
            } => {
                let span = self.span(&Range(*range));
                body.push(self.frame_line(&Range(*range)));
                let iterator =
                    self.resume_method("resumable_get_temp", vec![size(*slot + 3, span)], span);
                let iterator = self.rooted(iterator, &mut body, span);
                let input = if *initial {
                    b::call(&path("ResumeInput::Send"), vec![none(span)], span)
                } else {
                    b::method(b::name(input, span), "clone", vec![], span)
                };
                let step = b::call(
                    &path("resume_await_step"),
                    vec![
                        self.heap_ref(span),
                        b::borrow(b::name(&iterator, span), span),
                        input,
                    ],
                    span,
                );
                let mut yielding = vec![b::stmt(
                    self.resume_method(
                        "resumable_set_pc",
                        vec![unsigned((*repeat + 1) as u32, span)],
                        span,
                    ),
                    span,
                )];
                let owner =
                    self.resume_method("resumable_get_temp", vec![size(*slot + 4, span)], span);
                let owner = self.rooted(owner, &mut yielding, span);
                yielding.push(b::stmt(
                    self.resume_method(
                        "resumable_set_awaiting",
                        vec![b::call("Some", vec![b::name(&owner, span)], span)],
                        span,
                    ),
                    span,
                ));
                let mut completing = Vec::new();
                let value = self.rooted(
                    b::name("compat_async_context_completed", span),
                    &mut completing,
                    span,
                );
                let completed = if *entering {
                    completing.push(b::stmt(
                        self.resume_method(
                            "resumable_set_temp",
                            vec![size(*slot + 2, span), b::name(&value, span)],
                            span,
                        ),
                        span,
                    ));
                    self.async_context_clear_await(*slot, &mut completing, span);
                    self.resume_jump(*next, span)
                } else {
                    let finished = self.temporary();
                    completing.push(b::binding(
                        &finished,
                        None,
                        Some(b::call(
                            &path("finish_async_context_exit"),
                            vec![
                                self.heap_ref(span),
                                b::name("resumable", span),
                                size(*slot, span),
                                unsigned((*next + 1) as u32, span),
                                b::name(&value, span),
                            ],
                            span,
                        )),
                        span,
                    ));
                    self.async_context_clear_await(*slot, &mut completing, span);
                    returned(b::name(&finished, span), span)
                };
                let mut failing = Vec::new();
                let error = if *entering {
                    b::name("compat_async_context_error", span)
                } else {
                    let failed = self.temporary();
                    failing.push(b::binding(
                        &failed,
                        None,
                        Some(b::call(
                            &path("fail_async_context_exit"),
                            vec![
                                self.heap_ref(span),
                                b::name("resumable", span),
                                size(*slot, span),
                                b::name("compat_async_context_error", span),
                            ],
                            span,
                        )),
                        span,
                    ));
                    b::try_expr(b::name(&failed, span), span)
                };
                self.async_context_clear_await(*slot, &mut failing, span);
                b::expr(
                    r::ExprKind::Match(
                        step,
                        vec![
                            arm(
                                variant(
                                    "Ok",
                                    Some(variant(
                                        &path("AwaitStep::Yield"),
                                        Some(b::pattern(
                                            "compat_async_context_yielded",
                                            false,
                                            span,
                                        )),
                                        span,
                                    )),
                                    span,
                                ),
                                b::block_expr(
                                    yielding,
                                    Some(outcome(
                                        b::name("compat_async_context_yielded", span),
                                        "AwaitYield",
                                        span,
                                    )),
                                    span,
                                ),
                                span,
                            ),
                            arm(
                                variant(
                                    "Ok",
                                    Some(variant(
                                        &path("AwaitStep::Return"),
                                        Some(b::pattern(
                                            "compat_async_context_completed",
                                            false,
                                            span,
                                        )),
                                        span,
                                    )),
                                    span,
                                ),
                                b::block_expr(completing, Some(completed), span),
                                span,
                            ),
                            arm(
                                variant(
                                    "Err",
                                    Some(b::pattern("compat_async_context_error", false, span)),
                                    span,
                                ),
                                b::block_expr(
                                    failing,
                                    Some(returned(b::call("Err", vec![error], span), span)),
                                    span,
                                ),
                                span,
                            ),
                        ]
                        .into(),
                        r::MatchKind::Prefix,
                    ),
                    span,
                )
            }
            Block::AsyncWithPartialExit { slot, range } => {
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
                self.async_context_clear_await(*slot, &mut body, span);
                for index in *slot..*slot + 3 {
                    body.push(b::stmt(
                        self.resume_method("resumable_clear_temp", vec![size(index, span)], span),
                        span,
                    ));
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
            _ => unreachable!("non async context continuation block"),
        };
        let span = expression.span;
        Ok(b::block_expr(body, Some(expression), span))
    }
}
