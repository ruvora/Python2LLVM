use super::{Lowering, Ranged, Span, Type, b, p, r};
use crate::classes::{MethodInfo, MethodKind, exception_field_default, exception_method_default};

impl Lowering<'_> {
    pub(super) fn exception_augmented_get(
        &mut self,
        receiver: Box<r::Expr>,
        ty: &Type,
        field: &str,
        result: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        if let Type::ExceptionClass(owner) = ty {
            let info = self.program.exception_classes[owner].clone();
            if info.fields.contains_key(field) {
                return self.exception_field(receiver, owner, field, span);
            }
            if let Some(property) = info.properties.get(field) {
                return self.exception_dispatch(receiver, owner, &property.getter, &[], span);
            }
        }
        self.exception_payload_attribute(receiver, field, result.clone(), span)?
            .ok_or_else(|| format!("exception attribute '{field}' has no augmented read"))
    }
    pub(super) fn exception_augmented_set(
        &mut self,
        receiver: Box<r::Expr>,
        ty: &Type,
        field: &str,
        value: Box<r::Expr>,
        source: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        if let Type::ExceptionClass(owner) = ty {
            let info = self.program.exception_classes[owner].clone();
            if info.fields.contains_key(field) {
                return Ok(b::try_expr(
                    b::method(
                        self.exception_field_slot(receiver, owner, field, span)?,
                        "set",
                        vec![value],
                        span,
                    ),
                    span,
                ));
            }
            if let Some(property) = info.properties.get(field) {
                let setter = property
                    .setter
                    .as_ref()
                    .ok_or_else(|| format!("exception property '{field}' is read-only"))?;
                return self.exception_dispatch(receiver, owner, setter, &[value], span);
            }
        }
        if field == "args" {
            if matches!(source, Type::TupleVar(_)) {
                let name = "py_exception_augmented_args";
                let values = self.exception_argument_vector(
                    b::method(b::name(name, span), "clone", vec![], span),
                    source,
                    span,
                )?;
                let set = b::try_expr(
                    b::method(
                        receiver,
                        "set_arguments_tuple",
                        vec![b::borrow(b::name(name, span), span), values],
                        span,
                    ),
                    span,
                );
                return Ok(b::block_expr(
                    vec![b::binding(name, None, Some(value), span)],
                    Some(set),
                    span,
                ));
            }
            let values = self.exception_argument_vector(value, source, span)?;
            return Ok(b::try_expr(
                b::method(receiver, "set_arguments", vec![values], span),
                span,
            ));
        }
        self.exception_set_payload(
            receiver,
            value,
            source,
            (field != "value").then_some(field),
            span,
        )
    }
    fn exception_lexical_method(&self, node: &impl Ranged) -> Option<MethodInfo> {
        self.program
            .exception_classes
            .values()
            .flat_map(|info| {
                info.own_methods
                    .values()
                    .chain(info.own_properties.values().flat_map(|property| {
                        std::iter::once(&property.getter).chain(property.setter.iter())
                    }))
            })
            .filter(|method| {
                method.definition.start() <= node.start() && node.end() <= method.definition.end()
            })
            .min_by_key(|method| {
                u32::from(method.definition.end()) - u32::from(method.definition.start())
            })
            .cloned()
    }
    fn exception_receiver_local(&self, method: &MethodInfo, span: Span) -> Box<r::Expr> {
        let parameter = &method.signature.parameters[0].0;
        let local = b::name(&format!("py_v_{parameter}"), span);
        if self.cells.contains(parameter) {
            b::try_expr(b::method(local, "get", vec![], span), span)
        } else if self.protected_locals.contains(parameter) {
            b::try_expr(
                b::call(
                    "pyrustc_runtime::read_local",
                    vec![b::borrow(local, span), b::lit_str(parameter, span)],
                    span,
                ),
                span,
            )
        } else {
            b::method(local, "clone", vec![], span)
        }
    }
    fn exception_super_call(
        &mut self,
        call: &p::ExprCall,
        attribute: &p::ExprAttribute,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let Some(lexical) = self.exception_lexical_method(call) else {
            return Ok(None);
        };
        let span = self.span(call);
        let receiver = "py_exception_super_receiver";
        let native_receiver = self.exception_receiver_local(&lexical, span);
        let mut evaluated = self.evaluate_dynamic_call_arguments(call)?;
        let target = self.kind(&p::Expr::Call(call.clone()))?;
        let mut selected = b::try_expr(
            b::call(
                "pyrustc_runtime::missing_exception_field",
                vec![b::lit_str(attribute.attr.as_str(), span)],
                span,
            ),
            span,
        );
        let mut cases = self
            .program
            .exception_classes
            .values()
            .filter(|info| info.mro.contains(&lexical.owner))
            .cloned()
            .collect::<Vec<_>>();
        cases.sort_by_key(|info| info.mro.len());
        for actual in cases {
            let after = actual
                .mro
                .iter()
                .position(|name| name == &lexical.owner)
                .ok_or("exception lexical owner absent from descendant MRO")?
                + 1;
            let method = actual.mro[after..]
                .iter()
                .filter_map(|base| self.program.exception_classes.get(base))
                .find_map(|info| info.own_methods.get(attribute.attr.as_str()))
                .cloned();
            let value = if let Some(method) = method {
                let skip = usize::from(method.kind != MethodKind::Static);
                let mut args =
                    self.exception_arguments_with_skip(&method, &evaluated, skip, span)?;
                if method.kind == MethodKind::Instance {
                    args.insert(0, b::method(b::name(receiver, span), "clone", vec![], span));
                } else if method.kind == MethodKind::Class {
                    args.insert(0, self.custom_exception_type(&actual.name, span)?);
                }
                args.push(b::borrow(b::name("py_ctx", span), span));
                let result = b::try_expr(b::call(&exception_native(&method), args, span), span);
                let source = self.effective_function_result(
                    &format!("{}::{}", method.owner, method.name),
                    &method.signature,
                );
                let result = self.coerce(result, &source, &target, span)?;
                let check = self.validate_dynamic_arguments(
                    &method.signature.parameters[skip..],
                    self.program
                        .call_layouts
                        .get(&format!("{}::{}", method.owner, method.name)),
                    &evaluated,
                    span,
                )?;
                b::block_expr(vec![b::stmt(check, span)], Some(result), span)
            } else if attribute.attr.as_str() == "__init__" {
                let base = actual.mro[after..]
                    .iter()
                    .find(|base| crate::frontend::is_exception_type_name(base))
                    .ok_or("exception builtin base missing")?;
                let base = if matches!(
                    base.as_str(),
                    "OSError" | "EnvironmentError" | "WindowsError"
                ) {
                    "IOError"
                } else {
                    base
                };
                b::try_expr(
                    b::method(
                        b::name(receiver, span),
                        "initialize_builtin",
                        vec![
                            b::name(&format!("pyrustc_runtime::ErrorKind::{base}"), span),
                            self.exception_values(&evaluated, span, true)?,
                            self.exception_keyword_values(&evaluated, span)?,
                        ],
                        span,
                    ),
                    span,
                )
            } else {
                b::try_expr(
                    b::call(
                        "pyrustc_runtime::missing_exception_field",
                        vec![b::lit_str(attribute.attr.as_str(), span)],
                        span,
                    ),
                    span,
                )
            };
            let matches = b::method(
                b::name(receiver, span),
                if lexical.kind == MethodKind::Class {
                    "is_subclass"
                } else {
                    "is_class"
                },
                vec![b::lit_str(&actual.name, span)],
                span,
            );
            selected = conditional(matches, value, selected, span);
        }
        let mut statements = self.traced_binding(
            receiver,
            None,
            native_receiver,
            &lexical.signature.parameters[0].1,
            span,
        )?;
        statements.push(b::stmt(
            b::try_expr(
                b::method(b::name(receiver, span), "ensure_current", vec![], span),
                span,
            ),
            span,
        ));
        statements.append(&mut evaluated.statements);
        Ok(Some(b::block_expr(statements, Some(selected), span)))
    }
    pub(super) fn class_object_variant_test(
        &self,
        value: Box<r::Expr>,
        target: &str,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let name = "py_class_object_variant";
        let mut selected = b::lit_bool(false, span);
        for (actual, _) in self
            .program
            .classes
            .iter()
            .filter(|(_, info)| info.mro.iter().any(|base| base == target))
        {
            let matches = b::try_expr(
                b::call(
                    "pyrustc_runtime::class_matches",
                    vec![
                        b::borrow(b::name(name, span), span),
                        b::borrow(self.class_token_slot(actual, span)?, span),
                    ],
                    span,
                ),
                span,
            );
            selected = b::binary(r::BinOpKind::Or, matches, selected, span);
        }
        Ok(b::block_expr(
            vec![
                b::binding(name, None, Some(value), span),
                b::stmt(
                    b::try_expr(
                        b::method(b::name(name, span), "ensure_current", vec![], span),
                        span,
                    ),
                    span,
                ),
            ],
            Some(selected),
            span,
        ))
    }
    fn exception_protocol(
        &mut self,
        method: &MethodInfo,
        span: Span,
    ) -> Result<(Box<r::Expr>, Option<Box<r::Expr>>), String> {
        let parameters = Type::Tuple(vec![Type::Error]);
        let argument = "py_exception_protocol_args";
        let call = |child: Vec<r::Stmt>| {
            let value = b::method(
                tuple_field(b::name(argument, span), 0, span),
                "clone",
                vec![],
                span,
            );
            b::block_expr(
                child,
                Some(b::call(
                    &exception_native(method),
                    vec![value, b::borrow(b::name("py_ctx", span), span)],
                    span,
                )),
                span,
            )
        };
        let (capture, child) = self.weak_context(span)?;
        let closure = super::functions::closure(
            argument,
            self.native_type(&parameters, span)?,
            self.result_type(&Type::Str, span)?,
            call(child),
            span,
        );
        let local = b::block_expr(
            vec![capture],
            Some(b::call(
                "pyrustc_runtime::Callable::new",
                vec![closure],
                span,
            )),
            span,
        );
        let factory = if let Some((captures, checks, child)) =
            self.thread_context_for_methods(&[method.clone()], span)?
        {
            let closure = super::functions::closure(
                argument,
                self.native_type(&parameters, span)?,
                self.result_type(&Type::Str, span)?,
                call(child),
                span,
            );
            let function = b::call("pyrustc_runtime::ThreadCallable::new", vec![closure], span);
            let returned = b::ty_path(
                "pyrustc_runtime::ThreadCallable",
                vec![
                    self.native_type(&parameters, span)?,
                    self.native_type(&Type::Str, span)?,
                ],
                span,
            );
            let result = b::ty_path("pyrustc_runtime::PyResult", vec![returned], span);
            let closure = super::functions::closure(
                "py_exception_factory_args",
                self.native_type(&Type::None, span)?,
                result,
                b::block_expr(checks, Some(b::call("Ok", vec![function], span)), span),
                span,
            );
            Some(b::block_expr(
                captures,
                Some(b::call(
                    "pyrustc_runtime::Callable::new",
                    vec![closure],
                    span,
                )),
                span,
            ))
        } else {
            None
        };
        Ok((local, factory))
    }
    pub(super) fn exception_method_call(
        &mut self,
        call: &p::ExprCall,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Attribute(attribute) = &*call.func else {
            return Ok(None);
        };
        if matches!(&*attribute.value,p::Expr::Call(proxy) if matches!(&*proxy.func,p::Expr::Name(name) if name.id.as_str()=="super"))
        {
            return self.exception_super_call(call, attribute);
        }
        let receiver_type = self.kind(&attribute.value)?;
        if receiver_type == Type::ErrorType {
            if let p::Expr::Name(owner) = &*attribute.value {
                let owner_name = owner.id.as_str();
                let info = self.program.exception_classes.get(owner_name).cloned();
                let method = info
                    .as_ref()
                    .and_then(|info| info.methods.get(attribute.attr.as_str()))
                    .cloned();
                if method.is_some()
                    || attribute.attr.as_str() == "__init__"
                        && (info.is_some() || crate::frontend::is_exception_type_name(owner_name))
                {
                    let span = self.span(call);
                    let class = self.expression(&attribute.value)?;
                    let class_name = self.temporary();
                    let mut evaluated = self.evaluate_call_arguments(call)?;
                    let mut prefix = vec![b::binding(&class_name, None, Some(class), span)];
                    prefix.append(&mut evaluated.statements);
                    let value = if let Some(method) = method {
                        let skip = usize::from(method.kind == MethodKind::Class);
                        let mut args =
                            self.exception_arguments_with_skip(&method, &evaluated, skip, span)?;
                        if method.kind == MethodKind::Class {
                            args.insert(0, b::name(&class_name, span));
                        }
                        args.push(b::borrow(b::name("py_ctx", span), span));
                        let check = self.validate_dynamic_arguments(
                            &method.signature.parameters[skip..],
                            self.program
                                .call_layouts
                                .get(&format!("{}::{}", method.owner, method.name)),
                            &evaluated,
                            span,
                        )?;
                        prefix.push(b::stmt(check, span));
                        b::try_expr(b::call(&exception_native(&method), args, span), span)
                    } else {
                        let instance = if let Some(pack) = &evaluated.dynamic_pack {
                            let first = b::try_expr(
                                b::method(
                                    b::name(&pack.name, span),
                                    "first_positional",
                                    vec![],
                                    span,
                                ),
                                span,
                            );
                            self.checked_argument_value(
                                first,
                                &pack.ty,
                                &Type::Error,
                                "self",
                                span,
                            )?
                        } else {
                            let first = evaluated
                                .positional
                                .first()
                                .ok_or("exception initializer requires an instance")?;
                            self.checked_argument_value(
                                b::name(&first.name, span),
                                &first.ty,
                                &Type::Error,
                                "self",
                                span,
                            )?
                        };
                        if let Some(pack) = &mut evaluated.dynamic_pack {
                            let rest = self.temporary();
                            prefix.push(b::binding(
                                &rest,
                                None,
                                Some(b::method(
                                    b::name(&pack.name, span),
                                    "without_first_positional",
                                    vec![],
                                    span,
                                )),
                                span,
                            ));
                            pack.name = rest;
                        } else {
                            evaluated.positional.remove(0);
                        }
                        let base = info
                            .as_ref()
                            .map(|info| info.base_kind.as_str())
                            .unwrap_or(owner_name);
                        let base =
                            if matches!(base, "OSError" | "EnvironmentError" | "WindowsError") {
                                "IOError"
                            } else {
                                base
                            };
                        b::try_expr(
                            b::method(
                                instance,
                                "initialize_builtin",
                                vec![
                                    b::name(&format!("pyrustc_runtime::ErrorKind::{base}"), span),
                                    self.exception_values(&evaluated, span, true)?,
                                    self.exception_keyword_values(&evaluated, span)?,
                                ],
                                span,
                            ),
                            span,
                        )
                    };
                    return Ok(Some(b::block_expr(prefix, Some(value), span)));
                }
            }
        }
        let Type::ExceptionClass(owner) = &receiver_type else {
            return Ok(None);
        };
        let Some(method) = self.program.exception_classes[owner]
            .methods
            .get(attribute.attr.as_str())
            .cloned()
        else {
            return Ok(None);
        };
        let span = self.span(call);
        let receiver = self.expression(&attribute.value)?;
        let name = self.temporary();
        let mut evaluated = self.evaluate_call_arguments(call)?;
        let args = self.exception_bound_arguments(&method, &evaluated, span)?;
        let result = self.exception_dispatch(b::name(&name, span), owner, &method, &args, span)?;
        let key = format!("{}::{}", method.owner, method.name);
        let skip = usize::from(method.kind != MethodKind::Static);
        let check = self.validate_dynamic_arguments(
            &method.signature.parameters[skip..],
            self.program.call_layouts.get(&key),
            &evaluated,
            span,
        )?;
        let mut statements = self.traced_binding(&name, None, receiver, &receiver_type, span)?;
        statements.append(&mut evaluated.statements);
        statements.push(b::stmt(check, span));
        Ok(Some(b::block_expr(statements, Some(result), span)))
    }
    pub(super) fn exception_definition_values(
        &mut self,
        owner: &str,
        span: Span,
    ) -> Result<Vec<r::Stmt>, String> {
        let info = self.program.exception_classes[owner].clone();
        let mut statements = Vec::new();
        for (field, (defined, value)) in &info.field_defaults {
            if defined == owner {
                let lowered = self.expression(value)?;
                let lowered =
                    self.coerce(lowered, &self.kind(value)?, &info.fields[field], span)?;
                let set = b::method(
                    self.global_slot(&exception_field_default(owner, field), span)?,
                    "set",
                    vec![lowered],
                    span,
                );
                statements.push(b::stmt(b::try_expr(set, span), span));
            }
        }
        for method in
            info.own_methods
                .values()
                .chain(info.own_properties.values().flat_map(|property| {
                    std::iter::once(&property.getter).chain(property.setter.iter())
                }))
        {
            for (parameter, value) in &method.defaults {
                let expected = &method
                    .signature
                    .parameters
                    .iter()
                    .find(|(name, _)| name == parameter)
                    .unwrap()
                    .1;
                let lowered = self.expression(value)?;
                let lowered = self.coerce(lowered, &self.kind(value)?, expected, span)?;
                let slot = self.global_slot(
                    &exception_method_default(owner, &method.name, parameter),
                    span,
                )?;
                statements.push(b::stmt(
                    b::try_expr(b::method(slot, "set", vec![lowered], span), span),
                    span,
                ));
            }
        }
        Ok(statements)
    }
    pub(super) fn finish_exception_instance(
        &mut self,
        owner: &str,
        error: Box<r::Expr>,
        evaluated: &super::calls::EvaluatedCall,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let info = self.program.exception_classes[owner].clone();
        let name = "py_exception_instance";
        let mut statements = vec![b::binding(
            name,
            Some(b::ty_path("pyrustc_runtime::PyError", vec![], span)),
            Some(error),
            span,
        )];
        let mut tuple = b::unit(span);
        for (field, ty) in info.fields.iter().rev() {
            let cell = if let Some((defined, _)) = info.field_defaults.get(field) {
                let value = b::try_expr(
                    b::method(
                        self.global_slot(&exception_field_default(defined, field), span)?,
                        "get",
                        vec![],
                        span,
                    ),
                    span,
                );
                b::try_expr(
                    b::call(
                        "pyrustc_runtime::Global::graph_from_value",
                        vec![value],
                        span,
                    ),
                    span,
                )
            } else {
                b::call("pyrustc_runtime::Global::graph_new", vec![], span)
            };
            let cell = b::block_expr(
                vec![b::binding(
                    "py_exception_field_slot",
                    Some(b::ty_path(
                        "pyrustc_runtime::Global",
                        vec![self.native_type(ty, span)?],
                        span,
                    )),
                    Some(cell),
                    span,
                )],
                Some(b::name("py_exception_field_slot", span)),
                span,
            );
            tuple = b::expr(r::ExprKind::Tup(vec![cell, tuple].into()), span);
        }
        let data = b::call("pyrustc_runtime::ExceptionFields::new", vec![tuple], span);
        let setter = if info
            .fields
            .values()
            .all(|ty| ty.is_thread_safe_in(&self.program.classes))
        {
            "set_send_data"
        } else {
            "set_local_data"
        };
        statements.push(b::stmt(
            b::try_expr(
                b::method(b::name(name, span), setter, vec![data], span),
                span,
            ),
            span,
        ));
        for (protocol, setter, factory_setter) in [
            ("__str__", "set_str", "set_thread_str_factory"),
            ("__repr__", "set_repr", "set_thread_repr_factory"),
        ] {
            if let Some(method) = info.methods.get(protocol) {
                let (callback, factory) = self.exception_protocol(method, span)?;
                statements.push(b::stmt(
                    b::try_expr(
                        b::method(b::name(name, span), setter, vec![callback], span),
                        span,
                    ),
                    span,
                ));
                if let Some(factory) = factory {
                    statements.push(b::stmt(
                        b::try_expr(
                            b::method(b::name(name, span), factory_setter, vec![factory], span),
                            span,
                        ),
                        span,
                    ));
                }
            }
        }
        if let Some(method) = info.methods.get("__init__") {
            let arguments = self.exception_bound_arguments(method, evaluated, span)?;
            let mut values = vec![b::method(b::name(name, span), "clone", vec![], span)];
            values.extend(arguments);
            values.push(b::borrow(b::name("py_ctx", span), span));
            statements.push(b::stmt(
                b::try_expr(b::call(&exception_native(method), values, span), span),
                span,
            ));
        }
        Ok(b::block_expr(statements, Some(b::name(name, span)), span))
    }

    fn exception_bound_arguments(
        &self,
        method: &MethodInfo,
        evaluated: &super::calls::EvaluatedCall,
        span: Span,
    ) -> Result<Vec<Box<r::Expr>>, String> {
        let skip = usize::from(method.kind != MethodKind::Static);
        self.exception_arguments_with_skip(method, evaluated, skip, span)
    }
    fn exception_arguments_with_skip(
        &self,
        method: &MethodInfo,
        evaluated: &super::calls::EvaluatedCall,
        skip: usize,
        span: Span,
    ) -> Result<Vec<Box<r::Expr>>, String> {
        let key = format!("{}::{}", method.owner, method.name);
        let layout = self.program.call_layouts.get(&key);
        self.bind_checked_arguments(
            &method.signature.parameters[skip..],
            layout,
            evaluated,
            span,
            |parameter, _| {
                if method.defaults.contains_key(parameter) {
                    Ok(b::try_expr(
                        b::method(
                            self.global_slot(
                                &exception_method_default(&method.owner, &method.name, parameter),
                                span,
                            )?,
                            "get",
                            vec![],
                            span,
                        ),
                        span,
                    ))
                } else {
                    Err(format!("missing exception method parameter '{parameter}'"))
                }
            },
        )
    }
    pub(super) fn exception_object_expression(
        &mut self,
        expression: &p::Expr,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Attribute(attribute) = expression else {
            return Ok(None);
        };
        let receiver_type = self.kind(&attribute.value)?;
        if receiver_type.is_exception()
            && matches!(
                attribute.attr.as_str(),
                "message" | "__cause__" | "__context__" | "__traceback__" | "__suppress_context__"
            )
        {
            let span = self.span(expression);
            let receiver = self.expression(&attribute.value)?;
            let name = "py_exception_attribute_receiver";
            let value = match attribute.attr.as_str() {
                "message" => b::try_expr(
                    b::method(b::name(name, span), "message", vec![], span),
                    span,
                ),
                "__suppress_context__" => {
                    b::method(b::name(name, span), "suppress_context", vec![], span)
                }
                "__traceback__" => b::call(
                    "pyrustc_runtime::optional_union",
                    vec![b::call(
                        "pyrustc_runtime::exception_traceback",
                        vec![b::borrow(b::name(name, span), span)],
                        span,
                    )],
                    span,
                ),
                field => b::call(
                    "pyrustc_runtime::optional_union",
                    vec![b::method(
                        b::name(name, span),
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
            };
            return Ok(Some(b::block_expr(
                vec![
                    b::binding(name, None, Some(receiver), span),
                    b::stmt(
                        b::try_expr(
                            b::method(b::name(name, span), "ensure_current", vec![], span),
                            span,
                        ),
                        span,
                    ),
                ],
                Some(value),
                span,
            )));
        }
        let Type::ExceptionClass(owner) = &receiver_type else {
            return Ok(None);
        };
        let info = self.program.exception_classes[owner].clone();
        let field = attribute.attr.as_str();
        let span = self.span(expression);
        let receiver = self.expression(&attribute.value)?;
        if let Some(property) = info.properties.get(field) {
            return self
                .exception_dispatch(receiver, owner, &property.getter, &[], span)
                .map(Some);
        }
        if info.fields.contains_key(field) {
            return self.exception_field(receiver, owner, field, span).map(Some);
        }
        if let Some(method) = info.methods.get(field) {
            return self
                .exception_bound_method_value(receiver, owner, method, span)
                .map(Some);
        }
        Ok(None)
    }

    pub(super) fn exception_bound_method_value(
        &mut self,
        receiver: Box<r::Expr>,
        owner: &str,
        method: &MethodInfo,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let skip = usize::from(method.kind != MethodKind::Static);
        let parameters = method.signature.parameters[skip..]
            .iter()
            .map(|(_, ty)| ty.clone())
            .collect::<Vec<_>>();
        let result = self.effective_function_result(
            &format!("{}::{}", method.owner, method.name),
            &method.signature,
        );
        let args_name = "py_exception_bound_args";
        let receiver_name = "py_exception_bound_receiver";
        let trace_name = "py_exception_bound_trace";
        let args = (0..parameters.len())
            .map(|index| {
                b::method(
                    tuple_field(b::name(args_name, span), index, span),
                    "clone",
                    vec![],
                    span,
                )
            })
            .collect::<Vec<_>>();
        let (capture, child) = self.weak_context(span)?;
        let call = self.exception_dispatch(
            b::method(b::name(receiver_name, span), "clone", vec![], span),
            owner,
            method,
            &args,
            span,
        )?;
        let body = b::block_expr(child, Some(b::call("Ok", vec![call], span)), span);
        let closure = super::functions::closure(
            args_name,
            exception_tuple_type(self, &parameters, span)?,
            self.result_type(&result, span)?,
            body,
            span,
        );
        let mut prefix = vec![
            b::binding(receiver_name, None, Some(receiver), span),
            b::stmt(
                b::try_expr(
                    b::method(b::name(receiver_name, span), "ensure_current", vec![], span),
                    span,
                ),
                span,
            ),
            b::binding(
                trace_name,
                None,
                Some(b::method(
                    b::name(receiver_name, span),
                    "clone",
                    vec![],
                    span,
                )),
                span,
            ),
            capture,
        ];
        let function = b::call("pyrustc_runtime::Callable::new", vec![closure], span);
        let trace = super::functions::closure(
            "py_exception_graph_target",
            b::ty_path("pyrustc_runtime::GraphId", vec![], span),
            b::ty_path(
                "pyrustc_runtime::PyResult",
                vec![b::ty_path("bool", vec![], span)],
                span,
            ),
            b::call(
                "pyrustc_runtime::PyGraph::reaches",
                vec![
                    b::borrow(b::name(trace_name, span), span),
                    b::name("py_exception_graph_target", span),
                ],
                span,
            ),
            span,
        );
        let function = b::method(function, "with_graph_trace", vec![trace], span);
        let identity = b::method(
            b::call(
                "pyrustc_runtime::PyIdentity::object_identity",
                vec![b::borrow(b::name(receiver_name, span), span)],
                span,
            ),
            "unwrap",
            vec![],
            span,
        );
        prefix.push(b::binding(
            "py_exception_bound_identity",
            None,
            Some(identity),
            span,
        ));
        let function = b::method(
            function,
            "with_equality_key",
            vec![
                b::name("py_exception_bound_identity", span),
                b::lit_str(&format!("{}::{}", method.owner, method.name), span),
            ],
            span,
        );
        let function = if parameters
            .iter()
            .all(|ty| ty.is_thread_safe_in(&self.program.classes))
            && result.is_thread_safe_in(&self.program.classes)
        {
            let methods = self
                .program
                .exception_classes
                .values()
                .filter(|info| info.mro.iter().any(|base| base == owner))
                .filter_map(|info| info.methods.get(&method.name))
                .cloned()
                .collect::<Vec<_>>();
            if let Some((captures, mut checks, child)) =
                self.thread_context_for_methods(&methods, span)?
            {
                let thread_receiver = "py_exception_thread_receiver";
                prefix.push(b::binding(
                    thread_receiver,
                    None,
                    Some(b::method(
                        b::name(receiver_name, span),
                        "clone",
                        vec![],
                        span,
                    )),
                    span,
                ));
                prefix.extend(captures);
                checks.push(b::stmt(
                    b::try_expr(
                        b::call(
                            "pyrustc_runtime::ensure_transferable",
                            vec![b::borrow(b::name(thread_receiver, span), span)],
                            span,
                        ),
                        span,
                    ),
                    span,
                ));
                checks.push(b::binding(
                    thread_receiver,
                    None,
                    Some(b::method(
                        b::name(thread_receiver, span),
                        "clone",
                        vec![],
                        span,
                    )),
                    span,
                ));
                let call = self.exception_dispatch(
                    b::method(b::name(thread_receiver, span), "clone", vec![], span),
                    owner,
                    method,
                    &args,
                    span,
                )?;
                let closure = super::functions::closure(
                    args_name,
                    exception_tuple_type(self, &parameters, span)?,
                    self.result_type(&result, span)?,
                    b::block_expr(child, Some(b::call("Ok", vec![call], span)), span),
                    span,
                );
                let native = b::call("pyrustc_runtime::ThreadCallable::new", vec![closure], span);
                let return_type = b::ty_path(
                    "pyrustc_runtime::ThreadCallable",
                    vec![
                        exception_tuple_type(self, &parameters, span)?,
                        self.native_type(&result, span)?,
                    ],
                    span,
                );
                let factory = super::functions::closure(
                    "py_exception_unused_factory_args",
                    self.native_type(&Type::None, span)?,
                    b::ty_path("pyrustc_runtime::PyResult", vec![return_type], span),
                    b::block_expr(checks, Some(b::call("Ok", vec![native], span)), span),
                    span,
                );
                let mut factory = *factory;
                if let r::ExprKind::Closure(closure) = &mut factory.kind {
                    closure.fn_decl.inputs = Default::default();
                }
                b::method(
                    function,
                    "with_thread_factory_value",
                    vec![Box::new(factory)],
                    span,
                )
            } else {
                function
            }
        } else {
            function
        };
        prefix.push(b::binding(
            "py_exception_bound_callable",
            None,
            Some(function),
            span,
        ));
        Ok(b::block_expr(
            prefix,
            Some(b::name("py_exception_bound_callable", span)),
            span,
        ))
    }

    pub(super) fn exception_store(
        &mut self,
        target: &p::Expr,
        value: Box<r::Expr>,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Attribute(attribute) = target else {
            return Ok(None);
        };
        let receiver_type = self.kind(&attribute.value)?;
        if !receiver_type.is_exception() {
            return Ok(None);
        }
        let span = self.span(target);
        let receiver = self.expression(&attribute.value)?;
        let field = attribute.attr.as_str();
        if matches!(
            field,
            "__cause__" | "__context__" | "__suppress_context__" | "__traceback__"
        ) {
            let method = match field {
                "__cause__" => "set_cause",
                "__context__" => "set_context",
                "__traceback__" => "set_traceback",
                _ => "set_suppress_context",
            };
            let value = if field == "__suppress_context__" {
                value
            } else {
                b::call("pyrustc_runtime::optional_from_union", vec![value], span)
            };
            return Ok(Some(b::try_expr(
                b::method(receiver, method, vec![value], span),
                span,
            )));
        }
        let custom = if let Type::ExceptionClass(owner) = &receiver_type {
            let info = &self.program.exception_classes[owner];
            info.fields.contains_key(field) || info.properties.contains_key(field)
        } else {
            false
        };
        if !custom
            && matches!(
                field,
                "value"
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
            )
        {
            let source = self.kind(target)?;
            return self
                .exception_set_payload(
                    receiver,
                    value,
                    &source,
                    (field != "value").then_some(field),
                    span,
                )
                .map(Some);
        }
        if field == "args" && !custom {
            let source = self.kind(target)?;
            if matches!(source, Type::TupleVar(_)) {
                let name = "py_exception_args_tuple";
                let arguments = self.exception_argument_vector(
                    b::method(b::name(name, span), "clone", vec![], span),
                    &source,
                    span,
                )?;
                let setter = b::try_expr(
                    b::method(
                        receiver,
                        "set_arguments_tuple",
                        vec![b::borrow(b::name(name, span), span), arguments],
                        span,
                    ),
                    span,
                );
                return Ok(Some(b::block_expr(
                    vec![b::binding(name, None, Some(value), span)],
                    Some(setter),
                    span,
                )));
            }
            let arguments = self.exception_argument_vector(value, &source, span)?;
            return Ok(Some(b::try_expr(
                b::method(receiver, "set_arguments", vec![arguments], span),
                span,
            )));
        }
        if let Type::ExceptionClass(owner) = &receiver_type {
            let info = self.program.exception_classes[owner].clone();
            if let Some(property) = info.properties.get(field) {
                if let Some(setter) = &property.setter {
                    return self
                        .exception_dispatch(receiver, owner, setter, &[value], span)
                        .map(Some);
                }
                return Err(self.error(target, "exception property is read-only"));
            }
            if info.fields.contains_key(field) {
                let receiver_name = self.temporary();
                let value_name = self.temporary();
                let statements = vec![
                    b::binding(&value_name, None, Some(value), span),
                    b::binding(&receiver_name, None, Some(receiver), span),
                ];
                let stored =
                    self.exception_field_slot(b::name(&receiver_name, span), owner, field, span)?;
                let stored = b::try_expr(
                    b::method(stored, "set", vec![b::name(&value_name, span)], span),
                    span,
                );
                return Ok(Some(b::block_expr(statements, Some(stored), span)));
            }
        }
        Ok(None)
    }

    pub(super) fn exception_set_payload(
        &self,
        receiver: Box<r::Expr>,
        value: Box<r::Expr>,
        source: &Type,
        attribute: Option<&str>,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let name = "py_exception_set_value";
        let receiver_name = "py_exception_set_receiver";
        let result = if let Type::Union(items) = source {
            let first = self.exception_set_payload(
                b::name(receiver_name, span),
                b::try_expr(b::method(b::name(name, span), "as_a", vec![], span), span),
                &items[0],
                attribute,
                span,
            )?;
            let rest = self.exception_set_payload(
                b::name(receiver_name, span),
                b::try_expr(b::method(b::name(name, span), "as_b", vec![], span), span),
                &Type::union(items[1..].to_vec()),
                attribute,
                span,
            )?;
            conditional(
                b::method(b::name(name, span), "is_a", vec![], span),
                first,
                rest,
                span,
            )
        } else {
            let send = source.is_thread_safe_in(&self.program.classes);
            let method = match (attribute.is_some(), send) {
                (true, true) => "set_send_attribute",
                (true, false) => "set_local_attribute",
                (false, true) => "set_send_value",
                (false, false) => "set_local_value",
            };
            let mut args = attribute
                .map(|attribute| vec![b::lit_str(attribute, span)])
                .unwrap_or_default();
            args.push(b::name(name, span));
            b::try_expr(
                b::method(b::name(receiver_name, span), method, args, span),
                span,
            )
        };
        Ok(b::block_expr(
            vec![
                b::binding(name, None, Some(value), span),
                b::binding(receiver_name, None, Some(receiver), span),
            ],
            Some(result),
            span,
        ))
    }
    pub(super) fn exception_field_slot(
        &self,
        receiver: Box<r::Expr>,
        owner: &str,
        field: &str,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let mut selected = b::try_expr(
            b::call(
                "pyrustc_runtime::missing_exception_field",
                vec![b::lit_str(field, span)],
                span,
            ),
            span,
        );
        for (actual, info) in self
            .program
            .exception_classes
            .iter()
            .rev()
            .filter(|(_, info)| info.mro.iter().any(|base| base == owner))
        {
            let index = info
                .fields
                .keys()
                .position(|name| name == field)
                .ok_or("exception field is absent in descendant")?;
            let data = generic_method(
                b::name("py_exception_field_receiver", span),
                "data_as",
                self.exception_data_type(actual, span)?,
                span,
            );
            let mut fields = b::method(b::try_expr(data, span), "fields", vec![], span);
            for _ in 0..index {
                fields = tuple_field(fields, 1, span);
            }
            let slot = b::method(tuple_field(fields, 0, span), "clone", vec![], span);
            selected = conditional(
                b::method(
                    b::name("py_exception_field_receiver", span),
                    "is_class",
                    vec![b::lit_str(actual, span)],
                    span,
                ),
                slot,
                selected,
                span,
            );
        }
        Ok(b::block_expr(
            vec![b::binding(
                "py_exception_field_receiver",
                None,
                Some(receiver),
                span,
            )],
            Some(selected),
            span,
        ))
    }

    pub(super) fn exception_field(
        &self,
        receiver: Box<r::Expr>,
        owner: &str,
        field: &str,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        Ok(b::try_expr(
            b::call(
                "pyrustc_runtime::read_exception_field",
                vec![
                    b::borrow(
                        self.exception_field_slot(receiver, owner, field, span)?,
                        span,
                    ),
                    b::lit_str(field, span),
                ],
                span,
            ),
            span,
        ))
    }

    pub(super) fn exception_dispatch(
        &self,
        receiver: Box<r::Expr>,
        owner: &str,
        visible: &MethodInfo,
        args: &[Box<r::Expr>],
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let mut selected = b::try_expr(
            b::call(
                "pyrustc_runtime::missing_exception_field",
                vec![b::lit_str(&visible.name, span)],
                span,
            ),
            span,
        );
        for (actual, info) in self
            .program
            .exception_classes
            .iter()
            .rev()
            .filter(|(_, info)| info.mro.iter().any(|base| base == owner))
        {
            let method = if visible.name.starts_with("_pyrust_property_set_") {
                info.properties
                    .values()
                    .filter_map(|property| property.setter.as_ref())
                    .find(|method| method.name == visible.name)
            } else {
                info.methods.get(&visible.name).or_else(|| {
                    info.properties
                        .get(&visible.name)
                        .map(|property| &property.getter)
                })
            }
            .unwrap_or(visible);
            let mut values = Vec::new();
            if method.kind == MethodKind::Instance {
                values.push(b::name("py_exception_method_receiver", span));
            } else if method.kind == MethodKind::Class {
                values.push(self.custom_exception_type(actual, span)?);
            }
            values.extend_from_slice(args);
            values.push(b::borrow(b::name("py_ctx", span), span));
            let result = b::try_expr(b::call(&exception_native(method), values, span), span);
            let result = self.coerce(
                result,
                &self.effective_function_result(
                    &format!("{}::{}", method.owner, method.name),
                    &method.signature,
                ),
                &self.effective_function_result(
                    &format!("{}::{}", visible.owner, visible.name),
                    &visible.signature,
                ),
                span,
            )?;
            selected = conditional(
                b::method(
                    b::name("py_exception_method_receiver", span),
                    "is_class",
                    vec![b::lit_str(actual, span)],
                    span,
                ),
                result,
                selected,
                span,
            );
        }
        Ok(b::block_expr(
            vec![
                b::binding("py_exception_method_receiver", None, Some(receiver), span),
                b::stmt(
                    b::try_expr(
                        b::method(
                            b::name("py_exception_method_receiver", span),
                            "ensure_current",
                            vec![],
                            span,
                        ),
                        span,
                    ),
                    span,
                ),
            ],
            Some(selected),
            span,
        ))
    }
    pub(super) fn exception_argument_vector(
        &self,
        value: Box<r::Expr>,
        source: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let name = "py_exception_args_source";
        let values = "py_exception_args_values";
        let mut statements = vec![b::binding(name, None, Some(value), span)];
        if let Type::Tuple(items) = source {
            let mut encoded = Vec::new();
            for (index, item) in items.iter().enumerate() {
                let value = b::method(
                    tuple_field(b::name(name, span), index, span),
                    "clone",
                    vec![],
                    span,
                );
                encoded.push(self.exception_argument(value, item, span)?);
            }
            return Ok(b::block_expr(
                statements,
                Some(b::call(
                    "Vec::from",
                    vec![b::expr(r::ExprKind::Array(encoded.into()), span)],
                    span,
                )),
                span,
            ));
        }
        let item = source
            .iterable_element()
            .ok_or("exception args assignment is not iterable")?;
        statements.push(b::binding(
            values,
            Some(b::ty_path(
                "Vec",
                vec![b::ty_path(
                    "pyrustc_runtime::ExceptionArgument",
                    vec![],
                    span,
                )],
                span,
            )),
            Some(b::call("Vec::new", vec![], span)),
            span,
        ));
        let iterator = self.call_iterator(b::name(name, span), source, span)?;
        let value = self.exception_argument(
            b::try_expr(b::name("py_exception_args_item", span), span),
            &item,
            span,
        )?;
        statements.push(b::stmt(
            b::expr(
                r::ExprKind::ForLoop(Box::new(r::ForLoop {
                    pat: b::pattern("py_exception_args_item", false, span),
                    iter: iterator,
                    body: b::block(
                        vec![b::stmt(
                            b::method(b::name(values, span), "push", vec![value], span),
                            span,
                        )],
                        span,
                    ),
                    label: None,
                    kind: r::ForLoopKind::For,
                })),
                span,
            ),
            span,
        ));
        Ok(b::block_expr(statements, Some(b::name(values, span)), span))
    }

    fn exception_data_type(&self, owner: &str, span: Span) -> Result<Box<r::Ty>, String> {
        let mut tuple = Box::new(r::Ty {
            id: r::DUMMY_NODE_ID,
            kind: r::TyKind::Tup(Default::default()),
            span,
        });
        for ty in self.program.exception_classes[owner].fields.values().rev() {
            let cell = b::ty_path(
                "pyrustc_runtime::Global",
                vec![self.native_type(ty, span)?],
                span,
            );
            tuple = Box::new(r::Ty {
                id: r::DUMMY_NODE_ID,
                kind: r::TyKind::Tup(vec![cell, tuple].into()),
                span,
            });
        }
        Ok(b::ty_path(
            "pyrustc_runtime::ExceptionFields",
            vec![tuple],
            span,
        ))
    }
    pub(super) fn exception_items(&mut self) -> Result<Vec<Box<r::Item>>, String> {
        let methods = self
            .program
            .exception_classes
            .values()
            .flat_map(|info| {
                info.own_methods
                    .values()
                    .chain(info.own_properties.values().flat_map(|property| {
                        std::iter::once(&property.getter).chain(property.setter.iter())
                    }))
            })
            .cloned()
            .collect::<Vec<_>>();
        let mut items = Vec::new();
        for method in methods {
            let mut definition = method.definition.clone();
            definition.name = format!("{}::{}", method.owner, method.name).into();
            items.push(self.lower_function_item(
                &definition,
                &method.signature,
                &exception_native(&method),
            )?);
        }
        Ok(items)
    }
}

fn exception_native(method: &MethodInfo) -> String {
    format!("py_exception_{}_{}", method.owner, method.name)
}
fn exception_tuple_type(
    lowering: &Lowering<'_>,
    parameters: &[Type],
    span: Span,
) -> Result<Box<r::Ty>, String> {
    Ok(Box::new(r::Ty {
        id: r::DUMMY_NODE_ID,
        kind: r::TyKind::Tup(
            parameters
                .iter()
                .map(|ty| lowering.native_type(ty, span))
                .collect::<Result<Vec<_>, _>>()?
                .into(),
        ),
        span,
    }))
}
fn tuple_field(value: Box<r::Expr>, index: usize, span: Span) -> Box<r::Expr> {
    b::expr(
        r::ExprKind::Field(
            value,
            rustc_span::Ident::new(rustc_span::Symbol::intern(&index.to_string()), span),
        ),
        span,
    )
}
fn generic_method(receiver: Box<r::Expr>, name: &str, ty: Box<r::Ty>, span: Span) -> Box<r::Expr> {
    let mut call = b::method(receiver, name, vec![], span);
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
fn conditional(
    condition: Box<r::Expr>,
    yes: Box<r::Expr>,
    no: Box<r::Expr>,
    span: Span,
) -> Box<r::Expr> {
    b::expr(
        r::ExprKind::If(
            condition,
            b::block(
                vec![r::Stmt {
                    id: r::DUMMY_NODE_ID,
                    kind: r::StmtKind::Expr(yes),
                    span,
                }],
                span,
            ),
            Some(no),
        ),
        span,
    )
}
