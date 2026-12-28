//! Closed counted reductions. The loop index and accumulator never escape.
use super::*;

pub(crate) struct CountedReduction<'a> {
    pub(crate) limit: &'a str,
    pub(crate) index: &'a str,
    pub(crate) initial: i64,
    pub(crate) step: Region,
}

impl<'a> CountedReduction<'a> {
    pub(crate) fn analyze(body: &'a [p::Stmt]) -> Option<Self> {
        let (initial, body) = body.split_first()?;
        let (target, initial) = match initial {
            p::Stmt::Assign(initial) => {
                let [target] = initial.targets.as_slice() else { return None };
                (target, initial.value.as_ref())
            }
            p::Stmt::AnnAssign(initial) => (initial.target.as_ref(), initial.value.as_deref()?),
            _ => return None,
        };
        let accumulator = name(target)?;
        let p::Expr::Constant(initial) = initial else { return None };
        let p::Constant::Int(initial) = &initial.value else { return None };
        let (declared_index, body) = match body {
            [p::Stmt::AnnAssign(index), rest @ ..] if index.value.is_none() => {
                (Some(name(&index.target)?), rest)
            }
            _ => (None, body),
        };
        let [p::Stmt::For(loop_), p::Stmt::Return(ret)] = body else { return None };
        let index = name(&loop_.target)?;
        if !loop_.orelse.is_empty() || declared_index.is_some_and(|name| name != index)
            || accumulator == index || name(ret.value.as_deref()?)? != accumulator
        {
            return None;
        }
        let limit = range_limit(loop_)?;
        if limit == index || limit == accumulator {
            return None;
        }
        let [p::Stmt::AugAssign(update)] = loop_.body.as_slice() else { return None };
        if name(&update.target)? != accumulator || update.op != p::Operator::Add {
            return None;
        }
        let step = Region::integer_expression(&update.value)?;
        if step.instructions.iter().any(|instruction| match &instruction.operation {
            Operation::ReadLocal(name) => name != index,
            Operation::ResolveCallee(name) => [index, accumulator].contains(&name.as_str()),
            _ => false,
        }) {
            return None;
        }
        Some(Self { limit, index, initial: initial.to_string().parse().ok()?, step })
    }
}

pub(super) fn range_limit(loop_: &p::StmtFor) -> Option<&str> {
    let p::Expr::Call(range) = loop_.iter.as_ref() else { return None };
    let [limit] = range.args.as_slice() else { return None };
    if name(&range.func)? != "range" || !range.keywords.is_empty() {
        return None;
    }
    name(limit)
}

pub(super) fn name(expression: &p::Expr) -> Option<&str> {
    let p::Expr::Name(name) = expression else { return None };
    Some(name.id.as_str())
}
