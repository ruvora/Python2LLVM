//! Select one slot contract per exact class across this closed call graph.
use super::*;
use memory::OwnerSlot;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub(crate) enum Mode {
    Borrowed,
    Owned,
    Shared,
}

pub(crate) fn list_class(ty: &Ty) -> Option<usize> {
    match ty {
        Ty::List(ListElement::Record(class)) => Some(*class),
        _ => None,
    }
}

pub(super) fn dict_class(ty: &Ty) -> Option<usize> {
    match ty {
        Ty::Dict(item) => item.record_class(),
        _ => None,
    }
}

pub(super) fn container_class(ty: &Ty) -> Option<usize> {
    list_class(ty).or_else(|| dict_class(ty))
}

pub(super) fn select(functions: &[Function], entry: &Function, field_classes: &BTreeSet<usize>) -> BTreeMap<usize, Mode> {
    let all = || functions.iter().chain(std::iter::once(entry));
    let types = || all().flat_map(|function| {
        function.values.iter().chain(&function.locals).chain(&function.params)
            .chain(std::iter::once(&function.result))
    });
    let classes: BTreeSet<_> = types().filter_map(container_class).collect();
    let dictionary_classes: BTreeSet<_> = types().filter_map(dict_class).collect();
    classes.into_iter().map(|class| {
        if field_classes.contains(&class) {
            return (class, Mode::Shared);
        }
        if dictionary_classes.contains(&class) {
            let local_containers = all().all(|f| {
                container_class(&f.result) != Some(class) && f.result != Ty::Record(class)
                    && f.params.iter().all(|ty| container_class(ty) != Some(class))
            });
            // Each dictionary is confined to its frame. Stack records and
            // record arguments survive every local use, provided no constructor
            // for this class can reuse an address on a backedge.
            let mode = if local_containers && all().all(|f| !repeated_constructor(f, class)) {
                Mode::Borrowed
            } else if local_containers && all().all(|f| {
                !f.params.contains(&Ty::Record(class)) && owned_writes(f, class).is_some()
            }) {
                Mode::Owned
            } else {
                Mode::Shared
            };
            return (class, mode);
        }
        let list = Ty::List(ListElement::Record(class));
        let record = Ty::Record(class);
        let crosses_boundary = all().any(|f| {
            f.result == list || f.result == record || f.params.contains(&list)
        });
        let escapes_borrow = all().any(|f| {
            f.result == list || f.result == record || f.params.contains(&list)
                && f.blocks.iter().any(|block| matches!(&block.end, Some(Term::Try {
                    operation: Fallible::ListAppend(target, _) | Fallible::ListWrite(target, ..), ..
                }) if f.values[target.0] == list))
        });
        let mode = if !escapes_borrow && all().all(|f| stack_reuse(f, class)) {
            Mode::Borrowed
        } else if !crosses_boundary && all().all(|f| {
            !f.params.contains(&record) && owned_writes(f, class).is_some()
        }) {
            Mode::Owned
        } else {
            Mode::Shared
        };
        (class, mode)
    }).collect()
}

fn repeated_constructor(function: &Function, class: usize) -> bool {
    function.blocks.iter().enumerate().any(|(index, block)| {
        let creates = |place: PlaceId| function.records[place.0] == class;
        let constructs = block.ops.iter().any(|(_, op)| matches!(op, Op::Record(place, _) if creates(*place)))
            || matches!(block.end, Some(Term::Try { operation: Fallible::Record(place, _), .. }) if creates(place));
        let id = BlockId(index);
        constructs && memory::downstream(function, id).contains(&id)
    })
}

fn stack_reuse(function: &Function, class: usize) -> bool {
    let creates = |place: PlaceId| function.records[place.0] == class;
    let repeated: Vec<_> = function.blocks.iter().enumerate().filter_map(|(index, block)| {
        let constructor = block.ops.iter().any(|(_, op)| matches!(op, Op::Record(place, _) if creates(*place)))
            || matches!(block.end, Some(Term::Try { operation: Fallible::Record(place, _), .. }) if creates(place));
        let id = BlockId(index);
        (constructor && memory::downstream(function, id).contains(&id)).then_some(id)
    }).collect();
    if repeated.is_empty() {
        return true;
    }
    let target = Ty::List(ListElement::Record(class));
    let is_list = |value: ValueId| function.values[value.0] == target;
    let blocks = (0..function.blocks.len()).map(BlockId).collect();
    let (live, _) = memory::reference_liveness(function, &blocks);
    // A recycled stack address may not be reachable through a mutable list or
    // a record value derived from a list in an earlier iteration. Limit this
    // proof to fixed literals and locally consumed field accesses.
    if function.blocks.iter().any(|block| match &block.end {
        Some(Term::Try { operation: Fallible::ListRead(list, _), success, .. }) if is_list(*list) =>
            !immediate_field_use(function, *success, &live[success.0]),
        Some(Term::Try { operation: Fallible::ListWrite(list, ..) | Fallible::ListAppend(list, _)
                       | Fallible::ListPop(list, _) | Fallible::ListPopLast(list)
                       | Fallible::ListSlice(list, ..), .. }) => is_list(*list),
        _ => false,
    }) {
        return false;
    }
    for id in repeated {
        let mut refs = live[id.0].clone();
        let has_list = |refs: &memory::LiveReferences| {
            refs.values.iter().any(|value| is_list(*value))
                || refs.locals.iter().any(|local| function.locals[local.0] == target)
        };
        let block = &function.blocks[id.0];
        if matches!(block.end, Some(Term::Try { operation: Fallible::Record(place, _), .. }) if creates(place))
            && has_list(&refs) {
            return false;
        }
        for (value, op) in block.ops.iter().rev() {
            refs.values.remove(value);
            match op {
                Op::Store(local, _) => { refs.locals.remove(local); }
                Op::Load(local) if is_list(*value) => { refs.locals.insert(*local); }
                Op::Record(place, _) if creates(*place) && has_list(&refs) => return false,
                _ => {}
            }
            refs.values.extend(memory::reference_inputs(op).into_iter().flatten().filter(|value| is_list(*value)));
        }
    }
    true
}

pub(super) fn calls_agree(function: &Function, earlier: &[Function], reachable: &BTreeSet<BlockId>) -> bool {
    reachable.iter().all(|id| {
        let Some(Term::Try { operation: Fallible::Call(target, args), success, .. }) = &function.blocks[id.0].end
        else { return true; };
        let callee = &earlier[*target];
        let mode = |f: &Function, ty: &Ty| {
            container_class(ty).and_then(|class| f.memory.record_list_modes.get(&class))
                .copied()
        };
        args.iter().zip(&callee.params).all(|(actual, formal)| {
            mode(function, &function.values[actual.0]) == mode(callee, formal)
        }) && mode(function, &function.values[function.blocks[success.0].params[0].0])
            == mode(callee, &callee.result)
    })
}

/// Unique slots accept direct constructor results, or a list pop whose
/// returned owner is immediately consumed by a container write.
pub(super) fn owned_writes(function: &Function, class: usize) -> Option<BTreeMap<BlockId, Vec<OwnerSlot>>> {
    let list = Ty::List(ListElement::Record(class));
    let has_dictionary = function.values.iter().any(|ty| dict_class(ty) == Some(class));
    let mut producers = BTreeMap::new();
    let mut pops = Vec::new();
    for (index, block) in function.blocks.iter().enumerate() {
        for (value, op) in &block.ops {
            if let Op::Record(place, _) = op
                && function.records[place.0] == class
            {
                producers.insert(*value, OwnerSlot::Constructor(*place));
            }
        }
        if let Some(Term::Try { operation, success, .. }) = &block.end {
            let result = function.blocks[success.0].params[0];
            match operation {
                Fallible::Record(place, _) if function.records[place.0] == class => {
                    producers.insert(result, OwnerSlot::Constructor(*place));
                }
                Fallible::ListPop(target, _) | Fallible::ListPopLast(target)
                    if has_dictionary && function.values[target.0] == list =>
                {
                    producers.insert(result, OwnerSlot::Returned(BlockId(index)));
                    pops.push((*success, result));
                }
                _ => {}
            }
        }
    }
    let mut moves = BTreeMap::new();
    let mut moved = BTreeSet::new();
    let reachable = (0..function.blocks.len()).map(BlockId).collect();
    let (live, _) = memory::reference_liveness(function, &reachable);
    for (index, block) in function.blocks.iter().enumerate() {
        let Some(Term::Try { operation, success, .. }) = &block.end else { continue; };
        let inputs: Vec<_> = match operation {
            Fallible::ListNew(ListElement::Record(item), items) if *item == class => items.clone(),
            Fallible::ListAppend(target, item) | Fallible::ListWrite(target, _, item)
                if function.values[target.0] == list => vec![*item],
            Fallible::DictNew(item, pairs) if item.record_class() == Some(class) =>
                pairs.iter().map(|&(_, value)| value).collect(),
            Fallible::DictSet(dict, _, value) | Fallible::DictReplacePresent(dict, _, value, _)
                if dict_class(&function.values[dict.0]) == Some(class) => vec![*value],
            Fallible::DictRead(dict, _) | Fallible::DictReadRefPresent(dict, ..)
                if dict_class(&function.values[dict.0]) == Some(class) =>
            {
                if !immediate_field_use(function, *success, &live[success.0]) { return None; }
                continue;
            }
            Fallible::ListSlice(target, ..) if function.values[target.0] == list => return None,
            Fallible::ListPop(target, _) | Fallible::ListPopLast(target)
                if has_dictionary && function.values[target.0] == list => continue,
            Fallible::ListRead(target, _) | Fallible::ListPop(target, _) | Fallible::ListPopLast(target)
                if function.values[target.0] == list => {
                    if !immediate_field_use(function, *success, &live[success.0]) {
                        return None;
                    }
                    continue;
                }
            _ => continue,
        };
        let slots = inputs.into_iter().map(|item| {
            if let Some((producer_success, _)) = pops.iter().find(|(_, value)| *value == item)
                && *producer_success != BlockId(index)
            {
                return None;
            }
            moved.insert(item).then(|| producers.get(&item).copied()).flatten()
        }).collect::<Option<Vec<_>>>()?;
        moves.insert(BlockId(index), slots);
    }
    // A constructor value stored in a local or passed elsewhere cannot donate
    // its sole owner. Direct input temporaries have no such additional uses.
    for block in &function.blocks {
        if block.ops.iter().any(|(_, op)| memory::reference_inputs(op).into_iter()
            .flatten().any(|value| moved.contains(&value))) {
            return None;
        }
        match &block.end {
            Some(Term::Return(value)) if moved.contains(value) => return None,
            Some(Term::Jump(edge)) if edge.args.iter().any(|value| moved.contains(value)) => return None,
            Some(Term::If(_, a, b)) if a.args.iter().chain(&b.args).any(|value| moved.contains(value)) => return None,
            Some(Term::Try { operation: Fallible::Call(_, args), .. })
                if args.iter().any(|value| moved.contains(value)) => return None,
            _ => {}
        }
    }
    if producers.iter().any(|(item, owner)| matches!(owner, OwnerSlot::Constructor(_)) && !moved.contains(item))
        || pops.iter().any(|(success, item)| {
            !moved.contains(item) && !immediate_field_use(function, *success, &live[success.0])
        })
    {
        return None;
    }
    Some(moves)
}

pub(super) fn immediate_field_use(function: &Function, success: BlockId, live: &memory::LiveReferences) -> bool {
    let value = function.blocks[success.0].params[0];
    !live.values.contains(&value)
        && function.blocks[success.0].ops.iter().all(|(_, op)| {
            !memory::reference_inputs(op).contains(&Some(value))
                || matches!(op, Op::Field(..) | Op::StoreField(..))
        })
}

pub(super) fn borrow_read(function: &Function, success: BlockId, live: &[memory::LiveReferences],
                         live_in: &[memory::LiveReferences]) -> bool {
    if immediate_field_use(function, success, &live[success.0]) {
        return true;
    }
    let block = &function.blocks[success.0];
    let payload = block.params[0];
    matches!(&block.end, Some(Term::Try {
        operation: Fallible::ListWrite(_, _, input) | Fallible::ListAppend(_, input), success, ..
    }) if *input == payload && !live_in[success.0].values.contains(&payload))
        && block.ops.iter().all(|(_, op)| matches!(op, Op::Const(_) | Op::Load(_) | Op::Unary(..)))
}

/// A record bound by a for-list loop may borrow its slot through a scalar
/// field read when no path changes the list or lets the binding escape.
pub(super) fn iteration_field_borrows(function: &Function, reachable: &BTreeSet<BlockId>,
                                      live: &[memory::LiveReferences]) -> BTreeMap<BlockId, LocalId> {
    if !function.failure_targets.is_empty() {
        return BTreeMap::new();
    }
    let mut borrows = BTreeMap::new();
    for &header in reachable {
        let test = &function.blocks[header.0];
        let Some((guard, Op::ListHasIndex(list, index))) = test.ops.last() else { continue };
        let Some(Term::If(condition, yes, _)) = &test.end else { continue };
        if condition != guard || list_class(&function.values[list.0]).is_none() {
            continue;
        }
        let read = yes.target;
        let check = &function.blocks[read.0];
        let Some(Term::Try { operation: Fallible::ListRead(source, cursor), success, .. }) =
            &check.end else { continue };
        if !check.ops.is_empty() || source != list || cursor != index
            || reachable.iter().any(|&other| other != header && memory::successors(function, other).any(|edge| edge == read))
        {
            continue;
        }
        let body = &function.blocks[success.0];
        let Some((_, Op::Store(local, object))) = body.ops.first() else { continue };
        if body.params.as_slice() != [*object] || local.0 < function.params.len()
            || live[success.0].values.contains(object) || live[success.0].locals.contains(local)
            || reachable.iter().any(|&other| other != read && memory::successors(function, other).any(|edge| edge == *success))
        {
            continue;
        }
        let mut loads = body.ops.iter().filter_map(|(value, op)| match op {
            Op::Load(id) if id == local => Some(*value),
            _ => None,
        });
        let (Some(loaded), None) = (loads.next(), loads.next()) else { continue };
        if live[success.0].values.contains(&loaded) {
            continue;
        }
        let mut reads = 0;
        let valid_uses = body.ops.iter().skip(1).all(|(value, op)| {
            if memory::reference_inputs(op).contains(&Some(*object)) {
                return false;
            }
            if memory::reference_inputs(op).contains(&Some(loaded)) {
                reads += 1;
                return matches!(op, Op::Field(base, _) if *base == loaded) && function.values[value.0].scalar();
            }
            true
        });
        if !valid_uses || reads != 1 || reachable.iter().any(|&site| site != *success
            && function.blocks[site.0].ops.iter().any(|(_, op)| matches!(op,
                Op::Load(id) | Op::Store(id, _) if id == local)))
        {
            continue;
        }
        let cycle = memory::downstream(function, header);
        if !cycle.contains(&header) {
            continue;
        }
        let inert = cycle.into_iter().filter(|&site| site == header || memory::downstream(function, site).contains(&header))
            .all(|site| {
                let block = &function.blocks[site.0];
                block.ops.iter().all(|(value, op)| {
                    match op {
                        Op::Store(id, stored) => (site == *success && id == local && stored == object)
                            || function.locals[id.0].scalar(),
                        Op::Load(id) => id == local || function.locals[id.0].scalar(),
                        Op::ListHasIndex(container, _) => container == list,
                        Op::Const(_) | Op::Field(..) | Op::Binary(..) | Op::Unary(..)
                            | Op::ListAdvance(..) | Op::Truth(..) => function.values[value.0].scalar(),
                        _ => false,
                    }
                }) && match block.end.as_ref().unwrap() {
                    Term::Jump(_) | Term::If(..) => true,
                    Term::Try { operation: Fallible::ListRead(..), .. } => site == read,
                    Term::Try { operation: Fallible::Binary(_, a, b), .. } =>
                        function.values[a.0].scalar() && function.values[b.0].scalar(),
                    _ => false,
                }
            });
        if inert {
            borrows.insert(read, *local);
        }
    }
    borrows
}
