use super::*;
use crate::semantic_codegen as native;
use crate::semantic_ir::{Operation, Region};
use std::convert::Infallible;

impl Generator {
    pub(super) fn semantic_counted_loop(
        &mut self,
        node: &p::StmtFunctionDef,
        scope: &Scope,
        span: Span,
    ) -> Option<r::Stmt> {
        use crate::semantic_ir::loops::CountedReduction;
        if !crate::semantic_ir::enabled()
            || scope.qualname != node.name.as_str()
            || !scope.freevars.is_empty()
            || scope.locals.contains("range")
            || !node.type_params.is_empty()
        {
            return None;
        }
        let plan = CountedReduction::analyze(&node.body)?;
        if !node.args.posonlyargs.iter().chain(&node.args.args)
            .any(|arg| arg.def.arg.as_str() == plan.limit)
        {
            return None;
        }
        let slot = scope.local_slot(&scope.mangle(plan.limit))?;
        let callees = self.semantic_functions.close_calls(&plan.step)?;
        if callees.iter().any(|name| scope.locals.contains(name) || scope.mangle(name) != *name) {
            return None;
        }
        let name = |name: &str| b::name(name, span);
        let kernel = self.symbol("counted_step", node.start().into());
        self.native_integer_regions.push(self.integer_function(
            &kernel, &plan.step, [plan.index].into_iter(), false, span,
        ));
        let reduction = self.symbol("counted_reduction", node.start().into());
        let count_ty = || b::ty_path("Option", vec![b::ty_path("i64", vec![], span)], span);
        let stop = b::binding("stop", None, Some(b::try_expr(name("count"), span)), span);
        let total = b::binding("total", None, Some(b::lit_int(plan.initial, span)), span);
        let term = b::try_expr(b::call(&kernel, vec![name("index")], span), span);
        let add = b::try_expr(b::method(name("total"), "checked_add", vec![term], span), span);
        let loop_ = b::expr(r::ExprKind::ForLoop(Box::new(r::ForLoop {
            pat: b::pattern("index", false, span),
            iter: b::expr(r::ExprKind::Range(Some(b::lit_int(0, span)), Some(name("stop")), r::RangeLimits::HalfOpen), span),
            body: b::block(vec![b::stmt(b::assign(name("total"), add, span), span)], span),
            label: None,
            kind: r::ForLoopKind::For,
        })), span);
        self.native_integer_regions.push(b::function(
            &reduction, vec![("count".into(), count_ty())], count_ty(),
            b::block(vec![stop, total, b::stmt(loop_, span), expression_statement(b::call("Some", vec![name("total")], span), span)], span),
            span,
        ));
        let mut guard = b::method(name("heap"), "source_canonical_range", vec![name("globals")], span);
        if !callees.is_empty() {
            guard = b::binary(r::BinOpKind::And, guard, b::method(name("heap"),
                "native_stack_available", vec![b::lit_int(callees.len() as i64, span)], span), span);
        }
        for callee in &callees {
            let expected = self.symbol("fn", self.semantic_functions.function(callee)?.offset);
            let check = b::method(name("heap"), "source_native_callee_is", vec![
                name("globals"), b::lit_str(callee, span), b::lit_str(&expected, span), name(&expected),
            ], span);
            guard = b::binary(r::BinOpKind::And, guard, check, span);
        }
        self.native_integer_functions.extend(callees);
        let count = b::method(name("heap"), "source_exact_i64_slot", vec![name("locals"), frames::unsigned(slot, span)], span);
        let attempt = b::call(&reduction, vec![count], span);
        let hit = b::block_expr(vec![
            records::boundary_event(true, 1, span),
            b::stmt(b::call(&path("trace_native_region"), vec![b::lit_str(&scope.qualname, span)], span), span),
            b::stmt(b::expr(r::ExprKind::Ret(Some(result(
                b::call(&path("Value::from"), vec![name("counted_total")], span), span,
            ))), span), span),
        ], None, span);
        let run = b::expr(r::ExprKind::Match(attempt, vec![
            protected::arm(protected::variant("Some", Some("counted_total"), span), hit, span),
            protected::arm(protected::variant("None", None, span), b::unit(span), span),
        ].into(), r::MatchKind::Prefix), span);
        let checked = b::expr(r::ExprKind::If(guard, b::block(vec![b::stmt(run, span)], span), None), span);
        Some(b::stmt(b::block_expr(vec![b::stmt(checked, span), records::boundary_event(false, 0, span)], None, span), span))
    }

    pub(super) fn semantic_return_expression(
        &mut self,
        expression: &p::Expr,
        scope: &Scope,
    ) -> Result<Box<r::Expr>, String> {
        let fallback = self.expression(expression, scope)?;
        if !crate::semantic_ir::enabled()
            || !scope.function
            || scope.class_annotation
            || scope.annotation_qualifier
        {
            return Ok(fallback);
        }
        if let Some(attempt) = self.semantic_projection(expression, scope) {
            let span = self.span(expression);
            return Ok(b::expr(
                r::ExprKind::Match(
                    attempt,
                    vec![
                        protected::arm(
                            protected::variant("Some", Some("projected_record"), span),
                            b::block_expr(
                                vec![b::stmt(
                                    b::call(
                                        &path("trace_native_region"),
                                        vec![b::lit_str(&scope.qualname, span)],
                                        span,
                                    ),
                                    span,
                                )],
                                Some(b::try_expr(b::name("projected_record", span), span)),
                                span,
                            ),
                            span,
                        ),
                        protected::arm(protected::variant("None", None, span), fallback, span),
                    ]
                    .into(),
                    r::MatchKind::Prefix,
                ),
                span,
            ));
        }
        let Some(region) = Region::integer_expression(expression) else {
            return Ok(fallback);
        };
        let Some(callees) = self.semantic_functions.close_calls(&region) else {
            return Ok(fallback);
        };
        // Leave single arithmetic expressions to the existing slot operation.
        if callees.is_empty()
            && region
                .instructions
                .iter()
                .filter(|value| matches!(value.operation, Operation::IntegerBinary(..)))
                .count()
                < 2
        {
            return Ok(fallback);
        }
        if callees.iter().any(|name| {
            scope.mangle(name) != *name
                || scope.locals.contains(name)
                || scope.freevars.contains(name)
        }) {
            return Ok(fallback);
        }
        let mut slots = BTreeMap::new();
        for instruction in &region.instructions {
            if let Operation::ReadLocal(name) = &instruction.operation {
                let Some(slot) = scope.local_slot(&scope.mangle(name)) else {
                    return Ok(fallback);
                };
                slots.insert(name.clone(), slot);
            }
        }

        let span = self.span(expression);
        let site = self.native_integer_regions.len();
        let symbol = format!(
            "{}_{site}",
            self.symbol("integer_region", expression.start().into())
        );
        let kernel = self.integer_function(
            &symbol,
            &region,
            slots.keys().map(String::as_str),
            true,
            span,
        );
        // Keep the native helper outside the source body's control-flow capture.
        // A Python try/finally must not rewrite this helper's Option propagation.
        self.native_integer_regions.push(kernel);
        // No operation in the admitted region can invoke Python or publish a
        // value. If narrowing or arithmetic fails, only this expression is retried.
        let inputs = slots
            .values()
            .map(|slot| {
                b::method(
                    b::name("heap", span),
                    "source_exact_i64_slot",
                    vec![b::name("locals", span), frames::unsigned(*slot, span)],
                    span,
                )
            })
            .collect();
        let mut attempt = b::call(&symbol, inputs, span);
        if !callees.is_empty() {
            let mut guard = b::method(
                b::name("heap", span),
                "native_stack_available",
                vec![b::lit_int(callees.len() as i64, span)],
                span,
            );
            for name in &callees {
                let function = self
                    .semantic_functions
                    .function(name)
                    .expect("closed call target");
                let source_symbol = self.symbol("fn", function.offset);
                let check = b::method(
                    b::name("heap", span),
                    "source_native_callee_is",
                    vec![
                        b::name("globals", span),
                        b::lit_str(name, span),
                        b::lit_str(&source_symbol, span),
                        b::name(&source_symbol, span),
                    ],
                    span,
                );
                guard = b::binary(r::BinOpKind::And, guard, check, span);
            }
            attempt = b::expr(
                r::ExprKind::If(
                    guard,
                    b::block(vec![expression_statement(attempt, span)], span),
                    Some(b::name("None", span)),
                ),
                span,
            );
        }
        self.native_integer_functions.extend(callees);
        let success = b::block_expr(
            vec![
                records::boundary_event(true, 1, span),
                b::stmt(
                    b::call(
                        &path("trace_native_region"),
                        vec![b::lit_str(&scope.qualname, span)],
                        span,
                    ),
                    span,
                ),
            ],
            Some(b::call(
                &path("Value::from"),
                vec![b::name("integer_region_result", span)],
                span,
            )),
            span,
        );
        Ok(b::expr(
            r::ExprKind::Match(
                attempt,
                vec![
                    protected::arm(
                        protected::variant("Some", Some("integer_region_result"), span),
                        success,
                        span,
                    ),
                    protected::arm(
                        protected::variant("None", None, span),
                        b::block_expr(
                            vec![records::boundary_event(false, 0, span)],
                            Some(fallback),
                            span,
                        ),
                        span,
                    ),
                ]
                .into(),
                r::MatchKind::Prefix,
            ),
            span,
        ))
    }

    fn semantic_projection(&self, expression: &p::Expr, scope: &Scope) -> Option<Box<r::Expr>> {
        use crate::semantic_ir::projection::{self, Read};
        let fields = projection::analyze(expression, |name| scope.local_slot(&scope.mangle(name)))?;
        let span = self.span(expression);
        let entries = fields
            .into_iter()
            .map(|(key, read)| {
                let value = match read {
                    Read::Local { slot, fields } => {
                        let fields = fields
                            .into_iter()
                            .map(|name| b::lit_str(name, span))
                            .collect::<Vec<_>>();
                        b::call(
                            &path("ProjectionRead::Local"),
                            vec![
                                frames::unsigned(slot, span),
                                b::borrow(b::expr(r::ExprKind::Array(fields.into()), span), span),
                            ],
                            span,
                        )
                    }
                    Read::Text(text) => b::call(
                        &path("ProjectionRead::Text"),
                        vec![b::lit_str(text, span)],
                        span,
                    ),
                    Read::Bool(boolean) => b::call(
                        &path("ProjectionRead::Bool"),
                        vec![b::lit_bool(boolean, span)],
                        span,
                    ),
                    Read::None => b::name(&path("ProjectionRead::None"), span),
                };
                b::expr(
                    r::ExprKind::Tup(vec![b::lit_str(key, span), value].into()),
                    span,
                )
            })
            .collect::<Vec<_>>();
        Some(b::method(
            b::name("heap", span),
            "source_project_record",
            vec![
                b::name("locals", span),
                b::borrow(b::expr(r::ExprKind::Array(entries.into()), span), span),
            ],
            span,
        ))
    }

    pub(super) fn emit_native_integer_functions(&mut self, items: &mut Vec<Box<r::Item>>) {
        items.append(&mut self.native_integer_regions);
        let names = std::mem::take(&mut self.native_integer_functions);
        let span = self.full_span();
        for name in names {
            let function = self
                .semantic_functions
                .function(&name)
                .expect("closed call target");
            items.push(self.integer_function(
                &self.symbol("integer_kernel", function.offset),
                &function.region,
                function.parameters.iter().map(String::as_str),
                false,
                span,
            ));
        }
    }

    fn integer_function<'a>(
        &self,
        symbol: &str,
        region: &Region,
        inputs: impl Iterator<Item = &'a str>,
        guarded: bool,
        span: Span,
    ) -> Box<r::Item> {
        let i64_type = || b::ty_path("i64", vec![], span);
        let optional_type = || b::ty_path("Option", vec![i64_type()], span);
        let mut names = BTreeMap::new();
        let parameters: Vec<_> = inputs
            .enumerate()
            .map(|(index, name)| {
                let parameter = format!("ir_input_{index}");
                names.insert(name, parameter.clone());
                (
                    parameter,
                    if guarded { optional_type() } else { i64_type() },
                )
            })
            .collect();
        let mut body = Vec::new();
        if guarded {
            for (name, _) in &parameters {
                body.push(b::binding(
                    name,
                    None,
                    Some(b::try_expr(b::name(name, span), span)),
                    span,
                ));
            }
        }
        let computation = native::lower(region, span, |instruction| -> Result<_, Infallible> {
            Ok(match &instruction.operation {
                Operation::ReadLocal(name) => b::name(&names[name.as_str()], span),
                Operation::Integer(number) => b::lit_int(*number, span),
                Operation::IntegerBinary(operator, left, right) => b::try_expr(
                    native::checked_integer(*operator, *left, *right, span),
                    span,
                ),
                Operation::ResolveCallee(_) => b::unit(span),
                Operation::Call(target, arguments) => {
                    let function = self
                        .semantic_functions
                        .function(region.callee(*target))
                        .expect("closed call target");
                    b::try_expr(
                        b::call(
                            &self.symbol("integer_kernel", function.offset),
                            arguments
                                .iter()
                                .map(|arg| native::value(*arg, span))
                                .collect(),
                            span,
                        ),
                        span,
                    )
                }
                    Operation::ReadField(_) | Operation::StoreField(..)
                    | Operation::CallProjection(..) | Operation::ReadProjection(..) => {
                    unreachable!("integer-only region")
                }
            })
        })
        .expect("integer emission is infallible after admission");
        body.push(expression_statement(
            b::call("Some", vec![computation], span),
            span,
        ));
        b::function(
            symbol,
            parameters,
            optional_type(),
            b::block(body, span),
            span,
        )
    }
}

fn expression_statement(value: Box<r::Expr>, span: Span) -> r::Stmt {
    r::Stmt {
        id: r::DUMMY_NODE_ID,
        span,
        kind: r::StmtKind::Expr(value),
    }
}
