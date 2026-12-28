use super::{Lowering, Span, Type, b, p, r};

impl Lowering<'_> {
    pub(super) fn awaited_native_value(
        &mut self,
        future: Box<r::Expr>,
        span: Span,
    ) -> Box<r::Expr> {
        let mut statements = Vec::new();
        let future = if let Some(graph) = self.capture_graph.clone() {
            let name = self.temporary();
            let key = (1_i64 << 61) + (self.next_temporary as i64);
            statements.push(b::binding(&name, None, Some(future), span));
            let probe = b::method(b::name(&name, span), "weak_graph_probe", vec![], span);
            statements.push(b::stmt(
                b::method(
                    b::name(&graph, span),
                    "register_probe",
                    vec![b::lit_int(key, span), probe],
                    span,
                ),
                span,
            ));
            b::name(&name, span)
        } else {
            future
        };
        statements.extend(self.suspension_checks(span));
        let future = b::call("pyrustc_runtime::cancellable", vec![future], span);
        let value = b::try_expr(b::expr(r::ExprKind::Await(future, span), span), span);
        b::block_expr(statements, Some(value), span)
    }
    pub(super) fn async_for_statement(
        &mut self,
        repeated: &p::StmtAsyncFor,
    ) -> Result<Vec<r::Stmt>, String> {
        let span = self.span(repeated);
        let Type::Class(class) = self.kind(&repeated.iter)? else {
            return Err(self.error(
                repeated,
                "async for requires a class with __aiter__ and __anext__",
            ));
        };
        let enter = &self.program.classes[&class].methods["__aiter__"];
        let Type::Class(iterator_class) = enter.signature.return_type.clone() else {
            return Err(self.error(repeated, "__aiter__ must return an async iterator instance"));
        };
        let next = &self.program.classes[&iterator_class].methods["__anext__"];
        let yielded_type = if next.is_async {
            next.signature.return_type.clone()
        } else {
            match &next.signature.return_type {
                Type::Coroutine(item) | Type::Task(item) => (**item).clone(),
                _ => return Err(self.error(repeated, "__anext__ must return an awaitable")),
            }
        };
        let source = self.expression(&repeated.iter)?;
        let iterator = self.class_protocol_call(source, &class, "__aiter__", span)?;
        let iterator_name = self.temporary();
        let item_name = self.temporary();
        let error_name = self.temporary();
        let flag = (!repeated.orelse.is_empty()).then(|| self.temporary());
        let iterator_type = self.native_type(&Type::Class(iterator_class.clone()), span)?;
        let graph = self.capture_graph.clone();
        let (iterator_type, iterator) = if graph.is_some() {
            (
                b::ty_path("pyrustc_runtime::Cell", vec![iterator_type], span),
                b::try_expr(
                    b::call(
                        "pyrustc_runtime::Cell::graph_from_value",
                        vec![iterator],
                        span,
                    ),
                    span,
                ),
            )
        } else {
            (iterator_type, iterator)
        };
        let mut output = vec![b::binding(
            &iterator_name,
            Some(iterator_type),
            Some(iterator),
            span,
        )];
        if let Some(graph) = &graph {
            let key = (u32::from(repeated.range.start()) as i64) * 8 + 3;
            output.push(b::stmt(
                b::method(
                    b::name(graph, span),
                    "register_named",
                    vec![
                        b::lit_int(key, span),
                        b::borrow(b::name(&iterator_name, span), span),
                    ],
                    span,
                ),
                span,
            ));
        }
        if let Some(flag) = &flag {
            output.push(b::binding(flag, None, Some(b::lit_bool(true, span)), span));
        }
        let next = self.class_protocol_call(
            if graph.is_some() {
                b::try_expr(
                    b::method(b::name(&iterator_name, span), "get", vec![], span),
                    span,
                )
            } else {
                b::method(b::name(&iterator_name, span), "clone", vec![], span)
            },
            &iterator_class,
            "__anext__",
            span,
        )?;
        let next_name = self.temporary();
        let mut next_body = vec![b::binding(&next_name, None, Some(next), span)];
        if let Some(graph) = &graph {
            let key = (u32::from(repeated.range.start()) as i64) * 8 + 4;
            let probe = b::method(b::name(&next_name, span), "weak_graph_probe", vec![], span);
            next_body.push(b::stmt(
                b::method(
                    b::name(graph, span),
                    "register_probe",
                    vec![b::lit_int(key, span), probe],
                    span,
                ),
                span,
            ));
        }
        next_body.extend(self.suspension_checks(span));
        let next = b::call(
            "pyrustc_runtime::cancellable",
            vec![b::name(&next_name, span)],
            span,
        );
        let awaited = b::expr(r::ExprKind::Await(next, span), span);
        next_body.push(r::Stmt {
            id: r::DUMMY_NODE_ID,
            kind: r::StmtKind::Expr(awaited),
            span,
        });
        let capture = b::expr(
            r::ExprKind::Gen(
                r::CaptureBy::Ref,
                b::block(next_body, span),
                r::CoroutineKind::Async,
                span,
            ),
            span,
        );
        let result = b::expr(r::ExprKind::Await(capture, span), span);
        self.loops.push(flag.clone());
        let item = self.coerce(
            b::name(&item_name, span),
            &yielded_type,
            &self.target_type(&repeated.target)?,
            span,
        )?;
        let mut body = vec![b::stmt(self.store(&repeated.target, item)?, span)];
        body.extend(self.statements(&repeated.body)?);
        self.loops.pop();
        let propagated = b::try_expr(b::call("Err", vec![b::name(&error_name, span)], span), span);
        let matched = b::expr(
            r::ExprKind::Match(
                result,
                vec![
                    async_arm(
                        async_variant("Ok", &item_name, span),
                        None,
                        b::block_expr(body, None, span),
                        span,
                    ),
                    async_arm(
                        async_variant("Err", &error_name, span),
                        Some(b::method(
                            b::name(&error_name, span),
                            "matches",
                            vec![b::lit_str("StopAsyncIteration", span)],
                            span,
                        )),
                        b::expr(r::ExprKind::Break(None, None), span),
                        span,
                    ),
                    async_arm(
                        async_variant("Err", &error_name, span),
                        None,
                        propagated,
                        span,
                    ),
                ]
                .into(),
                r::MatchKind::Prefix,
            ),
            span,
        );
        output.push(b::stmt(
            b::expr(
                r::ExprKind::Loop(b::block(vec![b::stmt(matched, span)], span), None, span),
                span,
            ),
            span,
        ));
        output.push(b::stmt(
            b::call("drop", vec![b::name(&iterator_name, span)], span),
            span,
        ));
        if let Some(flag) = flag {
            let body = b::block(self.statements(&repeated.orelse)?, span);
            output.push(b::stmt(
                b::expr(r::ExprKind::If(b::name(&flag, span), body, None), span),
                span,
            ));
        }
        Ok(vec![b::stmt(
            b::block_expr(output, Some(b::unit(span)), span),
            span,
        )])
    }

    pub(super) fn wrap_async_body(
        &self,
        body: Vec<r::Stmt>,
        _result: &Type,
        span: Span,
    ) -> Result<Vec<r::Stmt>, String> {
        let (mut graph_prefix, body, graph_trace) = self.suspended_graph_body(body, span)?;
        let context = self.suspended_context(span);
        let capture = b::binding(
            "py_ctx",
            Some(self.context_type(span)?),
            Some(context),
            span,
        );
        let future = b::expr(
            r::ExprKind::Gen(
                r::CaptureBy::Value { move_kw: span },
                b::block(body, span),
                r::CoroutineKind::Async,
                span,
            ),
            span,
        );
        let coroutine = b::call("pyrustc_runtime::Coroutine::new", vec![future], span);
        let coroutine = if let Some(probe) = graph_trace {
            self.attach_graph_probe(coroutine, &probe, span)?
        } else {
            coroutine
        };
        let returned = b::call("Ok", vec![coroutine], span);
        graph_prefix.extend(vec![
            capture,
            r::Stmt {
                id: r::DUMMY_NODE_ID,
                kind: r::StmtKind::Expr(returned),
                span,
            },
        ]);
        Ok(graph_prefix)
    }

    pub(super) fn await_expression(
        &mut self,
        awaited: &p::ExprAwait,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(awaited);
        let future = self.expression(&awaited.value)?;
        if let Some(graph) = self.capture_graph.clone() {
            let name = self.temporary();
            let binding = b::binding(
                &name,
                Some(self.native_type(&self.kind(&awaited.value)?, span)?),
                Some(future),
                span,
            );
            let key = (u32::from(awaited.range.start()) as i64) * 8 + 1;
            let probe = b::method(b::name(&name, span), "weak_graph_probe", vec![], span);
            let register = b::stmt(
                b::method(
                    b::name(&graph, span),
                    "register_probe",
                    vec![b::lit_int(key, span), probe],
                    span,
                ),
                span,
            );
            let future = b::call(
                "pyrustc_runtime::cancellable",
                vec![b::name(&name, span)],
                span,
            );
            let result = b::try_expr(b::expr(r::ExprKind::Await(future, span), span), span);
            let mut statements = vec![binding, register];
            statements.extend(self.suspension_checks(span));
            return Ok(b::block_expr(statements, Some(result), span));
        }
        let future = b::call("pyrustc_runtime::cancellable", vec![future], span);
        let awaited = b::expr(r::ExprKind::Await(future, span), span);
        Ok(b::try_expr(awaited, span))
    }

    pub(super) fn async_call(
        &mut self,
        call: &p::ExprCall,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Name(function) = &*call.func else {
            return Ok(None);
        };
        let Some(function) = function.id.as_str().strip_prefix("_pyrust_asyncio_") else {
            return Ok(None);
        };
        if function == "gather" {
            return self.gather_call(call).map(Some);
        }
        if !matches!(function, "run" | "create_task" | "sleep" | "yield_now") {
            return Ok(None);
        }
        let span = self.span(call);
        if !call.keywords.is_empty() {
            return Err(self.error(call, "native async functions require positional arguments"));
        }
        let mut statements = Vec::new();
        let mut arguments = Vec::new();
        for argument in &call.args {
            let value = self.expression(argument)?;
            let name = self.temporary();
            statements.extend(self.traced_binding(
                &name,
                None,
                value,
                &self.kind(argument)?,
                span,
            )?);
            arguments.push(b::name(&name, span));
        }
        let value = match function {
            "run" | "create_task" => {
                let native = if function == "run" { "run" } else { "spawn" };
                b::try_expr(
                    b::call(&format!("pyrustc_runtime::{native}"), arguments, span),
                    span,
                )
            }
            "sleep" => {
                let value = arguments.pop().ok_or("asyncio.sleep requires a duration")?;
                let ty = self.kind(&call.args[0])?;
                let value = match ty {
                    Type::Float => value,
                    Type::Int => cast(value, "f64", span),
                    Type::Bool => cast(cast(value, "i64", span), "f64", span),
                    _ => return Err(self.error(call, "asyncio.sleep requires a numeric duration")),
                };
                b::call("pyrustc_runtime::sleep", vec![value], span)
            }
            "yield_now" => b::call("pyrustc_runtime::yield_now", vec![], span),
            _ => unreachable!(),
        };
        Ok(Some(b::block_expr(statements, Some(value), span)))
    }

    fn gather_call(&mut self, call: &p::ExprCall) -> Result<Box<r::Expr>, String> {
        use rustpython_ast::Ranged;
        let span = self.span(call);
        let Type::Task(result) = self.kind(&p::Expr::Call(call.clone()))? else {
            return Err(self.error(call, "gather result must be a task"));
        };
        let Type::List(item) = *result else {
            return Err(self.error(call, "gather task must return a list"));
        };
        let mut order = call
            .args
            .iter()
            .enumerate()
            .map(|(index, value)| (u32::from(value.start()), false, index))
            .collect::<Vec<_>>();
        order.extend(
            call.keywords
                .iter()
                .enumerate()
                .map(|(index, value)| (u32::from(value.start()), true, index)),
        );
        order.sort_by_key(|entry| entry.0);
        let mut statements = Vec::new();
        let mut names = vec![String::new(); call.args.len()];
        let mut exceptions = None;
        let mut with_exceptions = false;
        for (_, keyword, index) in order {
            let expression = if keyword {
                &call.keywords[index].value
            } else {
                &call.args[index]
            };
            let value = self.expression(expression)?;
            let name = self.temporary();
            statements.extend(self.traced_binding(
                &name,
                None,
                value,
                &self.kind(expression)?,
                span,
            )?);
            if keyword {
                if !call.keywords[index]
                    .arg
                    .as_ref()
                    .is_some_and(|name| name.as_str() == "return_exceptions")
                {
                    return Err(self.error(call, "gather keyword has no lowering"));
                }
                with_exceptions = !matches!(expression,p::Expr::Constant(value) if value.value==p::Constant::Bool(false));
                exceptions = Some(name);
            } else {
                names[index] = name;
            }
        }
        let mut inputs = Vec::new();
        for (argument, name) in call.args.iter().zip(names) {
            let graph_name = self.temporary();
            statements.push(b::binding(
                &graph_name,
                None,
                Some(b::method(b::name(&name, span), "clone", vec![], span)),
                span,
            ));
            let source = match self.kind(argument)? {
                Type::Coroutine(item) | Type::Task(item) => *item,
                _ => return Err(self.error(argument, "gather requires an awaitable")),
            };
            let identity_name = self.temporary();
            statements.push(b::binding(
                &identity_name,
                None,
                Some(b::method(
                    b::name(&name, span),
                    "awaitable_identity",
                    vec![],
                    span,
                )),
                span,
            ));
            let awaited = b::try_expr(
                b::expr(
                    r::ExprKind::Await(
                        b::call(
                            "pyrustc_runtime::cancellable",
                            vec![b::name(&name, span)],
                            span,
                        ),
                        span,
                    ),
                    span,
                ),
                span,
            );
            let value = self.coerce(awaited, &source, &item, span)?;
            let body = b::block(
                vec![r::Stmt {
                    id: r::DUMMY_NODE_ID,
                    kind: r::StmtKind::Expr(b::call("Ok", vec![value], span)),
                    span,
                }],
                span,
            );
            let future = b::expr(
                r::ExprKind::Gen(
                    r::CaptureBy::Value { move_kw: span },
                    body,
                    r::CoroutineKind::Async,
                    span,
                ),
                span,
            );
            let coroutine = b::call("pyrustc_runtime::Coroutine::new", vec![future], span);
            let coroutine = self.attach_graph_probe(coroutine, &graph_name, span)?;
            inputs.push(b::call(
                "pyrustc_runtime::GatherInput::new",
                vec![b::name(&identity_name, span), coroutine],
                span,
            ));
        }
        let inputs_name = self.temporary();
        let inputs_type = b::ty_path(
            "Vec",
            vec![b::ty_path(
                "pyrustc_runtime::GatherInput",
                vec![self.native_type(&item, span)?],
                span,
            )],
            span,
        );
        let inputs = b::call(
            "Vec::from",
            vec![b::expr(r::ExprKind::Array(inputs.into()), span)],
            span,
        );
        statements.push(b::binding(
            &inputs_name,
            Some(inputs_type),
            Some(inputs),
            span,
        ));
        let mut arguments = vec![b::name(&inputs_name, span)];
        let function = if with_exceptions {
            arguments.push(
                exceptions
                    .map(|name| b::name(&name, span))
                    .unwrap_or_else(|| b::lit_bool(false, span)),
            );
            let error_name = "py_gather_error";
            let converted = self.coerce(b::name(error_name, span), &Type::Error, &item, span)?;
            let parameter = r::Param {
                attrs: Default::default(),
                ty: self.native_type(&Type::Error, span)?,
                pat: b::pattern(error_name, false, span),
                id: r::DUMMY_NODE_ID,
                span,
                is_placeholder: false,
                has_const_keyword: false,
            };
            let closure = b::expr(
                r::ExprKind::Closure(Box::new(r::Closure {
                    binder: r::ClosureBinder::NotPresent,
                    capture_clause: r::CaptureBy::Value { move_kw: span },
                    constness: r::Const::No,
                    coroutine_marker: None,
                    movability: r::Movability::Movable,
                    fn_decl: Box::new(r::FnDecl {
                        inputs: vec![parameter].into(),
                        output: r::FnRetTy::Ty(self.native_type(&item, span)?),
                    }),
                    body: converted,
                    fn_decl_span: span,
                    fn_arg_span: span,
                })),
                span,
            );
            arguments.push(closure);
            "pyrustc_runtime::gather_exceptions"
        } else {
            "pyrustc_runtime::gather"
        };
        Ok(b::block_expr(
            statements,
            Some(b::try_expr(b::call(function, arguments, span), span)),
            span,
        ))
    }

    pub(super) fn async_method_call(
        &mut self,
        call: &p::ExprCall,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Attribute(attribute) = &*call.func else {
            return Ok(None);
        };
        if !matches!(self.kind(&attribute.value)?, Type::Task(_)) {
            return Ok(None);
        }
        let span = self.span(call);
        if !call.args.is_empty() || !call.keywords.is_empty() {
            return Err(self.error(call, "task methods require no arguments"));
        }
        let receiver = self.expression(&attribute.value)?;
        let name = attribute.attr.as_str();
        let native = match name {
            "done" => "is_done",
            "cancelled" => "is_cancelled",
            "cancel" | "is_done" | "is_cancelled" | "result" | "join" => name,
            _ => return Err(self.error(call, "task method has no native lowering")),
        };
        let result = b::method(receiver, native, vec![], span);
        Ok(Some(if name == "result" {
            b::try_expr(result, span)
        } else {
            result
        }))
    }
}

fn async_variant(path: &str, name: &str, span: Span) -> Box<r::Pat> {
    Box::new(r::Pat {
        id: r::DUMMY_NODE_ID,
        kind: r::PatKind::TupleStruct(
            None,
            b::path(path, span),
            vec![*b::pattern(name, false, span)].into(),
        ),
        span,
    })
}

fn async_arm(
    pat: Box<r::Pat>,
    guard: Option<Box<r::Expr>>,
    body: Box<r::Expr>,
    span: Span,
) -> r::Arm {
    r::Arm {
        attrs: Default::default(),
        pat,
        guard: guard.map(|cond| {
            Box::new(r::Guard {
                cond: *cond,
                span_with_leading_if: span,
            })
        }),
        body: Some(body),
        span,
        id: r::DUMMY_NODE_ID,
        is_placeholder: false,
    }
}

fn cast(value: Box<r::Expr>, ty: &str, span: Span) -> Box<r::Expr> {
    b::expr(r::ExprKind::Cast(value, b::ty_path(ty, vec![], span)), span)
}
