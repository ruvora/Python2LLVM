//! Presence facts for optional records in a verified function.
use super::{memory::successors, BlockId, Fallible, Function, Op, Term, Ty, ValueId};
use crate::hir::{FieldInit, Record};

pub(crate) struct Presence {
    values: Vec<bool>,
    returns_present: bool,
}

impl Presence {
    pub(crate) fn contains(&self, value: ValueId) -> bool {
        self.values[value.0]
    }
}

#[derive(Clone, Copy)]
enum Predecessor {
    None,
    One(BlockId),
    Several,
}

impl Predecessor {
    fn one(self) -> Option<BlockId> {
        match self {
            Self::One(id) => Some(id),
            _ => None,
        }
    }
}

pub(crate) fn prove(function: &Function, order: &[BlockId], records: &[Record],
    earlier: &[Presence]) -> Presence
{
    let mut proof = Presence { values: vec![false; function.values.len()], returns_present: false };
    if !function.failure_targets.is_empty() || !function.values.iter().any(optional_record) {
        return proof;
    }

    let mut predecessors = vec![Predecessor::None; function.blocks.len()];
    for &id in order {
        for target in successors(function, id) {
            predecessors[target.0] = match predecessors[target.0] {
                Predecessor::None => Predecessor::One(id),
                _ => Predecessor::Several,
            };
        }
    }
    let unknown_locals = vec![false; function.locals.len()];
    let mut outgoing = vec![unknown_locals.clone(); function.blocks.len()];
    loop {
        let mut changed = false;
        for &id in order {
            let block = &function.blocks[id.0];
            let predecessor = if id.0 == 0 { None } else { predecessors[id.0].one() };
            // No presence fact survives a merge without a proof on each edge.
            let mut locals = predecessor.map_or_else(|| unknown_locals.clone(), |prev| outgoing[prev.0].clone());
            if let (Some(prev), [value]) = (predecessor, block.params.as_slice())
                && optional_record(&function.values[value.0])
                && let Some(Term::Try { operation, success, .. }) = &function.blocks[prev.0].end
                && *success == id
            {
                let present = match operation {
                    Fallible::OptionalValue(source) => matches!(function.values[source.0], Ty::Record(_)),
                    Fallible::OptionalClone(source) => proof.contains(*source),
                    Fallible::Call(target, _) => earlier.get(*target).is_some_and(|callee| callee.returns_present),
                    Fallible::OptionalFieldRead(_, field) => initial_field_is_present(
                        function, prev, *field, &predecessors, records, &proof),
                    _ => false,
                };
                if present {
                    changed |= !std::mem::replace(&mut proof.values[value.0], true);
                }
            }
            for (value, op) in &block.ops {
                let present = match op {
                    Op::Store(local, source) => {
                        locals[local.0] = proof.contains(*source);
                        false
                    }
                    Op::Load(local) => locals[local.0],
                    Op::OptionalValue(source) => matches!(function.values[source.0], Ty::Record(_)),
                    _ => false,
                };
                if present && optional_record(&function.values[value.0]) {
                    changed |= !std::mem::replace(&mut proof.values[value.0], true);
                }
            }
            if outgoing[id.0] != locals {
                outgoing[id.0] = locals;
                changed = true;
            }
        }
        if !changed { break; }
    }

    let mut returns = order.iter().filter_map(|block| match &function.blocks[block.0].end {
        Some(Term::Return(value)) => Some(*value),
        _ => None,
    });
    proof.returns_present = returns.next().is_some_and(|first| proof.contains(first) && returns.all(|value| proof.contains(value)));
    proof
}

fn optional_record(ty: &Ty) -> bool {
    matches!(ty.optional_payload(), Some(Ty::Record(_)))
}

fn initial_field_is_present(function: &Function, read: BlockId, field: usize,
    predecessors: &[Predecessor], records: &[Record], proof: &Presence) -> bool
{
    // The ownership verifier proved that this is an untouched field of the
    // immediately preceding fresh record, read before its first publication.
    if !function.memory.moved_optional_field_reads.contains(&read) {
        return false;
    }
    let Some(previous) = predecessors[read.0].one() else { return false; };
    let Some(Term::Try { operation: Fallible::Record(place, args), success, .. }) = &function.blocks[previous.0].end
        else { return false; };
    if *success != read { return false; }
    let record = &records[function.records[place.0]];
    let Some((_, FieldInit::Param(index))) = record.initializers.iter().rev().find(|(index, _)| *index == field)
        else { return false; };
    let arg = args[*index];
    matches!(function.values[arg.0], Ty::Record(_)) || proof.contains(arg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{analyze, CompileOptions, Language};

    #[test]
    fn optional_presence_preserves_nullable_arguments_and_join_paths() {
        let source = r#"
class Item:
    value: int
    def __init__(self, value: int) -> None:
        self.value = value

class Box:
    item: Item | None
    def __init__(self, item: Item | None) -> None:
        self.item = item

def present(item: Item) -> Item | None:
    box = Box(item)
    saved = box.item
    box.item = None
    return saved

def nullable(item: Item | None) -> Item | None:
    box = Box(item)
    saved = box.item
    box.item = None
    return saved

def joined(item: Item, choose: bool) -> Item | None:
    if choose:
        selected = present(item)
    else:
        selected = nullable(None)
    return selected

def test(item: Item, choose: bool) -> int:
    selected = joined(item, choose)
    if selected is None:
        return 0
    return selected.value

print(test(Item(1), int(input()) != 0))
"#;
        let options = CompileOptions { language: Language::Native, bridge_probe: false };
        let plan = crate::mir::lower(analyze(source, "presence.py", options).unwrap()).unwrap();
        let mut earlier = Vec::new();
        for function in plan.functions() {
            let mut order = vec![BlockId(0)];
            order.extend(super::super::memory::downstream(function, BlockId(0)).into_iter().filter(|id| id.0 != 0));
            let proof = prove(function, &order, plan.records(), &earlier);
            if function.result.optional_payload().is_some() {
                assert_eq!(proof.returns_present, function.name == "present", "{}", function.name);
            }
            earlier.push(proof);
        }
    }
}
