//! PEP 709 eager comprehensions in the owner's native continuation graph.
//! Only plain tracing values cross suspension; no Python frame is synthesized.
use super::*;
const ITERATOR: &str = ".pyrustc-iterator-";
const APPEND: &str = ".pyrustc-comprehension-append-";
pub(super) struct LexicalComprehension {
    pub expression: p::Expr,
    pub parent: Option<usize>,
}
pub(super) fn iterator_slot(name: &str) -> Option<usize> {
    name.strip_prefix(ITERATOR)?.parse().ok()
}
fn iterator(slot: usize, range: p::text_size::TextRange) -> p::Expr {
    p::Expr::Name(p::ExprName {
        range,
        id: format!("{ITERATOR}{slot}").into(),
        ctx: p::ExprContext::Load,
    })
}
impl Graph {
    pub(super) fn comprehension_scopes(&self, parent: &Scope) -> Result<Vec<Scope>, String> {
        let mut scopes = Vec::<Scope>::new();
        for item in &self.comprehensions {
            let parent = item.parent.map(|i| &scopes[i]).unwrap_or(parent);
            scopes.push(
                closures::resolved_comprehension(&item.expression, parent)
                    .map_err(|(offset, message)| format!("{offset}: compat-native: {message}"))?,
            );
        }
        Ok(scopes)
    }
    pub(super) fn comprehension_operand(
        &mut self,
        expression: &p::Expr,
        output: usize,
        next: usize,
    ) -> Result<usize, (u32, &'static str)> {
        let (parts, element, key, method) =
            comprehensions::parts(expression).expect("eager comprehension");
        let outer = self.context;
        let lexical = self.comprehensions.len();
        self.comprehensions.push(LexicalComprehension {
            expression: expression.clone(),
            parent: outer.comprehension,
        });
        let start = self.slots;
        let acquired = self.operand_slot();
        let state = self.operand_slot();
        let region = self.cleanups.len();
        let depth = outer.cleanup.map_or(1, |p| self.cleanups[p].depth + 1);
        self.cleanups.push(Cleanup {
            entry: 0,
            parent: outer.cleanup,
            depth,
        });
        let exit = self.push_in(
            Block::ComprehensionExit {
                state,
                start,
                end: start,
                range: expression.range(),
            },
            Context {
                pending: outer.pending + 1,
                ..outer
            },
        );
        self.cleanups[region].entry = exit;
        let active = Context {
            cleanup: Some(region),
            comprehension: Some(lexical),
            ..outer
        };
        let mut arguments = Vec::new();
        if let Some(key) = key {
            arguments.push(key.clone());
        }
        arguments.push(element.clone());
        let range = expression.range();
        let append = p::Expr::Call(p::ExprCall {
            range,
            func: Box::new(p::Expr::Name(p::ExprName {
                range,
                id: format!("{APPEND}{output}-{method}").into(),
                ctx: p::ExprContext::Load,
            })),
            args: arguments,
            keywords: vec![],
        });
        let mut body = vec![p::Stmt::Expr(p::StmtExpr {
            range,
            value: Box::new(append),
        })];
        for (i, part) in parts.iter().enumerate().rev() {
            for condition in part.ifs.iter().rev() {
                body = vec![p::Stmt::If(p::StmtIf {
                    range: condition.range(),
                    test: Box::new(condition.clone()),
                    body,
                    orelse: vec![],
                })];
            }
            let iter = Box::new(if i == 0 {
                iterator(acquired, part.iter.range())
            } else {
                part.iter.clone()
            });
            let range = part.target.range();
            body = vec![if part.is_async {
                p::Stmt::AsyncFor(p::StmtAsyncFor {
                    range,
                    target: Box::new(part.target.clone()),
                    iter,
                    body,
                    orelse: vec![],
                    type_comment: None,
                })
            } else {
                p::Stmt::For(p::StmtFor {
                    range,
                    target: Box::new(part.target.clone()),
                    iter,
                    body,
                    orelse: vec![],
                    type_comment: None,
                })
            }];
        }
        let body = self.suite_in(&body, next, None, active)?;
        let enter = self.push_in(
            Block::ComprehensionEnter {
                expression: expression.clone(),
                state,
                output,
                method,
                next: body,
            },
            active,
        );
        let first = &parts[0];
        self.context = outer;
        let raw = self.operand_slot();
        let acquire = self.push(Block::ComprehensionAcquire {
            value: operands::temporary(raw, first.iter.range()),
            slot: acquired,
            asynchronous: first.is_async,
            next: enter,
        });
        let result = self.operand_value(&first.iter, raw, acquire);
        self.context = outer;
        self.blocks[exit] = Block::ComprehensionExit {
            state,
            start,
            end: self.slots,
            range: expression.range(),
        };
        result
    }
    pub(super) fn comprehension_append_statement(
        &mut self,
        statement: &p::Stmt,
        next: usize,
    ) -> Option<Result<usize, (u32, &'static str)>> {
        let p::Stmt::Expr(expression) = statement else {
            return None;
        };
        let p::Expr::Call(call) = &*expression.value else {
            return None;
        };
        let p::Expr::Name(name) = &*call.func else {
            return None;
        };
        let suffix = name.id.as_str().strip_prefix(APPEND)?;
        let (output, kind) = suffix.split_once('-')?;
        let output = output.parse().ok()?;
        let method = match kind {
            "list" => "list_append",
            "dict" => "dict_set",
            "set_from_values" => "set_add",
            _ => return None,
        };
        Some((|| {
            let key = (method == "dict_set").then(|| self.operand_slot());
            let value = self.operand_slot();
            let complete = self.push(Block::ComprehensionAppend {
                expression: (*expression.value).clone(),
                output,
                method,
                key,
                value,
                next,
            });
            let value_source = call.args.last().expect("comprehension element");
            let mut entry = self.operand_value(value_source, value, complete)?;
            if let Some(slot) = key {
                entry = self.operand_value(&call.args[0], slot, entry)?;
            }
            Ok(entry)
        })())
    }
}

impl Generator {
    pub(super) fn comprehension_resume_block(
        &mut self,
        block: &Block,
        scope: &Scope,
    ) -> Result<Box<r::Expr>, String> {
        let mut body = Vec::new();
        let result = match block {
            Block::ComprehensionAcquire {
                value,
                slot,
                asynchronous,
                next,
            } => {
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
                            &path(if *asynchronous {
                                "get_async_iterator"
                            } else {
                                "get_iterator"
                            }),
                            vec![self.heap_ref(span), b::name(&value, span)],
                            span,
                        ),
                        span,
                    )),
                    span,
                ));
                body.push(b::stmt(
                    self.resume_method(
                        "resumable_set_temp",
                        vec![
                            size(*slot, span),
                            b::try_expr(
                                b::method(b::name(&acquired, span), "get", vec![], span),
                                span,
                            ),
                        ],
                        span,
                    ),
                    span,
                ));
                self.resume_jump(*next, span)
            }
            Block::ComprehensionEnter {
                expression,
                state,
                output,
                method,
                next,
            } => {
                let span = self.span(expression);
                body.push(b::stmt(
                    self.resume_method(
                        "resumable_set_temp",
                        vec![size(*state, span), none(span)],
                        span,
                    ),
                    span,
                ));
                let saved = self.temporary();
                let targets = comprehensions::target_names(expression, scope);
                body.push(b::binding(
                    &saved,
                    None,
                    Some(b::try_expr(
                        b::method(
                            b::name("heap", span),
                            "begin_resumable_comprehension",
                            vec![
                                b::name("resumable", span),
                                vector(targets.iter().map(|n| text(n, span)).collect(), span),
                            ],
                            span,
                        ),
                        span,
                    )),
                    span,
                ));
                body.push(b::stmt(
                    self.resume_method(
                        "resumable_set_temp",
                        vec![
                            size(*state, span),
                            b::try_expr(
                                b::method(b::name(&saved, span), "get", vec![], span),
                                span,
                            ),
                        ],
                        span,
                    ),
                    span,
                ));
                let arguments = if *method == "dict" {
                    vec![]
                } else {
                    vec![vector(vec![], span)]
                };
                let created = b::try_expr(
                    b::method(b::name("heap", span), method, arguments, span),
                    span,
                );
                let value = self.rooted(object(created, span), &mut body, span);
                body.push(b::stmt(
                    self.resume_method(
                        "resumable_set_temp",
                        vec![size(*output, span), b::name(&value, span)],
                        span,
                    ),
                    span,
                ));
                self.resume_jump(*next, span)
            }
            Block::ComprehensionAppend {
                expression,
                output,
                method,
                key,
                value,
                next,
            } => {
                let span = self.span(expression);
                body.push(self.frame_line(expression));
                let container =
                    self.resume_method("resumable_get_temp", vec![size(*output, span)], span);
                let container = self.rooted(container, &mut body, span);
                let handle = b::method(
                    b::method(b::name(&container, span), "object", vec![], span),
                    "expect",
                    vec![b::lit_str("native comprehension container", span)],
                    span,
                );
                let mut arguments = vec![handle];
                if let Some(slot) = key {
                    arguments.push(self.resume_method(
                        "resumable_get_temp",
                        vec![size(*slot, span)],
                        span,
                    ));
                }
                arguments.push(self.resume_method(
                    "resumable_get_temp",
                    vec![size(*value, span)],
                    span,
                ));
                body.push(b::stmt(
                    b::try_expr(
                        b::method(b::name("heap", span), method, arguments, span),
                        span,
                    ),
                    span,
                ));
                self.resume_jump(*next, span)
            }
            Block::ComprehensionExit {
                state,
                start,
                end,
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
                let state =
                    self.resume_method("resumable_get_temp", vec![size(*state, span)], span);
                let state = self.rooted(state, &mut body, span);
                let handle = b::method(b::name(&state, span), "object", vec![], span);
                let condition = b::method(handle.clone(), "is_some", vec![], span);
                let finish = b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "end_resumable_comprehension",
                        vec![b::method(
                            handle,
                            "expect",
                            vec![b::lit_str("active native comprehension state", span)],
                            span,
                        )],
                        span,
                    ),
                    span,
                );
                body.push(b::stmt(
                    b::expr(
                        r::ExprKind::If(
                            condition,
                            b::block(vec![b::stmt(finish, span)], span),
                            None,
                        ),
                        span,
                    ),
                    span,
                ));
                for slot in *start..*end {
                    body.push(b::stmt(
                        self.resume_method("resumable_clear_temp", vec![size(slot, span)], span),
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
            _ => unreachable!("non-comprehension continuation"),
        };
        let span = result.span;
        Ok(b::block_expr(body, Some(result), span))
    }
}
