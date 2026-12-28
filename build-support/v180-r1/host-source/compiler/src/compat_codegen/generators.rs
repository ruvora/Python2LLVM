//! Generator expressions become resumable Rust callbacks with traced lexical
//! storage. The outer iterable is evaluated once when the generator is made.
use super::*;
use rustpython_ast::Visitor;

pub(super) fn generator_function(node: &p::ExprGeneratorExp) -> p::StmtFunctionDef {
    generator_synthetic(node, false)
}
fn generator_synthetic(node: &p::ExprGeneratorExp, yielding: bool) -> p::StmtFunctionDef {
    let first = node
        .generators
        .first()
        .expect("validated generator expression");
    let mut body = if yielding {
        vec![p::Stmt::Expr(p::StmtExpr {
            range: node.elt.range(),
            value: Box::new(p::Expr::Yield(p::ExprYield {
                range: node.elt.range(),
                value: Some(node.elt.clone()),
            })),
        })]
    } else {
        vec![p::Stmt::Return(p::StmtReturn {
            range: node.elt.range(),
            value: Some(node.elt.clone()),
        })]
    };
    for generator in node.generators.iter().rev() {
        for filter in generator.ifs.iter().rev() {
            body = vec![p::Stmt::If(p::StmtIf {
                range: filter.range(),
                test: Box::new(filter.clone()),
                body,
                orelse: vec![],
            })];
        }
        let iter = if std::ptr::eq(generator, first) {
            p::Expr::Name(p::ExprName {
                range: first.iter.range(),
                id: ".0".into(),
                ctx: p::ExprContext::Load,
            })
        } else {
            generator.iter.clone()
        };
        body = vec![p::Stmt::For(p::StmtFor {
            range: if yielding {
                p::text_size::TextRange::new(generator.target.start(), node.end())
            } else {
                node.range
            },
            target: Box::new(generator.target.clone()),
            iter: Box::new(iter),
            body,
            orelse: vec![],
            type_comment: None,
        })];
    }
    p::StmtFunctionDef {
        range: node.range,
        name: "<genexpr>".into(),
        args: Box::new(p::Arguments {
            range: node.range,
            posonlyargs: vec![],
            args: vec![p::ArgWithDefault {
                range: node.range,
                def: p::Arg {
                    range: node.range,
                    arg: ".0".into(),
                    annotation: None,
                    type_comment: None,
                },
                default: None,
            }],
            vararg: None,
            kwonlyargs: vec![],
            kwarg: None,
        }),
        body,
        decorator_list: vec![],
        returns: None,
        type_comment: None,
        type_params: vec![],
    }
}

impl CompatProgram {
    pub(super) fn validate_generator_expression(
        &self,
        node: &p::ExprGeneratorExp,
    ) -> Result<(), String> {
        if node.generators.is_empty() || node.generators.iter().any(|part| part.is_async) {
            return Err(self.diagnostic(
                node,
                "asynchronous or missing generator clauses are not supported yet",
            ));
        }
        #[derive(Default)]
        struct AwaitInBody {
            found: bool,
        }
        impl Visitor for AwaitInBody {
            walk_match_cases!();
            fn visit_expr_await(&mut self, _: p::ExprAwait) {
                self.found = true;
            }
            fn visit_expr_lambda(&mut self, node: p::ExprLambda) {
                for arg in node
                    .args
                    .posonlyargs
                    .into_iter()
                    .chain(node.args.args)
                    .chain(node.args.kwonlyargs)
                {
                    if let Some(value) = arg.default {
                        self.visit_expr(*value);
                    }
                }
            }
            fn visit_keyword(&mut self, node: p::Keyword) {
                self.visit_expr(node.value);
            }
            fn visit_comprehension(&mut self, node: p::Comprehension) {
                self.visit_expr(node.iter);
                for value in node.ifs {
                    self.visit_expr(value);
                }
            }
        }
        let mut awaiting = AwaitInBody::default();
        awaiting.visit_expr((*node.elt).clone());
        for (index, part) in node.generators.iter().enumerate() {
            if index != 0 {
                awaiting.visit_expr(part.iter.clone());
            }
            for value in &part.ifs {
                awaiting.visit_expr(value.clone());
            }
        }
        if awaiting.found {
            return Err(self.diagnostic(
                node,
                "asynchronous generator expressions require native async-generator state machines",
            ));
        }
        for part in &node.generators {
            if let Some(offset) = comprehensions::iterable_assignment(&part.iter) {
                return Err(self.at(
                    offset,
                    "assignment expression cannot be used in a comprehension iterable expression",
                ));
            }
        }
        for part in &node.generators {
            self.validate_target(&part.target)?;
            self.validate_expr(&part.iter)?;
            for filter in &part.ifs {
                self.validate_expr(filter)?;
            }
        }
        self.validate_expr(&node.elt)
    }
}

impl Generator {
    pub(super) fn generator_expression(
        &mut self,
        node: &p::ExprGeneratorExp,
        parent: &Scope,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(node);
        let synthetic = generator_function(node);
        let child = self.function_scope(&synthetic, parent);
        if self.emitted_generators.insert(u32::from(node.start())) {
            // Static callbacks have their own Rust control-flow scope.
            let outer_loops = std::mem::take(&mut self.loop_stack);
            let outer_protected = std::mem::take(&mut self.protected_loop_depths);
            let item = if node.generators.len() > 1 {
                self.resumable_body(&generator_synthetic(node, true), parent, "genexpr")
            } else {
                self.generator_step(node, &child)
            };
            self.loop_stack = outer_loops;
            self.protected_loop_depths = outer_protected;
            self.pending_generators.push(item?);
            let mut nested = Vec::new();
            self.lambda_items(&synthetic.body, &child, &mut nested)?;
            self.pending_generators.extend(nested);
        }
        let mut statements = Vec::new();
        let iterable = self.expression(&node.generators[0].iter, parent)?;
        let source = self.rooted(iterable, &mut statements, span);
        let iterator = self.temporary();
        statements.push(b::binding(
            &iterator,
            None,
            Some(b::try_expr(
                b::call(
                    &path("get_iterator"),
                    vec![self.heap_ref(span), b::name(&source, span)],
                    span,
                ),
                span,
            )),
            span,
        ));
        let locals = self.temporary();
        statements.push(b::binding(
            &locals,
            None,
            Some(self.frame_locals(&child, None, span)),
            span,
        ));
        self.rooted(object(b::name(&locals, span), span), &mut statements, span);
        for name in &child.freevars {
            let cell = b::try_expr(
                b::method(
                    b::name("heap", span),
                    if parent.freevars.contains(name)
                        && if parent.class_body {
                            !parent.cellvars.contains(name)
                        } else {
                            !parent.locals.contains(name)
                        }
                    {
                        "locals_free_cell"
                    } else {
                        "locals_cell"
                    },
                    vec![
                        b::name("locals", span),
                        b::lit_str(&parent.mangle(name), span),
                    ],
                    span,
                ),
                span,
            );
            statements.push(b::stmt(
                b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "locals_bind_free_cell",
                        vec![
                            b::name(&locals, span),
                            b::lit_str(&child.mangle(name), span),
                            cell,
                        ],
                        span,
                    ),
                    span,
                ),
                span,
            ));
        }
        statements.push(b::stmt(
            b::try_expr(
                b::method(
                    b::name("heap", span),
                    "locals_set",
                    vec![
                        b::name(&locals, span),
                        b::call(&path("Value::from"), vec![b::lit_str(".0", span)], span),
                        self.guard_get(&iterator, span),
                    ],
                    span,
                ),
                span,
            ),
            span,
        ));
        let metadata = self.function_code_with_kind(&synthetic, parent, "genexpr");
        let multiple = node.generators.len() > 1;
        let offset = b::expr(
            r::ExprKind::Cast(
                b::lit_int(i64::from(u32::from(node.start())), span),
                b::ty_path("u32", vec![], span),
            ),
            span,
        );
        let mut args = vec![
            b::name(
                &self.symbol(
                    if multiple { "resume" } else { "genexpr" },
                    u32::from(node.start()),
                ),
                span,
            ),
            metadata,
            b::name("globals", span),
            b::name(&locals, span),
        ];
        if multiple {
            args.push(offset);
            args.push(b::expr(
                r::ExprKind::Cast(
                    b::lit_int(node.generators.len() as i64, span),
                    b::ty_path("usize", vec![], span),
                ),
                span,
            ));
        } else {
            args.push(self.guard_get(&iterator, span));
            args.push(offset);
        }
        let created = b::try_expr(
            b::method(
                b::name("heap", span),
                if multiple {
                    "generator_new_resumable"
                } else {
                    "generator_new"
                },
                args,
                span,
            ),
            span,
        );
        Ok(b::block_expr(statements, Some(object(created, span)), span))
    }

    fn generator_step(
        &mut self,
        node: &p::ExprGeneratorExp,
        scope: &Scope,
    ) -> Result<Box<r::Item>, String> {
        let span = self.span(node);
        let info = self.temporary();
        let expect_field = |field_name: &str, message: &str| {
            b::method(
                field(b::name(&info, span), field_name, span),
                "expect",
                vec![b::lit_str(message, span)],
                span,
            )
        };
        let mut statements = vec![
            b::binding(
                &info,
                None,
                Some(b::try_expr(
                    b::method(
                        b::name("heap", span),
                        "generator_info",
                        vec![b::name("generator", span)],
                        span,
                    ),
                    span,
                )),
                span,
            ),
            b::binding(
                "globals",
                None,
                Some(expect_field("globals", "active generator globals")),
                span,
            ),
            b::binding(
                "locals",
                None,
                Some(expect_field("locals", "active generator locals")),
                span,
            ),
            b::binding(
                "iterator",
                None,
                Some(expect_field("iterator", "active generator iterator")),
                span,
            ),
        ];
        let next = self.temporary();
        let mut body = vec![
            self.frame_line(node),
            b::binding(
                &next,
                None,
                Some(b::try_expr(
                    b::call(
                        &path("iterator_next"),
                        vec![
                            self.heap_ref(span),
                            b::borrow(b::name("iterator", span), span),
                        ],
                        span,
                    ),
                    span,
                )),
                span,
            ),
        ];
        body.push(b::stmt(
            b::expr(
                r::ExprKind::If(
                    b::method(b::name(&next, span), "is_none", vec![], span),
                    b::block(
                        vec![b::stmt(
                            b::expr(
                                r::ExprKind::Ret(Some(result(b::name("None", span), span))),
                                span,
                            ),
                            span,
                        )],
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
                    vec![b::lit_str("checked generator iterator result", span)],
                    span,
                ),
                "get",
                vec![],
                span,
            ),
            span,
        );
        body.extend(self.assign_target(&node.generators[0].target, value, scope)?);
        for filter in &node.generators[0].ifs {
            body.push(self.frame_line(filter));
            let condition = self.condition(filter, scope)?;
            body.push(b::stmt(
                b::expr(
                    r::ExprKind::If(
                        b::expr(r::ExprKind::Unary(r::UnOp::Not, condition), span),
                        b::block(
                            vec![b::stmt(b::expr(r::ExprKind::Continue(None), span), span)],
                            span,
                        ),
                        None,
                    ),
                    span,
                ),
                span,
            ));
        }
        body.push(self.frame_line(&*node.elt));
        let value = self.expression(&node.elt, scope)?;
        body.push(b::stmt(
            b::expr(
                r::ExprKind::Ret(Some(result(b::call("Some", vec![value], span), span))),
                span,
            ),
            span,
        ));
        statements.push(r::Stmt {
            id: r::DUMMY_NODE_ID,
            span,
            kind: r::StmtKind::Expr(b::expr(
                r::ExprKind::Loop(b::block(body, span), None, span),
                span,
            )),
        });
        let heap_type = Box::new(r::Ty {
            id: r::DUMMY_NODE_ID,
            kind: r::TyKind::Ref(
                None,
                b::ty_path(&path("Heap"), vec![], span),
                r::Mutability::Mut,
            ),
            span,
        });
        Ok(b::function(
            &self.symbol("genexpr", u32::from(node.start())),
            vec![
                ("heap".into(), heap_type),
                (
                    "generator".into(),
                    b::ty_path(&path("ObjectHandle"), vec![], span),
                ),
            ],
            b::ty_path(
                &path("RuntimeResult"),
                vec![b::ty_path(
                    "Option",
                    vec![b::ty_path(&path("Value"), vec![], span)],
                    span,
                )],
                span,
            ),
            b::block(statements, span),
            span,
        ))
    }
}
