use super::*;

fn fixed_record_transfer(
    function: &Function,
    from: &Provenance,
    constants: &BTreeMap<ValueId, FixedKey>,
    new: BlockId,
    read: BlockId,
    key: ValueId,
    item: ValueId,
) -> Option<(BlockId, PlaceId)> {
    // The record must have just been constructed. Its constructor slot is the
    // sole owner until the checked read publishes that same duty.
    let Source::Local(place) = from.values[item.0].first()? else { return None };
    let creation = &function.blocks[new.0];
    if creation.params.as_slice() != [item]
        || !creation.ops.iter().all(|(_, op)| matches!(op, Op::Const(_) | Op::String(_)))
        || !function.blocks.iter().any(|block| matches!(&block.end, Some(Term::Try {
            operation: Fallible::Record(p, _), success, ..
        }) if p == place && *success == new))
    {
        return None;
    }
    let read_block = &function.blocks[read.0];
    let (table_local, table) = match read_block.ops.first()? {
        (_, Op::Store(local, table)) => (*local, *table),
        _ => return None,
    };
    let Term::Try { operation: Fallible::DictRead(read_table, read_key), success: delete, .. } =
        read_block.end.as_ref()? else { return None };
    let loads = |ops: &[(ValueId, Op)], table_id| {
        ops.iter().any(|(id, op)| *id == table_id && matches!(op, Op::Load(local) if *local == table_local))
            && ops.iter().all(|(_, op)| matches!(op, Op::Load(_) | Op::Const(_) | Op::String(_)))
    };
    let stored_key = constants.get(&key)?;
    if read_block.params.as_slice() != [table]
        || !loads(&read_block.ops[1..], *read_table)
        || constants.get(read_key) != Some(stored_key)
    {
        return None;
    }
    let delete_block = &function.blocks[delete.0];
    let (result_local, result) = match delete_block.ops.first()? {
        (_, Op::Store(local, result)) => (*local, *result),
        _ => return None,
    };
    let Term::Try { operation: Fallible::DictDelete(delete_table, delete_key), success: exit, .. } =
        delete_block.end.as_ref()? else { return None };
    let exit = &function.blocks[exit.0];
    if delete_block.params.as_slice() != [result]
        || result_local == table_local
        || !loads(&delete_block.ops[1..], *delete_table)
        || constants.get(delete_key) != Some(stored_key)
        || !matches!((&exit.ops[..], &exit.end),
            ([(loaded, Op::Load(local))], Some(Term::Return(value)))
                if *local == result_local && loaded == value)
    {
        return None;
    }
    Some((*delete, *place))
}

pub(super) fn select_fixed_dicts(
    function: &Function,
    reachable: &BTreeSet<BlockId>,
    from: &Provenance,
    live: &[LiveReferences],
    plan: &mut MemoryPlan,
) {
    let constants: BTreeMap<_, _> = reachable
        .iter()
        .flat_map(|site| &function.blocks[site.0].ops)
        .filter_map(|(id, operation)| match operation {
            Op::Const(Constant::Int(key)) => Some((*id, FixedKey::Int(*key))),
            Op::String(literal) => Some((*id, FixedKey::String(literal.canonical_utf8()))),
            _ => None,
        })
        .collect();
    let mut candidates = BTreeMap::new();
    let mut transfers = BTreeMap::new();
    for &site in reachable {
        let Some(Term::Try {
            operation: Fallible::DictNew(item, pairs),
            success, ..
        }) = &function.blocks[site.0].end
        else {
            continue;
        };
        if plan.field_containers.contains(&Ty::Dict(*item)) {
            continue;
        }
        let recurrent = downstream(function, site).contains(&site);
        let record = item.record_class().is_some();
        let stack_fields = plan.stack_field_collections.contains(&site);
        if !stack_fields && item.record_class().is_some_and(|class| plan.field_classes.contains(&class)) {
            continue;
        }
        if !stack_fields && record && plan.record_dict_mode(*item) != Some(Mode::Borrowed) {
            if !recurrent && matches!(item, DictValue::StrRecord(class) if function.result == Ty::Record(*class))
                && plan.record_dict_mode(*item) == Some(Mode::Shared)
                && let [(key, value)] = pairs.as_slice()
                && let Some((delete, place)) =
                    fixed_record_transfer(function, from, &constants, site, *success, *key, *value)
            {
                candidates.insert(site, vec![constants[key].clone()]);
                transfers.insert(site, (*success, delete, place));
            }
            continue;
        }
        if pairs.len() > 16 || (recurrent && ((!item.string_key() && !record) || overlaps_at_call(site, &live[site.0], from)))
        {
            continue;
        }
        let Some(keys) = pairs
            .iter()
            .map(|(key, _)| constants.get(key).cloned())
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let mut rows = Vec::new();
        for key in keys {
            if !rows.contains(&key) {
                rows.push(key);
            }
        }
        // Long or cross-representation keys can benefit from the table's
        // cached lookup path. Bound the cost of replacing it with a comparison.
        if item.reference_value() && (!matches!(rows.as_slice(), [FixedKey::String(key)] if key.len() < 64)
            || pairs.iter().any(|&(_, value)| {
            from.values[value.0].is_empty()
                || from.values[value.0].iter().any(|source| *source != Source::Static)
        })) {
            continue;
        }
        candidates.insert(site, rows);
    }
    if candidates.is_empty() {
        plan.dict_constant_keys = constants;
        return;
    }
    for sources in &from.values {
        if sources.len() > 1 {
            for origin in sources {
                if let Source::FreshCall(site) = origin {
                    candidates.remove(site);
                }
            }
        }
    }
    let invalidate = |value: ValueId,
                      key: Option<ValueId>,
                      read: bool,
                      candidates: &mut BTreeMap<BlockId, Vec<FixedKey>>| {
        for origin in &from.values[value.0] {
            let Source::FreshCall(site) = origin else {
                continue;
            };
            let allowed = if matches!(function.values[value.0], Ty::Dict(item) if item.reference_value()) {
                read && key.is_some()
            } else if read && key.is_some()
                && matches!(function.values[value.0], Ty::Dict(item) if item.record_class().is_some())
                && candidates.get(site).is_some_and(|rows| rows.len() == 1)
                && !transfers.contains_key(site)
            {
                true
            } else {
                key.and_then(|key| constants.get(&key))
                    .is_some_and(|key| candidates.get(site).is_some_and(|rows| rows.contains(key)))
            };
            if !allowed {
                candidates.remove(site);
            }
        }
    };
    for &site in reachable {
        let block = &function.blocks[site.0];
        for (_, operation) in &block.ops {
            match operation {
                Op::DictScan(dict) | Op::DictIteratorNext(dict, _) => {
                    invalidate(*dict, None, false, &mut candidates);
                }
                Op::DictContains(dict, key, _) => invalidate(*dict, Some(*key), true, &mut candidates),
                Op::Identity(left, right, _) if matches!(
                    function.values[left.0], Ty::Dict(item) if item.reference_value()
                ) => {
                    invalidate(*left, None, false, &mut candidates);
                    invalidate(*right, None, false, &mut candidates);
                }
                Op::Record(_, args) | Op::Aggregate(args) => {
                    for &arg in args {
                        if matches!(function.values[arg.0], Ty::Dict(item) if item.reference_value()) {
                            invalidate(arg, None, false, &mut candidates);
                        }
                    }
                }
                Op::StoreField(_, _, arg) if matches!(
                    function.values[arg.0], Ty::Dict(item) if item.reference_value()
                ) => invalidate(*arg, None, false, &mut candidates),
                _ => {}
            }
        }
        match block.end.as_ref().unwrap() {
            Term::Try {
                operation: Fallible::DictRead(dict, key),
                ..
            } => invalidate(*dict, Some(*key), true, &mut candidates),
            Term::Try {
                operation: Fallible::DictSet(dict, key, _),
                ..
            } => invalidate(*dict, Some(*key), false, &mut candidates),
            Term::Try {
                operation: Fallible::DictDelete(dict, _),
                ..
            } => {
                if !matches!(from.values[dict.0].first(),
                    Some(Source::FreshCall(new)) if from.values[dict.0].len() == 1
                        && transfers.get(new).is_some_and(|(_, delete, _)| *delete == site))
                {
                    invalidate(*dict, None, false, &mut candidates);
                }
            }
            Term::Return(dict) => invalidate(*dict, None, false, &mut candidates),
            Term::Try {
                operation: Fallible::Call(_, args),
                ..
            } => {
                for &arg in args {
                    invalidate(arg, None, false, &mut candidates);
                }
            }
            Term::Try { operation: Fallible::Bridge(arg, _), .. } if matches!(
                function.values[arg.0], Ty::Dict(item) if item.reference_value()
            ) => invalidate(*arg, None, false, &mut candidates),
            _ => {}
        }
    }
    if candidates.is_empty() {
        plan.dict_constant_keys = constants;
        return;
    }
    for (index, sources) in from.values.iter().enumerate() {
        if let Some(Source::FreshCall(site)) = sources.first()
            && sources.len() == 1
            && candidates.contains_key(site)
        {
            plan.fixed_dict_views.insert(ValueId(index), *site);
        }
    }
    plan.dict_constant_keys = constants;
    plan.fixed_record_transfers = transfers.into_iter()
        .filter_map(|(new, (read, _, place))| candidates.contains_key(&new).then_some((read, place)))
        .collect();
    plan.fixed_dicts = candidates;
}

fn structural_operands(term: &Term, earlier: &[Function]) -> Vec<ValueId> {
    match term {
        Term::Try {
            operation: Fallible::DictSet(dict, ..) | Fallible::DictDelete(dict, _),
            ..
        } => vec![*dict],
        Term::Try {
            operation: Fallible::Call(callee, args),
            ..
        } => earlier[*callee]
            .memory
            .dict_structure
            .iter()
            .map(|&index| args[index])
            .collect(),
        _ => Vec::new(),
    }
}

// A single literal key starts at row zero. Its value can be replaced
// in place. Read the current row at the original checked-read site.
pub(super) fn stable_single_record_rows(
    function: &Function, reachable: &BTreeSet<BlockId>, from: &Provenance, plan: &MemoryPlan,
) -> BTreeSet<BlockId> {
    reachable.iter().filter_map(|&site| {
        let Some(Term::Try { operation: Fallible::DictRead(dict, key), .. }) =
            &function.blocks[site.0].end else { return None; };
        let ty = &function.values[dict.0];
        if !matches!(ty, Ty::Dict(DictValue::StrRecord(_)))
            || plan.field_containers.contains(ty) || plan.fixed_dict_views.contains_key(dict)
            || !downstream(function, site).contains(&site)
        {
            return None;
        }
        let origins = &from.values[dict.0];
        let (Some(FixedKey::String(key)), Some(&Source::FreshCall(origin))) =
            (plan.dict_constant_keys.get(key), origins.first()) else { return None; };
        if origins.len() != 1 { return None; }
        let Some(Term::Try { operation: Fallible::DictNew(_, pairs), .. }) =
            &function.blocks[origin.0].end else { return None; };
        let [(initial, _)] = pairs.as_slice() else { return None; };
        if !matches!(plan.dict_constant_keys.get(initial), Some(FixedKey::String(initial)) if initial == key)
            || downstream(function, origin).contains(&origin)
        {
            return None;
        }
        let aliases = |value: ValueId| from.values[value.0].contains(&Source::FreshCall(origin));
        let matches_key = |id: ValueId| {
            matches!(plan.dict_constant_keys.get(&id), Some(FixedKey::String(replacement)) if replacement == key)
        };
        let safe = reachable.iter().all(|&member| {
            let block = &function.blocks[member.0];
            let operands_safe = block.ops.iter().all(|(_, op)| match op {
                Op::Store(..) | Op::DictLength(..) | Op::DictContains(..) | Op::Identity(..) => true,
                Op::Record(_, values) | Op::Aggregate(values) => !values.iter().copied().any(aliases),
                _ => !reference_inputs(op).into_iter().flatten().any(aliases),
            });
            operands_safe && match block.end.as_ref().unwrap() {
                Term::Return(value) => !aliases(*value),
                Term::Try { operation, .. } => match operation {
                    Fallible::DictSet(receiver, key, _) => !aliases(*receiver) || matches_key(*key),
                    Fallible::DictDelete(receiver, _) => !aliases(*receiver),
                    Fallible::OptionalValue(value) | Fallible::OptionalClone(value)
                    | Fallible::OptionalFieldWrite(_, _, value) | Fallible::Bridge(value, _)
                    | Fallible::ListAppend(_, value) | Fallible::ListWrite(_, _, value) => !aliases(*value),
                    Fallible::Call(_, args) | Fallible::Record(_, args) | Fallible::ListNew(_, args) => {
                        !args.iter().copied().any(aliases)
                    }
                    Fallible::DictNew(_, pairs) => !pairs.iter().any(|&(k, v)| aliases(k) || aliases(v)),
                    _ => true,
                },
                _ => true,
            }
        });
        safe.then_some(site)
    }).collect()
}

pub(super) fn dense_record_scans(
    function: &Function,
    earlier: &[Function],
    reachable: &BTreeSet<BlockId>,
    from: &Provenance,
    field_containers: &[Ty],
) -> BTreeMap<ValueId, usize> {
    let scans = reachable.iter().flat_map(|id| &function.blocks[id.0].ops)
        .filter_map(|(result, op)| match op {
            Op::DictScan(dict) if record_lists::dict_class(&function.values[dict.0]).is_some()
                && !field_containers.contains(&function.values[dict.0]) => Some((*result, *dict)),
            _ => None,
        }).collect::<Vec<_>>();
    if scans.is_empty() {
        return BTreeMap::new();
    }
    let definitions: BTreeMap<_, _> = reachable.iter().flat_map(|id| &function.blocks[id.0].ops)
        .map(|(id, op)| (*id, op)).collect();
    let mutations = reachable.iter().flat_map(|id| structural_operands(
        function.blocks[id.0].end.as_ref().unwrap(), earlier)).collect::<Vec<_>>();
    scans.into_iter().filter_map(|(scan, dict)| {
        let sources = &from.values[dict.0];
        let Some(Source::FreshCall(origin)) = sources.first() else { return None; };
        if sources.len() != 1 || mutations.iter().any(|&other| may_alias(function, dict, other, from)) {
            return None;
        }
        let Some(Term::Try { operation: Fallible::DictNew(kind, pairs), .. }) = &function.blocks[origin.0].end
            else { return None; };
        let keys: BTreeSet<_> = if kind.string_key() {
            pairs.iter().map(|(key, _)| match definitions.get(key) {
                Some(Op::String(value)) => Some(value.canonical_utf8()),
                _ => None,
            }).collect::<Option<BTreeSet<_>>>()?
        } else {
            pairs.iter().map(|(key, _)| match definitions.get(key) {
                Some(Op::Const(Constant::Int(value))) => Some(value.to_le_bytes().to_vec()),
                _ => None,
            }).collect::<Option<BTreeSet<_>>>()?
        };
        Some((scan, keys.len()))
    }).collect()
}

fn may_alias(function: &Function, a: ValueId, b: ValueId, from: &Provenance) -> bool {
    if a == b {
        return true;
    }
    let (left, right) = (&from.values[a.0], &from.values[b.0]);
    left.is_empty()
        || right.is_empty()
        || left.iter().chain(right).any(|origin| match origin {
            Source::FieldRead(_) => true,
            Source::FreshCall(site) => matches!(&function.blocks[site.0].end,
                Some(Term::Try { operation, .. }) if nested_container_access(function, operation)),
            _ => false,
        })
        || !left.is_disjoint(right)
        || (left
            .iter()
            .any(|origin| matches!(origin, Source::Argument(_)))
            && right
                .iter()
                .any(|origin| matches!(origin, Source::Argument(_))))
}

fn verify_iteration(
    function: &Function,
    reachable: &BTreeSet<BlockId>,
    from: &Provenance,
    mutations: &BTreeMap<BlockId, Vec<ValueId>>,
) -> Result<(), Diagnostic> {
    for &block in reachable {
        for (_, op) in &function.blocks[block.0].ops {
            let Op::DictIteratorNext(dict, _) = op else { continue };
            if let Some((&site, _)) = mutations.iter()
                .find(|(_, values)| values.iter().any(|&value| may_alias(function, *dict, value, from)))
            {
                let Some(Term::Try { span, .. }) = function.blocks[site.0].end else { unreachable!() };
                return Err(Diagnostic::new(
                    "E1650 DictIterationMutation", span,
                    "cannot prove that the explicit dictionary iterator's keys remain unchanged",
                ));
            }
        }
    }
    for &header in reachable {
        let block = &function.blocks[header.0];
        let Some((proof, Op::DictHasEntry(dict, _))) = block.ops.last() else {
            continue;
        };
        let Some(Term::If(condition, yes, no)) = &block.end else {
            continue;
        };
        if condition != proof {
            continue;
        }
        let Some((_, Op::DictNext(_, _, scan))) = block
            .ops
            .iter()
            .find(|(_, op)| matches!(op, Op::DictNext(_, _, _)))
        else {
            continue;
        };
        let setup = reachable
            .iter()
            .copied()
            .find(|site| {
                function.blocks[site.0]
                    .ops
                    .iter()
                    .any(|(value, op)| value == scan && matches!(op, Op::DictScan(_)))
            })
            .expect("verified dictionary scan setup");
        let mut exits = vec![no.target];
        let mut visited = BTreeSet::from([setup]);
        while let Some(id) = exits.pop() {
            if id == header {
                return Err(Diagnostic::new(
                    "E1610 InvalidMir",
                    Span(0),
                    "dictionary scan re-entered after exhaustion without preparing a new snapshot",
                ));
            }
            if visited.insert(id) {
                exits.extend(successors(function, id));
            }
        }
        let mut pending = vec![yes.target];
        let mut visited = BTreeSet::from([header, no.target, setup]);
        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }
            let term = function.blocks[id.0].end.as_ref().unwrap();
            if mutations
                .get(&id)
                .is_some_and(|values| values.iter().any(|&value| may_alias(function, *dict, value, from)))
            {
                let Term::Try { span, .. } = term else {
                    unreachable!()
                };
                return Err(Diagnostic::new(
                    "E1650 DictIterationMutation",
                    *span,
                    "cannot prove that the active dictionary's keys remain unchanged",
                ));
            }
            pending.extend(successors(function, id));
        }
    }
    Ok(())
}

pub(super) fn loads_whole_string(
    function: &Function,
    reachable: &BTreeSet<BlockId>,
    from: &Provenance,
    candidate: ValueId,
    root: ValueId,
    origin: BlockId,
) -> bool {
    if candidate == root {
        return true;
    }
    let operations = || reachable.iter().flat_map(|id| &function.blocks[id.0].ops);
    let Some(local) = operations().find_map(|(value, op)| match op {
        Op::Load(local) if *value == candidate => Some(*local),
        _ => None,
    }) else {
        return false;
    };
    // Any reaching store from this origin must carry the returned view itself.
    // An interior slice may share the allocation origin but is not a whole key.
    operations().all(|(_, op)| match op {
        Op::Store(place, value)
            if *place == local && from.values[value.0].contains(&Source::FreshCall(origin)) =>
        {
            *value == root
        }
        _ => true,
    })
}

fn reusable_read_rows(function: &Function, reachable: &BTreeSet<BlockId>, plan: &mut MemoryPlan) {
    let pure_ops = |block: &Block| {
        block.ops.iter().all(|(_, op)| {
            matches!(
                op,
                Op::Const(_) | Op::String(_) | Op::Load(_) | Op::Binary(..) | Op::Unary(..)
            )
        })
    };
    for &read in reachable {
        let Some(Term::Try {
            operation: Fallible::DictRead(dict, key),
            success,
            ..
        }) = &function.blocks[read.0].end
        else {
            continue;
        };
        if !matches!(function.values[dict.0], Ty::Dict(item) if item.string_key() && !item.managed_value())
            || plan.fixed_dict_row(*dict, *key).is_some()
        {
            continue;
        }
        let read_block = &function.blocks[read.0];
        let read_local =
            |id| {
                let (index, local) = read_block.ops.iter().enumerate().find_map(
                    |(index, (value, op))| match op {
                        Op::Load(local) if *value == id => Some((index, *local)),
                        _ => None,
                    },
                )?;
                // For example, the loop cursor can be stored earlier in this
                // block. Only rebinding the loaded reference changes its value.
                read_block.ops[index + 1..]
                    .iter()
                    .all(|(_, op)| !matches!(op, Op::Store(place, _) if *place == local))
                    .then_some(local)
            };
        let mut current = *success;
        let mut visited = BTreeSet::new();
        let mut loads = BTreeMap::new();
        // Every checked success edge has one predecessor in VerifiedMir.
        // Walk only scalar computation with no stores, calls or table effects.
        while visited.insert(current) {
            let member = &function.blocks[current.0];
            if !pure_ops(member) {
                break;
            }
            loads.extend(member.ops.iter().filter_map(|(value, op)| match op {
                Op::Load(local) => Some((*value, *local)),
                _ => None,
            }));
            let same_place = |a, b| {
                a == b
                    || read_local(a)
                        .zip(loads.get(&b))
                        .is_some_and(|(a, b)| a == *b)
            };
            match &member.end {
                Some(Term::Try {
                    operation: Fallible::DictSet(dst, target, _),
                    ..
                }) if same_place(*dict, *dst)
                    && (same_place(*key, *target)
                        || plan
                            .dict_constant_keys
                            .get(key)
                            .zip(plan.dict_constant_keys.get(target))
                            .is_some_and(|(key, target)| key == target)) =>
                {
                    plan.dict_update_reads.insert(current, read);
                    break;
                }
                Some(Term::Try {
                    operation: Fallible::Binary(..) | Fallible::IntDivide(..) | Fallible::Negate(_),
                    success,
                    ..
                }) => current = *success,
                _ => break,
            }
        }
    }
}

fn static_string_values(function: &Function, from: &Provenance) -> BTreeSet<ValueId> {
    from.values.iter().enumerate().filter_map(|(index, sources)| {
        (function.values[index] == Ty::Str && sources.len() == 1 && sources.contains(&Source::Static))
            .then_some(ValueId(index))
    }).collect()
}

pub(super) fn plan_dicts(
    function: &Function,
    earlier: &[Function],
    reachable: &BTreeSet<BlockId>,
    from: &Provenance,
    live: &[LiveReferences],
    live_in: &[LiveReferences],
    shared_result: bool,
    plan: &mut MemoryPlan,
) -> Result<(), Diagnostic> {
    let mut mutations = BTreeMap::new();
    let mut call_owners = BTreeMap::new();
    select_fixed_dicts(function, reachable, from, live, plan);
    plan.stable_single_record_rows = stable_single_record_rows(function, reachable, from, plan);
    plan.dense_record_dict_scans = dense_record_scans(function, earlier, reachable, from, &plan.field_containers);
    reusable_read_rows(function, reachable, plan);
    plan.static_dict_keys = static_string_values(function, from);
    plan.reference_dict_inputs = from.values.iter().enumerate().filter_map(|(index, sources)| {
        (matches!(function.values[index], Ty::Dict(item) if item.reference_value())
            && !sources.is_empty() && sources.iter().all(|source| matches!(source, Source::Argument(_))))
            .then_some(ValueId(index))
    }).collect();
    for &id in reachable {
        let term = function.blocks[id.0].end.as_ref().unwrap();
        let mut changed = structural_operands(term, earlier);
        // A callee can reach a dictionary via a record without a dictionary argument.
        if matches!(term, Term::Try { operation: Fallible::Call(..), .. }) {
            changed.extend(function.values.iter().enumerate().filter_map(|(index, ty)|
                (matches!(ty, Ty::Dict(_)) && plan.field_containers.contains(ty)).then_some(ValueId(index))));
        }
        for &dict in &changed {
            if from.values[dict.0].is_empty() {
                plan.dict_structure.extend(
                    function
                        .params
                        .iter()
                        .enumerate()
                        .filter_map(|(index, ty)| matches!(ty, Ty::Dict(_)).then_some(index)),
                );
            }
            for origin in &from.values[dict.0] {
                if let Source::Argument(index) = origin {
                    plan.dict_structure.insert(*index);
                }
            }
        }
        if !changed.is_empty() {
            mutations.insert(id, changed);
        }
        let Term::Try { operation, .. } = term else {
            continue;
        };
        if let Term::Try {
            operation: Fallible::DictSet(dict, key, _),
            success,
            ..
        } = term
            && matches!(function.values[dict.0], Ty::Dict(item) if item.string_key())
            && let Some(Source::FreshCall(origin)) = from.values[key.0].first().copied()
            && from.values[key.0].len() == 1
            && matches!(&function.blocks[origin.0].end, Some(Term::Try {
                operation, success: acquired, ..
            }) if loads_whole_string(function, reachable, from, *key,
                    function.blocks[acquired.0].params[0], origin)
                && match operation {
                    Fallible::StringConcat(..) => true,
                    Fallible::Call(target, _) => earlier[*target].memory.string_result.owns(),
                    _ => false,
                })
            && !overlaps_at_call(origin, &live_in[success.0], from)
            && !live_in[success.0]
                .locals
                .iter()
                .any(|local| from.tails[id.0][local.0].contains(&Source::FreshCall(origin)))
        {
            plan.moved_dict_keys.insert(id, OwnerSlot::Returned(origin));
        }
        let callee = match operation {
            Fallible::DictNew(..) if !plan.fixed_dicts.contains_key(&id) => None,
            Fallible::Call(target, _)
                if matches!(earlier[*target].result, Ty::Dict(_))
                    && matches!(
                        earlier[*target].memory.result,
                        ReturnAbi::OwnedHeap | ReturnAbi::SharedHeap
                    ) =>
            {
                Some(*target)
            }
            _ => continue,
        };
        let owner = OwnerSlot::Returned(id);
        if matches!(operation, Fallible::DictNew(kind, _) if plan.field_containers.contains(&Ty::Dict(*kind))) {
            plan.shared_slots.insert(owner);
        }
        if let Some(target) = callee {
            call_owners.insert(id, target);
            if earlier[target].memory.result == ReturnAbi::SharedHeap {
                plan.shared_slots.insert(owner);
            }
        }
        if downstream(function, id).contains(&id) {
            if overlaps_at_call(id, &live[id.0], from) && !plan.shared_slots.contains(&owner) {
                if let Some(target) = callee {
                    plan.shared_targets.insert(target);
                } else {
                    plan.shared_slots.insert(owner);
                }
            }
            plan.recycled.insert(owner);
        }
        plan.owner_slots.insert(owner);
        plan.dict_owners.insert(owner);
    }
    verify_iteration(function, reachable, from, &mutations)?;
    if !matches!(function.result, Ty::Dict(_)) {
        return Ok(());
    }
    if plan.field_containers.contains(&function.result) {
        plan.result = ReturnAbi::SharedHeap;
        return Ok(());
    }
    let mut returned = Sources::new();
    for site in reachable {
        if let Some(Term::Return(value)) = function.blocks[site.0].end.as_ref() {
            if from.values[value.0].is_empty() {
                return Err(unsupported(Span(0), "dictionary return origin is unknown"));
            }
            returned.extend(&from.values[value.0]);
        }
    }
    if let Some(Source::Argument(index)) = returned.first().copied()
        && returned.len() == 1
    {
        plan.result = ReturnAbi::BorrowedFromArg(index);
        return Ok(());
    }
    if returned.is_empty() {
        plan.result = if shared_result { ReturnAbi::SharedHeap } else { ReturnAbi::OwnedHeap };
        return Ok(());
    }
    if !returned.iter().all(|origin| {
            matches!(origin, Source::FreshCall(site)
        if plan.dict_owners.contains(&OwnerSlot::Returned(*site)))
        })
    {
        return Err(unsupported(
            Span(0),
            "dict return must be fresh or borrow from one input",
        ));
    }
    let shared = shared_result
        || returned.iter().any(|origin| {
            matches!(origin, Source::FreshCall(site)
        if plan.shared_slots.contains(&OwnerSlot::Returned(*site)))
        });
    if shared {
        for origin in returned {
            let Source::FreshCall(site) = origin else {
                unreachable!()
            };
            let owner = OwnerSlot::Returned(site);
            if let Some(&target) = call_owners.get(&site)
                && !plan.shared_slots.contains(&owner)
            {
                plan.shared_targets.insert(target);
            }
            plan.shared_slots.insert(owner);
        }
        plan.result = ReturnAbi::SharedHeap;
    } else {
        plan.result = ReturnAbi::OwnedHeap;
    }
    Ok(())
}
