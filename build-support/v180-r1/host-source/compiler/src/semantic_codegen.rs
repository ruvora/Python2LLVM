//! Shared emission of ordered IR instructions into scoped Rust temporaries.
use crate::ast_builder as b;
use crate::semantic_ir::{Instruction, IntegerOperator, Operation, Region, ValueId};
use rustc_ast::ast as r;
use rustc_span::Span;

pub(crate) fn value(id: ValueId, span: Span) -> Box<r::Expr> {
    b::name(&format!("ir_value_{}", id.0), span)
}

pub(crate) fn lower<E>(
    region: &Region,
    span: Span,
    mut emit: impl FnMut(&Instruction) -> Result<Box<r::Expr>, E>,
) -> Result<Box<r::Expr>, E> {
    let statements = lower_steps(&region.instructions, span, &mut emit)?;
    Ok(b::block_expr(
        statements,
        Some(value(region.result, span)),
        span,
    ))
}

pub(crate) fn lower_steps<E>(
    instructions: &[Instruction],
    span: Span,
    mut emit: impl FnMut(&Instruction) -> Result<Box<r::Expr>, E>,
) -> Result<Vec<r::Stmt>, E> {
    let mut statements = Vec::with_capacity(instructions.len());
    for (index, instruction) in instructions.iter().enumerate() {
        let expression = emit(instruction)?;
        if matches!(
            instruction.operation,
            Operation::ResolveCallee(_) | Operation::StoreField(..)
        ) {
            statements.push(b::stmt(expression, span));
        } else {
            statements.push(b::binding(
                &format!("ir_value_{index}"),
                (!matches!(instruction.operation, Operation::CallProjection(..)))
                    .then(|| b::ty_path("i64", vec![], span)),
                Some(expression),
                span,
            ));
        }
    }
    Ok(statements)
}

pub(crate) fn checked_integer(
    operator: IntegerOperator,
    left: ValueId,
    right: ValueId,
    span: Span,
) -> Box<r::Expr> {
    let method = match operator {
        IntegerOperator::Add => "checked_add",
        IntegerOperator::Subtract => "checked_sub",
        IntegerOperator::Multiply => "checked_mul",
        IntegerOperator::PositiveRemainder => "checked_rem_euclid",
    };
    b::method(value(left, span), method, vec![value(right, span)], span)
}
