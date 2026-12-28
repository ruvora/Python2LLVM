//! A record stays in one region across a counted loop and its continuation.
use super::*;
use crate::semantic_ir::loops;

pub(crate) struct RecordReduction<'a> {
    pub(crate) receiver: &'a str,
    pub(crate) limit: &'a str,
    pub(crate) initial: i64,
    pub(crate) step: RecordFunction,
    pub(crate) finish: RecordFunction,
    pub(crate) callees: BTreeSet<String>,
    pub(crate) loop_writes: BTreeSet<usize>,
    pub(crate) finish_writes: BTreeSet<usize>,
}

impl RecordModule {
    pub(crate) fn reduction<'a>(
        &'a self,
        function: &'a p::StmtFunctionDef,
    ) -> Option<RecordReduction<'a>> {
        let [receiver, initial, rest @ ..] = function.body.as_slice() else {
            return None;
        };
        if rest.len() > 32 {
            return None;
        }
        let (receiver, layout_hint, source) = initializer(receiver)?;
        let layout_name = layout_hint.or_else(|| {
            let p::Expr::Call(constructor) = source else {
                return None;
            };
            annotation(&constructor.func)
        })?;
        let layout = self.layouts.get(layout_name)?;
        let (accumulator, _, value) = initializer(initial)?;
        let p::Expr::Constant(value) = value else {
            return None;
        };
        let p::Constant::Int(value) = &value.value else {
            return None;
        };
        let initial = value.to_string().parse().ok()?;
        let loop_index = rest.iter().position(|statement| {
            !matches!(statement, p::Stmt::AnnAssign(declaration)
                if declaration.value.is_none() && annotation(&declaration.target).is_some())
        })?;
        let rest = &rest[loop_index..];
        let [p::Stmt::For(loop_), continuation @ ..] = rest else {
            return None;
        };
        let limit = loops::range_limit(loop_)?;
        let index = annotation(&loop_.target)?;
        let names = BTreeSet::from([receiver, accumulator, limit, index]);
        if names.len() != 4
            || !loop_.orelse.is_empty()
            || !function
                .args
                .posonlyargs
                .iter()
                .chain(&function.args.args)
                .any(|arg| arg.def.arg.as_str() == limit)
        {
            return None;
        }
        let (p::Stmt::AugAssign(update), before_update) = loop_.body.split_last()? else {
            return None;
        };
        if annotation(&update.target)? != accumulator || update.op != p::Operator::Add {
            return None;
        }
        let (p::Stmt::Return(returned), before_return) = continuation.split_last()? else {
            return None;
        };
        let step = self.reduction_kernel(
            receiver,
            layout_name,
            layout,
            index,
            &names,
            before_update,
            &update.value,
        )?;
        let finish = self.reduction_kernel(
            receiver,
            layout_name,
            layout,
            accumulator,
            &names,
            before_return,
            returned.value.as_deref()?,
        )?;
        let step_plan = self.close_region(&step, BTreeSet::new())?;
        let finish_plan = self.close_region(&finish, BTreeSet::new())?;
        let callees = step_plan
            .callees
            .union(&finish_plan.callees)
            .cloned()
            .collect();
        Some(RecordReduction {
            receiver,
            limit,
            initial,
            step,
            finish,
            callees,
            loop_writes: step_plan.writes,
            finish_writes: finish_plan.writes,
        })
    }

    fn reduction_kernel<'a>(
        &'a self,
        receiver: &'a str,
        layout_name: &str,
        layout: &'a RecordLayout,
        input: &'a str,
        reserved: &BTreeSet<&'a str>,
        prefix: &'a [p::Stmt],
        result: &'a p::Expr,
    ) -> Option<RecordFunction> {
        if prefix.len() > 8 {
            return None;
        }
        let mut bindings = reserved.clone();
        let assignments = prefix
            .iter()
            .map(|statement| {
                let (name, _, value) = initializer(statement)?;
                bindings.insert(name).then_some((name, value))
            })
            .collect::<Option<Vec<_>>>()?;
        let mut builder = Builder {
            receiver,
            layout,
            module: self,
            locals: BTreeMap::new(),
            projections: BTreeMap::new(),
            instructions: Vec::new(),
            inputs: BTreeSet::from([input]),
            bindings,
        };
        for (local, value) in assignments {
            if let p::Expr::Call(call) = value
                && let Some(callee) = annotation(&call.func)
                && matches!(self.functions.get(callee)?.output, Output::Projection(..))
            {
                let (callee, target, arguments) = builder.record_call(call, 0)?;
                let value = push(
                    &mut builder.instructions,
                    call.range(),
                    Operation::CallProjection(target, arguments),
                );
                builder.projections.insert(local, (value, callee));
            } else {
                let value = builder.expression(value, 0)?;
                builder.locals.insert(local, value);
            }
        }
        let output = Output::Scalar(builder.expression(result, 0)?);
        Some(RecordFunction {
            offset: result.start().into(),
            layout: layout_name.to_owned(),
            receiver: receiver.to_owned(),
            parameters: vec![input.to_owned()],
            instructions: builder.instructions,
            output,
        })
    }
}

fn initializer(statement: &p::Stmt) -> Option<(&str, Option<&str>, &p::Expr)> {
    match statement {
        p::Stmt::AnnAssign(assign) => Some((
            annotation(&assign.target)?,
            annotation(&assign.annotation),
            assign.value.as_deref()?,
        )),
        p::Stmt::Assign(assign) => {
            let [target] = assign.targets.as_slice() else {
                return None;
            };
            Some((annotation(target)?, None, &assign.value))
        }
        _ => None,
    }
}
