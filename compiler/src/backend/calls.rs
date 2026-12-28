use std::collections::BTreeMap;

use super::{Lowering, Ranged, Span, Type, b, p, r};

#[derive(Clone)]
pub(super) struct EvaluatedArgument {
    pub name: String,
    pub ty: Type,
}

pub(super) struct EvaluatedCall {
    pub statements: Vec<r::Stmt>,
    pub positional: Vec<EvaluatedArgument>,
    pub keywords: BTreeMap<String, EvaluatedArgument>,
    pub keyword_order: Vec<String>,
    pub dynamic_pack: Option<EvaluatedArgument>,
}

enum ArgumentPosition {
    Positional(usize),
    Keyword(String),
}

impl Lowering<'_> {
    pub(super) fn call(&mut self, call: &p::ExprCall) -> Result<Box<r::Expr>, String> {
        if let Some(value) = self.module_call(call)? {
            return Ok(value);
        }
        if let Some(value) = self.import_call(call)? {
            return Ok(value);
        }
        if let Some(value) = self.custom_exception_call(call)? {
            return Ok(value);
        }
        if let Some(value) = self.exception_method_call(call)? {
            return Ok(value);
        }
        if let Some(value) = self.exception_reflection_call(call)? {
            return Ok(value);
        }
        if let Some(value) = self.sdk_call(call)? {
            return Ok(value);
        }
        if let Some(value) = self.sdk_method_call(call)? {
            return Ok(value);
        }
        if let Some(value) = self.generator_call(call)? {
            return Ok(value);
        }
        if let Some(value) = self.generator_method_call(call)? {
            return Ok(value);
        }
        if let Some(value) = self.thread_call(call)? {
            return Ok(value);
        }
        if let Some(value) = self.thread_method_call(call)? {
            return Ok(value);
        }
        if let Some(value) = self.class_call(call)? {
            return Ok(value);
        }
        if let Some(value) = self.async_call(call)? {
            return Ok(value);
        }
        if let Some(value) = self.async_method_call(call)? {
            return Ok(value);
        }
        if let Some(value) = self.ownership_call(call)? {
            return Ok(value);
        }
        if let Some(value) = self.optimized_string_call(call)? {
            return Ok(value);
        }
        let span = self.span(call);
        if let p::Expr::Name(function) = &*call.func {
            let function_name = function.id.as_str();
            if self.variables.contains_key(function_name)
                || self.program.globals.contains_key(function_name)
            {
                return self.invoke_callable(call);
            }
            let named = self.program.functions.contains_key(function_name);
            if function_name == "isinstance" && !named {
                let argument = call.args.first().ok_or("isinstance requires a value")?;
                let annotation = call.args.get(1).ok_or("isinstance requires a type")?;
                let value = self.expression(argument)?;
                let source = self.kind(argument)?;
                return self.instance_annotation_test(value, &source, annotation, span);
            }
            let mut statements = if named && !self.stable_functions.contains(function_name) {
                vec![b::stmt(
                    b::try_expr(
                        b::call(
                            "pyrustc_runtime::ensure_function_defined",
                            vec![
                                b::borrow(
                                    self.context_slot(self.function_flags[function_name], span),
                                    span,
                                ),
                                b::lit_str(&self.source_symbol_name(function_name), span),
                            ],
                            span,
                        ),
                        span,
                    ),
                    span,
                )]
            } else {
                Vec::new()
            };
            let evaluated = self.evaluate_call_arguments(call)?;
            let result = if named {
                self.named_function_call(function_name, &evaluated, span)?
            } else {
                self.builtin_call(function_name, call, &evaluated, span)?
            };
            statements.extend(evaluated.statements);
            return Ok(b::block_expr(statements, Some(result), span));
        }
        if let p::Expr::Attribute(attribute) = &*call.func {
            let receiver_type = self.kind(&attribute.value)?;
            let evaluated_receivers = call
                .args
                .iter()
                .chain(call.keywords.iter().map(|keyword| &keyword.value))
                .collect::<Vec<_>>();
            let receiver = self.string_receiver(&attribute.value, &evaluated_receivers)?;
            let receiver_name = self.temporary();
            let mut statements =
                self.traced_binding(&receiver_name, None, receiver, &receiver_type, span)?;
            let evaluated = self.evaluate_call_arguments(call)?;
            let result_type = self.kind(&p::Expr::Call(call.clone()))?;
            let result = self.container_method(
                &receiver_name,
                &receiver_type,
                attribute.attr.as_str(),
                &evaluated.positional,
                &result_type,
                span,
            )?;
            statements.extend(evaluated.statements);
            return Ok(b::block_expr(statements, Some(result), span));
        }
        if matches!(self.kind(&call.func)?, Type::Function(_, _)) {
            return self.invoke_callable(call);
        }
        Err(self.error(call, "call target does not have a native lowering yet"))
    }

    pub(super) fn evaluate_call_arguments(
        &mut self,
        call: &p::ExprCall,
    ) -> Result<EvaluatedCall, String> {
        let dynamic = call.keywords.iter().any(|keyword| keyword.arg.is_none())
            || call.args.iter().any(|argument| match argument {
                p::Expr::Starred(star) => !matches!(self.kind(&star.value), Ok(Type::Tuple(_))),
                _ => false,
            });
        if dynamic {
            return self.evaluate_dynamic_call_arguments(call);
        }
        let span = self.span(call);
        let mut ordered = call
            .args
            .iter()
            .enumerate()
            .map(|(index, argument)| {
                (
                    u32::from(argument.start()),
                    ArgumentPosition::Positional(index),
                    argument,
                )
            })
            .collect::<Vec<_>>();
        for keyword in &call.keywords {
            let name = keyword.arg.as_ref().ok_or_else(|| {
                self.error(
                    call,
                    "keyword dictionary unpacking has no native lowering yet",
                )
            })?;
            ordered.push((
                u32::from(keyword.value.start()),
                ArgumentPosition::Keyword(name.to_string()),
                &keyword.value,
            ));
        }
        let mut positional = vec![None; call.args.len()];
        let mut keywords = BTreeMap::new();
        let mut keyword_order = Vec::new();
        let mut statements = Vec::new();
        for (_, position, argument) in ordered {
            let actual = if let p::Expr::Starred(star) = argument {
                &*star.value
            } else {
                argument
            };
            let value = self.expression(actual)?;
            let evaluated = EvaluatedArgument {
                name: self.temporary(),
                ty: self.kind(actual)?,
            };
            statements.extend(self.traced_binding(
                &evaluated.name,
                None,
                value,
                &evaluated.ty,
                span,
            )?);
            match position {
                ArgumentPosition::Positional(index) => positional[index] = Some(evaluated),
                ArgumentPosition::Keyword(name) => {
                    keyword_order.push(name.clone());
                    keywords.insert(name, evaluated);
                }
            }
        }
        let mut expanded = Vec::new();
        for (source, argument) in call.args.iter().zip(
            positional
                .into_iter()
                .map(|argument| argument.expect("evaluated argument")),
        ) {
            if matches!(source, p::Expr::Starred(_)) {
                let Type::Tuple(items) = &argument.ty else {
                    return Err(
                        self.error(source, "unpacked positional value needs a fixed tuple type")
                    );
                };
                for (index, ty) in items.iter().enumerate() {
                    let field = rustc_span::Ident::new(
                        rustc_span::Symbol::intern(&index.to_string()),
                        span,
                    );
                    let value = b::method(
                        b::expr(
                            r::ExprKind::Field(b::name(&argument.name, span), field),
                            span,
                        ),
                        "clone",
                        vec![],
                        span,
                    );
                    let name = self.temporary();
                    statements.extend(self.traced_binding(&name, None, value, ty, span)?);
                    expanded.push(EvaluatedArgument {
                        name,
                        ty: ty.clone(),
                    });
                }
            } else {
                expanded.push(argument);
            }
        }
        Ok(EvaluatedCall {
            statements,
            positional: expanded,
            keywords,
            keyword_order,
            dynamic_pack: None,
        })
    }

    fn named_function_call(
        &self,
        function: &str,
        evaluated: &EvaluatedCall,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let signature = self
            .program
            .functions
            .get(function)
            .ok_or("missing signature")?;
        let mut arguments = self.bind_checked_arguments(
            &signature.parameters,
            self.program.call_layouts.get(function),
            evaluated,
            span,
            |parameter, expected| {
                let default = self
                    .defaults
                    .get(&(function.to_owned(), parameter.to_owned()))
                    .ok_or_else(|| format!("missing argument {parameter:?} for {function}"))?;
                let value = b::try_expr(
                    b::method(self.context_slot(default.index, span), "get", vec![], span),
                    span,
                );
                self.coerce(value, &default.ty, expected, span)
            },
        )?;
        let context = b::borrow(b::name("py_ctx", span), span);
        let validation = self.validate_dynamic_arguments(
            &signature.parameters,
            self.program.call_layouts.get(function),
            evaluated,
            span,
        )?;
        arguments.push(b::block_expr(
            vec![b::stmt(validation, span)],
            Some(context),
            span,
        ));
        Ok(checked_call(&format!("py_fn_{function}"), arguments, span))
    }

    pub(super) fn evaluate_dynamic_call_arguments(
        &mut self,
        call: &p::ExprCall,
    ) -> Result<EvaluatedCall, String> {
        let span = self.span(call);
        let mut types = Vec::new();
        for argument in &call.args {
            if let p::Expr::Starred(star) = argument {
                match self.kind(&star.value)? {
                    Type::Tuple(items) => types.extend(items),
                    other => types.push(other.iterable_element().ok_or_else(|| {
                        self.error(argument, "unpacked positional argument is not iterable")
                    })?),
                }
            } else {
                types.push(self.kind(argument)?);
            }
        }
        for keyword in &call.keywords {
            let ty = self.kind(&keyword.value)?;
            if keyword.arg.is_none() {
                let Type::Dict(_, item) = ty else {
                    return Err(self.error(call, "unpacked keyword argument requires a dictionary"));
                };
                types.push(*item);
            } else {
                types.push(ty);
            }
        }
        let element = if types.is_empty() {
            Type::None
        } else {
            Type::union(types)
        };
        let name = self.temporary();
        let native = b::ty_path(
            "pyrustc_runtime::ArgumentPack",
            vec![self.native_type(&element, span)?],
            span,
        );
        let mut statements = self.traced_binding(
            &name,
            Some(native),
            b::call("pyrustc_runtime::ArgumentPack::new", vec![], span),
            &element,
            span,
        )?;
        for argument in &call.args {
            let actual = if let p::Expr::Starred(star) = argument {
                &*star.value
            } else {
                argument
            };
            let source = self.kind(actual)?;
            let value = self.expression(actual)?;
            let temporary = self.temporary();
            statements.extend(self.traced_binding(&temporary, None, value, &source, span)?);
            if matches!(argument, p::Expr::Starred(_)) {
                if let Type::Tuple(items) = source {
                    for (index, ty) in items.iter().enumerate() {
                        let field = rustc_span::Ident::new(
                            rustc_span::Symbol::intern(&index.to_string()),
                            span,
                        );
                        let value = b::method(
                            b::expr(r::ExprKind::Field(b::name(&temporary, span), field), span),
                            "clone",
                            vec![],
                            span,
                        );
                        let value = self.coerce(value, ty, &element, span)?;
                        statements.push(b::stmt(
                            b::method(b::name(&name, span), "push_positional", vec![value], span),
                            span,
                        ));
                    }
                } else {
                    let item = source.iterable_element().ok_or("not iterable")?;
                    let iterator = self.call_iterator(b::name(&temporary, span), &source, span)?;
                    let item_name = self.temporary();
                    let item = self.coerce(
                        b::try_expr(b::name(&item_name, span), span),
                        &item,
                        &element,
                        span,
                    )?;
                    let mut body = vec![b::stmt(
                        b::method(b::name(&name, span), "push_positional", vec![item], span),
                        span,
                    )];
                    body.extend(self.refresh_traced_binding(&name, &element, span));
                    statements.push(b::stmt(
                        b::expr(
                            r::ExprKind::ForLoop(Box::new(r::ForLoop {
                                pat: b::pattern(&item_name, false, span),
                                iter: iterator,
                                body: b::block(body, span),
                                label: None,
                                kind: r::ForLoopKind::For,
                            })),
                            span,
                        ),
                        span,
                    ));
                }
            } else {
                let value = self.coerce(b::name(&temporary, span), &source, &element, span)?;
                statements.push(b::stmt(
                    b::method(b::name(&name, span), "push_positional", vec![value], span),
                    span,
                ));
            }
            statements.extend(self.refresh_traced_binding(&name, &element, span));
        }
        for keyword in &call.keywords {
            let source = self.kind(&keyword.value)?;
            let value = self.expression(&keyword.value)?;
            let temporary = self.temporary();
            statements.extend(self.traced_binding(&temporary, None, value, &source, span)?);
            if let Some(keyword) = &keyword.arg {
                let value = self.coerce(b::name(&temporary, span), &source, &element, span)?;
                let key = b::call(
                    "String::from",
                    vec![b::lit_str(keyword.as_str(), span)],
                    span,
                );
                statements.push(b::stmt(
                    b::try_expr(
                        b::method(b::name(&name, span), "push_keyword", vec![key, value], span),
                        span,
                    ),
                    span,
                ));
            } else {
                let Type::Dict(key_type, value_type) = source else {
                    return Err("keyword unpacking requires a dict".into());
                };
                let pairs = b::try_expr(
                    b::method(b::name(&temporary, span), "snapshot", vec![], span),
                    span,
                );
                let iterator = b::method(pairs, "into_iter", vec![], span);
                let pair = self.temporary();
                let field = |index: usize| {
                    b::expr(
                        r::ExprKind::Field(
                            b::name(&pair, span),
                            rustc_span::Ident::new(
                                rustc_span::Symbol::intern(&index.to_string()),
                                span,
                            ),
                        ),
                        span,
                    )
                };
                let key = self.checked_argument_value(
                    field(0),
                    &key_type,
                    &Type::Str,
                    "**keywords",
                    span,
                )?;
                let value = self.coerce(field(1), &value_type, &element, span)?;
                let mut body = vec![b::stmt(
                    b::try_expr(
                        b::method(b::name(&name, span), "push_keyword", vec![key, value], span),
                        span,
                    ),
                    span,
                )];
                body.extend(self.refresh_traced_binding(&name, &element, span));
                statements.push(b::stmt(
                    b::expr(
                        r::ExprKind::ForLoop(Box::new(r::ForLoop {
                            pat: b::pattern(&pair, false, span),
                            iter: iterator,
                            body: b::block(body, span),
                            label: None,
                            kind: r::ForLoopKind::For,
                        })),
                        span,
                    ),
                    span,
                ));
            }
            statements.extend(self.refresh_traced_binding(&name, &element, span));
        }
        Ok(EvaluatedCall {
            statements,
            positional: vec![],
            keywords: BTreeMap::new(),
            keyword_order: vec![],
            dynamic_pack: Some(EvaluatedArgument { name, ty: element }),
        })
    }

    pub(super) fn call_iterator(
        &self,
        value: Box<r::Expr>,
        ty: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        Ok(match ty {
            Type::Tuple(items) => {
                let source = "py_call_tuple_source";
                let target = if items.is_empty() {
                    Type::None
                } else {
                    Type::union(items.clone())
                };
                let mut values = Vec::new();
                for (index, ty) in items.iter().enumerate() {
                    let field = b::expr(
                        r::ExprKind::Field(
                            b::name(source, span),
                            rustc_span::Ident::new(
                                rustc_span::Symbol::intern(&index.to_string()),
                                span,
                            ),
                        ),
                        span,
                    );
                    let field = b::method(field, "clone", vec![], span);
                    values.push(b::call(
                        "Ok",
                        vec![self.coerce(field, ty, &target, span)?],
                        span,
                    ));
                }
                let vector = b::call(
                    "Vec::from",
                    vec![b::expr(r::ExprKind::Array(values.into()), span)],
                    span,
                );
                let iterator = b::method(vector, "into_iter", vec![], span);
                b::block_expr(
                    vec![b::binding(
                        source,
                        Some(self.native_type(ty, span)?),
                        Some(value),
                        span,
                    )],
                    Some(iterator),
                    span,
                )
            }
            Type::List(_) | Type::Range | Type::TupleVar(_) | Type::Bytes => {
                b::method(value, "iter", vec![], span)
            }
            Type::Dict(..) | Type::Set(_) | Type::DictView(_, _) => {
                b::try_expr(b::method(value, "iter", vec![], span), span)
            }
            Type::Str => b::call(
                "pyrustc_runtime::str_iter",
                vec![b::borrow(value, span)],
                span,
            ),
            Type::Generator(..) => b::try_expr(
                b::call(
                    "pyrustc_runtime::PyIterable::py_iter",
                    vec![b::borrow(value, span)],
                    span,
                ),
                span,
            ),
            _ => return Err(format!("{ty} does not support argument unpacking")),
        })
    }

    pub(super) fn checked_argument_value(
        &self,
        value: Box<r::Expr>,
        source: &Type,
        target: &Type,
        name: &str,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        if self.native_accepts(target, source) {
            return self.coerce(value, source, target, span);
        }
        if source.is_exception() && target.is_exception() {
            let temporary = "py_checked_exception";
            let condition = self.variant_test(
                b::method(b::name(temporary, span), "clone", vec![], span),
                source,
                target,
                span,
            )?;
            let valid = self.coerce(b::name(temporary, span), source, target, span)?;
            let invalid = checked_call(
                "pyrustc_runtime::argument_type_error",
                vec![
                    b::lit_str(name, span),
                    b::lit_str(&target.to_string(), span),
                ],
                span,
            );
            let selected = b::expr(
                r::ExprKind::If(
                    condition,
                    b::block(
                        vec![r::Stmt {
                            id: r::DUMMY_NODE_ID,
                            kind: r::StmtKind::Expr(valid),
                            span,
                        }],
                        span,
                    ),
                    Some(invalid),
                ),
                span,
            );
            return Ok(b::block_expr(
                vec![b::binding(temporary, None, Some(value), span)],
                Some(selected),
                span,
            ));
        }
        if matches!(
            (source, target),
            (Type::Class(_), Type::Class(_)) | (Type::ClassObject(_), Type::ClassObject(_))
        ) {
            if let Some(converted) = self.class_coerce(value.clone(), source, target, span)? {
                return Ok(converted);
            }
        }
        if let Type::Union(items) = source {
            let temporary = "py_dynamic_argument";
            let first = b::try_expr(
                b::method(b::name(temporary, span), "as_a", vec![], span),
                span,
            );
            let rest = b::try_expr(
                b::method(b::name(temporary, span), "as_b", vec![], span),
                span,
            );
            let first = self.checked_argument_value(first, &items[0], target, name, span)?;
            let rest = self.checked_argument_value(
                rest,
                &Type::union(items[1..].to_vec()),
                target,
                name,
                span,
            )?;
            let condition = b::method(b::name(temporary, span), "is_a", vec![], span);
            let selected = b::expr(
                r::ExprKind::If(
                    condition,
                    b::block(
                        vec![r::Stmt {
                            id: r::DUMMY_NODE_ID,
                            kind: r::StmtKind::Expr(first),
                            span,
                        }],
                        span,
                    ),
                    Some(rest),
                ),
                span,
            );
            return Ok(b::block_expr(
                vec![b::binding(
                    temporary,
                    Some(self.native_type(source, span)?),
                    Some(value),
                    span,
                )],
                Some(selected),
                span,
            ));
        }
        if let Type::Union(items) = target {
            let temporary = "py_checked_union_target";
            let mut selected = checked_call(
                "pyrustc_runtime::argument_type_error",
                vec![
                    b::lit_str(name, span),
                    b::lit_str(&target.to_string(), span),
                ],
                span,
            );
            for item in items.iter().rev() {
                let condition = self.variant_test(
                    b::method(b::name(temporary, span), "clone", vec![], span),
                    source,
                    item,
                    span,
                )?;
                let valid = self.checked_argument_value(
                    b::method(b::name(temporary, span), "clone", vec![], span),
                    source,
                    item,
                    name,
                    span,
                )?;
                let valid = self.coerce(valid, item, target, span)?;
                selected = b::expr(
                    r::ExprKind::If(
                        condition,
                        b::block(
                            vec![r::Stmt {
                                id: r::DUMMY_NODE_ID,
                                kind: r::StmtKind::Expr(valid),
                                span,
                            }],
                            span,
                        ),
                        Some(selected),
                    ),
                    span,
                );
            }
            return Ok(b::block_expr(
                vec![b::binding(temporary, None, Some(value), span)],
                Some(selected),
                span,
            ));
        }
        Ok(b::block_expr(
            vec![b::stmt(value, span)],
            Some(b::try_expr(
                b::call(
                    "pyrustc_runtime::argument_type_error",
                    vec![
                        b::lit_str(name, span),
                        b::lit_str(&target.to_string(), span),
                    ],
                    span,
                ),
                span,
            )),
            span,
        ))
    }

    pub(super) fn bind_checked_arguments(
        &self,
        parameters: &[(String, Type)],
        layout: Option<&crate::frontend::CallLayout>,
        evaluated: &EvaluatedCall,
        span: Span,
        default: impl Fn(&str, &Type) -> Result<Box<r::Expr>, String>,
    ) -> Result<Vec<Box<r::Expr>>, String> {
        if evaluated.dynamic_pack.is_some() {
            return self.bind_dynamic_arguments(parameters, layout, evaluated, span, &default);
        }
        let mut arguments = Vec::new();
        let positional_names = layout
            .map(|layout| {
                layout
                    .positional
                    .iter()
                    .filter(|name| parameters.iter().any(|(parameter, _)| parameter == *name))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| parameters.iter().map(|(name, _)| name).collect());
        for (parameter, expected) in parameters {
            if layout.and_then(|layout| layout.vararg.as_ref()) == Some(parameter) {
                let Type::TupleVar(element) = expected else {
                    return Err("invalid variadic signature".into());
                };
                let values = evaluated
                    .positional
                    .iter()
                    .skip(positional_names.len())
                    .map(|argument| {
                        self.coerce(b::name(&argument.name, span), &argument.ty, element, span)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let array = b::expr(r::ExprKind::Array(values.into()), span);
                arguments.push(b::call(
                    "pyrustc_runtime::PyTuple::from_vec",
                    vec![b::call("Vec::from", vec![array], span)],
                    span,
                ));
                continue;
            }
            if layout.and_then(|layout| layout.kwarg.as_ref()) == Some(parameter) {
                let Type::Dict(_, element) = expected else {
                    return Err("invalid keyword variadic signature".into());
                };
                let name = "py_keyword_arguments";
                let mut statements = vec![b::binding(
                    name,
                    Some(self.native_type(expected, span)?),
                    Some(b::call("pyrustc_runtime::Dict::new", vec![], span)),
                    span,
                )];
                for keyword in &evaluated.keyword_order {
                    if parameters.iter().any(|(parameter, _)| {
                        parameter == keyword
                            && layout.is_none_or(|layout| {
                                !layout.positional_only.contains(parameter)
                                    && !layout.vararg.as_ref().is_some_and(|v| v == parameter)
                                    && !layout.kwarg.as_ref().is_some_and(|v| v == parameter)
                            })
                    }) {
                        continue;
                    }
                    let argument = &evaluated.keywords[keyword];
                    let value =
                        self.coerce(b::name(&argument.name, span), &argument.ty, element, span)?;
                    statements.push(b::stmt(
                        b::try_expr(
                            b::method(
                                b::name(name, span),
                                "set",
                                vec![
                                    b::call("String::from", vec![b::lit_str(keyword, span)], span),
                                    value,
                                ],
                                span,
                            ),
                            span,
                        ),
                        span,
                    ));
                }
                arguments.push(b::block_expr(statements, Some(b::name(name, span)), span));
                continue;
            }
            let position = positional_names
                .iter()
                .position(|name| **name == *parameter);
            let value = if let Some(argument) = position
                .and_then(|position| evaluated.positional.get(position))
                .or_else(|| {
                    if layout.is_some_and(|layout| layout.positional_only.contains(parameter)) {
                        None
                    } else {
                        evaluated.keywords.get(parameter)
                    }
                }) {
                self.coerce(b::name(&argument.name, span), &argument.ty, expected, span)?
            } else {
                default(parameter, expected)?
            };
            arguments.push(value);
        }
        Ok(arguments)
    }

    pub(super) fn validate_dynamic_arguments(
        &self,
        parameters: &[(String, Type)],
        layout: Option<&crate::frontend::CallLayout>,
        evaluated: &EvaluatedCall,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        if evaluated.dynamic_pack.is_none() {
            return Ok(b::unit(span));
        }
        self.dynamic_bound_arguments(parameters, layout, evaluated, span, &[])
    }

    fn dynamic_bound_arguments(
        &self,
        parameters: &[(String, Type)],
        layout: Option<&crate::frontend::CallLayout>,
        evaluated: &EvaluatedCall,
        span: Span,
        required: &[String],
    ) -> Result<Box<r::Expr>, String> {
        let pack = evaluated
            .dynamic_pack
            .as_ref()
            .ok_or("dynamic argument pack is absent")?;
        let positional = layout
            .map(|layout| {
                layout
                    .positional
                    .iter()
                    .filter(|name| parameters.iter().any(|(parameter, _)| parameter == *name))
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| parameters.iter().map(|(name, _)| name.clone()).collect());
        let positional_only = layout
            .map(|layout| {
                layout
                    .positional_only
                    .iter()
                    .filter(|name| parameters.iter().any(|(parameter, _)| parameter == *name))
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let keyword_only = layout
            .map(|layout| {
                layout
                    .keyword_only
                    .iter()
                    .filter(|name| parameters.iter().any(|(parameter, _)| parameter == *name))
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let names = |names: &[String]| {
            b::borrow(
                b::expr(
                    r::ExprKind::Array(
                        names
                            .iter()
                            .map(|name| b::lit_str(name, span))
                            .collect::<Vec<_>>()
                            .into(),
                    ),
                    span,
                ),
                span,
            )
        };
        Ok(b::try_expr(
            b::method(
                b::name(&pack.name, span),
                "bind",
                vec![
                    names(&positional),
                    names(&positional_only),
                    names(&keyword_only),
                    names(required),
                    b::lit_bool(layout.is_some_and(|layout| layout.vararg.is_some()), span),
                    b::lit_bool(layout.is_some_and(|layout| layout.kwarg.is_some()), span),
                ],
                span,
            ),
            span,
        ))
    }

    fn bind_dynamic_arguments(
        &self,
        parameters: &[(String, Type)],
        layout: Option<&crate::frontend::CallLayout>,
        evaluated: &EvaluatedCall,
        span: Span,
        default: &impl Fn(&str, &Type) -> Result<Box<r::Expr>, String>,
    ) -> Result<Vec<Box<r::Expr>>, String> {
        let pack = evaluated
            .dynamic_pack
            .as_ref()
            .ok_or("dynamic argument pack is absent")?;
        let implicit = |name: &String| {
            layout.is_some_and(|layout| {
                layout.vararg.as_ref() == Some(name) || layout.kwarg.as_ref() == Some(name)
            })
        };
        let required = parameters
            .iter()
            .filter(|(name, ty)| !implicit(name) && default(name, ty).is_err())
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        let mut arguments = Vec::new();
        for (parameter, expected) in parameters {
            let bound =
                self.dynamic_bound_arguments(parameters, layout, evaluated, span, &required)?;
            let mut statements = vec![b::binding("py_bound_arguments", None, Some(bound), span)];
            let value = if layout.and_then(|layout| layout.vararg.as_ref()) == Some(parameter) {
                let Type::TupleVar(element) = expected else {
                    return Err("invalid variadic argument type".into());
                };
                statements.push(b::binding(
                    "py_bound_values",
                    Some(b::ty_path(
                        "Vec",
                        vec![self.native_type(element, span)?],
                        span,
                    )),
                    Some(b::call("Vec::new", vec![], span)),
                    span,
                ));
                let source =
                    b::method(b::name("py_bound_arguments", span), "varargs", vec![], span);
                let item = self.checked_argument_value(
                    b::name("py_bound_item", span),
                    &pack.ty,
                    element,
                    parameter,
                    span,
                )?;
                let body = vec![b::stmt(
                    b::method(b::name("py_bound_values", span), "push", vec![item], span),
                    span,
                )];
                statements.push(b::stmt(
                    b::expr(
                        r::ExprKind::ForLoop(Box::new(r::ForLoop {
                            pat: b::pattern("py_bound_item", false, span),
                            iter: source,
                            body: b::block(body, span),
                            label: None,
                            kind: r::ForLoopKind::For,
                        })),
                        span,
                    ),
                    span,
                ));
                b::call(
                    "pyrustc_runtime::PyTuple::from_vec",
                    vec![b::name("py_bound_values", span)],
                    span,
                )
            } else if layout.and_then(|layout| layout.kwarg.as_ref()) == Some(parameter) {
                let Type::Dict(_, element) = expected else {
                    return Err("invalid keyword variadic argument type".into());
                };
                statements.push(b::binding(
                    "py_bound_values",
                    Some(self.native_type(expected, span)?),
                    Some(b::call("pyrustc_runtime::Dict::new", vec![], span)),
                    span,
                ));
                let source = b::method(b::name("py_bound_arguments", span), "kwargs", vec![], span);
                let field = |index: usize| {
                    b::expr(
                        r::ExprKind::Field(
                            b::name("py_bound_item", span),
                            rustc_span::Ident::new(
                                rustc_span::Symbol::intern(&index.to_string()),
                                span,
                            ),
                        ),
                        span,
                    )
                };
                let item =
                    self.checked_argument_value(field(1), &pack.ty, element, parameter, span)?;
                let body = vec![b::stmt(
                    b::try_expr(
                        b::method(
                            b::name("py_bound_values", span),
                            "set",
                            vec![field(0), item],
                            span,
                        ),
                        span,
                    ),
                    span,
                )];
                statements.push(b::stmt(
                    b::expr(
                        r::ExprKind::ForLoop(Box::new(r::ForLoop {
                            pat: b::pattern("py_bound_item", false, span),
                            iter: source,
                            body: b::block(body, span),
                            label: None,
                            kind: r::ForLoopKind::For,
                        })),
                        span,
                    ),
                    span,
                ));
                b::name("py_bound_values", span)
            } else {
                let supplied = b::method(
                    b::name("py_bound_arguments", span),
                    "argument",
                    vec![b::lit_str(parameter, span)],
                    span,
                );
                let value = self.checked_argument_value(
                    b::name("py_bound_item", span),
                    &pack.ty,
                    expected,
                    parameter,
                    span,
                )?;
                let fallback = default(parameter, expected).unwrap_or_else(|_| {
                    b::try_expr(
                        b::call(
                            "pyrustc_runtime::missing_argument",
                            vec![b::lit_str(parameter, span)],
                            span,
                        ),
                        span,
                    )
                });
                let some = Box::new(r::Pat {
                    id: r::DUMMY_NODE_ID,
                    kind: r::PatKind::TupleStruct(
                        None,
                        b::path("Some", span),
                        vec![*b::pattern("py_bound_item", false, span)].into(),
                    ),
                    span,
                });
                let none = Box::new(r::Pat {
                    id: r::DUMMY_NODE_ID,
                    kind: r::PatKind::Path(None, b::path("None", span)),
                    span,
                });
                let arm = |pat, body| r::Arm {
                    attrs: Default::default(),
                    pat,
                    guard: None,
                    body: Some(body),
                    span,
                    id: r::DUMMY_NODE_ID,
                    is_placeholder: false,
                };
                b::expr(
                    r::ExprKind::Match(
                        supplied,
                        vec![arm(some, value), arm(none, fallback)].into(),
                        r::MatchKind::Prefix,
                    ),
                    span,
                )
            };
            arguments.push(b::block_expr(statements, Some(value), span));
        }
        Ok(arguments)
    }

    fn builtin_call(
        &self,
        function: &str,
        call: &p::ExprCall,
        evaluated: &EvaluatedCall,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let arguments = &evaluated.positional;
        let first = arguments.first();
        let first_value = || {
            first
                .map(|argument| b::name(&argument.name, span))
                .ok_or_else(|| format!("{function} requires an argument"))
        };
        match function {
            "print" => {
                let values = arguments
                    .iter()
                    .map(|argument| {
                        checked_call(
                            "pyrustc_runtime::str_value",
                            vec![b::borrow(b::name(&argument.name, span), span)],
                            span,
                        )
                    })
                    .collect::<Vec<_>>();
                let values = b::expr(r::ExprKind::Array(values.into()), span);
                let separator = evaluated
                    .keywords
                    .get("sep")
                    .map(|argument| {
                        b::method(b::name(&argument.name, span), "as_str", vec![], span)
                    })
                    .unwrap_or_else(|| b::lit_str(" ", span));
                let ending = evaluated
                    .keywords
                    .get("end")
                    .map(|argument| {
                        b::method(b::name(&argument.name, span), "as_str", vec![], span)
                    })
                    .unwrap_or_else(|| b::lit_str("\n", span));
                Ok(checked_call(
                    "pyrustc_runtime::print_with",
                    vec![b::borrow(values, span), separator, ending],
                    span,
                ))
            }
            "len" => {
                let argument = first.ok_or("len requires an argument")?;
                if let Some(value) = self.class_length(first_value()?, &argument.ty, span)? {
                    return Ok(value);
                }
                match &argument.ty {
                    Type::Tuple(items) => Ok(b::lit_int(items.len() as i64, span)),
                    Type::Str => Ok(checked_call(
                        "pyrustc_runtime::str_len",
                        vec![b::borrow(first_value()?, span)],
                        span,
                    )),
                    _ => Ok(b::try_expr(
                        b::method(first_value()?, "len", vec![], span),
                        span,
                    )),
                }
            }
            "range" => {
                let mut values = arguments
                    .iter()
                    .map(|argument| b::name(&argument.name, span))
                    .collect::<Vec<_>>();
                let (start, stop, step) = match values.len() {
                    1 => (b::lit_int(0, span), values.remove(0), b::lit_int(1, span)),
                    2 => (values.remove(0), values.remove(0), b::lit_int(1, span)),
                    3 => (values.remove(0), values.remove(0), values.remove(0)),
                    _ => return Err("range requires one to three arguments".to_owned()),
                };
                Ok(checked_call(
                    "pyrustc_runtime::PyRange::new",
                    vec![start, stop, step],
                    span,
                ))
            }
            "str" => Ok(match first {
                None => b::call("String::new", vec![], span),
                Some(_) => checked_call(
                    "pyrustc_runtime::str_value",
                    vec![b::borrow(first_value()?, span)],
                    span,
                ),
            }),
            "repr" => Ok(checked_call(
                "pyrustc_runtime::repr_value",
                vec![b::borrow(first_value()?, span)],
                span,
            )),
            "input" => {
                let prompt = if let Some(argument) = first {
                    b::borrow(b::name(&argument.name, span), span)
                } else {
                    b::lit_str("", span)
                };
                Ok(checked_call("pyrustc_runtime::input", vec![prompt], span))
            }
            "bool" => Ok(match first {
                None => b::lit_bool(false, span),
                Some(_) => checked_call(
                    "pyrustc_runtime::truthy",
                    vec![b::borrow(first_value()?, span)],
                    span,
                ),
            }),
            "int" | "float" => match first {
                None if function == "int" => Ok(b::lit_int(0, span)),
                None => Ok(b::lit_float(0.0, span)),
                Some(argument) => convert_numeric(function, first_value()?, &argument.ty, span),
            },
            "abs" => {
                let argument = first.ok_or("abs requires an argument")?;
                if argument.ty == Type::Float {
                    Ok(checked_call(
                        "pyrustc_runtime::fresh_float",
                        vec![b::method(first_value()?, "abs", vec![], span)],
                        span,
                    ))
                } else {
                    let value = if argument.ty == Type::Bool {
                        cast(first_value()?, "i64", span)
                    } else {
                        first_value()?
                    };
                    Ok(checked_call("pyrustc_runtime::int_abs", vec![value], span))
                }
            }
            "min" | "max" if arguments.len() > 1 => {
                let values = arguments
                    .iter()
                    .map(|argument| b::name(&argument.name, span))
                    .collect::<Vec<_>>();
                let values = b::expr(r::ExprKind::Array(values.into()), span);
                Ok(checked_call(
                    &format!("pyrustc_runtime::{function}_values"),
                    vec![b::borrow(values, span)],
                    span,
                ))
            }
            "min" | "max" | "sum" => {
                let argument = first.ok_or_else(|| format!("{function} requires an iterable"))?;
                let iterable = self.iterable_argument(argument, None, span)?;
                Ok(checked_call(
                    &format!("pyrustc_runtime::iterable_{function}"),
                    vec![b::borrow(iterable, span)],
                    span,
                ))
            }
            "list" | "set" => {
                let ty = self.kind(&p::Expr::Call(call.clone()))?;
                let item = match &ty {
                    Type::List(item)
                    | Type::Set(item)
                    | Type::TupleVar(item)
                    | Type::DictView(_, item) => item.as_ref(),
                    _ => return Err("container constructor has no element type".to_owned()),
                };
                if let Some(argument) = first {
                    let iterable = self.iterable_argument(argument, Some(item), span)?;
                    let function = if function == "list" {
                        "collect_iterable"
                    } else {
                        "set_from_iterable"
                    };
                    Ok(checked_call(
                        &format!("pyrustc_runtime::{function}"),
                        vec![b::borrow(iterable, span)],
                        span,
                    ))
                } else {
                    let name = if function == "list" { "List" } else { "Set" };
                    Ok(b::call(
                        &format!("pyrustc_runtime::{name}::new"),
                        vec![],
                        span,
                    ))
                }
            }
            "dict" => Ok(b::call("pyrustc_runtime::Dict::new", vec![], span)),
            name if crate::frontend::is_exception_type_name(name) => {
                let kind = if matches!(name, "OSError" | "EnvironmentError" | "WindowsError") {
                    "IOError"
                } else {
                    name
                };
                Ok(checked_call(
                    "pyrustc_runtime::construct_exception",
                    vec![
                        b::name(&format!("pyrustc_runtime::ErrorKind::{kind}"), span),
                        self.exception_values(evaluated, span, true)?,
                        self.exception_keyword_values(evaluated, span)?,
                    ],
                    span,
                ))
            }
            _ => Err(self.error(
                call,
                "callable value or built-in has no native lowering yet",
            )),
        }
    }

    pub(super) fn exception_values(
        &self,
        evaluated: &EvaluatedCall,
        span: Span,
        allow_keywords: bool,
    ) -> Result<Box<r::Expr>, String> {
        let mut statements = Vec::new();
        let values = if let Some(pack) = &evaluated.dynamic_pack {
            if !allow_keywords {
                statements.push(b::stmt(
                    b::try_expr(
                        b::method(b::name(&pack.name, span), "reject_keywords", vec![], span),
                        span,
                    ),
                    span,
                ));
            }
            let values = "py_exception_arguments";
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
            let argument = "py_exception_argument";
            let encoded = self.exception_argument(b::name(argument, span), &pack.ty, span)?;
            let body = vec![b::stmt(
                b::method(b::name(values, span), "push", vec![encoded], span),
                span,
            )];
            statements.push(b::stmt(
                b::expr(
                    r::ExprKind::ForLoop(Box::new(r::ForLoop {
                        pat: b::pattern(argument, false, span),
                        iter: b::method(
                            b::name(&pack.name, span),
                            "positional_values",
                            vec![],
                            span,
                        ),
                        body: b::block(body, span),
                        label: None,
                        kind: r::ForLoopKind::For,
                    })),
                    span,
                ),
                span,
            ));
            b::name(values, span)
        } else {
            if !allow_keywords && !evaluated.keywords.is_empty() {
                statements.push(b::stmt(
                    b::try_expr(
                        b::call("pyrustc_runtime::exception_keyword_error", vec![], span),
                        span,
                    ),
                    span,
                ));
            }
            let arguments = evaluated
                .positional
                .iter()
                .map(|argument| {
                    self.exception_argument(b::name(&argument.name, span), &argument.ty, span)
                })
                .collect::<Result<Vec<_>, _>>()?;
            b::call(
                "Vec::from",
                vec![b::expr(r::ExprKind::Array(arguments.into()), span)],
                span,
            )
        };
        Ok(b::block_expr(statements, Some(values), span))
    }

    pub(super) fn exception_keyword_values(
        &self,
        evaluated: &EvaluatedCall,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        if let Some(pack) = &evaluated.dynamic_pack {
            let name = "py_exception_keywords";
            let pair = "py_exception_keyword";
            let field = |index: usize| {
                b::expr(
                    r::ExprKind::Field(
                        b::name(pair, span),
                        rustc_span::Ident::new(
                            rustc_span::Symbol::intern(&index.to_string()),
                            span,
                        ),
                    ),
                    span,
                )
            };
            let encoded = self.exception_argument(field(1), &pack.ty, span)?;
            let value = b::expr(r::ExprKind::Tup(vec![field(0), encoded].into()), span);
            let body = vec![b::stmt(
                b::method(b::name(name, span), "push", vec![value], span),
                span,
            )];
            let loop_ = b::expr(
                r::ExprKind::ForLoop(Box::new(r::ForLoop {
                    pat: b::pattern(pair, false, span),
                    iter: b::method(b::name(&pack.name, span), "keyword_values", vec![], span),
                    body: b::block(body, span),
                    label: None,
                    kind: r::ForLoopKind::For,
                })),
                span,
            );
            return Ok(b::block_expr(
                vec![
                    b::binding(name, None, Some(b::call("Vec::new", vec![], span)), span),
                    b::stmt(loop_, span),
                ],
                Some(b::name(name, span)),
                span,
            ));
        }
        let values = evaluated
            .keyword_order
            .iter()
            .map(|name| {
                let argument = &evaluated.keywords[name];
                let key = b::call("String::from", vec![b::lit_str(name, span)], span);
                let value =
                    self.exception_argument(b::name(&argument.name, span), &argument.ty, span)?;
                Ok(b::expr(r::ExprKind::Tup(vec![key, value].into()), span))
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(b::call(
            "Vec::from",
            vec![b::expr(r::ExprKind::Array(values.into()), span)],
            span,
        ))
    }

    pub(super) fn exception_argument(
        &self,
        value: Box<r::Expr>,
        source: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        if let Type::Union(items) = source {
            let name = "py_exception_union";
            let first = self.exception_argument(
                b::try_expr(b::method(b::name(name, span), "as_a", vec![], span), span),
                &items[0],
                span,
            )?;
            let rest = self.exception_argument(
                b::try_expr(b::method(b::name(name, span), "as_b", vec![], span), span),
                &Type::union(items[1..].to_vec()),
                span,
            )?;
            let condition = b::method(b::name(name, span), "is_a", vec![], span);
            return Ok(b::block_expr(
                vec![b::binding(name, None, Some(value), span)],
                Some(b::expr(
                    r::ExprKind::If(
                        condition,
                        b::block(
                            vec![r::Stmt {
                                id: r::DUMMY_NODE_ID,
                                kind: r::StmtKind::Expr(first),
                                span,
                            }],
                            span,
                        ),
                        Some(rest),
                    ),
                    span,
                )),
                span,
            ));
        }
        let constructor = if source.is_thread_safe_in(&self.program.classes) {
            "pyrustc_runtime::ExceptionArgument::send"
        } else {
            "pyrustc_runtime::ExceptionArgument::local"
        };
        Ok(b::call(constructor, vec![value], span))
    }

    fn container_method(
        &self,
        receiver: &str,
        receiver_type: &Type,
        method: &str,
        arguments: &[EvaluatedArgument],
        result_type: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let value = || b::name(receiver, span);
        let first = || {
            arguments
                .first()
                .map(|argument| b::name(&argument.name, span))
                .ok_or_else(|| format!("{method} requires an argument"))
        };
        match (receiver_type, method) {
            (Type::Dict(_, _), "keys" | "values" | "items") => Ok(b::try_expr(
                b::method(value(), &format!("{method}_view"), vec![], span),
                span,
            )),
            (Type::List(item), "append") => {
                let argument = arguments.first().ok_or("append requires a value")?;
                let argument = self.coerce(first()?, &argument.ty, item, span)?;
                Ok(b::try_expr(
                    b::method(value(), method, vec![argument], span),
                    span,
                ))
            }
            (Type::List(item), "count" | "index") => {
                let argument = arguments.first().ok_or("list search requires a needle")?;
                let needle = self.coerce(first()?, &argument.ty, item, span)?;
                Ok(b::try_expr(
                    b::method(value(), method, vec![b::borrow(needle, span)], span),
                    span,
                ))
            }
            (Type::List(_), "pop") => {
                let index = if arguments.is_empty() {
                    b::name("None", span)
                } else {
                    b::call("Some", vec![first()?], span)
                };
                Ok(b::try_expr(
                    b::method(value(), method, vec![index], span),
                    span,
                ))
            }
            (Type::List(item), "extend") => {
                let argument = arguments.first().ok_or("extend requires an iterable")?;
                let iterable = self.iterable_argument(argument, Some(item), span)?;
                Ok(checked_call(
                    "pyrustc_runtime::extend_iterable",
                    vec![b::borrow(value(), span), b::borrow(iterable, span)],
                    span,
                ))
            }
            (Type::List(_), "clear" | "copy")
            | (Type::Set(_), "clear")
            | (Type::Dict(_, _), "clear") => {
                Ok(b::try_expr(b::method(value(), method, vec![], span), span))
            }
            (Type::Set(item), "add") => {
                let argument = arguments.first().ok_or("add requires a value")?;
                let argument = self.coerce(first()?, &argument.ty, item, span)?;
                Ok(b::try_expr(
                    b::method(value(), method, vec![argument], span),
                    span,
                ))
            }
            (Type::Set(item), "discard" | "remove") | (Type::Dict(item, _), "pop") => {
                let argument = arguments.first().ok_or("method requires a key")?;
                let key = self.coerce(first()?, &argument.ty, item, span)?;
                Ok(b::try_expr(
                    b::method(value(), method, vec![b::borrow(key, span)], span),
                    span,
                ))
            }
            (Type::Dict(key_type, item), "get") => {
                let found = "py_dictionary_lookup";
                let argument = arguments.first().ok_or("get requires a key")?;
                let key = self.coerce(first()?, &argument.ty, key_type, span)?;
                let lookup = b::try_expr(
                    b::method(value(), "lookup", vec![b::borrow(key, span)], span),
                    span,
                );
                let condition = b::method(b::name(found, span), "is_some", vec![], span);
                let present = b::method(b::name(found, span), "unwrap", vec![], span);
                let present = self.coerce(present, item, result_type, span)?;
                let missing = if let Some(default) = arguments.get(1) {
                    self.coerce(b::name(&default.name, span), &default.ty, result_type, span)?
                } else {
                    self.coerce(b::unit(span), &Type::None, result_type, span)?
                };
                let present = b::block(
                    vec![r::Stmt {
                        id: r::DUMMY_NODE_ID,
                        kind: r::StmtKind::Expr(present),
                        span,
                    }],
                    span,
                );
                let select = b::expr(
                    r::ExprKind::If(
                        condition,
                        present,
                        Some(b::block_expr(vec![], Some(missing), span)),
                    ),
                    span,
                );
                Ok(b::block_expr(
                    vec![b::binding(found, None, Some(lookup), span)],
                    Some(select),
                    span,
                ))
            }
            (Type::Str, "upper" | "lower") => {
                let native = if method == "upper" {
                    "to_uppercase"
                } else {
                    "to_lowercase"
                };
                Ok(b::method(value(), native, vec![], span))
            }
            (Type::Str, "encode") => Ok(b::call(
                "pyrustc_runtime::str_encode_utf8",
                vec![b::borrow(value(), span)],
                span,
            )),
            (Type::Bytes, "decode") => Ok(b::try_expr(
                b::method(value(), "decode_utf8", vec![], span),
                span,
            )),
            (Type::Str, "strip" | "split") => {
                let native = if method == "strip" {
                    "str_strip"
                } else {
                    "str_split_whitespace"
                };
                Ok(b::call(
                    &format!("pyrustc_runtime::{native}"),
                    vec![b::borrow(value(), span)],
                    span,
                ))
            }
            (Type::Str, "startswith" | "endswith") => {
                let native = if method == "startswith" {
                    "starts_with"
                } else {
                    "ends_with"
                };
                let pattern = b::method(first()?, "as_str", vec![], span);
                Ok(b::method(value(), native, vec![pattern], span))
            }
            _ => Err(format!(
                "method {receiver_type}.{method} has no native lowering yet"
            )),
        }
    }

    fn iterable_argument(
        &self,
        argument: &EvaluatedArgument,
        expected_item: Option<&Type>,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let Type::Tuple(items) = &argument.ty else {
            return Ok(b::name(&argument.name, span));
        };
        let element = argument
            .ty
            .iterable_element()
            .or_else(|| expected_item.cloned())
            .ok_or("empty tuple requires an explicit iterable element type")?;
        let values = items
            .iter()
            .enumerate()
            .map(|(index, ty)| {
                let field =
                    rustc_span::Ident::new(rustc_span::Symbol::intern(&index.to_string()), span);
                let value = b::expr(
                    r::ExprKind::Field(b::name(&argument.name, span), field),
                    span,
                );
                let value = b::method(value, "clone", vec![], span);
                self.coerce(value, ty, &element, span)
            })
            .collect::<Result<Vec<_>, String>>()?;
        let array = b::expr(r::ExprKind::Array(values.into()), span);
        Ok(b::call(
            "pyrustc_runtime::List::from_vec",
            vec![b::call("Vec::from", vec![array], span)],
            span,
        ))
    }

    fn instance_annotation_test(
        &self,
        value: Box<r::Expr>,
        source: &Type,
        annotation: &p::Expr,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        if let p::Expr::Name(name) = annotation {
            if self.program.classes.contains_key(name.id.as_str()) {
                return self.instance_test(value, source, &Type::Class(name.id.to_string()), span);
            }
            if crate::frontend::is_exception_type_name(name.id.as_str())
                || self
                    .program
                    .exception_classes
                    .contains_key(name.id.as_str())
            {
                if self
                    .program
                    .exception_classes
                    .contains_key(name.id.as_str())
                {
                    let temporary = "py_exception_instance_value";
                    let test = self.error_instance_test(
                        b::name(temporary, span),
                        source,
                        name.id.as_str(),
                        span,
                    );
                    return Ok(b::block_expr(
                        vec![
                            b::binding(temporary, None, Some(value), span),
                            b::stmt(self.ensure_exception_defined(name.id.as_str(), span)?, span),
                        ],
                        Some(test),
                        span,
                    ));
                }
                return Ok(self.error_instance_test(value, source, name.id.as_str(), span));
            }
        }
        if let p::Expr::BinOp(union) = annotation {
            if union.op == p::Operator::BitOr {
                let name = "py_isinstance_argument";
                let left = self.instance_annotation_test(
                    b::method(b::name(name, span), "clone", vec![], span),
                    source,
                    &union.left,
                    span,
                )?;
                let right = self.instance_annotation_test(
                    b::method(b::name(name, span), "clone", vec![], span),
                    source,
                    &union.right,
                    span,
                )?;
                let test = b::binary(r::BinOpKind::Or, left, right, span);
                return Ok(b::block_expr(
                    vec![b::binding(name, None, Some(value), span)],
                    Some(test),
                    span,
                ));
            }
        }
        let target = annotation_type(annotation)?;
        self.instance_test(value, source, &target, span)
    }

    fn error_instance_test(
        &self,
        value: Box<r::Expr>,
        source: &Type,
        selector: &str,
        span: Span,
    ) -> Box<r::Expr> {
        if source.is_exception() {
            return b::method(value, "matches", vec![b::lit_str(selector, span)], span);
        }
        let name = "py_exception_type_value";
        let result = if let Type::Union(items) = source {
            let condition = b::method(b::name(name, span), "is_a", vec![], span);
            let first = self.error_instance_test(
                b::try_expr(b::method(b::name(name, span), "as_a", vec![], span), span),
                &items[0],
                selector,
                span,
            );
            let remaining = self.error_instance_test(
                b::try_expr(b::method(b::name(name, span), "as_b", vec![], span), span),
                &Type::union(items[1..].to_vec()),
                selector,
                span,
            );
            let first = b::block(
                vec![r::Stmt {
                    id: r::DUMMY_NODE_ID,
                    kind: r::StmtKind::Expr(first),
                    span,
                }],
                span,
            );
            b::expr(
                r::ExprKind::If(
                    condition,
                    first,
                    Some(b::block_expr(vec![], Some(remaining), span)),
                ),
                span,
            )
        } else {
            b::lit_bool(false, span)
        };
        b::block_expr(
            vec![b::binding(name, None, Some(value), span)],
            Some(result),
            span,
        )
    }

    fn instance_test(
        &self,
        value: Box<r::Expr>,
        source: &Type,
        target: &Type,
        span: Span,
    ) -> Result<Box<r::Expr>, String> {
        let Type::Union(targets) = target else {
            return self.variant_test(value, source, target, span);
        };
        let name = "py_isinstance_value";
        let tests = targets
            .iter()
            .map(|target| {
                self.variant_test(
                    b::method(b::name(name, span), "clone", vec![], span),
                    source,
                    target,
                    span,
                )
            })
            .collect::<Result<Vec<_>, String>>()?;
        let test = tests
            .into_iter()
            .reduce(|left, right| b::binary(r::BinOpKind::Or, left, right, span))
            .unwrap_or_else(|| b::lit_bool(false, span));
        Ok(b::block_expr(
            vec![b::binding(name, None, Some(value), span)],
            Some(test),
            span,
        ))
    }
}

fn checked_call(function: &str, arguments: Vec<Box<r::Expr>>, span: Span) -> Box<r::Expr> {
    b::try_expr(b::call(function, arguments, span), span)
}

fn cast(value: Box<r::Expr>, ty: &str, span: Span) -> Box<r::Expr> {
    b::expr(r::ExprKind::Cast(value, b::ty_path(ty, vec![], span)), span)
}

fn convert_numeric(
    function: &str,
    value: Box<r::Expr>,
    source: &Type,
    span: Span,
) -> Result<Box<r::Expr>, String> {
    Ok(match (function, source) {
        ("int", Type::Int) | ("float", Type::Float) => value,
        ("int", Type::Bool) => cast(value, "i64", span),
        ("int", Type::Float) => checked_call("pyrustc_runtime::int_from_float", vec![value], span),
        ("int", Type::Str) => checked_call(
            "pyrustc_runtime::int_from_str",
            vec![b::borrow(value, span)],
            span,
        ),
        ("float", Type::Int) => cast(value, "f64", span),
        ("float", Type::Bool) => cast(cast(value, "i64", span), "f64", span),
        ("float", Type::Str) => checked_call(
            "pyrustc_runtime::float_from_str",
            vec![b::borrow(value, span)],
            span,
        ),
        _ => {
            return Err(format!(
                "{function} conversion from {source} has no native lowering"
            ));
        }
    })
}

fn annotation_type(expression: &p::Expr) -> Result<Type, String> {
    match expression {
        p::Expr::Name(name) => match name.id.as_str() {
            "int" => Ok(Type::Int),
            "float" => Ok(Type::Float),
            "bool" => Ok(Type::Bool),
            "str" => Ok(Type::Str),
            "bytes" => Ok(Type::Bytes),
            "None" => Ok(Type::None),
            "range" => Ok(Type::Range),
            other if crate::frontend::is_exception_type_name(other) => Ok(Type::Error),
            other => Err(format!(
                "type {other} has no native isinstance lowering yet"
            )),
        },
        p::Expr::Constant(constant) if constant.value == p::Constant::None => Ok(Type::None),
        p::Expr::BinOp(binary) if binary.op == p::Operator::BitOr => Ok(Type::union([
            annotation_type(&binary.left)?,
            annotation_type(&binary.right)?,
        ])),
        p::Expr::Subscript(subscript) => {
            let p::Expr::Name(name) = &*subscript.value else {
                return Err("isinstance requires an explicit supported type".to_owned());
            };
            let parts = match &*subscript.slice {
                p::Expr::Tuple(tuple) => tuple.elts.iter().collect::<Vec<_>>(),
                other => vec![other],
            };
            let types = parts
                .into_iter()
                .map(annotation_type)
                .collect::<Result<Vec<_>, _>>()?;
            match (name.id.as_str(), types.as_slice()) {
                ("list", [item]) => Ok(Type::List(Box::new(item.clone()))),
                ("set", [item]) => Ok(Type::Set(Box::new(item.clone()))),
                ("dict", [key, value]) => {
                    Ok(Type::Dict(Box::new(key.clone()), Box::new(value.clone())))
                }
                ("tuple", _) => Ok(Type::Tuple(types)),
                ("Optional", [item]) => Ok(Type::union([item.clone(), Type::None])),
                ("Union", _) => Ok(Type::union(types)),
                _ => Err("type annotation has no native isinstance lowering yet".to_owned()),
            }
        }
        _ => Err("type annotation has no native isinstance lowering yet".to_owned()),
    }
}
