use super::*;

impl Generator {
    /// A source name provides a candidate. The runtime compares the actual
    /// callable's identity after evaluating all positional arguments in order.
    pub(super) fn source_intrinsic_call(
        &mut self,
        call: &p::ExprCall,
        scope: &Scope,
    ) -> Result<Option<Box<r::Expr>>, String> {
        let p::Expr::Name(name) = call.func.as_ref() else {
            return Ok(None);
        };
        if !call.keywords.is_empty() {
            return Ok(None);
        }
        let intrinsic = match (name.id.as_str(), call.args.len()) {
            ("len", 1) => "Len",
            ("abs", 1) => "Abs",
            ("range", 1..=3) => "Range",
            _ => return Ok(None),
        };
        let span = self.span(call);
        let mut statements = Vec::new();
        let callable = self.intrinsic_operand(&call.func, scope, &mut statements)?;
        let mut positional = Vec::with_capacity(call.args.len());
        for argument in &call.args {
            let value = self.intrinsic_operand(argument, scope, &mut statements)?;
            positional.push(b::name(&value, span));
        }
        let result = b::try_expr(
            b::method(
                b::name("heap", span),
                "call_source_intrinsic",
                vec![
                    b::name(&path(&format!("SourceIntrinsic::{intrinsic}")), span),
                    b::name(&callable, span),
                    b::expr(r::ExprKind::Array(positional.into()), span),
                ],
                span,
            ),
            span,
        );
        Ok(Some(b::block_expr(statements, Some(result), span)))
    }

    fn intrinsic_operand(
        &mut self,
        expression: &p::Expr,
        scope: &Scope,
        statements: &mut Vec<r::Stmt>,
    ) -> Result<String, String> {
        let value = self.expression(expression, scope)?;
        let span = self.span(expression);
        if let p::Expr::Name(name) = expression {
            let name = scope.mangle(name.id.as_str());
            // source_load_local_slot already pins objects in the active frame.
            if scope.function && scope.locals.contains(&name) && scope.local_slot(&name).is_some() {
                let temporary = self.temporary();
                statements.push(b::binding(&temporary, None, Some(value), span));
                return Ok(temporary);
            }
        }
        Ok(self.rooted(value, statements, span))
    }
}
