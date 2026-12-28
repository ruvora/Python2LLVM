use super::{Lowering, Type, b, p, r};
use rustpython_ast::Visitor;

/// Borrow a stable local receiver only across evaluation that cannot suspend.
/// Container borrows are restricted to ordinary synchronous frames: suspended
/// frames retain their existing owned snapshot and graph-tracing path.
impl Lowering<'_> {
    pub(super) fn string_receiver(
        &mut self,
        receiver: &p::Expr,
        evaluated: &[&p::Expr],
    ) -> Result<Box<r::Expr>, String> {
        #[derive(Default)]
        struct Suspension(bool);
        impl Visitor for Suspension {
            fn visit_expr_await(&mut self, _: p::ExprAwait) {
                self.0 = true;
            }
            fn visit_expr_yield(&mut self, _: p::ExprYield) {
                self.0 = true;
            }
            fn visit_expr_yield_from(&mut self, _: p::ExprYieldFrom) {
                self.0 = true;
            }
            fn visit_expr_named_expr(&mut self, _: p::ExprNamedExpr) {
                self.0 = true;
            }
        }
        let mut suspension = Suspension::default();
        for expression in evaluated {
            suspension.visit_expr((*expression).clone());
        }
        let ty = self.kind(receiver)?;
        let borrowable = ty == Type::Str
            || (self.capture_graph.is_none()
                && matches!(ty, Type::List(_) | Type::Dict(_, _) | Type::Set(_)));
        if !suspension.0 && borrowable {
            let span = self.span(receiver);
            if let p::Expr::Name(name) = receiver {
                let name = name.id.as_str();
                if self.variables.get(name) == Some(&ty)
                    && !self.cells.contains(name)
                    && !self.protected_locals.contains(name)
                {
                    return Ok(b::borrow(b::name(&format!("py_v_{name}"), span), span));
                }
            }
            if ty == Type::Str
                && let p::Expr::Constant(value) = receiver
            {
                if let p::Constant::Str(text) = &value.value {
                    return Ok(b::lit_str(text, span));
                }
            }
        }
        self.expression(receiver)
    }

    /// These builtin-only rewrites remove unobservable temporary strings. They
    /// do not alter String's value ABI, named/user calls, or argument order.
    pub(super) fn optimized_string_call(
        &mut self,
        call: &p::ExprCall,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let span = self.span(call);
        if let p::Expr::Attribute(method) = &*call.func
            && self.kind(&method.value)? == Type::Str
            && call.keywords.is_empty()
        {
            if matches!(method.attr.as_str(), "startswith" | "endswith")
                && call.args.len() == 1
                && let p::Expr::Constant(argument) = &call.args[0]
                && let p::Constant::Str(pattern) = &argument.value
            {
                let receiver = self.string_receiver(&method.value, &[])?;
                let native = if method.attr.as_str() == "startswith" {
                    "starts_with"
                } else {
                    "ends_with"
                };
                return Ok(Some(b::method(
                    receiver,
                    native,
                    vec![b::lit_str(pattern, span)],
                    span,
                )));
            }
            if method.attr.as_str() == "lower"
                && call.args.is_empty()
                && let p::Expr::Call(strip) = &*method.value
                && strip.args.is_empty()
                && strip.keywords.is_empty()
                && let p::Expr::Attribute(strip_method) = &*strip.func
                && strip_method.attr.as_str() == "strip"
                && self.kind(&strip_method.value)? == Type::Str
            {
                let receiver = self.string_receiver(&strip_method.value, &[])?;
                return Ok(Some(b::call(
                    "pyrustc_runtime::str_strip_lower",
                    vec![b::borrow(receiver, span)],
                    span,
                )));
            }
        }
        if let p::Expr::Name(function) = &*call.func
            && function.id.as_str() == "len"
            && !self.variables.contains_key("len")
            && !self.program.globals.contains_key("len")
            && !self.program.functions.contains_key("len")
            && !self.program.classes.contains_key("len")
            && !self.program.exception_classes.contains_key("len")
            && !self.program.sdk.functions.contains_key("len")
            && self.program.sdk.type_for_symbol("len").is_none()
            && call.args.len() == 1
            && call.keywords.is_empty()
            && let p::Expr::Subscript(subscript) = &call.args[0]
            && self.kind(&subscript.value)? == Type::Str
            && let p::Expr::Slice(slice) = &*subscript.slice
            && slice
                .step
                .as_ref()
                .is_none_or(|step| positive_literal(step) == Some(1))
            && let Some(start) = slice
                .lower
                .as_ref()
                .map_or(Some(0), |bound| positive_literal(bound))
            && let Some(stop) = slice
                .upper
                .as_ref()
                .and_then(|bound| positive_literal(bound))
        {
            let receiver = self.string_receiver(&subscript.value, &[])?;
            let unsigned = |value| {
                b::expr(
                    r::ExprKind::Cast(b::lit_int(value, span), b::ty_path("u64", vec![], span)),
                    span,
                )
            };
            return Ok(Some(b::try_expr(
                b::call(
                    "pyrustc_runtime::str_slice_len_forward",
                    vec![b::borrow(receiver, span), unsigned(start), unsigned(stop)],
                    span,
                ),
                span,
            )));
        }
        Ok(None)
    }
}

fn positive_literal(expression: &p::Expr) -> Option<i64> {
    let p::Expr::Constant(constant) = expression else {
        return None;
    };
    let p::Constant::Int(value) = &constant.value else {
        return None;
    };
    value
        .to_string()
        .parse::<i64>()
        .ok()
        .filter(|value| *value >= 0)
}
