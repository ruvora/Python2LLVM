//! Native async-for continuations. Acquisition and each await step stay AOT
//! Rust calls; a pending iterator is stored as tracing values, never drained.
use super::*;

impl Graph {
    pub(super) fn async_for_statement(
        &mut self,
        node: &p::StmtAsyncFor,
        next: usize,
        loops: Option<LoopTargets>,
    ) -> Result<usize, (u32, &'static str)> {
        Self::pure(&node.iter)?;
        Self::pure(&node.target)?;
        let outer = self.context;
        let slot = self.slots;
        self.slots += 3;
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
            Block::AsyncForExit {
                slot,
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
        let repeat = self.push_in(
            Block::Return {
                value: None,
                range: node.range,
            },
            active,
        );
        self.blocks[repeat] = Block::AsyncForDrive {
            node: node.clone(),
            slot,
            body,
            exhausted,
            repeat,
            initial: false,
        };
        let initial = self.push_in(
            Block::AsyncForDrive {
                node: node.clone(),
                slot,
                body,
                exhausted,
                repeat,
                initial: true,
            },
            active,
        );
        self.blocks[advance] = Block::AsyncForNext {
            node: node.clone(),
            slot,
            next: initial,
            exhausted,
        };
        Ok(self.push_in(
            Block::AsyncForStart {
                node: node.clone(),
                slot,
                next: advance,
            },
            outer,
        ))
    }
}

impl Generator {
    fn async_for_error(&self, error: &str, exhausted: usize, span: Span) -> Box<r::Expr> {
        let stop = b::try_expr(
            b::method(
                b::name("heap", span),
                "error_matches",
                vec![
                    b::borrow(b::name(error, span), span),
                    b::name(&path("BuiltinType::StopAsyncIteration"), span),
                ],
                span,
            ),
            span,
        );
        let acknowledge = b::expr(
            r::ExprKind::Match(
                b::name(error, span),
                vec![
                    arm(
                        variant(
                            &path("RuntimeError::Raised"),
                            Some(b::pattern("compat_async_for_exception", false, span)),
                            span,
                        ),
                        b::block_expr(
                            vec![b::stmt(
                                b::try_expr(
                                    b::method(
                                        b::name("heap", span),
                                        "clear_exception",
                                        vec![b::name("compat_async_for_exception", span)],
                                        span,
                                    ),
                                    span,
                                ),
                                span,
                            )],
                            Some(b::unit(span)),
                            span,
                        ),
                        span,
                    ),
                    arm(
                        Box::new(r::Pat {
                            id: r::DUMMY_NODE_ID,
                            span,
                            kind: r::PatKind::Wild,
                        }),
                        b::unit(span),
                        span,
                    ),
                ]
                .into(),
                r::MatchKind::Prefix,
            ),
            span,
        );
        b::expr(
            r::ExprKind::If(
                stop,
                b::block(
                    vec![
                        b::stmt(acknowledge, span),
                        b::stmt(self.resume_jump(exhausted, span), span),
                    ],
                    span,
                ),
                Some(returned(
                    b::call("Err", vec![b::name(error, span)], span),
                    span,
                )),
            ),
            span,
        )
    }
    fn async_for_clear_await(&self, slot: usize, body: &mut Vec<r::Stmt>, span: Span) {
        body.push(b::stmt(
            self.resume_method("resumable_set_awaiting", vec![b::name("None", span)], span),
            span,
        ));
        for index in [slot + 1, slot + 2] {
            body.push(b::stmt(
                self.resume_method("resumable_clear_temp", vec![size(index, span)], span),
                span,
            ));
        }
    }
    pub(super) fn async_for_resume_block(
        &mut self,
        block: &Block,
        scope: &Scope,
        input: &str,
    ) -> Result<Box<r::Expr>, String> {
        let mut statements = Vec::new();
        let expression = match block {
            Block::AsyncForStart { node, slot, next } => {
                let span = self.span(node);
                statements.push(self.frame_line(&*node.iter));
                let source = self.expression(&node.iter, scope)?;
                let source = self.rooted(source, &mut statements, span);
                let iterator = self.temporary();
                let acquire = if matches!(&*node.iter,p::Expr::Name(name) if eager_comprehensions::iterator_slot(name.id.as_str()).is_some()) {
                    b::method(b::name("heap",span),"root",vec![b::name(&source,span)],span)
                } else {
                    b::call(&path("get_async_iterator"),vec![self.heap_ref(span),b::name(&source,span)],span)
                };
                statements.push(b::binding(
                    &iterator,
                    None,
                    Some(b::try_expr(
                        acquire,
                        span,
                    )),
                    span,
                ));
                statements.push(b::stmt(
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
            Block::AsyncForNext {
                node,
                slot,
                next,
                exhausted,
            } => {
                let span = self.span(node);
                statements.push(self.frame_line(node));
                let iterator =
                    self.resume_method("resumable_get_temp", vec![size(*slot, span)], span);
                let iterator = self.rooted(iterator, &mut statements, span);
                let acquired = self.temporary();
                let value = b::call(
                    &path("acquire_async_next"),
                    vec![
                        self.heap_ref(span),
                        b::borrow(b::name(&iterator, span), span),
                    ],
                    span,
                );
                let value = b::expr(
                    r::ExprKind::Match(
                        value,
                        vec![
                            arm(
                                variant(
                                    "Ok",
                                    Some(b::pattern("compat_async_for_acquired", false, span)),
                                    span,
                                ),
                                b::name("compat_async_for_acquired", span),
                                span,
                            ),
                            arm(
                                variant(
                                    "Err",
                                    Some(b::pattern("compat_async_for_error", false, span)),
                                    span,
                                ),
                                self.async_for_error("compat_async_for_error", *exhausted, span),
                                span,
                            ),
                        ]
                        .into(),
                        r::MatchKind::Prefix,
                    ),
                    span,
                );
                statements.push(b::binding(&acquired, None, Some(value), span));
                let awaitable = b::try_expr(
                    b::method(
                        field(b::name(&acquired, span), "awaitable", span),
                        "get",
                        vec![],
                        span,
                    ),
                    span,
                );
                let awaitable = self.rooted(awaitable, &mut statements, span);
                let driver = b::try_expr(
                    b::method(
                        field(b::name(&acquired, span), "iterator", span),
                        "get",
                        vec![],
                        span,
                    ),
                    span,
                );
                let driver = self.rooted(driver, &mut statements, span);
                statements.push(b::stmt(
                    self.resume_method(
                        "resumable_set_temp",
                        vec![
                            size(*slot + 1, span),
                            b::method(b::name(&driver, span), "clone", vec![], span),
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
                            vec![b::borrow(b::name(&awaitable, span), span)],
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
                                kind: r::StmtKind::Expr(b::name(&awaitable, span)),
                            }],
                            span,
                        ),
                        Some(b::name(&driver, span)),
                    ),
                    span,
                );
                let owner = self.rooted(owner, &mut statements, span);
                statements.push(b::stmt(
                    self.resume_method(
                        "resumable_set_temp",
                        vec![size(*slot + 2, span), b::name(&owner, span)],
                        span,
                    ),
                    span,
                ));
                self.resume_jump(*next, span)
            }
            Block::AsyncForDrive {
                node,
                slot,
                body,
                exhausted,
                repeat,
                initial,
            } => {
                let span = self.span(node);
                statements.push(self.frame_line(node));
                let iterator =
                    self.resume_method("resumable_get_temp", vec![size(*slot + 1, span)], span);
                let iterator = self.rooted(iterator, &mut statements, span);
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
                    self.resume_method("resumable_get_temp", vec![size(*slot + 2, span)], span);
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
                let completed = self.rooted(
                    b::name("compat_async_for_completed", span),
                    &mut completing,
                    span,
                );
                self.async_for_clear_await(*slot, &mut completing, span);
                completing.push(self.frame_line(&*node.target));
                completing.extend(self.assign_target(
                    &node.target,
                    b::name(&completed, span),
                    scope,
                )?);
                let mut failed = Vec::new();
                self.async_for_clear_await(*slot, &mut failed, span);
                b::expr(
                    r::ExprKind::Match(
                        step,
                        vec![
                            arm(
                                variant(
                                    "Ok",
                                    Some(variant(
                                        &path("AwaitStep::Yield"),
                                        Some(b::pattern("compat_async_for_yielded", false, span)),
                                        span,
                                    )),
                                    span,
                                ),
                                b::block_expr(
                                    yielding,
                                    Some(outcome(
                                        b::name("compat_async_for_yielded", span),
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
                                        Some(b::pattern("compat_async_for_completed", false, span)),
                                        span,
                                    )),
                                    span,
                                ),
                                b::block_expr(
                                    completing,
                                    Some(self.resume_jump(*body, span)),
                                    span,
                                ),
                                span,
                            ),
                            arm(
                                variant(
                                    "Err",
                                    Some(b::pattern("compat_async_for_error", false, span)),
                                    span,
                                ),
                                b::block_expr(
                                    failed,
                                    Some(self.async_for_error(
                                        "compat_async_for_error",
                                        *exhausted,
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
                )
            }
            Block::AsyncForExit { slot, range } => {
                let span = self.span(&Range(*range));
                statements.push(b::stmt(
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
                statements.push(b::stmt(
                    self.resume_method("resumable_set_awaiting", vec![b::name("None", span)], span),
                    span,
                ));
                for index in *slot..*slot + 3 {
                    statements.push(b::stmt(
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
            _ => unreachable!("non async-for continuation block"),
        };
        let span = expression.span;
        Ok(b::block_expr(statements, Some(expression), span))
    }
}
