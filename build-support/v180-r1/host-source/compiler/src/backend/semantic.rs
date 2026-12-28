use super::*;
use crate::semantic_codegen as native;
use crate::semantic_ir::{Operation, Region};

impl Lowering<'_> {
    pub(super) fn semantic_integer_return(
        &mut self,
        expression: &p::Expr,
    ) -> Result<Option<Box<r::Expr>>, String> {
        if self.kind(expression)? != Type::Int {
            return Ok(None);
        }
        let Some(region) = Region::integer_expression(expression) else {
            return Ok(None);
        };
        for instruction in &region.instructions {
            match &instruction.operation {
                Operation::ReadLocal(name) if self.variables.get(name) != Some(&Type::Int) => {
                    return Ok(None);
                }
                Operation::Call(callee, arguments)
                    if !self.native_integer_target(region.callee(*callee), arguments.len()) =>
                {
                    return Ok(None);
                }
                _ => {}
            }
        }
        let span = self.span(expression);
        let body = native::lower(&region, span, |instruction| {
            let span = self.span(instruction);
            let value = match &instruction.operation {
                Operation::ReadLocal(name) => {
                    return self.expression(&p::Expr::Name(p::ExprName {
                        range: instruction.source,
                        id: p::Identifier::new(name),
                        ctx: p::ExprContext::Load,
                    }));
                }
                Operation::Integer(number) => b::lit_int(*number, span),
                Operation::IntegerBinary(operator, left, right) => b::try_expr(
                    b::method(
                        native::checked_integer(*operator, *left, *right, span),
                        "ok_or_else",
                        vec![b::name("pyrustc_runtime::PyError::overflow", span)],
                        span,
                    ),
                    span,
                ),
                Operation::ResolveCallee(name) => {
                    if self.stable_functions.contains(name) {
                        b::unit(span)
                    } else {
                        b::try_expr(
                            b::call(
                                "pyrustc_runtime::ensure_function_defined",
                                vec![
                                    b::borrow(
                                        self.context_slot(self.function_flags[name], span),
                                        span,
                                    ),
                                    b::lit_str(&self.source_symbol_name(name), span),
                                ],
                                span,
                            ),
                            span,
                        )
                    }
                }
                Operation::Call(target, arguments) => {
                    let mut positional: Vec<_> = arguments
                        .iter()
                        .map(|id| native::value(*id, span))
                        .collect();
                    positional.push(b::borrow(b::name("py_ctx", span), span));
                    b::try_expr(
                        b::call(
                            &format!("py_fn_{}", region.callee(*target)),
                            positional,
                            span,
                        ),
                        span,
                    )
                }
                Operation::ReadField(_) | Operation::StoreField(..)
                | Operation::CallProjection(..) | Operation::ReadProjection(..) => unreachable!("integer-only region"),
            };
            Ok(self.annotate_expression_at(instruction, value))
        })?;
        Ok(Some(body))
    }

    fn native_integer_target(&self, name: &str, arity: usize) -> bool {
        if self.variables.contains_key(name)
            || self.program.globals.contains_key(name)
            || self.program.async_functions.contains(name)
            || self.program.generator_functions.contains_key(name)
        {
            return false;
        }
        let Some(signature) = self.program.functions.get(name) else {
            return false;
        };
        let Some(layout) = self.program.call_layouts.get(name) else {
            return false;
        };
        signature.return_type == Type::Int
            && signature.parameters.len() == arity
            && layout.positional.len() == arity
            && layout.keyword_only.is_empty()
            && layout.vararg.is_none()
            && layout.kwarg.is_none()
            && signature
                .parameters
                .iter()
                .zip(&layout.positional)
                .all(|((parameter, ty), positional)| parameter == positional && *ty == Type::Int)
    }
}
