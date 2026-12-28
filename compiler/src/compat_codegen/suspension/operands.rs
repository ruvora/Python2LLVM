//! Compile-time expression splitting. Intermediate values are ordinary traced
//! slots; every evaluation, branch and call is still statically emitted Rust.
use super::*;
const PREFIX: &str = ".pyrustc-operand-";
pub(super) fn operand_slot(name: &str) -> Option<usize> {
    name.strip_prefix(PREFIX)?.parse().ok()
}
pub(super) fn temporary(slot: usize, range: p::text_size::TextRange) -> p::Expr {
    p::Expr::Name(p::ExprName {
        range,
        id: format!("{PREFIX}{slot}").into(),
        ctx: p::ExprContext::Load,
    })
}
pub(super) fn nested_statement_value(statement: &p::Stmt) -> Option<&p::Expr> {
    let value = match statement {
        p::Stmt::Expr(node) => &*node.value,
        p::Stmt::Assign(node) => &*node.value,
        p::Stmt::AnnAssign(node) => node.value.as_deref()?,
        p::Stmt::Return(node) => node.value.as_deref()?,
        _ => return None,
    };
    if !Suspends::expression(value) {
        return None;
    }
    match value {
        p::Expr::Await(node) if !Suspends::expression(&node.value) => None,
        p::Expr::Yield(node)
            if node
                .value
                .as_deref()
                .is_none_or(|v| !Suspends::expression(v)) =>
        {
            None
        }
        p::Expr::YieldFrom(node) if !Suspends::expression(&node.value) => None,
        _ => Some(value),
    }
}
impl Graph {
    pub(super) fn operand_condition(
        &mut self,
        value: &p::Expr,
        yes: usize,
        no: usize,
    ) -> Result<usize, (u32, &'static str)> {
        if !Suspends::expression(value) {
            return Ok(self.push(Block::Branch {
                test: value.clone(),
                yes,
                no,
            }));
        }
        let outer = self.context;
        let start = self.slots;
        let output = self.operand_slot();
        let region = self.cleanups.len();
        let depth = outer.cleanup.map_or(1, |p| self.cleanups[p].depth + 1);
        self.cleanups.push(Cleanup {
            entry: 0,
            parent: outer.cleanup,
            depth,
        });
        let exit = self.push_in(
            Block::OperandExit {
                start,
                end: start,
                range: value.range(),
            },
            Context {
                pending: outer.pending + 1,
                ..outer
            },
        );
        self.cleanups[region].entry = exit;
        self.context = Context {
            cleanup: Some(region),
            ..outer
        };
        let result = if let p::Expr::Compare(comparison) = value {
            self.comparison_operand(comparison, output, yes, Some(no))
        } else {
            let branch = self.push(Block::Branch {
                test: temporary(output, value.range()),
                yes,
                no,
            });
            self.operand_value(value, output, branch)
        };
        self.context = outer;
        self.blocks[exit] = Block::OperandExit {
            start,
            end: self.slots,
            range: value.range(),
        };
        result
    }
    fn comparison_operand(
        &mut self,
        node: &p::ExprCompare,
        output: usize,
        next: usize,
        false_branch: Option<usize>,
    ) -> Result<usize, (u32, &'static str)> {
        let slots: Vec<_> = (0..=node.comparators.len())
            .map(|_| self.operand_slot())
            .collect();
        let mut entry = next;
        for (index, (op, right)) in node.ops.iter().zip(&node.comparators).enumerate().rev() {
            // A value expression returns the falsy comparison object as-is.
            // A condition routes its result without truth-testing it again.
            let compare_next = if index + 1 < node.ops.len() || false_branch.is_some() {
                self.push(Block::Branch {
                    test: temporary(output, node.range),
                    yes: entry,
                    no: false_branch.unwrap_or(next),
                })
            } else {
                entry
            };
            let compare = self.push(Block::OperandEval {
                value: p::Expr::Compare(p::ExprCompare {
                    range: node.range,
                    left: Box::new(temporary(slots[index], node.range)),
                    ops: vec![*op],
                    comparators: vec![temporary(slots[index + 1], right.range())],
                }),
                slot: output,
                next: compare_next,
            });
            entry = self.operand_value(right, slots[index + 1], compare)?;
        }
        self.operand_value(&node.left, slots[0], entry)
    }
    pub(super) fn operand_slot(&mut self) -> usize {
        let slot = self.slots;
        self.slots += 1;
        slot
    }
    pub(super) fn operand_statement(
        &mut self,
        statement: &p::Stmt,
        value: &p::Expr,
        next: usize,
        loops: Option<LoopTargets>,
    ) -> Result<usize, (u32, &'static str)> {
        let outer = self.context;
        let start = self.slots;
        let output = self.operand_slot();
        let region = self.cleanups.len();
        let depth = outer.cleanup.map_or(1, |p| self.cleanups[p].depth + 1);
        self.cleanups.push(Cleanup {
            entry: 0,
            parent: outer.cleanup,
            depth,
        });
        let exit = self.push_in(
            Block::OperandExit {
                start,
                end: start,
                range: statement.range(),
            },
            Context {
                pending: outer.pending + 1,
                ..outer
            },
        );
        self.cleanups[region].entry = exit;
        self.context = Context {
            cleanup: Some(region),
            ..outer
        };
        let mut rewritten = statement.clone();
        let replacement = Box::new(temporary(output, value.range()));
        match &mut rewritten {
            p::Stmt::Expr(node) => node.value = replacement,
            p::Stmt::Assign(node) => {
                for target in &node.targets {
                    Self::pure(target)?;
                }
                node.value = replacement;
            }
            p::Stmt::AnnAssign(node) => {
                Self::pure(&node.target)?;
                node.value = Some(replacement);
            }
            p::Stmt::Return(node) => node.value = Some(replacement),
            p::Stmt::Assert(node) => node.msg = Some(replacement),
            _ => unreachable!("expression-bearing continuation statement"),
        }
        let completed = match rewritten {
            p::Stmt::Return(node) => self.push(Block::Return {
                value: node.value.map(|v| *v),
                range: node.range,
            }),
            statement => self.push(Block::Atomic {
                statement,
                next,
                loops,
            }),
        };
        let result = self.operand_value(value, output, completed);
        self.context = outer;
        self.blocks[exit] = Block::OperandExit {
            start,
            end: self.slots,
            range: statement.range(),
        };
        result
    }
    pub(super) fn operand_value(
        &mut self,
        value: &p::Expr,
        output: usize,
        next: usize,
    ) -> Result<usize, (u32, &'static str)> {
        if !Suspends::expression(value) {
            return Ok(self.push(Block::OperandEval {
                value: value.clone(),
                slot: output,
                next,
            }));
        }
        let range = value.range();
        let mut rewritten = value.clone();
        let mut operands = Vec::<(p::Expr, usize)>::new();
        match &mut rewritten {
            p::Expr::Yield(node) => {
                let resume = self.push(Block::OperandResume {
                    slot: output,
                    next,
                    range,
                });
                if let Some(value) = node.value.as_deref().cloned() {
                    let slot = self.operand_slot();
                    node.value = Some(Box::new(temporary(slot, value.range())));
                    let emitted = self.push(Block::Yield {
                        node: node.clone(),
                        next: resume,
                    });
                    return self.operand_value(&value, slot, emitted);
                }
                return Ok(self.push(Block::Yield {
                    node: node.clone(),
                    next: resume,
                }));
            }
            p::Expr::ListComp(_) | p::Expr::SetComp(_) | p::Expr::DictComp(_) => {
                return self.comprehension_operand(value, output, next);
            }
            p::Expr::Await(node) => {
                let original = (*node.value).clone();
                let input = self.operand_slot();
                node.value = Box::new(temporary(input, original.range()));
                let slot = self.slots;
                self.slots += 3;
                let completed = self.push(Block::OperandEval {
                    value: temporary(slot + 2, range),
                    slot: output,
                    next,
                });
                let repeat = self.push(Block::Return { value: None, range });
                self.blocks[repeat] = Block::AwaitDrive {
                    node: node.clone(),
                    slot,
                    next: completed,
                    repeat,
                    initial: false,
                    delegated: false,
                };
                let initial = self.push(Block::AwaitDrive {
                    node: node.clone(),
                    slot,
                    next: completed,
                    repeat,
                    initial: true,
                    delegated: false,
                });
                let start = self.push(Block::AwaitStart {
                    node: node.clone(),
                    slot,
                    next: initial,
                    delegated: false,
                });
                return self.operand_value(&original, input, start);
            }
            p::Expr::Call(node) => {
                if node.args.iter().any(|v| matches!(v, p::Expr::Starred(_)))
                    || node.keywords.iter().any(|v| v.arg.is_none())
                {
                    return Err((
                        range.start().into(),
                        "suspending starred call expansion requires native operand collection",
                    ));
                }
                let slot = self.operand_slot();
                operands.push(((*node.func).clone(), slot));
                node.func = Box::new(temporary(slot, node.func.range()));
                for argument in &mut node.args {
                    let slot = self.operand_slot();
                    operands.push((argument.clone(), slot));
                    *argument = temporary(slot, argument.range());
                }
                for keyword in &mut node.keywords {
                    let slot = self.operand_slot();
                    operands.push((keyword.value.clone(), slot));
                    keyword.value = temporary(slot, keyword.value.range());
                }
            }
            p::Expr::Attribute(node) => {
                let slot = self.operand_slot();
                operands.push(((*node.value).clone(), slot));
                node.value = Box::new(temporary(slot, node.value.range()));
            }
            p::Expr::Subscript(node) => {
                for value in [&mut node.value, &mut node.slice] {
                    let slot = self.operand_slot();
                    operands.push(((**value).clone(), slot));
                    **value = temporary(slot, value.range());
                }
            }
            p::Expr::BinOp(node) => {
                for value in [&mut node.left, &mut node.right] {
                    let slot = self.operand_slot();
                    operands.push(((**value).clone(), slot));
                    **value = temporary(slot, value.range());
                }
            }
            p::Expr::Compare(node) => return self.comparison_operand(node, output, next, None),
            p::Expr::UnaryOp(node) => {
                let slot = self.operand_slot();
                operands.push(((*node.operand).clone(), slot));
                node.operand = Box::new(temporary(slot, node.operand.range()));
            }
            p::Expr::NamedExpr(node) => {
                let slot = self.operand_slot();
                operands.push(((*node.value).clone(), slot));
                node.value = Box::new(temporary(slot, node.value.range()));
            }
            p::Expr::Tuple(node) => {
                for value in &mut node.elts {
                    if matches!(value, p::Expr::Starred(_)) {
                        return Err((
                            range.start().into(),
                            "suspending starred display requires native operand collection",
                        ));
                    }
                    let slot = self.operand_slot();
                    operands.push((value.clone(), slot));
                    *value = temporary(slot, value.range());
                }
            }
            p::Expr::List(node) => {
                for value in &mut node.elts {
                    if matches!(value, p::Expr::Starred(_)) {
                        return Err((
                            range.start().into(),
                            "suspending starred display requires native operand collection",
                        ));
                    }
                    let slot = self.operand_slot();
                    operands.push((value.clone(), slot));
                    *value = temporary(slot, value.range());
                }
            }
            p::Expr::BoolOp(node) => {
                let mut selected = next;
                for (i, operand) in node.values.iter().enumerate().rev() {
                    let next = if i + 1 == node.values.len() {
                        selected
                    } else {
                        let (yes, no) = if node.op == p::BoolOp::And {
                            (selected, next)
                        } else {
                            (next, selected)
                        };
                        self.push(Block::Branch {
                            test: temporary(output, operand.range()),
                            yes,
                            no,
                        })
                    };
                    selected = self.operand_value(operand, output, next)?;
                }
                return Ok(selected);
            }
            p::Expr::IfExp(node) => {
                let yes = self.operand_value(&node.body, output, next)?;
                let no = self.operand_value(&node.orelse, output, next)?;
                let slot = self.operand_slot();
                let branch = self.push(Block::Branch {
                    test: temporary(slot, node.test.range()),
                    yes,
                    no,
                });
                return self.operand_value(&node.test, slot, branch);
            }
            _ => {
                return Err((
                    range.start().into(),
                    "suspension nested in this expression requires operand continuation lowering",
                ));
            }
        }
        let mut selected = self.push(Block::OperandEval {
            value: rewritten,
            slot: output,
            next,
        });
        for (value, slot) in operands.into_iter().rev() {
            selected = self.operand_value(&value, slot, selected)?;
        }
        Ok(selected)
    }
}

impl Generator {
    pub(super) fn operand_resume_block(
        &mut self,
        block: &Block,
        scope: &Scope,
        input: &str,
    ) -> Result<Box<r::Expr>, String> {
        let mut body = Vec::new();
        let result = match block {
            Block::OperandResume { slot, next, range } => {
                let span = self.span(&Range(*range));
                let value = b::try_expr(
                    b::call(
                        &path("resume_input_value"),
                        vec![
                            self.heap_ref(span),
                            b::method(b::name(input, span), "clone", vec![], span),
                        ],
                        span,
                    ),
                    span,
                );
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
            Block::OperandEval { value, slot, next } => {
                let span = self.span(value);
                body.push(self.frame_line(value));
                let value = self.expression(value, scope)?;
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
            Block::OperandExit { start, end, range } => {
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
                for slot in *start..*end {
                    body.push(b::stmt(
                        self.resume_method("resumable_clear_temp", vec![size(slot, span)], span),
                        span,
                    ));
                }
                body.push(b::stmt(
                    self.resume_method("resumable_set_awaiting", vec![b::name("None", span)], span),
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
            _ => unreachable!("non-operand native continuation"),
        };
        let span = result.span;
        Ok(b::block_expr(body, Some(result), span))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn graph(source: &str) -> Graph {
        let suite = crate::compat_parser::parse_suite(source, "operands.py").unwrap();
        let p::Stmt::AsyncFunctionDef(node) = &suite.body[0] else {
            panic!("async function")
        };
        Graph::new(&asyncs::async_function(node)).unwrap()
    }
    #[test]
    fn nested_call_splits_callee_arguments_and_await_into_traced_slots() {
        let graph = graph("async def f():\n result.append(await read(value))\n");
        assert!(
            graph
                .blocks
                .iter()
                .any(|b| matches!(b, Block::AwaitStart { .. }))
        );
        assert!(graph.blocks.iter().any(|b| matches!(
            b,
            Block::OperandEval {
                value: p::Expr::Attribute(_),
                ..
            }
        )));
        assert!(graph.blocks.iter().any(|b| matches!(
            b,
            Block::OperandEval {
                value: p::Expr::Call(_),
                ..
            }
        )));
        let (start, end) = graph
            .blocks
            .iter()
            .find_map(|b| {
                if let Block::OperandExit { start, end, .. } = b {
                    Some((*start, *end))
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(start, 0);
        assert_eq!(end, graph.slots);
        assert!(end > 3);
    }
    #[test]
    fn boolean_and_conditional_operands_keep_native_branch_blocks() {
        let graph = graph(
            "async def f():\n return (left() and await a()) if await test() else await b()\n",
        );
        assert_eq!(
            graph
                .blocks
                .iter()
                .filter(|b| matches!(b, Block::Branch { .. }))
                .count(),
            2
        );
        assert_eq!(
            graph
                .blocks
                .iter()
                .filter(|b| matches!(b, Block::AwaitStart { .. }))
                .count(),
            3
        );
    }
}
