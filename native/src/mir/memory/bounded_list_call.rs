use super::*;

#[derive(Clone, Copy)]
enum Value {
    Int(i64),
    Bool(bool),
    List,
    Unit,
}

impl Value {
    fn int(self) -> Option<i64> {
        match self { Self::Int(value) => Some(value), _ => None }
    }

    fn boolean(self) -> Option<bool> {
        match self { Self::Bool(value) => Some(value), _ => None }
    }
}

/// Evaluate only verified scalar and one-list operations. Any unknown effect,
/// exceptional edge, unproved access, or exhausted analysis budget rejects the
/// stack placement. The generated call still runs every original operation.
fn maximum_length(function: &Function, mut items: Vec<i64>) -> Option<usize> {
    const MAX_SLOTS: usize = 16;
    if function.params.as_slice() != [Ty::List(ListElement::Int)]
        || function.result != Ty::Int || !function.failure_targets.is_empty()
        || items.len() > MAX_SLOTS
    {
        return None;
    }
    let mut values = vec![None; function.values.len()];
    let mut locals = vec![None; function.locals.len()];
    locals[0] = Some(Value::List);
    let mut current = BlockId(0);
    for _ in 0..128 {
        let block = &function.blocks[current.0];
        for (id, op) in &block.ops {
            let get = |value: ValueId| values[value.0];
            let value = match op {
                Op::Const(Constant::Int(value)) => Value::Int(*value),
                Op::Const(Constant::Bool(value)) => Value::Bool(*value),
                Op::Load(local) => locals[local.0]?,
                Op::Store(local, value) => {
                    locals[local.0] = Some(get(*value)?);
                    Value::Unit
                }
                Op::Truth(value) => Value::Bool(get(*value)?.boolean()?),
                Op::Binary(Binary::Eq, left, right) =>
                    Value::Bool(get(*left)?.int()? == get(*right)?.int()?),
                Op::ListHasIndex(list, index) if matches!(get(*list)?, Value::List) =>
                    Value::Bool(usize::try_from(get(*index)?.int()?).is_ok_and(|i| i < items.len())),
                Op::ListReadGuarded(list, index, guard)
                    if matches!(get(*list)?, Value::List) && get(*guard)?.boolean()? =>
                    Value::Int(*items.get(usize::try_from(get(*index)?.int()?).ok()?)?),
                Op::ListAdvance(index, guard) if get(*guard)?.boolean()? =>
                    Value::Int(get(*index)?.int()?.checked_add(1)?),
                _ => return None,
            };
            values[id.0] = Some(value);
        }
        let get = |value: ValueId| values[value.0];
        let edge = match block.end.as_ref()? {
            Term::Return(result) => {
                get(*result)?.int()?;
                return Some(items.len());
            }
            Term::Jump(edge) => edge,
            Term::If(test, yes, no) => if get(*test)?.boolean()? { yes } else { no },
            Term::Try { operation, success, .. } => {
                let value = match operation {
                    Fallible::Binary(Binary::Add, left, right) =>
                        Value::Int(get(*left)?.int()?.checked_add(get(*right)?.int()?)?),
                    Fallible::ListAppend(list, item)
                        if matches!(get(*list)?, Value::List) && items.len() < MAX_SLOTS =>
                    {
                        items.push(get(*item)?.int()?);
                        Value::Unit
                    }
                    _ => return None,
                };
                values[function.blocks[success.0].params[0].0] = Some(value);
                current = *success;
                continue;
            }
            _ => return None,
        };
        let incoming = edge.args.iter().map(|&id| get(id)).collect::<Option<Vec<_>>>()?;
        current = edge.target;
        for (param, value) in function.blocks[current.0].params.iter().zip(incoming) {
            values[param.0] = Some(value);
        }
    }
    None
}

pub(super) fn eligible_capacity(function: &Function, earlier: &[Function], site: BlockId,
                               from: &Provenance, reachable: &BTreeSet<BlockId>) -> Option<usize> {
    let Term::Try { operation: Fallible::ListNew(ListElement::Int, items), success, .. } =
        function.blocks[site.0].end.as_ref()? else { return None; };
    let call = &function.blocks[success.0];
    let Term::Try { operation: Fallible::Call(target, args), success: after, .. } =
        call.end.as_ref()? else { return None; };
    if !call.ops.is_empty() || args.as_slice() != call.params.as_slice()
        || function.failure_targets.contains_key(&site) || function.failure_targets.contains_key(success)
    {
        return None;
    }
    let call_input = *args.first()?;
    if from.values[call_input.0] != BTreeSet::from([Source::FreshCall(site)]) {
        return None;
    }
    let initial = items.iter().map(|item| {
        function.blocks[site.0].ops.iter().find_map(|(id, op)| match op {
            Op::Const(Constant::Int(value)) if item == id => Some(*value),
            _ => None,
        })
    }).collect::<Option<Vec<_>>>()?;
    let capacity = maximum_length(earlier.get(*target)?, initial)?;
    if capacity <= items.len() {
        return None;
    }
    let (_, live_in) = reference_liveness(function, reachable);
    if overlaps_at_call(site, &live_in[after.0], from) {
        return None;
    }
    Some(capacity)
}
