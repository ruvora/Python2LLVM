//! Conservative record provenance and effects. Record facts do not authorize alias attributes.
use super::*;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Origin {
    Parameter(usize),
    Allocation(PlaceId),
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Alias {
    MustAlias,
    MayAlias,
    NoAlias,
}

#[derive(Debug, Default)]
pub(crate) struct EffectSummary {
    pub may_fail: bool,
    pub io: bool,
    pub bridge: bool,
    pub may_diverge: bool,
    pub record_reads: BTreeSet<(usize, usize)>,
    pub record_writes: BTreeSet<(usize, usize)>,
    pub unknown_record_effect: bool,
    pub forwarded_parameters: BTreeSet<usize>,
    pub may_escape: BTreeSet<usize>,
    pub call_aliases: BTreeMap<(BlockId, usize, usize), Alias>,
}

fn extend<T: Copy + Ord>(to: &mut BTreeSet<T>, from: &BTreeSet<T>) -> bool {
    let size = to.len();
    to.extend(from);
    size != to.len()
}

fn origins(function: &Function, blocks: &BTreeSet<BlockId>) -> Vec<BTreeSet<Origin>> {
    let mut values = vec![BTreeSet::new(); function.values.len()];
    let mut slots = vec![BTreeSet::new(); function.locals.len()];
    for (index, ty) in function.params.iter().enumerate() {
        if matches!(ty, Ty::Record(_)) {
            slots[index].insert(Origin::Parameter(index));
        }
    }
    let mut changed = true;
    while changed {
        changed = false;
        for block in blocks {
            let block = &function.blocks[block.0];
            for (id, op) in &block.ops {
                match op {
                    Op::Record(place, _) => {
                        changed |= values[id.0].insert(Origin::Allocation(*place))
                    }
                    Op::Load(local) => changed |= extend(&mut values[id.0], &slots[local.0]),
                    Op::Store(local, value) => {
                        changed |= extend(&mut slots[local.0], &values[value.0])
                    }
                    _ if matches!(function.values[id.0], Ty::Record(_)) => {
                        changed |= values[id.0].insert(Origin::Unknown)
                    }
                    _ => {}
                }
            }
            for edge in match block.end.as_ref().unwrap() {
                Term::Jump(edge) => vec![edge],
                Term::If(_, a, b) => vec![a, b],
                _ => vec![],
            } {
                for (param, from) in function.blocks[edge.target.0].params.iter().zip(&edge.args) {
                    let source = values[from.0].clone();
                    changed |= extend(&mut values[param.0], &source);
                }
            }
            if let Term::Try { operation, success, .. } = block.end.as_ref().unwrap() {
                let value = function.blocks[success.0].params[0];
                match operation {
                    Fallible::Record(place, _) => changed |= values[value.0].insert(Origin::Allocation(*place)),
                    Fallible::ListRead(..) | Fallible::ListPop(..) | Fallible::ListPopLast(..)
                        if matches!(function.values[value.0], Ty::Record(_)) => {
                            changed |= values[value.0].insert(Origin::Unknown);
                        }
                    _ => {}
                }
            }
        }
    }
    values
}

fn alias(function: &Function, values: &[BTreeSet<Origin>], a: ValueId, b: ValueId) -> Alias {
    if a == b {
        return Alias::MustAlias;
    }
    if function.values[a.0] != function.values[b.0] {
        return Alias::NoAlias;
    }
    let (left, right) = (&values[a.0], &values[b.0]);
    if left.len() == 1 && left == right && matches!(left.first(), Some(Origin::Parameter(_))) {
        return Alias::MustAlias;
    }
    if !left.is_empty()
        && !right.is_empty()
        && left.is_disjoint(right)
        && left
            .iter()
            .chain(right)
            .all(|origin| !matches!(origin, Origin::Unknown))
        && !(left.iter().any(|p| matches!(p, Origin::Parameter(_)))
            && right.iter().any(|p| matches!(p, Origin::Parameter(_))))
    {
        return Alias::NoAlias;
    }
    Alias::MayAlias
}

fn parameters(origins: &BTreeSet<Origin>) -> impl Iterator<Item = usize> + '_ {
    origins.iter().filter_map(|origin| match origin {
        Origin::Parameter(index) => Some(*index),
        _ => None,
    })
}

fn mark_field(effects: &mut EffectSummary, origins: &BTreeSet<Origin>, field: usize, write: bool) {
    effects.unknown_record_effect |= origins.is_empty() || origins.contains(&Origin::Unknown);
    let fields = if write {
        &mut effects.record_writes
    } else {
        &mut effects.record_reads
    };
    fields.extend(parameters(origins).map(|param| (param, field)));
}

pub(crate) fn summarize_effects(
    function: &Function,
    blocks: &BTreeSet<BlockId>,
    earlier: &[EffectSummary],
) -> EffectSummary {
    let values = origins(function, blocks);
    let mut result = EffectSummary {
        may_diverge: !function.loop_latches.is_empty(),
        ..EffectSummary::default()
    };
    for &id in blocks {
        let block = &function.blocks[id.0];
        let mut last_store = BTreeMap::new();
        let mut reads = BTreeMap::new();
        for (order, (value, op)) in block.ops.iter().enumerate() {
            match op {
                Op::Store(local, _) => {
                    last_store.insert(*local, order + 1);
                }
                Op::Load(local) if matches!(function.values[value.0], Ty::Record(_)) => {
                    reads.insert(
                        *value,
                        (*local, last_store.get(local).copied().unwrap_or(0)),
                    );
                }
                Op::Field(record, field) | Op::StringFieldLength(record, field) => {
                    mark_field(&mut result, &values[record.0], *field, false)
                }
                Op::StoreField(record, field, _) => {
                    mark_field(&mut result, &values[record.0], *field, true)
                }
                _ => {}
            }
        }
        match block.end.as_ref().unwrap() {
            Term::Try {
                operation: Fallible::Call(target, args),
                ..
            } => {
                let callee = &earlier[*target];
                result.may_fail |= callee.may_fail;
                result.io |= callee.io;
                result.bridge |= callee.bridge;
                result.may_diverge |= callee.may_diverge;
                result.unknown_record_effect |= callee.unknown_record_effect;
                for &(arg, field) in &callee.record_reads {
                    mark_field(&mut result, &values[args[arg].0], field, false);
                }
                for &(arg, field) in &callee.record_writes {
                    mark_field(&mut result, &values[args[arg].0], field, true);
                }
                for &arg in &callee.may_escape {
                    result.may_escape.extend(parameters(&values[args[arg].0]));
                }
                for (i, &a) in args.iter().enumerate() {
                    if !matches!(function.values[a.0], Ty::Record(_)) {
                        continue;
                    }
                    result.forwarded_parameters.extend(parameters(&values[a.0]));
                    for (j, &b) in args.iter().enumerate().skip(i + 1) {
                        if matches!(function.values[b.0], Ty::Record(_)) {
                            let relation = if reads
                                .get(&a)
                                .is_some_and(|read| Some(read) == reads.get(&b))
                            {
                                Alias::MustAlias
                            } else {
                                alias(function, &values, a, b)
                            };
                            result.call_aliases.insert((id, i, j), relation);
                        }
                    }
                }
            }
            Term::Try { operation, .. } => {
                match operation {
                    Fallible::StringFieldRead(record, field) | Fallible::OptionalFieldRead(record, field) =>
                        mark_field(&mut result, &values[record.0], *field, false),
                    Fallible::StringFieldWrite(record, field, _) | Fallible::OptionalFieldWrite(record, field, _) =>
                        mark_field(&mut result, &values[record.0], *field, true),
                    _ => {}
                }
                result.may_fail |= match operation {
                    Fallible::Record(place, _) => function
                        .memory
                        .owner_slots
                        .contains(&memory::OwnerSlot::Constructor(*place)),
                    _ => !function.facts.proven_overflow_checks.contains(&id),
                };
                result.io |= matches!(operation, Fallible::Input | Fallible::Print(_) | Fallible::NativeIo(..));
                result.bridge |= matches!(operation, Fallible::Bridge(..));
            }
            Term::Return(value) => result.may_escape.extend(parameters(&values[value.0])),
            Term::Throw { .. } | Term::Propagate { .. } => result.may_fail = true,
            _ => {}
        }
    }
    result
}
