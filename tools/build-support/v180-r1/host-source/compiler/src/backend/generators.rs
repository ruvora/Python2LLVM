use super::{Lowering, Span, Type, b, p, r};
use std::collections::BTreeSet;

impl Lowering<'_> {
    pub(super) fn exception_payload_expression(
        &mut self,
        expression: &p::Expr,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Attribute(attribute) = expression else {
            return Ok(None);
        };
        let receiver_type = self.kind(&attribute.value)?;
        if !receiver_type.is_exception() {
            return Ok(None);
        }
        let field = attribute.attr.as_str();
        if let Type::ExceptionClass(owner) = &receiver_type {
            let info = &self.program.exception_classes[owner];
            if info.fields.contains_key(field) || info.properties.contains_key(field) {
                return Ok(None);
            }
        }
        if !matches!(
            field,
            "args"
                | "value"
                | "name"
                | "obj"
                | "path"
                | "name_from"
                | "msg"
                | "errno"
                | "strerror"
                | "filename"
                | "filename2"
                | "winerror"
                | "characters_written"
                | "encoding"
                | "object"
                | "start"
                | "end"
                | "reason"
        ) {
            return Ok(None);
        }
        let receiver = self.expression(&attribute.value)?;
        let target = self.kind(expression)?;
        self.exception_payload_attribute(receiver, field, target, self.span(expression))
    }
    pub(super) fn exception_payload_attribute(
        &mut self,
        receiver: Box<r::Expr>,
        field: &str,
        target: Type,
        span: Span,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let arguments = field == "args";
        let metadata = field != "args" && field != "value";
        let name = self.temporary();
        let empty = BTreeSet::new();
        let pool = if arguments {
            &self.program.exception_argument_types
        } else if metadata {
            self.program
                .exception_attribute_types
                .get(field)
                .unwrap_or(&empty)
        } else {
            &self.program.exception_payload_types
        };
        let mut sources = BTreeSet::from([Type::None]);
        sources.extend(pool.iter().flat_map(|ty| match ty {
            Type::Union(items) => items.clone(),
            other => vec![other.clone()],
        }));
        sources.extend(
            self.program
                .generator_functions
                .values()
                .map(|(_, _, result)| result.clone()),
        );
        if arguments {
            sources.insert(Type::Str);
        }
        let missing = || {
            b::try_expr(
                if metadata {
                    b::call(
                        "pyrustc_runtime::missing_exception_field",
                        vec![b::lit_str(field, span)],
                        span,
                    )
                } else {
                    b::call("pyrustc_runtime::missing_exception_value", vec![], span)
                },
                span,
            )
        };
        let mut selected = missing();
        let index = "py_exception_argument_index";
        let element = if let Type::TupleVar(item) = &target {
            item.as_ref()
        } else {
            &target
        };
        for source in sources.iter().rev() {
            let native = self.native_type(source, span)?;
            let method_args = if metadata {
                vec![b::lit_str(field, span)]
            } else if arguments {
                vec![b::name(index, span)]
            } else {
                vec![]
            };
            let condition = generic_payload_method(
                b::name(&name, span),
                if metadata {
                    "attribute_is"
                } else if arguments {
                    "argument_is"
                } else {
                    "payload_is"
                },
                native.clone(),
                method_args.clone(),
                span,
            );
            let value = b::try_expr(
                generic_payload_method(
                    b::name(&name, span),
                    if metadata {
                        "attribute_as"
                    } else if arguments {
                        "argument_as"
                    } else {
                        "payload_as"
                    },
                    native,
                    method_args,
                    span,
                ),
                span,
            );
            let condition = match source {
                Type::ExceptionClass(class) => b::binary(
                    r::BinOpKind::And,
                    condition,
                    b::method(
                        value.clone(),
                        "matches",
                        vec![b::lit_str(class, span)],
                        span,
                    ),
                    span,
                ),
                Type::ClassObject(class) => b::binary(
                    r::BinOpKind::And,
                    condition,
                    self.class_object_variant_test(value.clone(), class, span)?,
                    span,
                ),
                _ => condition,
            };
            if !element.accepts(source) && !matches!(source, Type::Union(_)) {
                continue;
            }
            let value = self.coerce(value, source, element, span)?;
            selected = b::expr(
                r::ExprKind::If(
                    condition,
                    b::block(
                        vec![r::Stmt {
                            id: r::DUMMY_NODE_ID,
                            kind: r::StmtKind::Expr(value),
                            span,
                        }],
                        span,
                    ),
                    Some(selected),
                ),
                span,
            );
        }
        if arguments {
            let values = "py_exception_argument_values";
            let iter = b::expr(
                r::ExprKind::Range(
                    Some(b::lit_int(0, span)),
                    Some(b::method(
                        b::name(&name, span),
                        "argument_count",
                        vec![],
                        span,
                    )),
                    r::RangeLimits::HalfOpen,
                ),
                span,
            );
            let body = vec![b::stmt(
                b::method(b::name(values, span), "push", vec![selected], span),
                span,
            )];
            let statements = vec![
                b::binding(&name, None, Some(receiver), span),
                b::stmt(
                    b::try_expr(
                        b::method(b::name(&name, span), "ensure_current", vec![], span),
                        span,
                    ),
                    span,
                ),
                b::binding(
                    values,
                    Some(b::ty_path(
                        "Vec",
                        vec![self.native_type(element, span)?],
                        span,
                    )),
                    Some(b::call("Vec::new", vec![], span)),
                    span,
                ),
                b::stmt(
                    b::expr(
                        r::ExprKind::ForLoop(Box::new(r::ForLoop {
                            pat: b::pattern(index, false, span),
                            iter,
                            body: b::block(body, span),
                            label: None,
                            kind: r::ForLoopKind::For,
                        })),
                        span,
                    ),
                    span,
                ),
            ];
            return Ok(Some(b::block_expr(
                statements,
                Some(b::method(
                    b::name(&name, span),
                    "arguments_tuple",
                    vec![b::name(values, span)],
                    span,
                )),
                span,
            )));
        }
        if metadata {
            return Ok(Some(b::block_expr(
                vec![
                    b::binding(&name, None, Some(receiver), span),
                    b::stmt(
                        b::try_expr(
                            b::method(b::name(&name, span), "ensure_current", vec![], span),
                            span,
                        ),
                        span,
                    ),
                ],
                Some(selected),
                span,
            )));
        }
        let is_stop = b::method(
            b::name(&name, span),
            "matches",
            vec![b::lit_str("StopIteration", span)],
            span,
        );
        let selected = b::expr(
            r::ExprKind::If(
                is_stop,
                b::block(
                    vec![r::Stmt {
                        id: r::DUMMY_NODE_ID,
                        kind: r::StmtKind::Expr(selected),
                        span,
                    }],
                    span,
                ),
                Some(missing()),
            ),
            span,
        );
        Ok(Some(b::block_expr(
            vec![
                b::binding(&name, None, Some(receiver), span),
                b::stmt(
                    b::try_expr(
                        b::method(b::name(&name, span), "ensure_current", vec![], span),
                        span,
                    ),
                    span,
                ),
            ],
            Some(selected),
            span,
        )))
    }

    pub(super) fn wrap_generator_body(
        &self,
        body: Vec<r::Stmt>,
        _yield_type: &Type,
        send_type: &Type,
        return_type: &Type,
        span: Span,
    ) -> Result<Vec<r::Stmt>, String> {
        let (mut graph_prefix, body, graph_trace) = self.suspended_graph_body(body, span)?;
        let capture = b::binding(
            "py_ctx",
            Some(self.context_type(span)?),
            Some(self.suspended_context(span)),
            span,
        );
        let parameter = r::Param {
            attrs: Default::default(),
            ty: b::ty_path(
                "pyrustc_runtime::ResumeArg",
                vec![self.native_type(send_type, span)?],
                span,
            ),
            pat: b::pattern("_py_generator_initial", false, span),
            id: r::DUMMY_NODE_ID,
            span,
            is_placeholder: false,
            has_const_keyword: false,
        };
        let mut closure = b::expr(
            r::ExprKind::Closure(Box::new(r::Closure {
                binder: r::ClosureBinder::NotPresent,
                capture_clause: r::CaptureBy::Value { move_kw: span },
                constness: r::Const::No,
                coroutine_marker: None,
                movability: r::Movability::Movable,
                fn_decl: Box::new(r::FnDecl {
                    inputs: vec![parameter].into(),
                    output: r::FnRetTy::Ty(self.result_type(return_type, span)?),
                }),
                body: b::block_expr(body, None, span),
                fn_decl_span: span,
                fn_arg_span: span,
            })),
            span,
        );
        closure.attrs.push(rustc_ast::attr::mk_attr_word(
            self.attr_id_generator,
            r::AttrStyle::Outer,
            rustc_span::Symbol::intern("coroutine"),
            span,
        ));
        let encoder = if return_type.is_thread_safe_in(&self.program.classes) {
            "pyrustc_runtime::stop_iteration_send"
        } else {
            "pyrustc_runtime::stop_iteration_local"
        };
        let generator = b::call(
            "pyrustc_runtime::Generator::new_with_encoder",
            vec![closure, b::name(encoder, span)],
            span,
        );
        let generator = if let Some(probe) = graph_trace {
            self.attach_graph_probe(generator, &probe, span)?
        } else {
            generator
        };
        graph_prefix.extend(vec![
            capture,
            r::Stmt {
                id: r::DUMMY_NODE_ID,
                kind: r::StmtKind::Expr(b::call("Ok", vec![generator], span)),
                span,
            },
        ]);
        Ok(graph_prefix)
    }

    pub(super) fn yield_expression(
        &mut self,
        yielded: &p::ExprYield,
        discard: bool,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(yielded);
        let (yield_type, send_type, _) = self
            .generator_types
            .clone()
            .ok_or_else(|| self.error(yielded, "yield has no enclosing generator type"))?;
        let value = if let Some(value) = &yielded.value {
            let lowered = self.expression(value)?;
            self.coerce(lowered, &self.kind(value)?, &yield_type, span)?
        } else {
            self.coerce(b::unit(span), &Type::None, &yield_type, span)?
        };
        let name = self.temporary();
        let mut statements = vec![b::binding(
            &name,
            Some(self.native_type(&yield_type, span)?),
            Some(value),
            span,
        )];
        statements.extend(self.suspension_checks(span));
        let suspended = yield_value(b::name(&name, span), span);
        if discard {
            return Ok(b::block_expr(
                statements,
                Some(b::try_expr(
                    b::call("pyrustc_runtime::resume_discard", vec![suspended], span),
                    span,
                )),
                span,
            ));
        }
        let received = b::try_expr(
            b::call("pyrustc_runtime::resume_value", vec![suspended], span),
            span,
        );
        if send_type.accepts(&Type::None) {
            let none = self.coerce(b::unit(span), &Type::None, &send_type, span)?;
            Ok(b::block_expr(
                statements,
                Some(b::method(received, "unwrap_or", vec![none], span)),
                span,
            ))
        } else {
            Ok(b::block_expr(
                statements,
                Some(b::try_expr(
                    b::call("pyrustc_runtime::require_send", vec![received], span),
                    span,
                )),
                span,
            ))
        }
    }

    pub(super) fn yield_from_expression(
        &mut self,
        yielded: &p::ExprYieldFrom,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(yielded);
        let (outer_yield, outer_send, _) = self
            .generator_types
            .clone()
            .ok_or_else(|| self.error(yielded, "yield from has no enclosing generator type"))?;
        let delegated_type = self.kind(&yielded.value)?;
        let (delegate, inner_yield, inner_send, inner_return, regular_iterator) =
            if let Type::Generator(item, sent, returned) = delegated_type {
                (
                    self.expression(&yielded.value)?,
                    *item,
                    *sent,
                    *returned,
                    false,
                )
            } else {
                let item = delegated_type
                    .iterable_element()
                    .ok_or_else(|| self.error(yielded, "yield from requires an iterable"))?;
                (
                    self.iterator_generator(&yielded.value)?,
                    item,
                    Type::None,
                    Type::None,
                    true,
                )
            };
        let name = self.temporary();
        let input = self.temporary();
        let value = self.temporary();
        let returned = self.temporary();
        let returned_value = self.temporary();
        let result_type = self.kind(&p::Expr::YieldFrom(yielded.clone()))?;
        let mut statements = vec![
            b::binding(&name, None, Some(delegate), span),
            b::binding(
                &input,
                Some(b::ty_path(
                    "pyrustc_runtime::ResumeArg",
                    vec![self.native_type(&outer_send, span)?],
                    span,
                )),
                Some(b::name("pyrustc_runtime::ResumeArg::Next", span)),
                span,
            ),
        ];
        if let Some(graph) = &self.capture_graph {
            let key = (u32::from(yielded.range.start()) as i64) * 8 + 2;
            let probe = b::method(b::name(&name, span), "weak_graph_probe", vec![], span);
            statements.push(b::stmt(
                b::method(
                    b::name(graph, span),
                    "register_probe",
                    vec![b::lit_int(key, span), probe],
                    span,
                ),
                span,
            ));
        }
        let argument = if regular_iterator {
            b::try_expr(
                b::call(
                    "pyrustc_runtime::delegate_iter_input",
                    vec![b::name(&input, span)],
                    span,
                ),
                span,
            )
        } else if inner_send != outer_send {
            b::try_expr(
                b::call(
                    "pyrustc_runtime::resume_without_send",
                    vec![b::name(&input, span)],
                    span,
                ),
                span,
            )
        } else {
            b::name(&input, span)
        };
        let step = b::try_expr(
            b::method(
                b::name(&name, span),
                "delegate_optional",
                vec![argument],
                span,
            ),
            span,
        );
        let item = self.coerce(b::name(&value, span), &inner_yield, &outer_yield, span)?;
        let item_name = self.temporary();
        let mut checks = vec![b::binding(
            &item_name,
            Some(self.native_type(&outer_yield, span)?),
            Some(item),
            span,
        )];
        checks.extend(self.suspension_checks(span));
        let suspended = b::block_expr(
            checks,
            Some(b::assign(
                b::name(&input, span),
                yield_value(b::name(&item_name, span), span),
                span,
            )),
            span,
        );
        let some = self.coerce(
            b::name(&returned_value, span),
            &inner_return,
            &result_type,
            span,
        )?;
        let none = if result_type.accepts(&Type::None) {
            self.coerce(b::unit(span), &Type::None, &result_type, span)?
        } else {
            b::try_expr(
                b::call("pyrustc_runtime::fresh_delegate_exhausted", vec![], span),
                span,
            )
        };
        let completion = match_value(
            b::name(&returned, span),
            vec![
                arm(variant("Some", &returned_value, span), some, span),
                arm(path_pattern("None", span), none, span),
            ],
            span,
        );
        let finished = b::expr(r::ExprKind::Break(None, Some(completion)), span);
        let matched = match_value(
            step,
            vec![
                arm(
                    variant("pyrustc_runtime::GeneratorStep::Yielded", &value, span),
                    suspended,
                    span,
                ),
                arm(
                    variant("pyrustc_runtime::GeneratorStep::Complete", &returned, span),
                    finished,
                    span,
                ),
            ],
            span,
        );
        let loop_body = b::block(vec![b::stmt(matched, span)], span);
        let repeated = b::expr(r::ExprKind::Loop(loop_body, None, span), span);
        Ok(b::block_expr(statements, Some(repeated), span))
    }

    pub(super) fn generator_call(
        &mut self,
        call: &p::ExprCall,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Name(function) = &*call.func else {
            return Ok(None);
        };
        if !matches!(function.id.as_str(), "next" | "iter") {
            return Ok(None);
        }
        if self.variables.contains_key(function.id.as_str())
            || self.program.globals.contains_key(function.id.as_str())
            || self.program.functions.contains_key(function.id.as_str())
            || self.program.classes.contains_key(function.id.as_str())
        {
            return Ok(None);
        }
        let span = self.span(call);
        let Some(argument) = call.args.first() else {
            return Err(self.error(call, "iterator builtin requires an argument"));
        };
        let source_type = self.kind(argument)?;
        if function.id.as_str() == "iter" {
            let value = if matches!(source_type, Type::Generator(..)) {
                self.expression(argument)?
            } else {
                self.iterator_generator(argument)?
            };
            return Ok(Some(value));
        }
        let Type::Generator(item, _, _) = source_type.clone() else {
            return Err(self.error(call, "next requires a generator or iterator"));
        };
        let value = self.expression(argument)?;
        if call.args.len() == 1 {
            return Ok(Some(b::try_expr(
                b::method(value, "next", vec![], span),
                span,
            )));
        }
        let default = &call.args[1];
        let default_value = self.expression(default)?;
        let name = self.temporary();
        let default_name = self.temporary();
        let yielded_name = self.temporary();
        let result_type = self.kind(&p::Expr::Call(call.clone()))?;
        let mut statements = self.traced_binding(&name, None, value, &source_type, span)?;
        statements.extend(self.traced_binding(
            &default_name,
            None,
            default_value,
            &self.kind(default)?,
            span,
        )?);
        let next = b::try_expr(
            b::method(b::name(&name, span), "next_optional", vec![], span),
            span,
        );
        let yielded = self.coerce(b::name(&yielded_name, span), &item, &result_type, span)?;
        let default = self.coerce(
            b::name(&default_name, span),
            &self.kind(default)?,
            &result_type,
            span,
        )?;
        let selected = match_value(
            next,
            vec![
                arm(variant("Some", &yielded_name, span), yielded, span),
                arm(path_pattern("None", span), default, span),
            ],
            span,
        );
        Ok(Some(b::block_expr(statements, Some(selected), span)))
    }

    fn iterator_generator(&mut self, source: &p::Expr) -> Result<Box<r::Expr>, String> {
        let span = self.span(source);
        let ty = self.kind(source)?;
        let value = self.expression(source)?;
        let name = self.temporary();
        let iterator = self.call_iterator(
            b::method(b::name(&name, span), "clone", vec![], span),
            &ty,
            span,
        )?;
        let generator = b::call(
            "pyrustc_runtime::generator_from_iterator_with_owner",
            vec![iterator, b::name(&name, span)],
            span,
        );
        Ok(b::block_expr(
            vec![b::binding(
                &name,
                Some(self.native_type(&ty, span)?),
                Some(value),
                span,
            )],
            Some(generator),
            span,
        ))
    }

    pub(super) fn generator_method_call(
        &mut self,
        call: &p::ExprCall,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Attribute(attribute) = &*call.func else {
            return Ok(None);
        };
        let receiver_type = self.kind(&attribute.value)?;
        let Type::Generator(_, send_type, _) = receiver_type.clone() else {
            return Ok(None);
        };
        let span = self.span(call);
        let receiver = self.expression(&attribute.value)?;
        let name = self.temporary();
        let mut statements = self.traced_binding(&name, None, receiver, &receiver_type, span)?;
        let mut arguments = Vec::new();
        for argument in &call.args {
            let value = self.expression(argument)?;
            let temporary = self.temporary();
            statements.extend(self.traced_binding(
                &temporary,
                None,
                value,
                &self.kind(argument)?,
                span,
            )?);
            arguments.push(b::name(&temporary, span));
        }
        let method = attribute.attr.as_str();
        let result = match method {
            "__iter__" => b::name(&name, span),
            "__next__" => b::try_expr(b::method(b::name(&name, span), "next", vec![], span), span),
            "send" => {
                let argument = call.args.first().ok_or("send requires one argument")?;
                let source = self.kind(argument)?;
                let value = arguments.pop().ok_or("send argument is missing")?;
                if source == Type::None {
                    b::try_expr(
                        b::method(b::name(&name, span), "send_none", vec![], span),
                        span,
                    )
                } else if source.accepts(&Type::None) {
                    let test = self.variant_test(value.clone(), &source, &Type::None, span)?;
                    let sent = self.coerce(value, &source, &send_type, span)?;
                    let none = b::try_expr(
                        b::method(b::name(&name, span), "send_none", vec![], span),
                        span,
                    );
                    let sent = b::try_expr(
                        b::method(b::name(&name, span), "send", vec![sent], span),
                        span,
                    );
                    b::expr(
                        r::ExprKind::If(
                            test,
                            b::block(
                                vec![r::Stmt {
                                    id: r::DUMMY_NODE_ID,
                                    kind: r::StmtKind::Expr(none),
                                    span,
                                }],
                                span,
                            ),
                            Some(sent),
                        ),
                        span,
                    )
                } else {
                    let sent = self.coerce(value, &source, &send_type, span)?;
                    b::try_expr(
                        b::method(b::name(&name, span), "send", vec![sent], span),
                        span,
                    )
                }
            }
            "throw" => {
                if call
                    .args
                    .first()
                    .is_some_and(|value| self.kind(value).is_ok_and(|ty| ty == Type::ErrorType))
                {
                    let value = arguments.pop().ok_or("throw exception type is missing")?;
                    arguments.push(b::call(
                        "pyrustc_runtime::PyError::new",
                        vec![b::method(value, "kind", vec![], span), b::lit_str("", span)],
                        span,
                    ));
                }
                b::try_expr(
                    b::method(b::name(&name, span), method, arguments, span),
                    span,
                )
            }
            "close" => b::try_expr(
                b::method(b::name(&name, span), method, arguments, span),
                span,
            ),
            _ => return Err(self.error(call, "generator method has no native lowering")),
        };
        Ok(Some(b::block_expr(statements, Some(result), span)))
    }
}

fn generic_payload_method(
    receiver: Box<r::Expr>,
    method: &str,
    ty: Box<r::Ty>,
    args: Vec<Box<r::Expr>>,
    span: Span,
) -> Box<r::Expr> {
    let mut call = b::method(receiver, method, args, span);
    if let r::ExprKind::MethodCall(method) = &mut call.kind {
        method.seg.args = Some(Box::new(r::GenericArgs::AngleBracketed(
            r::AngleBracketedArgs {
                span,
                args: vec![r::AngleBracketedArg::Arg(r::GenericArg::Type(ty))].into(),
            },
        )));
    }
    call
}

fn yield_value(value: Box<r::Expr>, span: Span) -> Box<r::Expr> {
    let value = b::call("Ok", vec![value], span);
    b::expr(r::ExprKind::Yield(r::YieldKind::Prefix(Some(value))), span)
}

fn path_pattern(path: &str, span: Span) -> Box<r::Pat> {
    Box::new(r::Pat {
        id: r::DUMMY_NODE_ID,
        kind: r::PatKind::Path(None, b::path(path, span)),
        span,
    })
}

fn variant(path: &str, name: &str, span: Span) -> Box<r::Pat> {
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

fn arm(pat: Box<r::Pat>, body: Box<r::Expr>, span: Span) -> r::Arm {
    r::Arm {
        attrs: Default::default(),
        pat,
        guard: None,
        body: Some(body),
        span,
        id: r::DUMMY_NODE_ID,
        is_placeholder: false,
    }
}

fn match_value(value: Box<r::Expr>, arms: Vec<r::Arm>, span: Span) -> Box<r::Expr> {
    b::expr(
        r::ExprKind::Match(value, arms.into(), r::MatchKind::Prefix),
        span,
    )
}
