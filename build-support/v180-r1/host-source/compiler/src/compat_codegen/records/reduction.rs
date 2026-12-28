use super::*;
use crate::semantic_ir::records::RecordReduction;

impl Generator {
    pub(in crate::compat_codegen) fn record_reduction_entry(
        &mut self,
        node: &p::StmtFunctionDef,
        scope: &Scope,
        span: Span,
    ) -> Option<r::Stmt> {
        if !crate::semantic_ir::enabled()
            || scope.qualname != node.name.as_str()
            || !scope.freevars.is_empty()
            || !scope.cellvars.is_empty()
            || scope.locals.contains("range")
        {
            return None;
        }
        let plan = self.record_functions.reduction(node)?;
        let receiver = scope.local_slot(&scope.mangle(plan.receiver))?;
        let limit = scope.local_slot(&scope.mangle(plan.limit))?;
        if plan
            .callees
            .iter()
            .any(|callee| scope.locals.contains(callee) || scope.mangle(callee) != *callee)
        {
            return None;
        }
        let layout_name = plan.step.layout.clone();
        let layout = &self.record_functions.layouts[&layout_name];
        let offset = u32::from(node.start());
        let probe = self.symbol("record_loop_probe", offset);
        let reducer = self.symbol("record_loop", offset);
        let step = self.symbol("record_loop_step", offset);
        let finish = self.symbol("record_loop_finish", offset);
        let items = [
            self.record_kernel_as(&step, &plan.step, span),
            self.record_kernel_as(&finish, &plan.finish, span),
            self.record_loop_kernel(&reducer, &step, &finish, &plan, span),
            self.record_loop_probe(&probe, &reducer, receiver, limit, &plan, span),
        ];
        let name = |name: &str| b::name(name, span);
        let value = || name("region_result");
        let mut success = vec![
            boundary_event(true, 1, span),
            b::stmt(
                b::call(
                    &path("trace_native_region"),
                    vec![b::lit_str(&scope.qualname, span)],
                    span,
                ),
                span,
            ),
            b::stmt(
                b::expr(
                    r::ExprKind::Ret(Some(result(
                        b::call(
                            &path("Value::from"),
                            vec![field(field(value(), "1", span), "1", span)],
                            span,
                        ),
                        span,
                    ))),
                    span,
                ),
                span,
            ),
        ];
        if !plan.loop_writes.is_empty() || !plan.finish_writes.is_empty() {
            let values = (0..layout.fields.len())
                .map(|index| {
                    field(
                        field(field(value(), "1", span), "0", span),
                        &record_field(index),
                        span,
                    )
                })
                .collect();
            let writes = (0..layout.fields.len())
                .map(|index| {
                    if plan.finish_writes.contains(&index) {
                        b::lit_bool(true, span)
                    } else if plan.loop_writes.contains(&index) {
                        field(value(), "2", span)
                    } else {
                        b::lit_bool(false, span)
                    }
                })
                .collect();
            let commit = b::method(
                name("heap"),
                "source_commit_record",
                vec![
                    field(value(), "0", span),
                    b::borrow(array(values, span), span),
                    b::borrow(array(writes, span), span),
                ],
                span,
            );
            success = vec![b::stmt(
                b::expr(r::ExprKind::If(commit, b::block(success, span), None), span),
                span,
            )];
        }
        let selected = b::call(
            &probe,
            vec![
                b::borrow(name("heap"), span),
                name("globals"),
                name("locals"),
            ],
            span,
        );
        let branch = b::expr(
            r::ExprKind::Match(
                selected,
                vec![
                    protected::arm(
                        protected::variant("Some", Some("region_result"), span),
                        b::block_expr(success, None, span),
                        span,
                    ),
                    protected::arm(protected::variant("None", None, span), b::unit(span), span),
                ]
                .into(),
                r::MatchKind::Prefix,
            ),
            span,
        );
        self.native_record_entries.extend(items);
        self.native_record_layouts.insert(layout_name);
        self.native_record_functions.extend(plan.callees);
        Some(b::stmt(
            b::block_expr(
                vec![b::stmt(branch, span), boundary_event(false, 0, span)],
                None,
                span,
            ),
            span,
        ))
    }

    fn record_loop_kernel(
        &self,
        symbol: &str,
        step: &str,
        finish: &str,
        plan: &RecordReduction<'_>,
        span: Span,
    ) -> Box<r::Item> {
        let name = |name: &str| b::name(name, span);
        let total = b::binding("total", None, Some(b::lit_int(plan.initial, span)), span);
        let call_step = b::try_expr(
            b::call(step, vec![name("record"), name("index")], span),
            span,
        );
        let add = b::try_expr(
            b::method(
                name("total"),
                "checked_add",
                vec![field(name("iteration"), "1", span)],
                span,
            ),
            span,
        );
        let statements = vec![
            b::binding("iteration", None, Some(call_step), span),
            b::stmt(
                b::assign(name("record"), field(name("iteration"), "0", span), span),
                span,
            ),
            b::stmt(b::assign(name("total"), add, span), span),
        ];
        let loop_ = b::expr(
            r::ExprKind::ForLoop(Box::new(r::ForLoop {
                pat: b::pattern("index", false, span),
                iter: b::expr(
                    r::ExprKind::Range(
                        Some(b::lit_int(0, span)),
                        Some(name("count")),
                        r::RangeLimits::HalfOpen,
                    ),
                    span,
                ),
                body: b::block(statements, span),
                label: None,
                kind: r::ForLoopKind::For,
            })),
            span,
        );
        b::function(
            symbol,
            vec![
                (
                    "record".into(),
                    b::ty_path(&self.record_symbol(&plan.step.layout), vec![], span),
                ),
                ("count".into(), int_type(span)),
            ],
            option(self.record_return_type(&plan.finish, span), span),
            b::block(
                vec![
                    total,
                    b::stmt(loop_, span),
                    tail(
                        b::call(finish, vec![name("record"), name("total")], span),
                        span,
                    ),
                ],
                span,
            ),
            span,
        )
    }

    fn record_loop_probe(
        &self,
        symbol: &str,
        reducer: &str,
        receiver: u32,
        limit: u32,
        plan: &RecordReduction<'_>,
        span: Span,
    ) -> Box<r::Item> {
        let name = |name: &str| b::name(name, span);
        let heap = || name("heap");
        let mut guard = b::method(
            heap(),
            "source_canonical_range",
            vec![name("globals")],
            span,
        );
        let stack = b::method(
            heap(),
            "native_stack_available",
            vec![b::lit_int(plan.callees.len() as i64, span)],
            span,
        );
        guard = b::binary(r::BinOpKind::And, guard, stack, span);
        for callee in &plan.callees {
            let expected = self.symbol("fn", self.record_functions.functions[callee].offset);
            let check = b::method(
                heap(),
                "source_native_callee_is",
                vec![
                    name("globals"),
                    b::lit_str(callee, span),
                    b::lit_str(&expected, span),
                    name(&expected),
                ],
                span,
            );
            guard = b::binary(r::BinOpKind::And, guard, check, span);
        }
        let decline = b::stmt(b::expr(r::ExprKind::Ret(Some(name("None"))), span), span);
        let check = b::expr(
            r::ExprKind::If(
                b::expr(r::ExprKind::Unary(r::UnOp::Not, guard), span),
                b::block(vec![decline], span),
                None,
            ),
            span,
        );
        let count = b::binding(
            "count",
            None,
            Some(b::try_expr(
                b::method(
                    heap(),
                    "source_exact_i64_slot",
                    vec![name("locals"), frames::unsigned(limit, span)],
                    span,
                ),
                span,
            )),
            span,
        );
        let layout = &self.record_functions.layouts[&plan.step.layout];
        let fields = layout
            .fields
            .iter()
            .map(|field| b::lit_str(field, span))
            .collect();
        let binding = b::binding(
            "binding",
            None,
            Some(b::try_expr(
                b::method(
                    heap(),
                    "source_bind_record_slot",
                    vec![
                        name("locals"),
                        frames::unsigned(receiver, span),
                        b::borrow(array(fields, span), span),
                    ],
                    span,
                ),
                span,
            )),
            span,
        );
        let field_names: Vec<_> = (0..layout.fields.len()).map(record_field).collect();
        let record = struct_expression(
            &self.record_symbol(&plan.step.layout),
            field_names
                .iter()
                .enumerate()
                .map(|(index, field)| {
                    (
                        field.as_str(),
                        b::method(
                            name("binding"),
                            "value",
                            vec![frames::unsigned(index as u32, span)],
                            span,
                        ),
                    )
                })
                .collect(),
            span,
        );
        let evaluated = b::binding(
            "evaluated",
            None,
            Some(b::try_expr(
                b::call(reducer, vec![record, name("count")], span),
                span,
            )),
            span,
        );
        let nonempty = b::binary(r::BinOpKind::Gt, name("count"), b::lit_int(0, span), span);
        let output = tail(
            b::call(
                "Some",
                vec![tuple(
                    vec![name("binding"), name("evaluated"), nonempty],
                    span,
                )],
                span,
            ),
            span,
        );
        let handle = || b::ty_path(&path("ObjectHandle"), vec![], span);
        let returned = tuple_type(
            vec![
                b::ty_path(&path("RecordBinding"), vec![], span),
                self.record_return_type(&plan.finish, span),
                b::ty_path("bool", vec![], span),
            ],
            span,
        );
        b::function(
            symbol,
            vec![
                (
                    "heap".into(),
                    reference(b::ty_path(&path("Heap"), vec![], span), span),
                ),
                ("globals".into(), handle()),
                ("locals".into(), handle()),
            ],
            option(returned, span),
            b::block(
                vec![b::stmt(check, span), count, binding, evaluated, output],
                span,
            ),
            span,
        )
    }
}
