use std::collections::BTreeMap;

use super::{Lowering, Span, Type, b, p, r};
use crate::sdk::{CallbackKind, FunctionInfo};
use rustpython_ast::Ranged;

impl Lowering<'_> {
    /// Canonical SDK spellings are ordinary identifiers inside Python scopes.
    /// Mirror frontend name resolution before choosing a native symbol, for
    /// both direct calls and first-class callable/constructor expressions.
    fn sdk_name_is_shadowed(&self, name: &str) -> bool {
        self.variables.contains_key(name)
            || self.program.globals.contains_key(name)
            || self.program.functions.contains_key(name)
            || self.program.classes.contains_key(name)
            || self.program.exception_classes.contains_key(name)
    }

    pub(super) fn sdk_call(&mut self, call: &p::ExprCall) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Name(name) = &*call.func else {
            return Ok(None);
        };
        if self.sdk_name_is_shadowed(name.id.as_str()) {
            return Ok(None);
        }
        let function = self
            .program
            .sdk
            .functions
            .get(name.id.as_str())
            .cloned()
            .or_else(|| {
                self.program
                    .sdk
                    .type_for_symbol(name.id.as_str())
                    .and_then(|native| native.constructor.clone())
            });
        let Some(function) = function else {
            return Ok(None);
        };
        self.sdk_invoke(&function, call, None).map(Some)
    }

    pub(super) fn sdk_method_call(
        &mut self,
        call: &p::ExprCall,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Attribute(attribute) = &*call.func else {
            return Ok(None);
        };
        let Type::Native { name, .. } = self.kind(&attribute.value)? else {
            return Ok(None);
        };
        let function = self
            .program
            .sdk
            .types
            .get(&name)
            .and_then(|native| native.methods.get(attribute.attr.as_str()))
            .cloned()
            .ok_or_else(|| self.error(call, "SDK method metadata is missing"))?;
        self.sdk_invoke(&function, call, Some(&attribute.value))
            .map(Some)
    }

    fn sdk_invoke(
        &mut self,
        function: &FunctionInfo,
        call: &p::ExprCall,
        receiver: Option<&p::Expr>,
    ) -> Result<Box<r::Expr>, String> {
        let span = self.span(call);
        let mut statements = Vec::new();
        let mut arguments = Vec::new();
        if let Some(receiver) = receiver {
            let value = self.expression(receiver)?;
            let name = self.temporary();
            statements.extend(self.traced_binding(
                &name,
                None,
                value,
                &self.kind(receiver)?,
                self.span(receiver),
            )?);
            arguments.push(b::name(&name, span));
        }
        let mut ordered = call
            .args
            .iter()
            .enumerate()
            .map(|(index, argument)| (u32::from(argument.start()), index, argument))
            .collect::<Vec<_>>();
        for keyword in &call.keywords {
            let index = function
                .parameters
                .iter()
                .position(|parameter| {
                    keyword
                        .arg
                        .as_ref()
                        .is_some_and(|name| name.as_str() == parameter.name)
                })
                .ok_or_else(|| {
                    self.error(&keyword.value, "SDK keyword has no checked parameter")
                })?;
            ordered.push((keyword.value.start().into(), index, &keyword.value));
        }
        ordered.sort_by_key(|(offset, _, _)| *offset);
        let mut bound = BTreeMap::new();
        for (_, index, expression) in ordered {
            let parameter = function
                .parameters
                .get(index)
                .ok_or_else(|| self.error(expression, "SDK argument has no parameter"))?;
            let value = self.expression(expression)?;
            let value = self.coerce(
                value,
                &self.kind(expression)?,
                &parameter.ty,
                self.span(expression),
            )?;
            let name = self.temporary();
            statements.extend(self.traced_binding(
                &name,
                None,
                value,
                &parameter.ty,
                self.span(expression),
            )?);
            bound.insert(index, name);
        }
        for (index, parameter) in function.parameters.iter().enumerate() {
            let name = bound
                .get(&index)
                .ok_or("SDK required argument is missing")?;
            let mut value = b::name(name, span);
            if parameter.callback == Some(CallbackKind::Thread) {
                let (filename, line) = self.sdk_source(call);
                value = b::try_expr(
                    b::method(
                        value,
                        "thread_callable_at",
                        vec![b::lit_str(&filename, span), b::lit_int(line as i64, span)],
                        span,
                    ),
                    span,
                );
            }
            arguments.push(value);
        }
        let value = b::call(&function.rust_path, arguments, span);
        let value = if function.fallible {
            let (filename, line) = self.sdk_source(call);
            b::try_expr(
                b::call(
                    "pyrustc_runtime::at_source",
                    vec![
                        value,
                        b::lit_str(&filename, span),
                        b::lit_int(line as i64, span),
                        b::lit_str(&function.python_name, span),
                    ],
                    span,
                ),
                span,
            )
        } else {
            value
        };
        Ok(b::block_expr(statements, Some(value), span))
    }

    pub(super) fn sdk_expression(
        &mut self,
        expression: &p::Expr,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let (function, receiver) = match expression {
            p::Expr::Name(name) => {
                if self.sdk_name_is_shadowed(name.id.as_str()) {
                    return Ok(None);
                }
                let function = self
                    .program
                    .sdk
                    .functions
                    .get(name.id.as_str())
                    .cloned()
                    .or_else(|| {
                        self.program
                            .sdk
                            .type_for_symbol(name.id.as_str())
                            .and_then(|native| native.constructor.clone())
                    });
                let Some(function) = function else {
                    return Ok(None);
                };
                (function, None)
            }
            p::Expr::Attribute(attribute) => {
                let Type::Native { name, .. } = self.kind(&attribute.value)? else {
                    return Ok(None);
                };
                let Some(function) = self
                    .program
                    .sdk
                    .types
                    .get(&name)
                    .and_then(|native| native.methods.get(attribute.attr.as_str()))
                    .cloned()
                else {
                    return Ok(None);
                };
                (function, Some(&*attribute.value))
            }
            _ => return Ok(None),
        };
        let span = self.span(expression);
        let mut captures = Vec::new();
        let mut arguments = Vec::new();
        let receiver_thread_safe = receiver.is_none_or(|receiver| {
            self.kind(receiver)
                .is_ok_and(|ty| ty.is_thread_safe_value())
        });
        let receiver_name = self.temporary();
        if let Some(receiver) = receiver {
            let value = self.expression(receiver)?;
            captures.extend(self.traced_binding(
                &receiver_name,
                None,
                value,
                &self.kind(receiver)?,
                span,
            )?);
            arguments.push(b::method(
                b::name(&receiver_name, span),
                "clone",
                vec![],
                span,
            ));
        }
        for (index, parameter) in function.parameters.iter().enumerate() {
            let field =
                rustc_span::Ident::new(rustc_span::Symbol::intern(&index.to_string()), span);
            let mut value = b::expr(
                r::ExprKind::Field(b::name("py_sdk_arguments", span), field),
                span,
            );
            if parameter.callback == Some(CallbackKind::Thread) {
                let (filename, line) = self.sdk_source(expression);
                value = b::try_expr(
                    b::method(
                        value,
                        "thread_callable_at",
                        vec![b::lit_str(&filename, span), b::lit_int(line as i64, span)],
                        span,
                    ),
                    span,
                );
            }
            arguments.push(value);
        }
        let call = b::call(&function.rust_path, arguments, span);
        let call = if function.fallible {
            call
        } else {
            b::call("Ok", vec![call], span)
        };
        let types = function
            .parameters
            .iter()
            .map(|parameter| self.native_type(&parameter.ty, span))
            .collect::<Result<Vec<_>, _>>()?;
        let argument_type = Box::new(r::Ty {
            id: r::DUMMY_NODE_ID,
            kind: r::TyKind::Tup(types.into()),
            span,
        });
        let closure = sdk_closure(
            argument_type,
            self.result_type(&function.signature.return_type, span)?,
            call,
            span,
        );
        let threaded = function.thread == "send_sync"
            && receiver_thread_safe
            && function
                .parameters
                .iter()
                .all(|parameter| parameter.ty.is_thread_safe_value())
            && function.signature.return_type.is_thread_safe_value();
        let value = if threaded {
            let local = self.temporary();
            let thread = self.temporary();
            if receiver.is_some() {
                let clone = b::binding(
                    &receiver_name,
                    None,
                    Some(b::method(
                        b::name(&receiver_name, span),
                        "clone",
                        vec![],
                        span,
                    )),
                    span,
                );
                captures.push(b::binding(
                    &local,
                    None,
                    Some(b::block_expr(vec![clone], Some(closure.clone()), span)),
                    span,
                ));
            } else {
                captures.push(b::binding(&local, None, Some(closure.clone()), span));
            }
            captures.push(b::binding(&thread, None, Some(closure), span));
            b::call(
                "pyrustc_runtime::Callable::with_thread",
                vec![b::name(&local, span), b::name(&thread, span)],
                span,
            )
        } else {
            b::call("pyrustc_runtime::Callable::new", vec![closure], span)
        };
        Ok(Some(b::block_expr(captures, Some(value), span)))
    }

    fn sdk_source(&self, node: &impl p::Ranged) -> (String, usize) {
        let offset = self.program.source_offset(node.start().into());
        if let Some(location) = self
            .program
            .source_map
            .as_ref()
            .and_then(|mapping| mapping.resolve(offset))
        {
            return (location.filename, location.line);
        };
        (
            self.program.filename.clone(),
            self.program.source[..offset as usize]
                .bytes()
                .filter(|byte| *byte == b'\n')
                .count()
                + 1,
        )
    }
}

fn sdk_closure(
    arguments: Box<r::Ty>,
    result: Box<r::Ty>,
    body: Box<r::Expr>,
    span: Span,
) -> Box<r::Expr> {
    let parameter = r::Param {
        attrs: Default::default(),
        ty: arguments,
        pat: b::pattern("py_sdk_arguments", false, span),
        id: r::DUMMY_NODE_ID,
        span,
        is_placeholder: false,
        has_const_keyword: false,
    };
    b::expr(
        r::ExprKind::Closure(Box::new(r::Closure {
            binder: r::ClosureBinder::NotPresent,
            capture_clause: r::CaptureBy::Value { move_kw: span },
            constness: r::Const::No,
            coroutine_marker: None,
            movability: r::Movability::Movable,
            fn_decl: Box::new(r::FnDecl {
                inputs: vec![parameter].into(),
                output: r::FnRetTy::Ty(result),
            }),
            body,
            fn_decl_span: span,
            fn_arg_span: span,
        })),
        span,
    )
}
