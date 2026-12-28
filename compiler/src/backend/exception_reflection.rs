use super::{Lowering, Span, Type, b, p, r};
use std::collections::BTreeSet;

const METADATA: &[&str] = &[
    "name",
    "obj",
    "path",
    "name_from",
    "msg",
    "errno",
    "strerror",
    "filename",
    "filename2",
    "winerror",
    "characters_written",
    "encoding",
    "object",
    "start",
    "end",
    "reason",
];
impl Lowering<'_> {
    pub(super) fn exception_reflection_call(
        &mut self,
        call: &p::ExprCall,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Name(function) = &*call.func else {
            return Ok(None);
        };
        let builtin = function.id.as_str();
        if !matches!(builtin, "getattr" | "hasattr" | "setattr")
            || self.variables.contains_key(builtin)
            || self.program.globals.contains_key(builtin)
            || self.program.functions.contains_key(builtin)
        {
            return Ok(None);
        }
        let Some(argument) = call.args.first() else {
            return Ok(None);
        };
        let receiver_type = self.kind(argument)?;
        if !receiver_type.is_exception() {
            return Ok(None);
        }
        let span = self.span(call);
        let result_type = self.kind(&p::Expr::Call(call.clone()))?;
        let mut prefix = Vec::new();
        let mut arguments = Vec::new();
        for argument in &call.args {
            let name = self.temporary();
            let value = self.expression(argument)?;
            let ty = self.kind(argument)?;
            prefix.extend(self.traced_binding(
                &name,
                Some(self.native_type(&ty, span)?),
                value,
                &ty,
                span,
            )?);
            arguments.push((name, ty));
        }
        let receiver = &arguments[0].0;
        let name = &arguments
            .get(1)
            .ok_or("reflection attribute name missing")?
            .0;
        let source = arguments.get(2).map(|(_, ty)| ty.clone());
        let default = if builtin == "getattr" {
            arguments.get(2)
        } else {
            None
        };
        let literal = match call.args.get(1) {
            Some(p::Expr::Constant(value)) => {
                if let p::Constant::Str(value) = &value.value {
                    Some(value.as_str())
                } else {
                    None
                }
            }
            _ => None,
        };
        let mut fields = BTreeSet::from([
            "args".to_owned(),
            "value".into(),
            "message".into(),
            "__cause__".into(),
            "__context__".into(),
            "__traceback__".into(),
            "__suppress_context__".into(),
        ]);
        fields.extend(METADATA.iter().map(|name| (*name).to_owned()));
        let classes = self
            .program
            .exception_classes
            .iter()
            .filter(|(_, info)| match &receiver_type {
                Type::ExceptionClass(base) => info.mro.contains(base),
                _ => true,
            })
            .map(|(name, info)| (name.clone(), info.clone()))
            .collect::<Vec<_>>();
        for (_, info) in &classes {
            fields.extend(info.fields.keys().cloned());
            fields.extend(info.properties.keys().cloned());
            fields.extend(info.methods.keys().cloned());
        }
        if let Some(literal) = literal {
            fields = BTreeSet::from([literal.to_owned()]);
        }
        let missing = |this: &Self| {
            this.exception_reflection_missing(receiver, name, builtin, default, &result_type, span)
        };
        let mut selected = missing(self)?;
        for field in fields.iter().rev() {
            let mut operation = if builtin == "setattr" {
                self.exception_reflection_builtin_store(
                    receiver,
                    field,
                    &arguments[2].0,
                    source.as_ref().unwrap(),
                    span,
                )?
                .unwrap_or(missing(self)?)
            } else {
                let raw = self.exception_reflection_builtin_get(receiver, field, span)?;
                self.exception_reflection_read_result(
                    receiver,
                    name,
                    builtin,
                    raw,
                    default,
                    &result_type,
                    span,
                )?
            };
            for (actual, info) in classes.iter().rev() {
                let custom = if builtin == "setattr" {
                    if let Some(property) = info.properties.get(field) {
                        if let Some(setter) = &property.setter {
                            let expected = &setter
                                .signature
                                .parameters
                                .get(1)
                                .ok_or("property setter input missing")?
                                .1;
                            let value = self.checked_argument_value(
                                b::method(b::name(&arguments[2].0, span), "clone", vec![], span),
                                source.as_ref().unwrap(),
                                expected,
                                field,
                                span,
                            )?;
                            Some(self.exception_dispatch(
                                b::method(b::name(receiver, span), "clone", vec![], span),
                                actual,
                                setter,
                                &[value],
                                span,
                            )?)
                        } else {
                            Some(missing(self)?)
                        }
                    } else if let Some(expected) = info.fields.get(field) {
                        let value = self.checked_argument_value(
                            b::method(b::name(&arguments[2].0, span), "clone", vec![], span),
                            source.as_ref().unwrap(),
                            expected,
                            field,
                            span,
                        )?;
                        let slot = self.exception_field_slot(
                            b::method(b::name(receiver, span), "clone", vec![], span),
                            actual,
                            field,
                            span,
                        )?;
                        Some(b::try_expr(b::method(slot, "set", vec![value], span), span))
                    } else {
                        None
                    }
                } else {
                    let raw = if let Some(property) = info.properties.get(field) {
                        Some((
                            self.exception_dispatch(
                                b::method(b::name(receiver, span), "clone", vec![], span),
                                actual,
                                &property.getter,
                                &[],
                                span,
                            )?,
                            property.getter.signature.return_type.clone(),
                        ))
                    } else if let Some(ty) = info.fields.get(field) {
                        Some((
                            self.exception_field(
                                b::method(b::name(receiver, span), "clone", vec![], span),
                                actual,
                                field,
                                span,
                            )?,
                            ty.clone(),
                        ))
                    } else if let Some(method) = info.methods.get(field) {
                        let skip = usize::from(method.kind != crate::classes::MethodKind::Static);
                        let ty = Type::Function(
                            method.signature.parameters[skip..]
                                .iter()
                                .map(|(_, ty)| ty.clone())
                                .collect(),
                            Box::new(self.effective_function_result(
                                &format!("{}::{}", method.owner, method.name),
                                &method.signature,
                            )),
                        );
                        Some((
                            self.exception_bound_method_value(
                                b::method(b::name(receiver, span), "clone", vec![], span),
                                actual,
                                method,
                                span,
                            )?,
                            ty,
                        ))
                    } else {
                        None
                    };
                    if raw.is_some() {
                        Some(self.exception_reflection_read_result(
                            receiver,
                            name,
                            builtin,
                            raw,
                            default,
                            &result_type,
                            span,
                        )?)
                    } else {
                        None
                    }
                };
                if let Some(custom) = custom {
                    operation = conditional(
                        b::method(
                            b::name(receiver, span),
                            "is_class",
                            vec![b::lit_str(actual, span)],
                            span,
                        ),
                        custom,
                        operation,
                        span,
                    );
                }
            }
            if literal.is_some() {
                selected = operation;
            } else {
                selected = conditional(
                    b::binary(
                        r::BinOpKind::Eq,
                        b::name(name, span),
                        b::lit_str(field, span),
                        span,
                    ),
                    operation,
                    selected,
                    span,
                );
            }
        }
        let selected = b::block_expr(
            vec![b::stmt(
                b::try_expr(
                    b::method(b::name(receiver, span), "ensure_current", vec![], span),
                    span,
                ),
                span,
            )],
            Some(selected),
            span,
        );
        let result = self.exception_reflection_capture(selected, &result_type, span)?;
        let result = b::call(
            "pyrustc_runtime::attribute_context_send",
            vec![
                result,
                b::borrow(b::name(receiver, span), span),
                b::borrow(b::name(name, span), span),
            ],
            span,
        );
        let offset = self.program.source_offset(call.range.start().into());
        let location = self
            .program
            .source_map
            .as_ref()
            .and_then(|map| map.resolve(offset));
        let (filename, line) = location
            .map(|location| (location.filename, location.line))
            .unwrap_or_else(|| {
                (
                    self.program.filename.clone(),
                    self.program.source[..offset as usize]
                        .bytes()
                        .filter(|byte| *byte == b'\n')
                        .count()
                        + 1,
                )
            });
        let result = b::try_expr(
            b::call(
                "pyrustc_runtime::at_source",
                vec![
                    result,
                    b::lit_str(&filename, span),
                    b::lit_int(line as i64, span),
                    b::lit_str(builtin, span),
                ],
                span,
            ),
            span,
        );
        Ok(Some(b::block_expr(prefix, Some(result), span)))
    }

    fn exception_reflection_capture(
        &self,
        value: Box<r::Expr>,
        ty: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let closure = b::expr(
            r::ExprKind::Closure(Box::new(r::Closure {
                binder: r::ClosureBinder::NotPresent,
                capture_clause: r::CaptureBy::Ref,
                constness: r::Const::No,
                coroutine_marker: None,
                movability: r::Movability::Movable,
                fn_decl: Box::new(r::FnDecl {
                    inputs: Default::default(),
                    output: r::FnRetTy::Ty(self.result_type(ty, span)?),
                }),
                body: b::block_expr(vec![], Some(b::call("Ok", vec![value], span)), span),
                fn_decl_span: span,
                fn_arg_span: span,
            })),
            span,
        );
        Ok(b::expr(
            r::ExprKind::Call(closure, Default::default()),
            span,
        ))
    }
    fn exception_reflection_builtin_type(&self, field: &str) -> Option<Type> {
        Some(match field {
            "args" => Type::TupleVar(Box::new(Type::union(
                self.program
                    .exception_argument_types
                    .iter()
                    .cloned()
                    .chain(
                        self.program
                            .generator_functions
                            .values()
                            .map(|(_, _, result)| result.clone()),
                    )
                    .chain([Type::Str]),
            ))),
            "value" => Type::union(
                self.program
                    .exception_payload_types
                    .iter()
                    .cloned()
                    .chain(
                        self.program
                            .generator_functions
                            .values()
                            .map(|(_, _, result)| result.clone()),
                    )
                    .chain([Type::None]),
            ),
            "message" => Type::Str,
            "__cause__" | "__context__" => Type::union([Type::None, Type::Error]),
            "__traceback__" => Type::union([Type::None, Type::Traceback]),
            "__suppress_context__" => Type::Bool,
            field if METADATA.contains(&field) => Type::union(
                self.program
                    .exception_attribute_types
                    .get(field)
                    .into_iter()
                    .flatten()
                    .cloned()
                    .chain([Type::None]),
            ),
            _ => return None,
        })
    }
    fn exception_reflection_builtin_get(
        &mut self,
        receiver: &str,
        field: &str,
        span: Span,
    ) -> Result<Option<(Box<r::Expr>, Type)>, String> {
        let Some(ty) = self.exception_reflection_builtin_type(field) else {
            return Ok(None);
        };
        let value = match field {
            "message" => b::try_expr(
                b::method(b::name(receiver, span), "message", vec![], span),
                span,
            ),
            "__suppress_context__" => {
                b::method(b::name(receiver, span), "suppress_context", vec![], span)
            }
            "__cause__" | "__context__" => b::call(
                "pyrustc_runtime::optional_union",
                vec![b::method(
                    b::name(receiver, span),
                    if field == "__cause__" {
                        "cause"
                    } else {
                        "context"
                    },
                    vec![],
                    span,
                )],
                span,
            ),
            "__traceback__" => b::call(
                "pyrustc_runtime::optional_union",
                vec![b::call(
                    "pyrustc_runtime::exception_traceback",
                    vec![b::borrow(b::name(receiver, span), span)],
                    span,
                )],
                span,
            ),
            _ => self
                .exception_payload_attribute(
                    b::method(b::name(receiver, span), "clone", vec![], span),
                    field,
                    ty.clone(),
                    span,
                )?
                .ok_or("exception payload getter is unavailable")?,
        };
        Ok(Some((value, ty)))
    }
    fn exception_reflection_read_result(
        &self,
        receiver: &str,
        name: &str,
        builtin: &str,
        raw: Option<(Box<r::Expr>, Type)>,
        default: Option<&(String, Type)>,
        result: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let (value, ty) = if let Some((value, ty)) = raw {
            if builtin == "hasattr" {
                (value, ty)
            } else {
                (self.coerce(value, &ty, result, span)?, result.clone())
            }
        } else {
            (
                b::try_expr(
                    b::call(
                        "pyrustc_runtime::missing_exception_field",
                        vec![b::borrow(b::name(name, span), span)],
                        span,
                    ),
                    span,
                ),
                if builtin == "hasattr" {
                    Type::None
                } else {
                    result.clone()
                },
            )
        };
        let captured = self.exception_reflection_capture(value, &ty, span)?;
        let contextual = b::call(
            "pyrustc_runtime::attribute_context_send",
            vec![
                captured,
                b::borrow(b::name(receiver, span), span),
                b::borrow(b::name(name, span), span),
            ],
            span,
        );
        Ok(if builtin == "hasattr" {
            b::try_expr(
                b::call(
                    "pyrustc_runtime::has_attribute_result",
                    vec![contextual],
                    span,
                ),
                span,
            )
        } else if let Some((name, ty)) = default {
            let fallback = self.coerce(
                b::method(b::name(name, span), "clone", vec![], span),
                ty,
                result,
                span,
            )?;
            b::try_expr(
                b::call(
                    "pyrustc_runtime::attribute_result_or",
                    vec![contextual, fallback],
                    span,
                ),
                span,
            )
        } else {
            b::try_expr(contextual, span)
        })
    }
    fn exception_reflection_missing(
        &self,
        receiver: &str,
        name: &str,
        builtin: &str,
        default: Option<&(String, Type)>,
        result: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        if builtin == "hasattr" {
            return Ok(b::lit_bool(false, span));
        }
        if let Some((name, ty)) = default {
            return self.coerce(
                b::method(b::name(name, span), "clone", vec![], span),
                ty,
                result,
                span,
            );
        }
        let error = b::call(
            "pyrustc_runtime::missing_exception_field",
            vec![b::borrow(b::name(name, span), span)],
            span,
        );
        Ok(b::try_expr(
            b::call(
                "pyrustc_runtime::attribute_context_send",
                vec![
                    error,
                    b::borrow(b::name(receiver, span), span),
                    b::borrow(b::name(name, span), span),
                ],
                span,
            ),
            span,
        ))
    }
    fn exception_reflection_builtin_store(
        &self,
        receiver: &str,
        field: &str,
        value: &str,
        source: &Type,
        span: Span,
    ) -> Result<Option<Box<r::Expr>>, String> {
        if field == "message" {
            return Ok(None);
        }
        if field == "args" {
            return self
                .exception_reflection_set_args(
                    receiver,
                    b::method(b::name(value, span), "clone", vec![], span),
                    source,
                    span,
                )
                .map(Some);
        }
        if matches!(
            field,
            "__cause__" | "__context__" | "__traceback__" | "__suppress_context__"
        ) {
            let target = self.exception_reflection_builtin_type(field).unwrap();
            let value = self.checked_argument_value(
                b::method(b::name(value, span), "clone", vec![], span),
                source,
                &target,
                field,
                span,
            )?;
            let value = if field == "__suppress_context__" {
                value
            } else {
                b::call("pyrustc_runtime::optional_from_union", vec![value], span)
            };
            return Ok(Some(b::try_expr(
                b::method(
                    b::name(receiver, span),
                    match field {
                        "__cause__" => "set_cause",
                        "__context__" => "set_context",
                        "__traceback__" => "set_traceback",
                        _ => "set_suppress_context",
                    },
                    vec![value],
                    span,
                ),
                span,
            )));
        }
        if field == "value" || METADATA.contains(&field) {
            return self
                .exception_set_payload(
                    b::method(b::name(receiver, span), "clone", vec![], span),
                    b::method(b::name(value, span), "clone", vec![], span),
                    source,
                    (field != "value").then_some(field),
                    span,
                )
                .map(Some);
        }
        Ok(None)
    }
    fn exception_reflection_set_args(
        &self,
        receiver: &str,
        value: Box<r::Expr>,
        source: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let name = "py_reflection_args_value";
        if let Type::Union(items) = source {
            let first = self.exception_reflection_set_args(
                receiver,
                b::try_expr(b::method(b::name(name, span), "as_a", vec![], span), span),
                &items[0],
                span,
            )?;
            let rest = self.exception_reflection_set_args(
                receiver,
                b::try_expr(b::method(b::name(name, span), "as_b", vec![], span), span),
                &Type::union(items[1..].to_vec()),
                span,
            )?;
            return Ok(b::block_expr(
                vec![b::binding(name, None, Some(value), span)],
                Some(conditional(
                    b::method(b::name(name, span), "is_a", vec![], span),
                    first,
                    rest,
                    span,
                )),
                span,
            ));
        }
        if source.iterable_element().is_none()
            && !matches!(source,Type::Tuple(items) if items.is_empty())
        {
            return Ok(b::block_expr(
                vec![b::stmt(value, span)],
                Some(b::try_expr(
                    b::call(
                        "pyrustc_runtime::argument_type_error",
                        vec![b::lit_str("args", span), b::lit_str("an iterable", span)],
                        span,
                    ),
                    span,
                )),
                span,
            ));
        }
        let arguments = self.exception_argument_vector(
            b::method(b::name(name, span), "clone", vec![], span),
            source,
            span,
        )?;
        let setter = if matches!(source, Type::TupleVar(_)) {
            b::method(
                b::name(receiver, span),
                "set_arguments_tuple",
                vec![b::borrow(b::name(name, span), span), arguments],
                span,
            )
        } else {
            b::method(
                b::name(receiver, span),
                "set_arguments",
                vec![arguments],
                span,
            )
        };
        Ok(b::block_expr(
            vec![b::binding(name, None, Some(value), span)],
            Some(b::try_expr(setter, span)),
            span,
        ))
    }
}
fn conditional(
    test: Box<r::Expr>,
    positive: Box<r::Expr>,
    negative: Box<r::Expr>,
    span: Span,
) -> Box<r::Expr> {
    b::expr(
        r::ExprKind::If(
            test,
            b::block(
                vec![r::Stmt {
                    id: r::DUMMY_NODE_ID,
                    kind: r::StmtKind::Expr(positive),
                    span,
                }],
                span,
            ),
            Some(negative),
        ),
        span,
    )
}
