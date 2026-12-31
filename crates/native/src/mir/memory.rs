//! Record provenance and the internal return ABI. Only verified blocks and values enter here.
use super::*;
mod dicts;
mod bounded_list_call;
use super::record_lists::{self, Mode};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ReturnAbi {
    #[default]
    Value,
    BorrowedFromArg(usize),
    CallerSlot,
    OwnedHeap,
    SharedHeap,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum StringReturn {
    #[default]
    None,
    StaticView,
    BorrowedFromParam(usize),
    OwnedBuffer,
    StaticOrOwned,
}

impl StringReturn {
    pub fn owns(self) -> bool {
        matches!(self, Self::OwnedBuffer | Self::StaticOrOwned)
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum OwnerSlot {
    Constructor(PlaceId),
    Returned(BlockId),
    Local(LocalId),
    Loaded(ValueId),
}

#[derive(Debug, Default)]
pub(crate) struct MemoryPlan {
    pub record_list_modes: BTreeMap<usize, Mode>,
    pub record_slot_moves: BTreeMap<BlockId, Vec<OwnerSlot>>,
    pub field_classes: BTreeSet<usize>,
    pub field_containers: Vec<Ty>,
    pub borrowed_nested_dicts: BTreeMap<BlockId, ValueId>,
    pub borrowed_field_keys: BTreeMap<BlockId, (BlockId, ValueId, usize)>,
    pub static_field_keys: BTreeSet<BlockId>,
    pub borrowed_optional_records: BTreeSet<BlockId>,
    pub moved_optional_records: BTreeMap<BlockId, BlockId>,
    pub moved_optional_field_reads: BTreeSet<BlockId>,
    pub stack_string_parent: Option<PlaceId>,
    pub moved_local_string_reads: BTreeSet<BlockId>,
    pub length_only_field_concats: BTreeSet<BlockId>,
    pub replaced_container_returns: BTreeMap<ValueId, ValueId>,
    pub moved_container_replacements: BTreeMap<ValueId, BlockId>,
    pub moved_string_field_writes: BTreeMap<BlockId, BlockId>,
    pub moved_string_field_returns: BTreeSet<BlockId>,
    pub stack_field_places: BTreeSet<PlaceId>,
    pub stack_field_collections: BTreeSet<BlockId>,
    pub borrowed_field_reads: BTreeSet<ValueId>,
    pub self_record_field_writes: BTreeSet<ValueId>,
    pub borrowed_field_locals: BTreeSet<LocalId>,
    pub stable_field_storage: bool,
    pub field_iteration_drops: BTreeMap<BlockId, BTreeSet<OwnerSlot>>,
    pub shared_record_dict_moves: BTreeMap<BlockId, OwnerSlot>,
    pub shared_record_list_moves: BTreeMap<BlockId, PlaceId>,
    pub record_local_moves: BTreeMap<ValueId, BlockId>,
    pub nonfinal_record_replacements: BTreeSet<ValueId>,
    pub infallible_field_initializations: BTreeMap<PlaceId, InfallibleFieldInitialization>,
    pub result: ReturnAbi,
    pub string_result: StringReturn,
    pub detached_strings: BTreeSet<BlockId>,
    pub transient_concats: BTreeSet<BlockId>,
    pub out_places: BTreeSet<PlaceId>,
    pub out_calls: BTreeSet<BlockId>,
    pub call_slots: BTreeMap<BlockId, usize>,
    call_slot_stack_bytes: usize,
    pub owner_slots: BTreeSet<OwnerSlot>,
    pub shared_slots: BTreeSet<OwnerSlot>,
    pub recycled: BTreeSet<OwnerSlot>,
    pub shared_targets: BTreeSet<usize>,
    pub stack_lists: BTreeMap<BlockId, usize>,
    pub bounded_argument_lists: BTreeMap<BlockId, usize>,
    pub managed_stack_lists: BTreeMap<BlockId, usize>,
    pub bounded_record_appends: BTreeSet<BlockId>,
    pub record_appends_with_spare: BTreeMap<BlockId, (ValueId, ValueId, BlockId, ValueId)>,
    pub list_out: Option<BlockId>,
    pub list_out_stack_capacity: Option<usize>,
    pub list_call_slots: BTreeSet<BlockId>,
    pub list_stack_call_slots: BTreeMap<BlockId, usize>,
    pub record_slice_call_slots: BTreeSet<BlockId>,
    pub list_owners: BTreeSet<OwnerSlot>,
    pub list_buffer_owners: BTreeSet<OwnerSlot>,
    pub list_effects: BTreeMap<usize, ListEffects>,
    pub borrowed_list_strings: BTreeSet<BlockId>,
    pub borrowed_record_dict_keys: BTreeMap<BlockId, (ValueId, ValueId)>,
    pub borrowed_dict_strings: BTreeSet<BlockId>,
    pub moved_dict_strings: BTreeMap<BlockId, OwnerSlot>,
    pub static_list_strings: BTreeSet<ValueId>,
    pub moved_list_strings: BTreeMap<BlockId, OwnerSlot>,
    pub shared_element_concats: BTreeSet<BlockId>,
    pub shared_string_params: BTreeSet<usize>,
    pub dict_owners: BTreeSet<OwnerSlot>,
    pub dict_structure: BTreeSet<usize>,
    pub dense_record_dict_scans: BTreeMap<ValueId, usize>,
    pub fixed_dicts: BTreeMap<BlockId, Vec<FixedKey>>,
    pub fixed_dict_views: BTreeMap<ValueId, BlockId>,
    pub stable_single_record_rows: BTreeSet<BlockId>,
    pub fixed_record_transfers: BTreeMap<BlockId, PlaceId>,
    pub dict_constant_keys: BTreeMap<ValueId, FixedKey>,
    pub static_dict_keys: BTreeSet<ValueId>,
    pub reference_dict_inputs: BTreeSet<ValueId>,
    pub moved_dict_keys: BTreeMap<BlockId, OwnerSlot>,
    pub dict_update_reads: BTreeMap<BlockId, BlockId>,
    pub cleanups: BTreeMap<BlockId, Cleanup>,
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub(crate) enum FixedKey {
    Int(i64),
    String(Vec<u8>),
}

impl MemoryPlan {
    pub fn record_list_mode(&self, ty: &Ty) -> Option<Mode> {
        record_lists::list_class(ty).and_then(|id| self.record_list_modes.get(&id).copied())
    }

    pub fn record_dict_mode(&self, kind: DictValue) -> Option<Mode> {
        kind.record_class().and_then(|id| self.record_list_modes.get(&id).copied())
    }

    pub fn fixed_dict_row(&self, dict: ValueId, key: ValueId) -> Option<usize> {
        let site = self.fixed_dict_views.get(&dict)?;
        let key = self.dict_constant_keys.get(&key)?;
        self.fixed_dicts[site].iter().position(|item| item == key)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ListEffects {
    writes_elements: bool,
    may_grow: bool,
    may_shrink: bool,
    may_replace_buffer: bool,
}

impl ListEffects {
    fn merge(&mut self, effects: Self) {
        self.writes_elements |= effects.writes_elements;
        self.may_grow |= effects.may_grow;
        self.may_shrink |= effects.may_shrink;
        self.may_replace_buffer |= effects.may_replace_buffer;
    }
}

#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct Cleanup {
    pub owners: BTreeSet<OwnerSlot>,
    pub transfer: Option<OwnerSlot>,
}

#[cfg(test)]
pub(super) fn verify_cleanups(
    function: &Function,
    earlier: &[Function],
    reachable: &BTreeSet<BlockId>,
) -> Result<(), Diagnostic> {
    let facts = ReferenceFacts::new(function, earlier, reachable);
    verify_cleanups_with_facts(function, earlier, reachable, &facts)
}

fn verify_cleanups_with_facts(
    function: &Function,
    earlier: &[Function],
    reachable: &BTreeSet<BlockId>,
    facts: &ReferenceFacts,
) -> Result<(), Diagnostic> {
    let memory = &function.memory;
    let (live, live_in) = (&facts.at_terminator, &facts.at_entry);
    if !memory.detached_strings.is_empty()
        && detached_string_views(function, reachable, &facts.base_origins, live_in) != memory.detached_strings
    {
        return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
            "detached string view lacks a valid lifetime proof"));
    }
    let from = facts.origins();
    if function.values.contains(&Ty::Bytes) {
        let mut checked = MemoryPlan::default();
        plan_strings(function, earlier, reachable, from, live_in, &mut checked)?;
        let return_matches = function.result != Ty::Bytes || memory.string_result == checked.string_result;
        let owners_match = reachable.iter().all(|&site| {
            let Some(Term::Try { success, .. }) = &function.blocks[site.0].end else { return true; };
            if function.values[function.blocks[success.0].params[0].0] != Ty::Bytes {
                return true;
            }
            let owner = OwnerSlot::Returned(site);
            memory.owner_slots.contains(&owner) == checked.owner_slots.contains(&owner)
                && memory.recycled.contains(&owner) == checked.recycled.contains(&owner)
                && !memory.shared_slots.contains(&owner)
        });
        if !return_matches || !owners_match {
            return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                "bytes operation lacks a valid buffer lifetime proof"));
        }
    }
    if function.values.iter().any(|ty| ty.optional_payload().is_some() && ty.reference()) {
        let mut checked = MemoryPlan::default();
        checked.borrowed_optional_records = borrowed_optional_records(function, reachable, live);
        plan_optional_owners(function, reachable, from, live_in, &mut checked)?;
        if memory.borrowed_optional_records != checked.borrowed_optional_records
            || memory.borrowed_optional_records.iter().any(|&site| memory.owner_slots.contains(&OwnerSlot::Returned(site)))
            || memory.moved_optional_records != moved_optional_records(function, reachable, from, live_in, &checked)
            || memory.moved_optional_field_reads != moved_optional_field_reads(function, reachable, from)
        {
            return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                "optional record access lacks a verified borrow or transfer"));
        }
        for owner in &checked.owner_slots {
            if !memory.owner_slots.contains(owner)
                || memory.shared_slots.contains(owner) != checked.shared_slots.contains(owner)
                || memory.list_owners.contains(owner) != checked.list_owners.contains(owner)
                || memory.dict_owners.contains(owner) != checked.dict_owners.contains(owner)
                || memory.recycled.contains(owner) != checked.recycled.contains(owner)
            {
                return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                    "optional acquisition does not have its verified cleanup contract"));
            }
        }
    }
    if !memory.record_list_modes.is_empty() || !memory.field_classes.is_empty() {
        if memory.record_local_moves != record_local_moves(function, reachable, live, memory) {
            return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                "record local move does not consume a single live owner"));
        }
    }
    if memory.nonfinal_record_replacements != nonfinal_record_replacements(function, earlier, reachable, memory) {
        return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
            "nonfinal record release does not have an independent live owner"));
    }
    let has_record_dictionary = function.values.iter().any(|ty| record_lists::dict_class(ty).is_some());
    if !has_record_dictionary && !memory.stable_single_record_rows.is_empty() {
        return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
            "direct record row requires an exact record dictionary"));
    }
    if has_record_dictionary {
        let mut projection = MemoryPlan { record_list_modes: memory.record_list_modes.clone(),
            field_classes: memory.field_classes.clone(),
            field_containers: memory.field_containers.clone(),
            stack_field_collections: memory.stack_field_collections.clone(), ..MemoryPlan::default() };
        dicts::select_fixed_dicts(function, reachable, from, live, &mut projection);
        if memory.fixed_dicts != projection.fixed_dicts
            || memory.fixed_dict_views != projection.fixed_dict_views
            || memory.dict_constant_keys != projection.dict_constant_keys
        {
            return Err(unsupported(Span(0), "record dictionary projection lacks a fixed and non-escaping key set"));
        }
        if memory.fixed_record_transfers != projection.fixed_record_transfers
            || memory.fixed_record_transfers.iter().any(|(&read, &place)| {
                let constructor = OwnerSlot::Constructor(place);
                let result = OwnerSlot::Returned(read);
                ![constructor, result].iter().all(|owner| {
                    memory.owner_slots.contains(owner) && memory.shared_slots.contains(owner)
                        && !memory.recycled.contains(owner)
                })
            })
        {
            return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                "record dictionary projection lacks a valid owner transfer"));
        }
        if memory.dense_record_dict_scans != dicts::dense_record_scans(function, earlier, reachable, from,
            &memory.field_containers) {
            return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                "dense record dictionary scan lacks an unchanged live row set"));
        }
        if memory.stable_single_record_rows != dicts::stable_single_record_rows(function, reachable, from, memory) {
            return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                "direct record row lacks an unchanged singleton key"));
        }
        if memory.shared_record_dict_moves != shared_record_dict_moves(function, reachable, live_in, memory) {
            return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                "record dictionary move does not consume a verified shared owner"));
        }
        for &id in reachable {
            let Some(Term::Try { operation, success, .. }) = &function.blocks[id.0].end else { continue };
            let (Fallible::DictRead(dict, _) | Fallible::DictReadRefPresent(dict, ..)) = operation else {
                continue;
            };
            let Some(class) = record_lists::dict_class(&function.values[dict.0]) else { continue };
            let owner = OwnerSlot::Returned(id);
            let Some(&mode) = memory.record_list_modes.get(&class) else {
                return Err(unsupported(Span(0), "record dictionary has no ownership mode"));
            };
            let immediate = record_lists::immediate_field_use(function, *success, &live[success.0]);
            let owns = mode == Mode::Shared && !immediate && memory.stack_field_collections.is_empty();
            if mode == Mode::Owned && !immediate
                || memory.owner_slots.contains(&owner) != owns
                || memory.shared_slots.contains(&owner) != owns
            {
                return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                    "record dictionary read has an inconsistent ownership proof"));
            }
        }
    }
    if function.values.iter().any(|ty| record_lists::container_class(ty).is_some()) {
        let iteration_borrows = record_lists::iteration_field_borrows(function, reachable, live);
        let mut checked_moves = BTreeMap::new();
        for (&class, &mode) in &memory.record_list_modes {
            if mode == Mode::Owned {
                checked_moves.extend(record_lists::owned_writes(function, class)
                    .ok_or_else(|| unsupported(Span(0), "unverified record ownership transfer"))?);
            }
        }
        let transfers_match = checked_moves == memory.record_slot_moves;
        let shared_moves_match =
            shared_record_list_moves(function, reachable, live_in, memory) == memory.shared_record_list_moves;
        let results_match = reachable.iter().all(|id| {
            let Some(Term::Try { operation, success, .. }) = &function.blocks[id.0].end else { return true; };
            let (list, pop) = match operation {
                Fallible::ListRead(list, _) => (*list, false),
                Fallible::ListPop(list, _) | Fallible::ListPopLast(list) => (*list, true),
                _ => return true,
            };
            let Some(mode) = memory.record_list_mode(&function.values[list.0]) else { return true; };
            let owns = match mode {
                Mode::Borrowed => false,
                Mode::Owned => pop,
                Mode::Shared => pop || memory.stack_field_collections.is_empty()
                    && !quiet_list_fields(function, reachable).contains(&list)
                    && !iteration_borrows.get(id).is_some_and(|local| memory.borrowed_field_locals.contains(local))
                    && !record_lists::borrow_read(function, *success, live, live_in),
            };
            let owner = OwnerSlot::Returned(*id);
            memory.owner_slots.contains(&owner) == owns
                && memory.shared_slots.contains(&owner) == (owns && mode == Mode::Shared)
        });
        if !transfers_match || !shared_moves_match || !results_match {
            return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                "record container operation has an inconsistent ownership proof"));
        }
    }
    if function.values.contains(&Ty::Str) || function.values.contains(&Ty::List(ListElement::Str)) {
        let mut verified = MemoryPlan::default();
        verified.detached_strings = memory.detached_strings.clone();
        plan_list_string_operations(function, reachable, from, live, live_in, &mut verified);
        plan_dict_string_borrows(function, reachable, live, live_in, &mut verified);
        plan_strings(function, earlier, reachable, from, live_in, &mut verified)?;
        verified.borrowed_field_keys = borrowed_field_keys(function, reachable, live_in);
        plan_list_string_moves(function, earlier, reachable, from, live_in, &mut verified);
        let valid = verified.borrowed_list_strings == memory.borrowed_list_strings
            && verified.borrowed_record_dict_keys == memory.borrowed_record_dict_keys
            && verified.borrowed_list_strings.iter().all(|&site| !memory.owner_slots.contains(&OwnerSlot::Returned(site)))
            && verified.borrowed_dict_strings == memory.borrowed_dict_strings
            && verified.borrowed_field_keys == memory.borrowed_field_keys
            && verified.moved_dict_strings == memory.moved_dict_strings
            && verified.static_list_strings == memory.static_list_strings
            && verified.moved_list_strings == memory.moved_list_strings
            && verified.shared_element_concats == memory.shared_element_concats
            && verified.shared_string_params == memory.shared_string_params
            && memory.moved_string_field_writes == string_field_writes(function, reachable, memory, live_in)
            && memory.moved_string_field_returns == string_field_returns(function, reachable, memory)
            && (memory.moved_local_string_reads.clone(), memory.length_only_field_concats.clone())
                == local_string_field_replacement(function, reachable, from, memory)
            && reachable.iter().all(|&site| {
                let owner = OwnerSlot::Returned(site);
                !matches!(function.blocks[site.0].end, Some(Term::Try {
                    operation: Fallible::StringFieldRead(..), ..
                })) || (memory.owner_slots.contains(&owner)
                    && !memory.shared_slots.contains(&owner)
                    && memory.recycled.contains(&owner) == verified.recycled.contains(&owner))
            });
        if !valid {
            return Err(Diagnostic::new(
                "E1610 InvalidMir",
                Span(0),
                "reference operation lacks a valid element lifetime proof",
            ));
        }
        if function.values.iter().any(|ty| matches!(ty, Ty::Dict(item) if item.reference_value())) {
            verified.record_list_modes.clone_from(&memory.record_list_modes);
            verified.field_containers.clone_from(&memory.field_containers);
            verified.stack_field_collections.clone_from(&memory.stack_field_collections);
            dicts::plan_dicts(function, earlier, reachable, from, live, live_in,
                memory.result == ReturnAbi::SharedHeap, &mut verified)?;
            if memory.fixed_dicts != verified.fixed_dicts || memory.fixed_dict_views != verified.fixed_dict_views {
                return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                    "reference dictionary projection lacks a fixed and non-escaping key set"));
            }
            if memory.static_dict_keys != verified.static_dict_keys
                || memory.reference_dict_inputs != verified.reference_dict_inputs
            {
                return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                    "reference dictionary storage lacks a valid static origin proof"));
            }
            if memory.moved_dict_keys != verified.moved_dict_keys {
                return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                    "reference dictionary key transfer lacks a valid ownership proof"));
            }
        }
        for &id in reachable {
            if let Some(Term::Try {
                operation: Fallible::DictRead(dict, _) | Fallible::DictReadRefPresent(dict, ..),
                ..
            }) =
                &function.blocks[id.0].end
                && matches!(function.values[dict.0], Ty::Dict(item) if item.reference_value())
                && verified.owner_slots.contains(&OwnerSlot::Returned(id))
                    != memory.owner_slots.contains(&OwnerSlot::Returned(id))
            {
                return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                    "reference dictionary read has an inconsistent result owner"));
            }
        }
    }
    if !memory.bounded_argument_lists.is_empty()
        || !memory.managed_stack_lists.is_empty() || !memory.bounded_record_appends.is_empty()
        || !memory.record_slice_call_slots.is_empty()
        || memory.list_out.is_some() && memory.record_list_mode(&function.result) == Some(Mode::Shared)
    {
            let mut verified_lists = MemoryPlan::default();
            verified_lists.static_list_strings.clone_from(&memory.static_list_strings);
            verified_lists.record_list_modes.clone_from(&memory.record_list_modes);
            verified_lists.field_containers.clone_from(&memory.field_containers);
            verified_lists.stack_field_collections.clone_from(&memory.stack_field_collections);
            plan_lists(function, earlier, reachable, from, live, false, &mut verified_lists)?;
            if verified_lists.bounded_argument_lists != memory.bounded_argument_lists
                || memory.bounded_argument_lists.keys()
                    .any(|site| memory.stack_lists.contains_key(site)
                        || memory.owner_slots.contains(&OwnerSlot::Returned(*site)))
                || verified_lists.managed_stack_lists != memory.managed_stack_lists
                || verified_lists.bounded_record_appends != memory.bounded_record_appends
                || !memory.bounded_record_appends.is_empty()
                    && verified_lists.stack_lists != memory.stack_lists
                || verified_lists.record_slice_call_slots != memory.record_slice_call_slots
                || memory.record_slice_call_slots.iter().any(|site| {
                    let owner = OwnerSlot::Returned(*site);
                    !memory.list_owners.contains(&owner) || !memory.owner_slots.contains(&owner)
                        || !memory.list_buffer_owners.contains(&owner) || memory.shared_slots.contains(&owner)
                        || memory.list_stack_call_slots.get(site) != verified_lists.list_stack_call_slots.get(site)
                })
                || memory.record_list_mode(&function.result) == Some(Mode::Shared)
                    && memory.list_out.is_some()
                    && (memory.list_out != verified_lists.list_out
                        || memory.list_out_stack_capacity != verified_lists.list_out_stack_capacity)
                || memory.managed_stack_lists.keys().any(|&block| {
                    let owner = OwnerSlot::Returned(block);
                    !memory.list_owners.contains(&owner) || !memory.owner_slots.contains(&owner)
                        || memory.shared_slots.contains(&owner) || memory.recycled.contains(&owner)
                })
            {
                return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                    "reference stack list lacks a fixed size and unique cleanup site"));
            }
    }
    if !memory.record_appends_with_spare.is_empty()
        && memory.record_appends_with_spare != record_appends_with_spare(function, earlier, from, memory)
    {
        return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
            "record list append lacks a verified spare slot"));
    }
    if memory.owner_slots.is_empty() && memory.result != ReturnAbi::SharedHeap {
        return Ok(());
    }
    let checked = cleanup_plan(function, reachable, from, memory);
    if memory.cleanups != checked {
        return Err(Diagnostic::new(
            "E1610 InvalidMir",
            Span(0),
            "native cleanup does not match the live ownership slots",
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Source {
    Argument(usize),
    Local(PlaceId),
    FreshCall(BlockId),
    FieldRead(ValueId),
    Static,
}

impl Source {
    // The producer supplies a candidate slot. Liveness and the memory plan establish ownership.
    fn candidate_owner_slot(self) -> Option<OwnerSlot> {
        match self {
            Self::Local(place) => Some(OwnerSlot::Constructor(place)),
            Self::FreshCall(call) => Some(OwnerSlot::Returned(call)),
            Self::FieldRead(value) => Some(OwnerSlot::Loaded(value)),
            Self::Argument(_) | Self::Static => None,
        }
    }
}

type Sources = BTreeSet<Source>;
type Locals = Vec<Sources>;

struct Provenance {
    values: Vec<Sources>,
    tails: Vec<Locals>,
}

/// Facts derived from the current MIR and the verified return ABI of its callees.
/// Provenance names a producer. In a loop the producer can create multiple
/// objects, and only the ownership plan decides which slots own an instance.
struct ReferenceFacts {
    base_origins: Provenance,
    detached_origins: Option<Provenance>,
    at_terminator: Vec<LiveReferences>,
    at_entry: Vec<LiveReferences>,
}

impl ReferenceFacts {
    fn new(function: &Function, earlier: &[Function], reachable: &BTreeSet<BlockId>) -> Self {
        let (at_terminator, at_entry) = reference_liveness(function, reachable);
        let base_origins = provenance(function, earlier, reachable, &BTreeSet::new());
        let detached = &function.memory.detached_strings;
        let detached_origins = (!detached.is_empty())
            .then(|| provenance(function, earlier, reachable, detached));
        Self { base_origins, detached_origins, at_terminator, at_entry }
    }

    fn origins(&self) -> &Provenance {
        self.detached_origins.as_ref().unwrap_or(&self.base_origins)
    }
}

pub(super) fn verify_memory_plan(
    function: &Function,
    earlier: &[Function],
    reachable: &BTreeSet<BlockId>,
    field_classes: &BTreeSet<usize>,
    field_containers: &[Ty],
    records: &[hir::Record],
) -> Result<(), Diagnostic> {
    let facts = ReferenceFacts::new(function, earlier, reachable);
    verify_record_call_slots(function, earlier, reachable, records, &facts)?;
    verify_local_field_owners_with_facts(function, earlier, reachable, field_classes, records, &facts)?;
    verify_container_field_owners_with_facts(function, earlier, reachable, field_containers, &facts)?;
    verify_cleanups_with_facts(function, earlier, reachable, &facts)
}

fn unsupported(span: Span, reason: &str) -> Diagnostic {
    Diagnostic::new("E1603 ObjectEscape", span, reason)
}

fn extend(target: &mut Sources, source: &Sources) -> bool {
    let size = target.len();
    target.extend(source);
    target.len() != size
}

pub(super) fn successors(function: &Function, block: BlockId) -> impl Iterator<Item = BlockId> {
    let normal = match function.blocks[block.0].end.as_ref().unwrap() {
        Term::Jump(edge) => [Some(edge.target), None],
        Term::If(_, yes, no) => [Some(yes.target), Some(no.target)],
        Term::Try { success, .. } => [Some(*success), None],
        Term::Return(_) | Term::Throw { .. } | Term::Propagate { .. } => [None; 2],
    };
    normal.into_iter().flatten().chain(function.failure_targets.get(&block).copied())
}

pub(super) fn downstream(function: &Function, from: BlockId) -> BTreeSet<BlockId> {
    let mut visited = BTreeSet::new();
    let mut pending = successors(function, from).collect::<Vec<_>>();
    while let Some(block) = pending.pop() {
        if visited.insert(block) {
            pending.extend(successors(function, block));
        }
    }
    visited
}

fn provenance(
    function: &Function,
    earlier: &[Function],
    reachable: &BTreeSet<BlockId>,
    detached_strings: &BTreeSet<BlockId>,
) -> Provenance {
    let mut values = vec![Sources::new(); function.values.len()];
    let mut starts = vec![None::<Locals>; function.blocks.len()];
    let mut locals = vec![Sources::new(); function.locals.len()];
    for (index, ty) in function.params.iter().enumerate() {
        if ty.reference() {
            locals[index].insert(Source::Argument(index));
        }
    }
    starts[0] = Some(locals);
    let mut tails = vec![Vec::new(); function.blocks.len()];
    let mut changed = true;
    while changed {
        changed = false;
        for &id in reachable {
            let Some(mut locals) = starts[id.0].clone() else {
                continue;
            };
            let block = &function.blocks[id.0];
            for (value, op) in &block.ops {
                match op {
                    Op::String(_) | Op::Bytes(_) => changed |= values[value.0].insert(Source::Static),
                    Op::Record(place, _) => {
                        changed |= values[value.0].insert(Source::Local(*place))
                    }
                    Op::Field(..) if function.values[value.0].identity_reference() => {
                        changed |= values[value.0].insert(Source::FieldRead(*value));
                    }
                    Op::Load(local) if function.values[value.0].reference() => {
                        changed |= extend(&mut values[value.0], &locals[local.0]);
                    }
                    Op::Store(local, source) if function.locals[local.0].reference() => {
                        locals[local.0].clone_from(&values[source.0]);
                    }
                    _ => {}
                }
            }
            let term = block.end.as_ref().unwrap();
            let edges = match term {
                Term::Jump(edge) => [Some(edge), None],
                Term::If(_, yes, no) => [Some(yes), Some(no)],
                _ => [None; 2],
            };
            for edge in edges.into_iter().flatten() {
                for (param, argument) in
                    function.blocks[edge.target.0].params.iter().zip(&edge.args)
                {
                    let from = values[argument.0].clone();
                    changed |= extend(&mut values[param.0], &from);
                }
            }
            if let Term::Try {
                operation, success, ..
            } = term
            {
                let value = function.blocks[success.0].params[0];
                match operation {
                    Fallible::Call(..) if function.values[value.0].optional_payload().is_some()
                        && function.values[value.0].reference() =>
                    {
                        changed |= values[value.0].insert(Source::FreshCall(id));
                    }
                    Fallible::Call(target, args) if matches!(function.values[value.0], Ty::Str | Ty::Bytes) => {
                        match earlier[*target].memory.string_result {
                            StringReturn::StaticView => {
                                changed |= values[value.0].insert(Source::Static)
                            }
                            StringReturn::BorrowedFromParam(index) => {
                                let from = values[args[index].0].clone();
                                changed |= extend(&mut values[value.0], &from);
                            }
                            StringReturn::OwnedBuffer | StringReturn::StaticOrOwned => {
                                changed |= values[value.0].insert(Source::FreshCall(id));
                                if earlier[*target].memory.string_result
                                    == StringReturn::StaticOrOwned
                                {
                                    changed |= values[value.0].insert(Source::Static);
                                }
                            }
                            StringReturn::None => {}
                        }
                    }
                    Fallible::Call(target, args) => match earlier[*target].memory.result {
                        ReturnAbi::Value => {}
                        ReturnAbi::BorrowedFromArg(index) => {
                            let from = values[args[index].0].clone();
                            changed |= extend(&mut values[value.0], &from);
                        }
                        ReturnAbi::CallerSlot | ReturnAbi::OwnedHeap | ReturnAbi::SharedHeap => {
                            changed |= values[value.0].insert(Source::FreshCall(id));
                        }
                    },
                    Fallible::Record(place, _) => {
                        changed |= values[value.0].insert(Source::Local(*place))
                    }
                    Fallible::StartupEnvironment(read) if read.result().reference() => {
                        changed |= values[value.0].insert(Source::FreshCall(id));
                    }
                    Fallible::ServiceAwait(operation, _) if operation.owns_result() => {
                        changed |= values[value.0].insert(Source::FreshCall(id));
                    }
                    Fallible::StringConcat(..) | Fallible::StringFieldRead(..)
                    | Fallible::JsonMaterializeString(..)
                    | Fallible::BytesConcat(..) | Fallible::BytesFromArray(..) | Fallible::BytesBase64(..)
                    | Fallible::JsonEncode(..)
                    | Fallible::NativeIo(IoKind::ReadFile | IoKind::TcpExchange | IoKind::TcpReceive | IoKind::AwaitTcpReceive | IoKind::AwaitHttpRead | IoKind::AwaitHttpWrite, _)
                    | Fallible::OptionalValue(..) | Fallible::OptionalClone(..)
                    | Fallible::OptionalGet(..) | Fallible::OptionalFieldRead(..)
                    | Fallible::DictStringKey(..)
                    | Fallible::ListNew(..)
                    | Fallible::DictNew(..)
                    | Fallible::ListSlice(..) => {
                        changed |= values[value.0].insert(Source::FreshCall(id))
                    }
                    Fallible::DictRead(..) | Fallible::DictReadRefPresent(..)
                    | Fallible::ListRead(..) | Fallible::ListPop(..) | Fallible::ListPopLast(..)
                        if function.values[value.0].reference() =>
                    {
                        changed |= values[value.0].insert(Source::FreshCall(id));
                    }
                    Fallible::StringIndex(..) | Fallible::StringSlice(..)
                        if detached_strings.contains(&id) =>
                    {
                        changed |= values[value.0].insert(Source::FreshCall(id));
                    }
                    Fallible::StringIndex(source, _) | Fallible::StringSlice(source, ..)
                    | Fallible::BytesSlice(source, ..) => {
                        let from = values[source.0].clone();
                        changed |= extend(&mut values[value.0], &from);
                    }
                    _ => {}
                }
            }
            for next in successors(function, id) {
                if let Some(current) = &mut starts[next.0] {
                    for (target, source) in current.iter_mut().zip(&locals) {
                        changed |= extend(target, source);
                    }
                } else {
                    starts[next.0] = Some(locals.clone());
                    changed = true;
                }
            }
            tails[id.0] = locals;
        }
    }
    Provenance { values, tails }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct LiveReferences {
    pub(super) values: BTreeSet<ValueId>,
    pub(super) locals: BTreeSet<LocalId>,
}

pub(super) fn reference_inputs(op: &Op) -> [Option<ValueId>; 2] {
    match op {
        Op::Store(_, value)
        | Op::Field(value, _)
        | Op::Truth(value)
        | Op::StringLength(value)
        | Op::BytesLength(value)
        | Op::JsonSyntaxOffset(value)
        | Op::StringFieldLength(value, _)
        | Op::OptionalValue(value)
        | Op::OptionalTest(value, _)
        | Op::OptionalGet(value, _)
        | Op::ListLength(value)
        | Op::ListHasIndex(value, _)
        | Op::ListReadGuarded(value, ..)
        | Op::DictLength(value)
        | Op::DictScan(value)
        | Op::DictNext(value, ..)
        | Op::DictIteratorNext(value, ..)
        | Op::DictHasEntry(value, ..)
        | Op::DictKeyAt(value, ..)
        | Op::DictReadPresent(value, ..)
        | Op::DictWritePresent(value, ..)
        | Op::Unary(_, value) => [Some(*value), None],
        Op::Identity(a, b, _) | Op::Binary(_, a, b) | Op::DictContains(a, b, _)
        | Op::StoreField(a, _, b) => {
            [Some(*a), Some(*b)]
        }
        // All other verified operations work with scalars and scalar aggregates.
        _ => [None; 2],
    }
}

pub(super) fn reference_liveness(
    function: &Function,
    reachable: &BTreeSet<BlockId>,
) -> (Vec<LiveReferences>, Vec<LiveReferences>) {
    let mut starts = vec![LiveReferences::default(); function.blocks.len()];
    let mut tails = starts.clone();
    let append = |live: &mut LiveReferences, values: &[ValueId]| {
        live.values.extend(
            values
                .iter()
                .copied()
                .filter(|id| function.values[id.0].reference()),
        );
    };
    let mut changed = true;
    while changed {
        changed = false;
        for &id in reachable.iter().rev() {
            let block = &function.blocks[id.0];
            let term = block.end.as_ref().unwrap();
            let mut live = LiveReferences::default();
            for successor in successors(function, id) {
                live.values.extend(&starts[successor.0].values);
                live.locals.extend(&starts[successor.0].locals);
            }
            match term {
                Term::Jump(edge) => append(&mut live, &edge.args),
                Term::If(_, a, b) => {
                    append(&mut live, &a.args);
                    append(&mut live, &b.args);
                }
                Term::Return(value) => append(&mut live, &[*value]),
                Term::Throw { message, .. } => {
                    if let Some(value) = message { append(&mut live, &[*value]); }
                }
                Term::Try {
                    operation: Fallible::Call(_, args) | Fallible::Record(_, args) | Fallible::NativeIo(_, args)
                        | Fallible::ServiceAwait(_, args),
                    ..
                } => append(&mut live, args),
                Term::Try {
                    operation: Fallible::StringConcat(a, b) | Fallible::BytesConcat(a, b)
                        | Fallible::JsonMaterializeString(a, b, _)
                        | Fallible::JsonScalarRecordArgs(a, _, Some(b))
                        | Fallible::StringFieldWrite(a, _, b)
                        | Fallible::OptionalFieldWrite(a, _, b),
                    ..
                } => append(&mut live, &[*a, *b]),
                Term::Try {
                    operation:
                        Fallible::StringIndex(a, _)
                        | Fallible::BytesIndex(a, _) | Fallible::BytesSlice(a, ..)
                        | Fallible::BytesFromArray(a) | Fallible::BytesBase64(a)
                        | Fallible::JsonScalarRecordArgs(a, _, None)
                        | Fallible::JsonArrayNext(a, _, _)
                        | Fallible::JsonEncode(a, _)
                        | Fallible::StringFieldRead(a, _)
                        | Fallible::OptionalFieldRead(a, _)
                        | Fallible::OptionalValue(a) | Fallible::OptionalClone(a)
                        | Fallible::OptionalGet(a, _)
                        | Fallible::StringSlice(a, ..)
                        | Fallible::Print(a)
                        | Fallible::ListRead(a, _)
                        | Fallible::ListPop(a, _)
                        | Fallible::ListPopLast(a)
                        | Fallible::ListSlice(a, ..),
                    ..
                } => append(&mut live, &[*a]),
                Term::Try {
                    operation: Fallible::ListWrite(list, _, value) | Fallible::ListAppend(list, value),
                    ..
                } => append(&mut live, &[*list, *value]),
                Term::Try {
                    operation: Fallible::ListNew(_, values),
                    ..
                } => append(&mut live, values),
                Term::Try {
                    operation:
                        Fallible::DictRead(dict, key)
                        | Fallible::DictDelete(dict, key),
                    ..
                } => append(&mut live, &[*dict, *key]),
                Term::Try {
                    operation: Fallible::DictSet(dict, key, value),
                    ..
                } => append(&mut live, &[*dict, *key, *value]),
                Term::Try {
                    operation: Fallible::DictReplacePresent(dict, _, value, _),
                    ..
                } => append(&mut live, &[*dict, *value]),
                Term::Try {
                    operation: Fallible::DictStringKey(dict, ..) | Fallible::DictReadRefPresent(dict, ..),
                    ..
                } => append(&mut live, &[*dict]),
                Term::Try {
                    operation: Fallible::DictNew(_, pairs),
                    ..
                } => {
                    for &(key, value) in pairs {
                        append(&mut live, &[key, value]);
                    }
                }
                _ => {}
            }
            tails[id.0] = live.clone();
            for (value, op) in block.ops.iter().rev() {
                live.values.remove(value);
                match op {
                    Op::Load(local) if function.values[value.0].reference() => {
                        live.locals.insert(*local);
                    }
                    Op::Store(local, _) if function.locals[local.0].reference() => {
                        live.locals.remove(local);
                    }
                    _ => {}
                }
                for source in reference_inputs(op).into_iter().flatten() {
                    append(&mut live, &[source]);
                }
            }
            for param in &block.params {
                live.values.remove(param);
            }
            if starts[id.0] != live {
                starts[id.0] = live;
                changed = true;
            }
        }
    }
    (tails, starts)
}

fn overlaps_at_call(id: BlockId, refs: &LiveReferences, from: &Provenance) -> bool {
    let prior = Source::FreshCall(id);
    refs.values
        .iter()
        .any(|value| from.values[value.0].contains(&prior))
        || refs
            .locals
            .iter()
            .any(|local| from.tails[id.0][local.0].contains(&prior))
}

// Bound the record-result scratch reservation across the closed native call
// chain. Other locals and runtime helper frames have separate storage rules.
const RECORD_CALL_STACK_BYTES: usize = 4096;

fn callee_record_call_storage(function: &Function, earlier: &[Function], reachable: &BTreeSet<BlockId>) -> usize {
    reachable.iter().filter_map(|site| match &function.blocks[site.0].end {
        Some(Term::Try { operation: Fallible::Call(target, _), .. }) =>
            Some(earlier[*target].memory.call_slot_stack_bytes),
        _ => None,
    }).max().unwrap_or(0)
}

fn record_call_storage(record: &hir::Record) -> Option<usize> {
    record.fields.iter().try_fold(0usize, |bytes, (_, ty)| {
        // Round to the largest native record field alignment. Unknown field
        // representations must use a result that does not reserve this slot.
        let field = match ty {
            Ty::Str => 40,
            Ty::Optional(payload) if **payload == Ty::Str => 48,
            Ty::Optional(payload) if payload.scalar() => 16,
            Ty::Optional(payload) if payload.identity_reference() => 8,
            ty if ty.scalar() || ty.identity_reference() => 8,
            _ => return None,
        };
        bytes.checked_add(field)
    })
}

fn verify_record_call_slots(
    function: &Function, earlier: &[Function], reachable: &BTreeSet<BlockId>,
    records: &[hir::Record], facts: &ReferenceFacts,
) -> Result<(), Diagnostic> {
    let plan = &function.memory;
    let invalid = || Diagnostic::new("E1610 InvalidMir", Span(0),
        "record call storage lacks a verified stack reservation or previous-generation lifetime");
    let mut bytes = callee_record_call_storage(function, earlier, reachable);
    for &site in reachable {
        let Some(Term::Try { operation: Fallible::Call(target, _), .. }) = &function.blocks[site.0].end
        else { continue };
        let callee = &earlier[*target];
        if let Ty::Record(class) = callee.result
            && callee.memory.result == ReturnAbi::CallerSlot
            && !plan.out_calls.contains(&site)
        {
            if plan.call_slots.get(&site) != Some(&class)
                || downstream(function, site).contains(&site)
                    && overlaps_at_call(site, &facts.at_terminator[site.0], facts.origins())
            {
                return Err(invalid());
            }
            bytes = record_call_storage(&records[class]).and_then(|slot| bytes.checked_add(slot))
                .ok_or_else(invalid)?;
        } else if plan.call_slots.contains_key(&site) {
            return Err(invalid());
        }
    }
    if plan.call_slots.keys().any(|site| !reachable.contains(site))
        || bytes > RECORD_CALL_STACK_BYTES || plan.call_slot_stack_bytes != bytes
    {
        return Err(invalid());
    }
    Ok(())
}

fn transient_concat(
    function: &Function,
    mut block: BlockId,
    value: ValueId,
    live_in: &[LiveReferences],
) -> bool {
    let mut visited = BTreeSet::new();
    while visited.insert(block) {
        let current = &function.blocks[block.0];
        if current.ops.iter().any(|(_, op)| {
            !matches!(
                op,
                Op::Const(_) | Op::String(_) | Op::Load(_) | Op::Unary(..) | Op::Binary(..)
            ) || reference_inputs(op).contains(&Some(value))
        }) {
            return false;
        }
        let Some(Term::Try {
            operation, success, ..
        }) = &current.end
        else {
            return false;
        };
        match operation {
            Fallible::StringConcat(a, b) if [*a, *b].contains(&value) => {
                return !live_in[success.0].values.contains(&value);
            }
            Fallible::StringIndex(source, _) if *source != value => {}
            Fallible::IntDivide(a, b, _) | Fallible::Binary(_, a, b)
                if ![*a, *b].contains(&value) => {}
            Fallible::Negate(input) if *input != value => {}
            _ => return false,
        }
        block = *success;
    }
    false
}

fn can_borrow_element_read(
    function: &Function,
    success: BlockId,
    live: &[LiveReferences],
    live_in: &[LiveReferences],
) -> bool {
    let next = &function.blocks[success.0];
    let item = next.params[0];
    let end = next.end.as_ref().unwrap();
    !successors(function, success).any(|target| live_in[target.0].values.contains(&item))
        && next.ops.iter().all(|(_, op)| match op {
            Op::Store(local, _) if function.locals[local.0].reference() => false,
            _ => !reference_inputs(op).contains(&Some(item))
                || matches!(op, Op::StringLength(_) | Op::Truth(_)),
        })
        && (!live[success.0].values.contains(&item)
            || matches!(end, Term::Try { operation: Fallible::Print(value), .. } if *value == item))
}

fn plan_list_string_operations(
    function: &Function,
    reachable: &BTreeSet<BlockId>,
    from: &Provenance,
    live: &[LiveReferences],
    live_in: &[LiveReferences],
    plan: &mut MemoryPlan,
) {
    if !function.values.contains(&Ty::List(ListElement::Str)) {
        return;
    }
    let has_record_string_dict = function.values.iter().any(|ty| matches!(ty, Ty::Dict(DictValue::StrRecord(_))));
    let mut escaped = Sources::new();
    let mut predecessors = vec![0usize; function.blocks.len()];
    if has_record_string_dict {
        let mut escape = |value: ValueId| {
            if function.values[value.0] == Ty::List(ListElement::Str) {
                escaped.extend(&from.values[value.0]);
            }
        };
        for &site in reachable {
            let block = &function.blocks[site.0];
            for (_, op) in &block.ops {
                match op {
                    Op::Record(_, values) | Op::Aggregate(values) => values.iter().copied().for_each(&mut escape),
                    Op::StoreField(_, _, value) => escape(*value),
                    _ => {}
                }
            }
            match block.end.as_ref().unwrap() {
                Term::Return(value) | Term::Try { operation: Fallible::Bridge(value, _), .. } => escape(*value),
                Term::Try { operation: Fallible::Call(_, args) | Fallible::Record(_, args), .. } =>
                    args.iter().copied().for_each(&mut escape),
                _ => {}
            }
            for successor in successors(function, site) {
                predecessors[successor.0] += 1;
            }
        }
    }
    for &id in reachable {
        let Some(Term::Try { operation, success, .. }) = &function.blocks[id.0].end else {
            continue;
        };
        let values = match operation {
            Fallible::ListRead(list, index) if function.values[list.0] == Ty::List(ListElement::Str) => {
                if can_borrow_element_read(function, *success, live, live_in) {
                    plan.borrowed_list_strings.insert(id);
                } else if has_record_string_dict
                    && predecessors[success.0] == 1
                    && let Some(Source::FreshCall(origin)) = from.values[list.0].first()
                    && from.values[list.0].len() == 1
                    && !escaped.contains(&Source::FreshCall(*origin))
                    && matches!(function.blocks[origin.0].end,
                        Some(Term::Try { operation: Fallible::ListNew(ListElement::Str, _), .. }))
                    && (can_move_list_key_on_error(function, *success, live_in)
                        || can_borrow_record_mutation_key(function, reachable, from, *origin, id, *success))
                {
                    plan.borrowed_list_strings.insert(id);
                    plan.borrowed_record_dict_keys.insert(*success, (*list, *index));
                }
                continue;
            }
            _ => reference_list_inputs(function, operation),
        };
        for &value in values {
            if from.values[value.0].len() == 1 && from.values[value.0].contains(&Source::Static) {
                plan.static_list_strings.insert(value);
            }
        }
    }
}

fn can_move_list_key_on_error(function: &Function, site: BlockId, live_in: &[LiveReferences]) -> bool {
    let block = &function.blocks[site.0];
    let key = block.params[0];
    let Some(Term::Try { operation: Fallible::DictRead(dict, query), success, .. }) = &block.end else {
        return false;
    };
    // These operations cannot rebind, mutate, or free the source list after
    // the successful index check. Retain the original index for the error edge.
    *query == key && matches!(function.values[dict.0], Ty::Dict(DictValue::StrRecord(_)))
        && !live_in[success.0].values.contains(&key)
        && block.ops.iter().all(|(_, op)| matches!(op, Op::Load(_) | Op::Const(_)))
}

fn can_borrow_record_mutation_key(
    function: &Function,
    reachable: &BTreeSet<BlockId>,
    from: &Provenance,
    list_origin: BlockId,
    read: BlockId,
    delete: BlockId,
) -> bool {
    if downstream(function, list_origin).contains(&list_origin) {
        return false;
    }
    let block = &function.blocks[delete.0];
    let key = block.params[0];
    let Some(Term::Try { operation: Fallible::DictDelete(dict, query), .. }) = &block.end else {
        return false;
    };
    let origin = Source::FreshCall(read);
    let is_key = |value: ValueId| function.values[value.0] == Ty::Str && from.values[value.0].contains(&origin);
    let record_table = |value: ValueId| matches!(function.values[value.0], Ty::Dict(DictValue::StrRecord(_)));
    if !record_table(*dict) || !is_key(*query)
        || !dicts::loads_whole_string(function, reachable, from, *query, key, read)
        || !block.ops.iter().all(|(_, op)| {
            matches!(op, Op::Const(_) | Op::Load(_)) || matches!(op, Op::Store(_, value) if *value == key)
        })
        || from.values.iter().any(|sources| sources.contains(&origin) && sources.len() != 1)
    {
        return false;
    }
    // The caller proved that the list cannot escape. Its one owning slot keeps
    // the element roots alive. Append may move slots but preserves those roots.
    let is_backing_list = |value: ValueId| {
        from.values[value.0].is_empty() || from.values[value.0].contains(&Source::FreshCall(list_origin))
    };
    let contains_key = |values: &[ValueId]| values.iter().copied().any(is_key);
    let mut reinserts = false;
    for &site in reachable {
        let body = &function.blocks[site.0];
        if body.ops.iter().any(|(_, op)| match op {
            Op::Store(_, value) => is_key(*value) && *value != key,
            Op::StoreField(_, _, value) => is_key(*value),
            Op::Aggregate(items) | Op::Record(_, items) => contains_key(items),
            _ => reference_inputs(op).into_iter().flatten().any(is_key),
        }) {
            return false;
        }
        let invalid = match body.end.as_ref().unwrap() {
            Term::Return(value) => is_key(*value),
            Term::Throw { message, .. } => message.is_some_and(is_key),
            Term::Propagate { .. } => false,
            Term::Jump(edge) => contains_key(&edge.args),
            Term::If(_, yes, no) => contains_key(&yes.args) || contains_key(&no.args),
            Term::Try { operation, .. } => match operation {
                Fallible::DictDelete(_, query) if is_key(*query) => site != delete,
                Fallible::DictSet(dict, query, value) if is_key(*query) => {
                    reinserts = true;
                    !record_table(*dict) || is_key(*value)
                        || !dicts::loads_whole_string(function, reachable, from, *query, key, read)
                }
                Fallible::DictRead(_, value) | Fallible::DictSet(_, _, value)
                | Fallible::DictReplacePresent(_, _, value, _) | Fallible::Print(value)
                | Fallible::Bridge(value, _) | Fallible::StringIndex(value, _)
                | Fallible::StringSlice(value, ..) | Fallible::ListAppend(_, value) => is_key(*value),
                Fallible::ListWrite(list, _, value) => is_backing_list(*list) || is_key(*value),
                Fallible::ListPop(list, _) | Fallible::ListPopLast(list) => is_backing_list(*list),
                Fallible::ListNew(_, values) | Fallible::Call(_, values)
                | Fallible::Record(_, values) => contains_key(values),
                Fallible::DictNew(_, pairs) => pairs.iter().any(|&(k, v)| is_key(k) || is_key(v)),
                Fallible::StringConcat(a, b) => is_key(*a) || is_key(*b),
                _ => false,
            },
        };
        if invalid {
            return false;
        }
    }
    reinserts
}

fn plan_dict_string_borrows(
    function: &Function,
    reachable: &BTreeSet<BlockId>,
    live: &[LiveReferences],
    live_in: &[LiveReferences],
    plan: &mut MemoryPlan,
) {
    for &id in reachable {
        if let Some(Term::Try {
            operation: Fallible::DictRead(dict, _) | Fallible::DictReadRefPresent(dict, ..),
            success, ..
        }) =
            &function.blocks[id.0].end
            && matches!(function.values[dict.0], Ty::Dict(item) if item.reference_value())
            && can_borrow_element_read(function, *success, live, live_in)
        {
            plan.borrowed_dict_strings.insert(id);
        }
    }
}

fn reference_list_inputs<'a>(function: &Function, operation: &'a Fallible) -> &'a [ValueId] {
    match operation {
        Fallible::ListNew(ListElement::Str, values) => values,
        Fallible::ListWrite(list, _, value) | Fallible::ListAppend(list, value)
            if function.values[list.0] == Ty::List(ListElement::Str) =>
        {
            std::slice::from_ref(value)
        }
        _ => &[],
    }
}

/// A list may borrow an input's storage for the life of the program only if
/// every live caller supplies storage with that lifetime. Keep this proof
/// separate from the relative provenance used for cleanup and returns.
pub(super) fn static_element_inputs(
    functions: &[Function],
    entry: &Function,
    reachable: &[BTreeSet<BlockId>],
    live: &BTreeSet<usize>,
) -> Vec<BTreeSet<ValueId>> {
    let mut inputs = vec![BTreeSet::new(); functions.len() + 1];
    let function_at = |index| functions.get(index).unwrap_or(entry);
    if !live
        .iter()
        .any(|&index| {
            let function = function_at(index);
            function.constructs_string_fields || function.blocks.iter().any(|block| {
                matches!(block.end, Some(Term::Try { operation: Fallible::StringFieldWrite(..), .. }))
            }) || function.values.iter().any(|ty| {
                ty.optional_payload() == Some(&Ty::Str) ||
                *ty == Ty::List(ListElement::Str) || matches!(ty, Ty::Dict(item) if item.reference_value())
            })
        })
    {
        return inputs;
    }

    let mut static_params = vec![None::<BTreeSet<usize>>; inputs.len()];
    // Each verified direct call targets an earlier function. In this order
    // all live predecessors have contributed before a callee is visited.
    for &index in live.iter().rev() {
        let function = function_at(index);
        if !function.values.contains(&Ty::Str) {
            continue;
        }
        let from = provenance(
            function,
            &functions[..index],
            &reachable[index],
            &function.memory.detached_strings,
        );
        let params = static_params[index].take().unwrap_or_default();
        let is_static = |value: ValueId| {
            let origins = &from.values[value.0];
            !origins.is_empty()
                && origins.iter().all(|origin| match origin {
                    Source::Static => true,
                    Source::Argument(param) => params.contains(param),
                    _ => false,
                })
        };
        for &block in &reachable[index] {
            let Some(Term::Try { operation, .. }) = &function.blocks[block.0].end else {
                continue;
            };
            if let Fallible::Call(callee, arguments) = operation {
                let actual: BTreeSet<_> = arguments
                    .iter()
                    .enumerate()
                    .filter_map(|(param, &arg)| {
                        (function.values[arg.0] == Ty::Str && is_static(arg)).then_some(param)
                    })
                    .collect();
                match &mut static_params[*callee] {
                    Some(previous) => previous.retain(|param| actual.contains(param)),
                    first @ None => *first = Some(actual),
                }
            } else if let Fallible::DictSet(dict, key, value) = operation
                && matches!(function.values[dict.0], Ty::Dict(item) if item.reference_value())
            {
                inputs[index].extend([*key, *value].into_iter().filter(|value| is_static(*value)));
            } else if let Fallible::DictNew(item, pairs) = operation
                && item.reference_value()
            {
                inputs[index].extend(pairs.iter().flat_map(|&(key, value)| [key, value])
                    .filter(|value| is_static(*value)));
            } else if let Fallible::Record(_, args) = operation {
                inputs[index].extend(args.iter().copied()
                    .filter(|value| function.values[value.0] == Ty::Str && is_static(*value)));
            } else if let Fallible::StringFieldWrite(_, _, value) = operation {
                inputs[index].extend([*value].into_iter().filter(|value| is_static(*value)));
            } else if let Fallible::OptionalValue(value) = operation && function.values[value.0] == Ty::Str {
                inputs[index].extend([*value].into_iter().filter(|value| is_static(*value)));
            } else {
                inputs[index].extend(
                    reference_list_inputs(function, operation)
                        .iter()
                        .copied()
                        .filter(|value| {
                            !function.memory.static_list_strings.contains(value) && is_static(*value)
                        }),
                );
            }
        }
    }
    inputs
}

fn plan_list_string_moves(
    function: &Function,
    earlier: &[Function],
    reachable: &BTreeSet<BlockId>,
    from: &Provenance,
    live_in: &[LiveReferences],
    plan: &mut MemoryPlan,
) {
    for &id in reachable {
        let Some(Term::Try { operation, success, .. }) = &function.blocks[id.0].end else {
            continue;
        };
        let (value, moves) = match operation {
            Fallible::ListWrite(_, _, value) | Fallible::ListAppend(_, value)
                if function.values[value.0] == Ty::Str =>
            {
                (value, &mut plan.moved_list_strings)
            }
            Fallible::DictSet(dict, _, value) | Fallible::DictReplacePresent(dict, _, value, _)
                if matches!(function.values[dict.0], Ty::Dict(item) if item.reference_value()) =>
            {
                (value, &mut plan.moved_dict_strings)
            }
            _ => continue,
        };
        if from.values[value.0].len() == 1
            && let Some(Source::FreshCall(origin)) = from.values[value.0].first().copied()
            && plan.owner_slots.contains(&OwnerSlot::Returned(origin))
            && !plan.transient_concats.contains(&origin)
            && let Some(Term::Try { success: acquired, .. }) = &function.blocks[origin.0].end
            && dicts::loads_whole_string(function, reachable, from, *value,
                function.blocks[acquired.0].params[0], origin)
            && !overlaps_at_call(origin, &live_in[success.0], from)
            && !live_in[success.0].locals.iter().any(|local| {
                from.tails[id.0][local.0].contains(&Source::FreshCall(origin))
            })
        {
            moves.insert(id, OwnerSlot::Returned(origin));
        }
    }
    for &id in reachable {
        let Some(Term::Try { operation, .. }) = &function.blocks[id.0].end else {
            continue;
        };
        let (values, forwarded) = match operation {
            Fallible::Record(_, args) if function.constructs_string_fields => (args.as_slice(), None),
            Fallible::StringFieldWrite(_, _, value) => (std::slice::from_ref(value), None),
            Fallible::OptionalValue(value) => (std::slice::from_ref(value), None),
            Fallible::ListNew(ListElement::Str, items) => (items.as_slice(), None),
            Fallible::ListWrite(_, _, value) | Fallible::ListAppend(_, value)
                if function.values[value.0] == Ty::Str && !plan.moved_list_strings.contains_key(&id) =>
            {
                (std::slice::from_ref(value), None)
            }
            Fallible::DictSet(dict, _, value) | Fallible::DictReplacePresent(dict, _, value, _)
                if matches!(function.values[dict.0], Ty::Dict(item) if item.reference_value())
                    && !plan.moved_dict_strings.contains_key(&id) =>
            {
                (std::slice::from_ref(value), None)
            }
            Fallible::Call(target, args) => {
                (args.as_slice(), Some(&earlier[*target].memory.shared_string_params))
            }
            _ => continue,
        };
        for (index, &value) in values.iter().enumerate() {
            if function.values[value.0] != Ty::Str
                || forwarded.is_some_and(|params| !params.contains(&index)) || from.values[value.0].len() != 1 {
                continue;
            }
            match *from.values[value.0].first().unwrap() {
                Source::Argument(index) => {
                    plan.shared_string_params.insert(index);
                }
                Source::FreshCall(origin)
                    if !plan.transient_concats.contains(&origin)
                        && let Some(Term::Try { operation: Fallible::StringConcat(..), success, .. }) =
                            &function.blocks[origin.0].end
                        && (matches!(operation, Fallible::Record(..) | Fallible::StringFieldWrite(..))
                            || dicts::loads_whole_string(function, reachable, from, value,
                                function.blocks[success.0].params[0], origin)) =>
                {
                    plan.shared_element_concats.insert(origin);
                }
                _ => {}
            }
        }
    }
}

fn plan_strings(
    function: &Function,
    earlier: &[Function],
    reachable: &BTreeSet<BlockId>,
    from: &Provenance,
    live_in: &[LiveReferences],
    plan: &mut MemoryPlan,
) -> Result<(), Diagnostic> {
    let diagnostic = |span, message| Diagnostic::new("E1632 StringLifetime", span, message);
    if matches!(function.result, Ty::Str | Ty::Bytes) {
        let mut returned = Sources::new();
        for &id in reachable {
            if let Term::Return(value) = function.blocks[id.0].end.as_ref().unwrap() {
                let sources = &from.values[value.0];
                if sources.is_empty() {
                    return Err(diagnostic(
                        Span(0),
                        if function.result == Ty::Bytes { "bytes return needs a known storage origin" }
                        else { "string return needs a known storage origin" },
                    ));
                }
                returned.extend(sources);
            }
        }
        plan.string_result = if let Some(Source::Argument(arg)) = returned.first()
            && returned.len() == 1
        {
            StringReturn::BorrowedFromParam(*arg)
        } else if returned
            .iter()
            .any(|p| matches!(p, Source::Argument(_) | Source::Local(_)))
        {
            return Err(diagnostic(
                Span(0),
                if function.result == Ty::Bytes { "bytes return cannot mix a parameter borrow with another origin" }
                else { "string return cannot mix a parameter borrow with another origin" },
            ));
        } else if returned.iter().any(|p| matches!(p, Source::FreshCall(_))) {
            if returned.contains(&Source::Static) {
                StringReturn::StaticOrOwned
            } else {
                StringReturn::OwnedBuffer
            }
        } else {
            StringReturn::StaticView
        };
    }
    for &id in reachable {
        let Term::Try {
            operation,
            success,
            span,
        } = function.blocks[id.0].end.as_ref().unwrap()
        else {
            continue;
        };
        let acquired = match operation {
            Fallible::ServiceAwait(operation, _) => operation.owns_result(),
            Fallible::StringConcat(..) | Fallible::StringFieldRead(..) | Fallible::DictStringKey(..)
            | Fallible::BytesConcat(..) | Fallible::BytesFromArray(..) | Fallible::BytesBase64(..)
            | Fallible::JsonEncode(..)
            | Fallible::NativeIo(IoKind::ReadFile | IoKind::TcpExchange | IoKind::TcpReceive | IoKind::AwaitTcpReceive | IoKind::AwaitHttpRead | IoKind::AwaitHttpWrite, _) => true,
            Fallible::JsonMaterializeString(_, _, nullable) => !nullable,
            Fallible::StartupEnvironment(read) => read.result() == Ty::Str,
            Fallible::OptionalGet(..) => function.values[function.blocks[success.0].params[0].0] == Ty::Str,
            Fallible::DictRead(dict, _) | Fallible::DictReadRefPresent(dict, ..) => {
                matches!(function.values[dict.0], Ty::Dict(item) if item.reference_value())
                    && !plan.borrowed_dict_strings.contains(&id)
            }
            Fallible::ListRead(..) | Fallible::ListPop(..) | Fallible::ListPopLast(..) => {
                function.values[function.blocks[success.0].params[0].0] == Ty::Str
                    && !plan.borrowed_list_strings.contains(&id)
            }
            Fallible::StringIndex(..) | Fallible::StringSlice(..) => {
                plan.detached_strings.contains(&id)
            }
            Fallible::Call(target, _) => earlier[*target].memory.string_result.owns(),
            _ => false,
        };
        if matches!(operation, Fallible::StringConcat(..))
            && transient_concat(
                function,
                *success,
                function.blocks[success.0].params[0],
                live_in,
            )
        {
            plan.transient_concats.insert(id);
        }
        if acquired {
            let owner = OwnerSlot::Returned(id);
            plan.owner_slots.insert(owner);
            if downstream(function, id).contains(&id) {
                if overlaps_at_call(id, &live_in[success.0], from) {
                    return Err(diagnostic(
                        *span,
                        "a prior string alias remains live after this allocation site is reused",
                    ));
                }
                plan.recycled.insert(owner);
            }
        }
    }
    Ok(())
}

fn plan_optional_owners(function: &Function, reachable: &BTreeSet<BlockId>, from: &Provenance,
    live_in: &[LiveReferences], plan: &mut MemoryPlan) -> Result<(), Diagnostic>
{
    for &site in reachable {
        if plan.borrowed_optional_records.contains(&site) { continue; }
        let Some(Term::Try { operation, success, span }) = &function.blocks[site.0].end else { continue; };
        let ty = &function.values[function.blocks[success.0].params[0].0];
        let owns = matches!(operation, Fallible::OptionalValue(..) | Fallible::OptionalClone(..)
            | Fallible::OptionalGet(..) | Fallible::OptionalFieldRead(..) | Fallible::JsonMaterializeString(_, _, true))
            || matches!(operation, Fallible::Call(..) | Fallible::StartupEnvironment(_))
                && ty.optional_payload().is_some() && ty.reference();
        if !owns { continue; }
        let owner = OwnerSlot::Returned(site);
        if downstream(function, site).contains(&site) {
            if overlaps_at_call(site, &live_in[success.0], from) {
                return Err(unsupported(*span, "a previous optional snapshot is still live at this repeated acquisition"));
            }
            plan.recycled.insert(owner);
        }
        plan.owner_slots.insert(owner);
        if ty.identity_reference() || ty.optional_payload().is_some_and(Ty::identity_reference) {
            plan.shared_slots.insert(owner);
        }
        match ty {
            Ty::List(_) => { plan.list_owners.insert(owner); }
            Ty::Dict(_) => { plan.dict_owners.insert(owner); }
            _ => {}
        }
    }
    Ok(())
}

fn borrowed_optional_records(function: &Function, reachable: &BTreeSet<BlockId>,
    live: &[LiveReferences]) -> BTreeSet<BlockId>
{
    reachable.iter().copied().filter(|&site| {
        let Some(Term::Try { operation: Fallible::OptionalGet(..), success, .. }) =
            function.blocks[site.0].end else { return false };
        let block = &function.blocks[success.0];
        matches!(function.values[block.params[0].0], Ty::Record(_))
            && record_lists::immediate_field_use(function, success, &live[success.0])
            && block.ops.iter().all(|(id, op)| function.values[id.0].scalar() && match op {
                Op::Store(_, value) | Op::StoreField(_, _, value) => function.values[value.0].scalar(),
                Op::Const(_) | Op::Load(_) | Op::Field(..) | Op::StringFieldLength(..)
                    | Op::Binary(..) | Op::Unary(..) => true,
                _ => false,
            })
    }).collect()
}

fn moved_optional_records(function: &Function, reachable: &BTreeSet<BlockId>, from: &Provenance,
    live_in: &[LiveReferences], plan: &MemoryPlan) -> BTreeMap<BlockId, BlockId>
{
    reachable.iter().filter_map(|&site| {
        let Some(Term::Try { operation, success, .. }) = function.blocks[site.0].end.as_ref()
            else { return None };
        let value = match operation {
            Fallible::OptionalClone(value) if matches!(function.blocks[success.0].end,
                Some(Term::Return(result)) if function.blocks[success.0].params.as_slice() == [result])
                && function.blocks[success.0].ops.is_empty() => *value,
            Fallible::OptionalFieldWrite(_, _, value) => *value,
            _ => return None,
        };
        if !matches!(function.values[value.0].optional_payload(), Some(Ty::Record(_))) {
            return None;
        }
        let sources = &from.values[value.0];
        let Some(Source::FreshCall(source)) = sources.first().copied().filter(|_| sources.len() == 1)
            else { return None };
        let owner = OwnerSlot::Returned(source);
        let Some(Term::Try { operation: Fallible::OptionalValue(..) | Fallible::OptionalFieldRead(..)
            | Fallible::OptionalClone(..) | Fallible::Call(..), success: produced, .. }) =
            function.blocks[source.0].end else { return None };
        // FreshCall provenance and a live independent slot identify the exact
        // acquired alternative, including a null result. Nothing may read the
        // old obligation beyond this move.
        if function.values[function.blocks[produced.0].params[0].0] != function.values[value.0]
            || !plan.owner_slots.contains(&owner) || plan.recycled.contains(&owner)
            || overlaps_at_call(source, &live_in[success.0], from)
            || live_in[success.0].locals.iter().any(|local| from.tails[site.0][local.0].contains(&Source::FreshCall(source)))
        {
            return None;
        }
        Some((site, source))
    }).collect()
}

fn moved_optional_field_reads(function: &Function, reachable: &BTreeSet<BlockId>,
    from: &Provenance) -> BTreeSet<BlockId>
{
    reachable.iter().filter_map(|&site| {
        let Some(Term::Try { operation: Fallible::Record(place, _), success: read, .. }) =
            function.blocks[site.0].end else { return None; };
        let block = &function.blocks[read.0];
        let Some(Term::Try { operation: Fallible::OptionalFieldRead(parent, field), success: write, .. }) =
            block.end else { return None; };
        let next = &function.blocks[write.0];
        let Some(Term::Try { operation: Fallible::OptionalFieldWrite(receiver, target, value), .. }) =
            next.end else { return None; };
        let result = next.params[0];
        let origin = &BTreeSet::from([Source::Local(place)]);
        if field != target || !matches!(function.values[result.0].optional_payload(), Some(Ty::Record(_)))
            || &from.values[parent.0] != origin || &from.values[receiver.0] != origin
            || !block.ops.iter().all(|(_, op)| matches!(op, Op::Store(..) | Op::Load(..)))
            || !next.ops.iter().all(|(_, op)| matches!(op, Op::Store(..) | Op::Load(..) | Op::OptionalNone(..)))
            || !next.ops.iter().any(|(id, op)| *id == value && matches!(op, Op::OptionalNone(..)))
        {
            return None;
        }
        // The unpublished alias is confined to local bindings. Clearing the
        // field here is equivalent to the immediately following None write.
        Some(read)
    }).collect()
}

/// This success edge owns a whole shared concatenation with no aliases in
/// the current block. It can be transferred after the destination is ready.
pub(super) fn fresh_field_string(function: &Function, reachable: &BTreeSet<BlockId>,
    owner_plan: &MemoryPlan, target: BlockId, value: ValueId) -> Option<BlockId>
{
    let block = &function.blocks[target.0];
    if block.params.as_slice() != [value] || block.ops.iter().any(|(_, op)| uses_reference(op, value)) {
        return None;
    }
    let mut predecessors = reachable.iter().filter(|&&site| {
        successors(function, site).any(|next| next == target)
    });
    let (&site, None) = (predecessors.next()?, predecessors.next()) else { return None; };
    let slot = OwnerSlot::Returned(site);
    (matches!(function.blocks[site.0].end,
        Some(Term::Try { operation: Fallible::StringConcat(..), success, .. }) if success == target)
        && owner_plan.shared_element_concats.contains(&site)
        && owner_plan.owner_slots.contains(&slot)
        && !owner_plan.recycled.contains(&slot)).then_some(site)
}

fn string_field_writes(function: &Function, reachable: &BTreeSet<BlockId>, plan: &MemoryPlan,
    live_in: &[LiveReferences]) -> BTreeMap<BlockId, BlockId>
{
    reachable.iter().filter_map(|&id| {
        let Some(Term::Try { operation: Fallible::StringFieldWrite(_, _, value), success, .. })
            = function.blocks[id.0].end else { return None; };
        let source = fresh_field_string(function, reachable, plan, id, value)?;
        (!live_in[success.0].values.contains(&value)).then_some((id, source))
    }).collect()
}

fn string_field_returns(function: &Function, reachable: &BTreeSet<BlockId>, plan: &MemoryPlan)
    -> BTreeSet<BlockId>
{
    if function.result != Ty::Str {
        return BTreeSet::new();
    }
    reachable.iter().filter_map(|&site| {
        let Some(Term::Try { operation: Fallible::Record(place, _), success: read, .. })
            = function.blocks[site.0].end else { return None; };
        if !plan.owner_slots.contains(&OwnerSlot::Constructor(place)) {
            return None;
        }
        let block = &function.blocks[read.0];
        let Some(Term::Try { operation: Fallible::StringFieldRead(base, _), success, .. }) = block.end
            else { return None; };
        let &[parent] = block.params.as_slice() else { return None; };
        let local_only = match block.ops.as_slice() {
            [] => base == parent,
            [(_, Op::Store(local, value)), (loaded, Op::Load(source))] =>
                local == source && *value == parent && *loaded == base && local.0 >= function.params.len(),
            _ => false,
        };
        let exit = &function.blocks[success.0];
        (local_only && exit.ops.is_empty()
            && matches!(exit.end, Some(Term::Return(value)) if exit.params.as_slice() == [value]))
            .then_some(read)
    }).collect()
}

fn local_string_field_replacement(function: &Function, reachable: &BTreeSet<BlockId>,
    from: &Provenance, memory: &MemoryPlan) -> (BTreeSet<BlockId>, BTreeSet<BlockId>)
{
    let Some(place) = memory.stack_string_parent else { return Default::default(); };
    let mut moves = BTreeSet::new();
    let mut lengths = BTreeSet::new();
    for &site in reachable {
        let Some(Term::Try { operation: Fallible::Record(origin, _), success: read, .. }) =
            function.blocks[site.0].end else { continue; };
        let read_block = &function.blocks[read.0];
        let Some(Term::Try { operation: Fallible::StringFieldRead(parent, field), success: concat, .. }) =
            read_block.end else { continue; };
        let prepare = &function.blocks[concat.0];
        let Some(Term::Try { operation: Fallible::StringConcat(..), success: write, .. }) =
            prepare.end else { continue; };
        let Some(Term::Try { operation: Fallible::StringFieldWrite(target, selected, _), success: done, .. }) =
            function.blocks[write.0].end else { continue; };
        let local = BTreeSet::from([Source::Local(place)]);
        if origin != place || field != selected || from.values[parent.0] != local || from.values[target.0] != local
            || ![read, concat, write].iter().all(|id| function.blocks[id.0].ops.iter().all(|(_, op)|
                matches!(op, Op::Load(..) | Op::Store(..) | Op::Const(..) | Op::String(..))))
            || memory.moved_string_field_writes.get(&write) != Some(&concat)
        {
            continue;
        }
        // No observer can see the old field after this snapshot and before
        // replacement. On preparation failure only the snapshot owns it.
        moves.insert(read);
        if std::iter::once(done).chain(downstream(function, done)).all(|id| {
            !matches!(function.blocks[id.0].end, Some(Term::Try { operation:
                Fallible::StringFieldRead(_, used) | Fallible::StringFieldWrite(_, used, _), .. }) if used == field)
        }) {
            // The replacement's only available field observation is len().
            lengths.insert(concat);
        }
    }
    (moves, lengths)
}

fn small_returned_views(
    function: &Function,
    reachable: &BTreeSet<BlockId>,
    from: &Provenance,
) -> BTreeSet<BlockId> {
    if function.result != Ty::Str {
        return BTreeSet::new();
    }
    let constants: BTreeMap<_, _> = function
        .blocks
        .iter()
        .flat_map(|block| &block.ops)
        .filter_map(|(id, op)| {
            if let Op::Const(Constant::Int(n)) = op {
                Some((*id, *n))
            } else {
                None
            }
        })
        .collect();
    reachable
        .iter()
        .copied()
        .filter(|id| {
            let Some(Term::Try {
                operation, success, ..
            }) = &function.blocks[id.0].end
            else {
                return false;
            };
            let selected = &function.blocks[success.0];
            if !matches!(&selected.end, Some(Term::Return(id)) if *id == selected.params[0]) {
                return false;
            }
            let source = match operation {
                Fallible::StringIndex(source, _) => *source,
                Fallible::StringSlice(source, a, b, 1)
                    if constants
                        .get(a)
                        .zip(constants.get(b))
                        .is_some_and(|(a, b)| *a >= 0 && *b >= *a && *b - *a <= 256) =>
                {
                    *source
                }
                _ => return false,
            };
            let origins = &from.values[source.0];
            !origins.is_empty()
                && origins
                    .iter()
                    .all(|source| matches!(source, Source::FreshCall(_)))
        })
        .collect()
}

fn detached_string_views(
    function: &Function,
    reachable: &BTreeSet<BlockId>,
    from: &Provenance,
    live_in: &[LiveReferences],
) -> BTreeSet<BlockId> {
    let mut views = small_returned_views(function, reachable, from);
    if !function.values.contains(&Ty::Dict(DictValue::StrStr)) {
        return views;
    }
    for &origin in reachable {
        let Some(window) = string::concat_window(function, origin) else {
            continue;
        };
        let Some(Term::Try { success: store, .. }) = &function.blocks[window.slice.0].end else {
            continue;
        };
        let block = &function.blocks[store.0];
        let Some(Term::Try { operation: Fallible::DictSet(dict, key, item), success, .. }) =
            &block.end else {
            continue;
        };
        let root = Source::FreshCall(origin);
        let live = &live_in[success.0];
        // The checked concat keeps its allocation failure. The detached body
        // can move into the table before anyone else observes the original.
        if function.values[dict.0] == Ty::Dict(DictValue::StrStr)
            && *item == block.params[0]
            && !from.values[key.0].contains(&root)
            && block.ops.iter().all(|(_, op)| matches!(op, Op::Const(_) | Op::Load(_) | Op::String(_)))
            && !live.values.iter().any(|id| from.values[id.0].contains(&root))
            && !live.locals.iter().any(|id| from.tails[store.0][id.0].contains(&root))
        {
            views.insert(window.slice);
        }
    }
    views
}

fn cleanup_plan(
    function: &Function,
    reachable: &BTreeSet<BlockId>,
    from: &Provenance,
    memory: &MemoryPlan,
) -> BTreeMap<BlockId, Cleanup> {
    let mut active = vec![BTreeSet::new(); function.blocks.len()];
    let mut cleanups = BTreeMap::new();
    let mut changed = true;
    while changed {
        changed = false;
        for &id in reachable {
            let block = &function.blocks[id.0];
            let mut owners = active[id.0].clone();
            for (value, op) in &block.ops {
                if let Op::Store(local, _) = op {
                    let owner = OwnerSlot::Local(*local);
                    if memory.owner_slots.contains(&owner) {
                        owners.insert(owner);
                    }
                }
                let transferred = memory.replaced_container_returns.get(value).copied();
                let owner = OwnerSlot::Loaded(transferred.unwrap_or(*value));
                if memory.owner_slots.contains(&owner)
                    && (transferred.is_some() || !memory.replaced_container_returns.values().any(|read| read == value))
                {
                    owners.insert(owner);
                }
            }
            let term = block.end.as_ref().unwrap();
            let mut failure_owners = function.failure_targets.contains_key(&id).then(|| owners.clone());
            match term {
                Term::Throw { .. } | Term::Propagate { .. } => {
                    cleanups.insert(id, Cleanup { owners: owners.clone(), transfer: None });
                }
                Term::Return(value) => {
                    let sources = &from.values[value.0];
                    // A string view can become empty and lose its allocation
                    // pointer even when its static provenance stays the same.
                    let transfer = if !matches!(function.result, Ty::Str | Ty::Bytes) && sources.len() == 1 {
                        sources.first().copied().and_then(Source::candidate_owner_slot)
                            .filter(|owner| owners.contains(owner) && !memory.recycled.contains(owner))
                    } else {
                        None
                    };
                    cleanups.insert(
                        id,
                        Cleanup {
                            owners: owners.clone(),
                            transfer,
                        },
                    );
                }
                Term::Try { operation, .. } => {
                    cleanups.insert(
                        id,
                        Cleanup {
                            owners: owners.clone(),
                            transfer: None,
                        },
                    );
                    let acquired = match operation {
                        Fallible::Record(place, _) => Some(OwnerSlot::Constructor(*place)),
                        Fallible::ServiceAwait(operation, _) if operation.owns_result() => Some(OwnerSlot::Returned(id)),
                        Fallible::Call(..)
                        | Fallible::StartupEnvironment(..)
                        | Fallible::StringConcat(..)
                        | Fallible::BytesConcat(..)
                        | Fallible::BytesFromArray(..) | Fallible::BytesBase64(..)
                        | Fallible::JsonEncode(..)
                        | Fallible::NativeIo(IoKind::ReadFile | IoKind::TcpExchange | IoKind::TcpReceive | IoKind::AwaitTcpReceive | IoKind::AwaitHttpRead | IoKind::AwaitHttpWrite, _)
                        | Fallible::JsonMaterializeString(..)
                        | Fallible::StringFieldRead(..)
                        | Fallible::OptionalValue(..) | Fallible::OptionalClone(..)
                        | Fallible::OptionalGet(..) | Fallible::OptionalFieldRead(..)
                        | Fallible::StringIndex(..)
                        | Fallible::StringSlice(..)
                        | Fallible::DictStringKey(..)
                        | Fallible::DictRead(..)
                        | Fallible::DictReadRefPresent(..)
                        | Fallible::ListRead(..)
                        | Fallible::ListPop(..)
                        | Fallible::ListPopLast(..)
                        | Fallible::ListNew(..)
                        | Fallible::DictNew(..)
                        | Fallible::ListSlice(..) => Some(OwnerSlot::Returned(id)),
                        _ => None,
                    };
                    owners.extend(acquired.filter(|owner| memory.owner_slots.contains(owner)));
                }
                _ => {}
            }
            if let Some(ended) = memory.field_iteration_drops.get(&id) {
                owners.retain(|owner| !ended.contains(owner));
                if let Some(failure_owners) = &mut failure_owners {
                    failure_owners.retain(|owner| !ended.contains(owner));
                }
            }
            for successor in successors(function, id) {
                let before = active[successor.0].len();
                let outgoing = if function.failure_targets.get(&id) == Some(&successor) {
                    failure_owners.as_ref().unwrap()
                } else {
                    &owners
                };
                active[successor.0].extend(outgoing);
                changed |= before != active[successor.0].len();
            }
        }
    }
    cleanups
}

fn record_local_moves(function: &Function, reachable: &BTreeSet<BlockId>, live: &[LiveReferences],
                      memory: &MemoryPlan) -> BTreeMap<ValueId, BlockId> {
    let mut moves = BTreeMap::new();
    // Record returns select a transfer slot from the value's original
    // provenance. Keep it in place unless the return plan is also rewritten.
    if matches!(function.result, Ty::Record(_)) {
        return moves;
    }
    for &id in reachable {
        if !memory.shared_slots.contains(&OwnerSlot::Returned(id)) {
            continue;
        }
        let Some(Term::Try { success, .. }) = &function.blocks[id.0].end else { continue; };
        let next = &function.blocks[success.0];
        let result = next.params[0];
        if !matches!(function.values[result.0], Ty::Record(class)
            if memory.record_list_modes.get(&class) == Some(&Mode::Shared) || memory.field_classes.contains(&class))
            || live[success.0].values.contains(&result)
        {
            continue;
        }
        let mut uses = next.ops.iter().filter(|(_, op)| reference_inputs(op).contains(&Some(result)));
        if let (Some((store, Op::Store(local, _))), None) = (uses.next(), uses.next())
            && memory.shared_slots.contains(&OwnerSlot::Local(*local))
            && next.ops.iter().all(|(_, op)|
                !matches!(op, Op::Record(_, args) | Op::Aggregate(args) if args.contains(&result)))
        {
            moves.insert(*store, id);
        }
    }
    moves
}

/// A fresh record can transfer its constructor token to the list after
/// index validation or successful growth. The error edge keeps the token.
fn shared_record_list_moves(
    function: &Function, reachable: &BTreeSet<BlockId>, live_in: &[LiveReferences], memory: &MemoryPlan,
) -> BTreeMap<BlockId, PlaceId> {
    let mut moves = BTreeMap::new();
    for &site in reachable {
        let Some(Term::Try { operation: Fallible::Record(place, _), success: write, .. }) =
            &function.blocks[site.0].end else { continue };
        let class = function.records[place.0];
        if !memory.field_classes.contains(&class)
            || !memory.shared_slots.contains(&OwnerSlot::Constructor(*place))
        {
            continue;
        }
        let next = &function.blocks[write.0];
        let Some(Term::Try { operation: Fallible::ListAppend(list, input)
            | Fallible::ListWrite(list, _, input), success, .. }) = &next.end else { continue };
        let record = next.params[0];
        if *input == record
            && memory.record_list_mode(&function.values[list.0]) == Some(Mode::Shared)
            && !live_in[success.0].values.contains(&record)
            && next.ops.iter().all(|(_, op)| !reference_inputs(op).contains(&Some(record))
                && !matches!(op, Op::Record(_, args) | Op::Aggregate(args) if args.contains(&record)))
            && !reachable.iter().any(|other| *other != site
                && successors(function, *other).any(|id| id == *write))
        {
            moves.insert(*write, *place);
        }
    }
    moves
}

fn shared_record_dict_moves(function: &Function, reachable: &BTreeSet<BlockId>,
                            live_in: &[LiveReferences], memory: &MemoryPlan) -> BTreeMap<BlockId, OwnerSlot> {
    reachable.iter().filter_map(|&source| {
        let Some(Term::Try { operation: Fallible::ListPop(..) | Fallible::ListPopLast(..),
            success: write, .. }) = &function.blocks[source.0].end else { return None };
        let owner = OwnerSlot::Returned(source);
        if !memory.shared_slots.contains(&owner) {
            return None;
        }
        let next = &function.blocks[write.0];
        let Some(Term::Try { operation: Fallible::DictSet(receiver, _, item)
            | Fallible::DictReplacePresent(receiver, _, item, _), success, .. }) = &next.end
        else { return None };
        let Ty::Dict(kind) = function.values[receiver.0] else { return None };
        (memory.record_dict_mode(kind) == Some(Mode::Shared)
            && !kind.record_class().is_some_and(|class| memory.field_classes.contains(&class))
            && next.params[0] == *item
            && !next.ops.iter().any(|(_, op)| reference_inputs(op).contains(&Some(*item)))
            && !live_in[success.0].values.contains(item))
            .then_some((*write, owner))
    }).collect()
}

fn nonfinal_record_replacements(
    function: &Function,
    earlier: &[Function],
    reachable: &BTreeSet<BlockId>,
    memory: &MemoryPlan,
) -> BTreeSet<ValueId> {
    if !function.params.is_empty() || function.result != Ty::None || memory.record_local_moves.is_empty() {
        return BTreeSet::new();
    }
    // The parameterless function and its callees cannot acquire records from
    // outside this graph. Restrict the proof to classes whose constructors
    // all belong to this frame and keep their original owner until cleanup.
    let mut rooted_classes = BTreeSet::new();
    let mut unrooted_classes = BTreeSet::new();
    for &id in reachable {
        let Some(Term::Try { operation: Fallible::Record(place, _), .. }) = &function.blocks[id.0].end
        else { continue };
        let class = function.records[place.0];
        let owner = OwnerSlot::Constructor(*place);
        if memory.record_list_modes.get(&class) == Some(&Mode::Shared)
            && memory.shared_slots.contains(&owner)
            && memory.owner_slots.contains(&owner)
            && !memory.recycled.contains(&owner)
            && !memory.out_places.contains(place)
            && !downstream(function, id).contains(&id)
        {
            rooted_classes.insert(class);
        } else {
            unrooted_classes.insert(class);
        }
    }
    unrooted_classes.extend(earlier.iter().flat_map(|callee| callee.records.iter().copied()));
    unrooted_classes.extend(earlier.iter().chain(std::iter::once(function))
        .flat_map(|body| body.values.iter().chain(&body.locals).chain(std::iter::once(&body.result)))
        .filter_map(record_lists::dict_class));
    rooted_classes.retain(|class| !unrooted_classes.contains(class));
    reachable.iter().flat_map(|id| &function.blocks[id.0].ops).filter_map(|(value, op)| {
        let Op::Store(local, _) = op else { return None };
        let Ty::Record(class) = function.locals[local.0] else { return None };
        (!memory.field_classes.contains(&class) && rooted_classes.contains(&class)
            && memory.record_local_moves.contains_key(value)).then_some(*value)
    }).collect()
}

fn field_record(ty: &Ty, classes: &BTreeSet<usize>) -> bool {
    matches!(ty, Ty::Record(class) if classes.contains(class))
}

fn field_return_abi(
    function: &Function,
    reachable: &BTreeSet<BlockId>,
    from: &Provenance,
    classes: &BTreeSet<usize>,
) -> Result<Option<ReturnAbi>, Diagnostic> {
    if !field_record(&function.result, classes) {
        return Ok(None);
    }
    let mut origins = Sources::new();
    for &id in reachable {
        if let Some(Term::Return(value)) = &function.blocks[id.0].end {
            let sources = &from.values[value.0];
            if sources.is_empty() || sources.iter().any(|source| {
                matches!(source, Source::Static)
                    || matches!(source, Source::Argument(index)
                        if function.params.get(*index) != Some(&function.result))
            }) {
                return Err(unsupported(Span(0), "reference field return has no verified record origin"));
            }
            origins.extend(sources);
        }
    }
    Ok(Some(match origins.first() {
        Some(Source::Argument(index)) if origins.len() == 1 => ReturnAbi::BorrowedFromArg(*index),
        _ => ReturnAbi::SharedHeap,
    }))
}

/// One closed scalar helper can consume a transient reference without
/// acquiring storage. Keeping the proof local excludes forwarded callees,
/// field writes and all producers of independent record allocations.
fn stack_record_reader(callee: &Function) -> bool {
    callee.result.scalar() && callee.records.is_empty() && callee.memory.owner_slots.is_empty()
        && !callee.values.iter().any(|ty| record_lists::container_class(ty).is_some())
        && callee.blocks.iter().all(|block| {
            !block.ops.iter().any(|(_, op)| matches!(op, Op::StoreField(..)))
                && !matches!(block.end, Some(Term::Try { operation: Fallible::Call(..), .. }))
        })
}

/// Use existing fixed-size list and dictionary storage for read-only
/// literals whose receivers and lookups are known at every use.
fn stack_field_collections(
    function: &Function, reachable: &BTreeSet<BlockId>, from: &Provenance,
    live: &[LiveReferences],
) -> Option<BTreeSet<BlockId>> {
    let container = |value: ValueId| record_lists::container_class(&function.values[value.0]).is_some();
    let constants: BTreeMap<_, _> = reachable.iter().flat_map(|id| &function.blocks[id.0].ops)
        .filter_map(|(id, op)| match op {
            Op::Const(Constant::Int(key)) => Some((*id, FixedKey::Int(*key))),
            Op::String(key) => Some((*id, FixedKey::String(key.canonical_utf8()))),
            _ => None,
        }).collect();
    let origin = |value: ValueId| match from.values[value.0].first() {
        Some(Source::FreshCall(site)) if from.values[value.0].len() == 1 => Some(*site),
        _ => None,
    };
    let mut sites = BTreeSet::new();
    let mut slots = 0;
    for &id in reachable {
        let block = &function.blocks[id.0];
        if block.ops.iter().any(|(_, op)| match op {
            Op::Store(..) => false,
            Op::Record(_, args) | Op::Aggregate(args) => args.iter().copied().any(container),
            _ => reference_inputs(op).into_iter().flatten().any(container),
        }) {
            return None;
        }
        let Some(Term::Try { operation, .. }) = &block.end else { continue };
        let size = match operation {
            Fallible::ListNew(ListElement::Record(_), items) => items.len(),
            Fallible::DictNew(item, pairs) if item.record_class().is_some() => {
                if !pairs.iter().all(|(key, _)| constants.contains_key(key)) {
                    return None;
                }
                pairs.len()
            }
            Fallible::ListRead(list, key) if container(*list) => {
                let site = origin(*list)?;
                let Some(Term::Try { operation: Fallible::ListNew(_, items), .. }) =
                    &function.blocks[site.0].end else { return None };
                let Some(FixedKey::Int(index)) = constants.get(key) else { return None };
                if usize::try_from(*index).ok().is_none_or(|index| index >= items.len()) {
                    return None;
                }
                continue;
            }
            Fallible::DictRead(dict, key) if container(*dict) => {
                let site = origin(*dict)?;
                let Some(Term::Try { operation: Fallible::DictNew(_, pairs), .. }) =
                    &function.blocks[site.0].end else { return None };
                let key = constants.get(key)?;
                if !pairs.iter().any(|(candidate, _)| constants.get(candidate) == Some(key)) {
                    return None;
                }
                continue;
            }
            Fallible::Call(_, args) if args.iter().copied().any(container) => return None,
            Fallible::ListAppend(value, _) | Fallible::ListWrite(value, ..)
            | Fallible::ListPop(value, _) | Fallible::ListPopLast(value)
            | Fallible::ListSlice(value, ..) | Fallible::DictSet(value, ..)
            | Fallible::DictReplacePresent(value, ..) | Fallible::DictDelete(value, ..)
            | Fallible::DictReadRefPresent(value, ..) | Fallible::DictStringKey(value, ..)
            | Fallible::Bridge(value, _) | Fallible::Print(value) if container(*value) => return None,
            _ => continue,
        };
        if !(1..=16).contains(&size) || overlaps_at_call(id, &live[id.0], from) {
            return None;
        }
        slots += size;
        if slots > 64 {
            return None;
        }
        sites.insert(id);
    }
    function.values.iter().enumerate().all(|(index, _)| {
        let value = ValueId(index);
        !container(value) || origin(value).is_some_and(|site| sites.contains(&site))
    }).then_some(sites)
}

/// Reuse a constructor's stack slot only in an entirely local record graph.
/// Declaration order bounds transitive field reachability: a record cannot
/// contain a reference to its own class or to a later declaration.
fn stack_field_records(
    function: &Function, earlier: &[Function], reachable: &BTreeSet<BlockId>, from: &Provenance,
    live: &[LiveReferences], classes: &BTreeSet<usize>,
) -> (BTreeSet<PlaceId>, BTreeSet<BlockId>) {
    let ty = |value: ValueId| &function.values[value.0];
    if function.records.is_empty() || function.constructs_string_fields
        || !function.records.iter().all(|class| classes.contains(class))
        || matches!(function.result, Ty::Record(_))
        || function.params.iter().any(|ty| matches!(ty, Ty::Record(_)))
        || record_lists::container_class(&function.result).is_some()
        || function.params.iter().any(|ty| record_lists::container_class(ty).is_some())
    {
        return Default::default();
    }
    let collections = if function.values.iter().any(|ty| record_lists::container_class(ty).is_some()) {
        let Some(sites) = stack_field_collections(function, reachable, from, live) else {
            return Default::default();
        };
        sites
    } else { BTreeSet::new() };
    let mut places = BTreeSet::new();
    let mut repeated = false;
    for &id in reachable {
        let block = &function.blocks[id.0];
        if block.ops.iter().any(|(_, op)| matches!(op,
            Op::StoreField(_, _, item) if matches!(ty(*item), Ty::Record(_))))
        {
            return Default::default();
        }
        let Some(Term::Try { operation, success, .. }) = &block.end else { continue };
        match operation {
            Fallible::Call(target, args) if
                (args.iter().any(|&arg| matches!(ty(arg), Ty::Record(_)))
                    && !stack_record_reader(&earlier[*target]))
                || matches!(ty(function.blocks[success.0].params[0]), Ty::Record(_)) =>
            {
                return Default::default();
            }
            Fallible::Record(place, _) => {
                places.insert(*place);
                if !downstream(function, id).contains(&id) {
                    continue;
                }
                repeated = true;
                let class = function.records[place.0];
                let observes = |ty: &Ty, sources: &Sources| {
                    if let Some(element) = record_lists::container_class(ty) {
                        return element >= class;
                    }
                    let Ty::Record(view) = ty else { return false };
                    *view >= class && (sources.is_empty() || sources.iter().any(|source| match source {
                        Source::Local(other) => *other == *place || function.records[other.0] > class,
                        _ => true,
                    }))
                };
                if live[id.0].values.iter().any(|&value| observes(ty(value), &from.values[value.0]))
                    || live[id.0].locals.iter().any(|local| observes(&function.locals[local.0],
                        &from.tails[id.0][local.0]))
                {
                    return Default::default();
                }
            }
            _ => {}
        }
    }
    if repeated && places.len() == function.records.len() { (places, collections) } else { Default::default() }
}

fn stack_string_parent(function: &Function, reachable: &BTreeSet<BlockId>, records: &[hir::Record])
    -> Option<PlaceId>
{
    let &[class] = function.records.as_slice() else { return None };
    let primitive = |ty: &Ty| ty.scalar() || *ty == Ty::Str;
    if !function.constructs_string_fields || !primitive(&function.result)
        || !function.params.iter().all(primitive)
        || !records[class].fields.iter().all(|(_, ty)| primitive(ty))
        || !function.values.iter().all(|ty| primitive(ty) || *ty == Ty::Record(class))
    {
        return None;
    }
    let constructor = PlaceId(0);
    let mut allocation = None;
    for &site in reachable {
        let block = &function.blocks[site.0];
        if block.ops.iter().any(|(_, op)| {
            matches!(op, Op::Record(..))
                || matches!(op, Op::StoreField(_, _, value) if !primitive(&function.values[value.0]))
        }) {
            return None;
        }
        match &block.end {
            Some(Term::Try { operation: Fallible::Record(place, _), .. }) => {
                if *place != constructor || allocation.replace(site).is_some()
                    || downstream(function, site).contains(&site)
                {
                    return None;
                }
            }
            Some(Term::Try { operation: Fallible::Call(_, args), .. })
                if args.iter().any(|value| !primitive(&function.values[value.0])) => return None,
            _ => {}
        }
    }
    // This is the only record in the frame. Its address cannot be returned,
    // passed to a callee, or stored in any of the available field types.
    allocation.map(|_| constructor)
}

/// This closed callee can replace a field using only records reachable
/// from its arguments. An independent record return would introduce an
/// owner whose lifetime is not anchored by a caller constructor.
fn preserves_record_origins(callee: &Function) -> bool {
    callee.records.is_empty()
        && (!matches!(callee.result, Ty::Record(_))
            || matches!(callee.memory.result, ReturnAbi::BorrowedFromArg(_)))
        && !callee.values.iter().any(|ty| record_lists::container_class(ty).is_some())
        && !callee.blocks.iter().any(|block| matches!(block.end,
            Some(Term::Try { operation: Fallible::Call(..), .. })))
}

/// Each reachable record comes from an input or an allocation whose
/// frame token is never overwritten. No operation can replace a record
/// field while the function borrows a descendant of those roots.
fn stable_field_storage(function: &Function, earlier: &[Function], reachable: &BTreeSet<BlockId>,
    classes: &BTreeSet<usize>) -> bool
{
    if classes.is_empty() || matches!(function.result, Ty::Record(_))
        || function.values.iter().any(|ty| record_lists::container_class(ty).is_some())
    {
        return false;
    }
    let record = |value: ValueId| matches!(function.values[value.0], Ty::Record(_));
    // If an input record exists, its old child might only be owned by
    // that field. Locally created roots each retain a separate frame token.
    let all_roots_local = !function.params.iter().any(|ty| matches!(ty, Ty::Record(_)));
    let mut repeated_read = false;
    for &id in reachable {
        let block = &function.blocks[id.0];
        if !all_roots_local
            && block.ops.iter().any(|(_, op)| matches!(op, Op::StoreField(_, _, value) if record(*value)))
        {
            return false;
        }
        let mut a_field_read = false;
        for (value, op) in &block.ops {
            if matches!(op, Op::Field(..)) && record(*value) {
                a_field_read = true;
            }
        }
        repeated_read |= a_field_read && downstream(function, id).contains(&id);
        if let Some(Term::Try { operation, success, .. }) = &block.end {
            match operation {
                Fallible::Call(target, args) if
                    (args.iter().any(|&arg| record(arg)) || record(function.blocks[success.0].params[0]))
                    && !(all_roots_local && preserves_record_origins(&earlier[*target])) => return false,
                Fallible::Record(_, _) if downstream(function, id).contains(&id) => return false,
                _ => {}
            }
        }
    }
    repeated_read
}

/// A chain of field loads or an immediate assignment back to the same
/// field can use that field's existing ownership.
fn immediate_field_borrows(
    function: &Function, reachable: &BTreeSet<BlockId>, live: &[LiveReferences], stable: bool,
) -> (BTreeSet<ValueId>, BTreeSet<ValueId>) {
    let mut borrows = BTreeSet::new();
    let mut same_field_writes = BTreeSet::new();
    for &id in reachable {
        for (index, (value, op)) in function.blocks[id.0].ops.iter().enumerate() {
            if !matches!(op, Op::Field(..)) || !matches!(function.values[value.0], Ty::Record(_)) {
                continue;
            }
            if stable {
                borrows.insert(*value);
            }
            if live[id.0].values.contains(value) {
                continue;
            }
            let ops = &function.blocks[id.0].ops;
            let original = &ops[index + 1..];
            let mut product = original;
            let mut same_field_write = None;
            while let Some((_, Op::Field(receiver, _))) = product.first() {
                if receiver != value { break; }
                product = &product[1..];
            }
            if product.len() == original.len()
                && let Op::Field(receiver, field) = op
            {
                // Evaluating the assignment target may load the same
                // local again. Nothing can rebind it between these loads
                // and the write, or take the field's owner before the write.
                let before_read = index.checked_sub(1).and_then(|previous| ops.get(previous));
                let same_receiver = |loaded| {
                    loaded == *receiver || matches!(
                        (before_read, original.first()),
                        (Some((first, Op::Load(a))), Some((second, Op::Load(b))))
                            if first == receiver && *second == loaded && a == b
                    )
                };
                let write = match original {
                    [(write, Op::StoreField(to, member, input)), tail @ ..]
                        if same_receiver(*to) && member == field && input == value => Some((*write, tail)),
                    [(to, Op::Load(_)), (write, Op::StoreField(target, member, input)), tail @ ..]
                        if to == target && same_receiver(*to) && member == field && input == value => Some((*write, tail)),
                    _ => None,
                };
                if let Some((write, tail)) = write {
                    same_field_write = Some(write);
                    product = tail;
                }
            }
            if product.len() < original.len() && product.iter().all(|(_, operation)| {
                !reference_inputs(operation).contains(&Some(*value))
                    && !matches!(operation, Op::Record(_, args) if args.contains(value))
            }) {
                borrows.insert(*value);
                same_field_writes.extend(same_field_write);
            }
        }
    }
    (borrows, same_field_writes)
}

fn has_field_containers(function: &Function, classes: &BTreeSet<usize>) -> bool {
    function.values.iter().chain(&function.params)
        .any(|ty| record_lists::container_class(ty).is_some_and(|class| classes.contains(&class)))
}

fn field_lifetime_needs_independent_locals(
    function: &Function, reachable: &BTreeSet<BlockId>, classes: &BTreeSet<usize>,
) -> bool {
    if has_field_containers(function, classes) {
        return true;
    }
    if !function.values.iter().any(|ty| field_record(ty, classes)) {
        return false;
    }
    reachable.iter().any(|&id| {
        let block = &function.blocks[id.0];
        let produces_record = block.ops.iter().any(|(value, op)| {
            matches!(op, Op::Field(..)) && field_record(&function.values[value.0], classes)
        }) || matches!(&block.end, Some(Term::Try { success, .. })
            if field_record(&function.values[function.blocks[success.0].params[0].0], classes));
        produces_record && downstream(function, id).contains(&id)
    })
}

/// A local that can outlive a container lookup or the producer's next
/// iteration owns its record independently. A load can use that owner
/// directly when its uses end before a possible rebind or borrowed return.
fn field_load_crosses_edge(
    function: &Function, earlier: &[Function], id: BlockId, value: ValueId,
    live: &[LiveReferences], live_in: &[LiveReferences],
) -> bool {
    match function.blocks[id.0].end.as_ref().unwrap() {
        Term::Try { operation, success, .. } => live_in[success.0].values.contains(&value)
            || matches!(operation, Fallible::Call(target, args)
                if matches!(earlier[*target].memory.result, ReturnAbi::BorrowedFromArg(arg)
                    if args[arg] == value)),
        _ => live[id.0].values.contains(&value),
    }
}

/// An exact argument alias may use the same local owner when every use
/// finishes before that local is reassigned and the alias itself never escapes.
fn borrowed_field_locals(
    function: &Function, earlier: &[Function], reachable: &BTreeSet<BlockId>,
    live: &[LiveReferences], live_in: &[LiveReferences], locals: &BTreeSet<LocalId>,
) -> BTreeMap<LocalId, (LocalId, ValueId)> {
    let mut borrowed = BTreeMap::new();
    if function.result.reference() {
        return borrowed;
    }
    for &id in reachable {
        let block = &function.blocks[id.0];
        let Some(Term::Try { operation: Fallible::Call(target, args), success, .. }) = &block.end
        else { continue };
        let ReturnAbi::BorrowedFromArg(arg) = earlier[*target].memory.result else { continue };
        let value = args[arg];
        let Some((index, (_, Op::Load(root)))) = block.ops.iter().enumerate().find(|(_, (v, _))| *v == value)
        else { continue };
        let next = &function.blocks[success.0];
        let returned = next.params[0];
        let mut uses = next.ops.iter().filter(|(_, op)| uses_reference(op, returned));
        let (Some((_, Op::Store(alias, _))), None) = (uses.next(), uses.next()) else { continue };
        if root == alias || alias.0 < function.params.len()
            || !locals.contains(root) || !locals.contains(alias)
            || live_in[success.0].values.contains(&value) || live[success.0].values.contains(&returned)
            || block.ops[index + 1..].iter().any(|(_, op)| matches!(op, Op::Store(target, _) if target == root))
            || next.ops.iter().any(|(_, op)| matches!(op, Op::Store(target, _) if target == root))
            || reachable.iter().any(|other| *other != id
                && successors(function, *other).any(|block| block == *success))
        {
            continue;
        }
        let mut bindings = 0;
        let valid = reachable.iter().all(|&site| {
            let ops = &function.blocks[site.0].ops;
            let mut needed = live[site.0].locals.contains(alias);
            let mut reassigns_root = false;
            for (loaded, op) in ops.iter().rev() {
                match op {
                    Op::Store(local, _) if local == root => {
                        if needed { return false }
                        reassigns_root = true;
                    }
                    Op::Store(local, _) if local == alias => {
                        needed = false;
                        bindings += 1;
                    }
                    Op::Load(local) if local == alias => {
                        if reassigns_root || field_load_crosses_edge(function, earlier, site, *loaded, live, live_in) {
                            return false;
                        }
                        needed = true;
                    }
                    _ => {}
                }
            }
            true
        });
        if valid && bindings == 1 && !borrowed.contains_key(root)
            && !borrowed.values().any(|(source, _)| source == alias)
        {
            borrowed.insert(*alias, (*root, value));
        }
    }
    borrowed
}

fn uses_reference(op: &Op, value: ValueId) -> bool {
    reference_inputs(op).contains(&Some(value))
        || matches!(op, Op::Record(_, args) | Op::Aggregate(args) if args.contains(&value))
}

fn independent_field_locals(
    function: &Function, earlier: &[Function], reachable: &BTreeSet<BlockId>,
    live: &[LiveReferences], live_in: &[LiveReferences], classes: &BTreeSet<usize>,
) -> (BTreeSet<OwnerSlot>, BTreeSet<LocalId>) {
    if !field_lifetime_needs_independent_locals(function, reachable, classes) {
        return Default::default();
    }
    let locals = reachable.iter().flat_map(|id| &function.blocks[id.0].ops)
        .filter_map(|(_, op)| match op {
            Op::Store(local, _) if field_record(&function.locals[local.0], classes) => Some(*local),
            _ => None,
        }).collect::<BTreeSet<_>>();
    let borrowed = borrowed_field_locals(function, earlier, reachable, live, live_in, &locals);
    let mut slots = locals.iter().filter(|local| !borrowed.contains_key(local))
        .copied().map(OwnerSlot::Local).collect::<BTreeSet<_>>();
    let lists = quiet_list_fields(function, reachable);
    let from = provenance(function, earlier, reachable, &BTreeSet::new());
    let borrowed_items = |value: ValueId| {
        !from.values[value.0].is_empty() && from.values[value.0].iter().all(|origin| {
            matches!(origin, Source::FreshCall(site)
                if matches!(function.blocks[site.0].end, Some(Term::Try {
                    operation: Fallible::ListRead(list, _), ..
                }) if lists.contains(&list)))
        })
    };
    let mut item_locals = if lists.is_empty() { BTreeSet::new() } else {
        locals.iter().copied().filter(|local| reachable.iter().all(|id| {
            function.blocks[id.0].ops.iter().all(|(_, op)|
                !matches!(op, Op::Store(target, value) if target == local && !borrowed_items(*value)))
        })).collect::<BTreeSet<_>>()
    };
    item_locals.extend(record_lists::iteration_field_borrows(function, reachable, live).into_values()
        .filter(|local| locals.contains(local)));
    slots.retain(|owner| !matches!(owner, OwnerSlot::Local(local) if item_locals.contains(local)));
    for &id in reachable {
        let block = &function.blocks[id.0];
        for (index, (value, op)) in block.ops.iter().enumerate() {
            let Op::Load(local) = op else { continue };
            if !locals.contains(local) || borrowed.contains_key(local) || item_locals.contains(local) {
                continue;
            }
            let rebound = block.ops[index + 1..].iter()
                .any(|(_, op)| matches!(op, Op::Store(target, _) if target == local));
            let crosses_edge = field_load_crosses_edge(function, earlier, id, *value, live, live_in)
                && !borrowed.values().any(|(_, argument)| argument == value);
            if rebound || crosses_edge {
                slots.insert(OwnerSlot::Loaded(*value));
            }
        }
    }
    (slots, borrowed.into_keys().chain(item_locals).collect())
}

/// Propagate only aliases that rely on the same SSA owner. Loading a
/// managed local or reading a reference field creates a new pin. Function
/// borrows can still forward the incoming pin without acquiring their own.
fn field_ssa_aliases(function: &Function, earlier: &[Function], reachable: &BTreeSet<BlockId>,
    tracked: impl Fn(&Ty) -> bool)
    -> Vec<BTreeSet<ValueId>>
{
    let mut aliases = function.values.iter().enumerate().map(|(i, ty)| {
        if tracked(ty) { BTreeSet::from([ValueId(i)]) } else { BTreeSet::new() }
    }).collect::<Vec<_>>();
    loop {
        let mut changed = false;
        let mut forward = |from: ValueId, to: ValueId| {
            let origins = aliases[from.0].clone();
            let count = aliases[to.0].len();
            aliases[to.0].extend(origins);
            changed |= aliases[to.0].len() > count;
        };
        for &id in reachable {
            let block = &function.blocks[id.0];
            let edges = match block.end.as_ref().unwrap() {
                Term::Try { operation: Fallible::Call(target, args), success, .. } => {
                    let result = function.blocks[success.0].params[0];
                    if let ReturnAbi::BorrowedFromArg(arg) = earlier[*target].memory.result
                        && tracked(&function.values[result.0])
                    {
                        forward(args[arg], result);
                    }
                    [None, None]
                }
                Term::Jump(edge) => [Some(edge), None],
                Term::If(_, yes, no) => [Some(yes), Some(no)],
                _ => [None, None],
            };
            for edge in edges.into_iter().flatten() {
                for (&param, &arg) in function.blocks[edge.target.0].params.iter().zip(&edge.args) {
                    forward(arg, param);
                }
            }
        }
        if !changed {
            return aliases;
        }
    }
}

fn field_iterations(
    function: &Function, earlier: &[Function], reachable: &BTreeSet<BlockId>,
    live: &[LiveReferences], live_in: &[LiveReferences], plan: &MemoryPlan,
) -> Result<(BTreeSet<OwnerSlot>, BTreeMap<BlockId, BTreeSet<OwnerSlot>>), Diagnostic> {
    let mut recycled = BTreeSet::new();
    let mut origins = Vec::new();
    if !field_lifetime_needs_independent_locals(function, reachable, &plan.field_classes) {
        return Ok((recycled, BTreeMap::new()));
    }
    let aliases = field_ssa_aliases(function, earlier, reachable, |ty| matches!(ty, Ty::Record(_)));
    let in_cycle = |id| downstream(function, id).contains(&id);
    for &id in reachable {
        if !in_cycle(id) {
            continue;
        }
        let block = &function.blocks[id.0];
        let mut candidates = block.ops.iter().filter_map(|(value, op)| {
            if !field_record(&function.values[value.0], &plan.field_classes)
                || !plan.shared_slots.contains(&OwnerSlot::Loaded(*value))
            {
                return None;
            }
            Some(match op {
                Op::Field(..) | Op::Load(..) => (OwnerSlot::Loaded(*value), *value),
                _ => unreachable!("verified record pin"),
            })
        }).collect::<Vec<_>>();
        if let Some(Term::Try { operation, success, .. }) = &block.end {
            let value = function.blocks[success.0].params[0];
            if field_record(&function.values[value.0], &plan.field_classes) {
                let owner = match operation {
                    Fallible::Record(place, _) => OwnerSlot::Constructor(*place),
                    _ => OwnerSlot::Returned(id),
                };
                if plan.shared_slots.contains(&owner) {
                    candidates.push((owner, value));
                }
            }
        }
        for (owner, produced) in candidates {
            let still_live = live_in[id.0].values.iter().any(|&value| {
                aliases[value.0].contains(&produced)
            });
            if still_live {
                return Err(Diagnostic::new("E1710 RecordFieldLifetimePending", Span(0),
                    "an SSA record reference survives the next execution of its producing operation"));
            }
            recycled.insert(owner);
            origins.push((owner, produced));
        }
    }
    let mut drops = BTreeMap::new();
    if !recycled.is_empty() {
        for &id in reachable {
            let block = &function.blocks[id.0];
            let edges = match block.end.as_ref().unwrap() {
                Term::Jump(edge) => [Some(edge), None],
                Term::If(_, yes, no) => [Some(yes), Some(no)],
                _ => continue,
            };
            // The managed locals, fields and container slots keep their own
            // tokens. Only SSA views can still depend on an iteration pin.
            // Reject explicit record phi nodes until their pin is modeled.
            if edges.into_iter().flatten().flat_map(|edge| &edge.args)
                .any(|value| field_record(&function.values[value.0], &plan.field_classes))
            {
                return Err(Diagnostic::new("E1710 RecordFieldLifetimePending", Span(0),
                    "an iteration with a record SSA join requires separate lifetime proof"));
            }
            let slots = origins.iter().filter_map(|&(owner, produced)| {
                (!live[id.0].values.iter().any(|&value| aliases[value.0].contains(&produced)))
                    .then_some(owner)
            }).collect::<BTreeSet<_>>();
            if !slots.is_empty() {
                drops.insert(id, slots);
            }
        }
    }
    Ok((recycled, drops))
}

fn local_field_owners(
    function: &Function,
    earlier: &[Function],
    reachable: &BTreeSet<BlockId>,
    classes: &BTreeSet<usize>,
) -> Result<BTreeSet<OwnerSlot>, Diagnostic> {
    let mut owners = BTreeSet::new();
    if classes.is_empty() {
        return Ok(owners);
    }
    for &id in reachable {
        let block = &function.blocks[id.0];
        for (value, op) in &block.ops {
            match op {
                Op::Record(place, _) if classes.contains(&function.records[place.0]) => {
                    return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                        "record used in a reference field requires a checked shared allocation"));
                }
                Op::Field(..) if matches!(function.values[value.0], Ty::Record(_)) => {
                    owners.insert(OwnerSlot::Loaded(*value));
                }
                _ => {}
            }
        }
        if let Some(Term::Try { operation, span, .. }) = &block.end {
            match operation {
                Fallible::Record(place, _) if classes.contains(&function.records[place.0]) => {
                    owners.insert(OwnerSlot::Constructor(*place));
                }
                Fallible::Call(target, _) if field_record(&earlier[*target].result, classes) => {
                    match earlier[*target].memory.result {
                        ReturnAbi::SharedHeap => {
                            owners.insert(OwnerSlot::Returned(id));
                        }
                        ReturnAbi::BorrowedFromArg(_) => {}
                        _ => return Err(Diagnostic::new("E1610 InvalidMir", *span,
                            "reference field call requires a borrowed or shared record result")),
                    }
                }
                _ => {}
            }
        }
    }
    Ok(owners)
}

#[cfg(test)]
pub(super) fn verify_local_field_owners(
    function: &Function,
    earlier: &[Function],
    reachable: &BTreeSet<BlockId>,
    classes: &BTreeSet<usize>,
    records: &[hir::Record],
) -> Result<(), Diagnostic> {
    let facts = ReferenceFacts::new(function, earlier, reachable);
    verify_local_field_owners_with_facts(function, earlier, reachable, classes, records, &facts)
}

fn verify_local_field_owners_with_facts(
    function: &Function,
    earlier: &[Function],
    reachable: &BTreeSet<BlockId>,
    classes: &BTreeSet<usize>,
    records: &[hir::Record],
    facts: &ReferenceFacts,
) -> Result<(), Diagnostic> {
    if classes.is_empty() {
        if !function.memory.self_record_field_writes.is_empty() {
            return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                "record field self-assignment requires a verified field lifetime"));
        }
        return Ok(());
    }
    let plan = &function.memory;
    let from = facts.origins();
    let (live, live_in) = (&facts.at_terminator, &facts.at_entry);
    let (stack, collections) = if plan.field_containers.is_empty() {
        stack_field_records(function, earlier, reachable, from, live, classes)
    } else {
        Default::default()
    };
    let stable = plan.field_containers.is_empty() && stable_field_storage(function, earlier, reachable, classes);
    let (borrows, same_field_writes) = immediate_field_borrows(function, reachable, live, stable);
    if plan.stack_field_places != stack || plan.stack_field_collections != collections
        || plan.stack_string_parent != stack_string_parent(function, reachable, records)
        || plan.stack_string_parent.is_some_and(|place| {
            !plan.owner_slots.contains(&OwnerSlot::Constructor(place))
                || plan.out_places.contains(&place)
                || plan.owner_slots.iter().any(|owner| matches!(owner,
                    OwnerSlot::Loaded(value) if matches!(function.values[value.0], Ty::Record(_)))
                    || matches!(owner,
                    OwnerSlot::Local(local) if matches!(function.locals[local.0], Ty::Record(_))))
        })
        || plan.borrowed_field_reads != borrows || plan.self_record_field_writes != same_field_writes
        || plan.stable_field_storage != stable
    {
        return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
            "record stack placement or immediate field borrow lacks a lifetime proof"));
    }
    for &site in &collections {
        let owner = OwnerSlot::Returned(site);
        let has_storage = match &function.blocks[site.0].end {
            Some(Term::Try { operation: Fallible::ListNew(_, items), .. }) =>
                plan.stack_lists.get(&site) == Some(&items.len()),
            _ => plan.fixed_dicts.contains_key(&site),
        };
        if !has_storage || plan.owner_slots.contains(&owner)
            || plan.list_owners.contains(&owner) || plan.dict_owners.contains(&owner)
        {
            return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                "a record collection borrowing stack values requires fixed storage without cleanup"));
        }
    }
    let expected = if stack.is_empty() {
        local_field_owners(function, earlier, reachable, classes)?.into_iter()
            .filter(|slot| !matches!(slot, OwnerSlot::Loaded(value) if borrows.contains(value)))
            .collect()
    } else {
        BTreeSet::new()
    };
    let participating = function.values.iter().chain(&function.locals).chain(&function.params)
        .chain(std::iter::once(&function.result)).filter_map(record_lists::container_class);
    if &plan.field_classes != classes || participating.filter(|class| classes.contains(class))
        .any(|class| plan.record_list_modes.get(&class) != Some(&Mode::Shared))
    {
        return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
            "reference field classes require shared container ownership"));
    }
    if !expected.is_subset(&plan.owner_slots) || !expected.is_subset(&plan.shared_slots)
        || expected.iter().any(|owner| matches!(owner, OwnerSlot::Constructor(place)
            if plan.out_places.contains(place)))
    {
        return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
            "reference field operation lacks a frame-owned shared reference"));
    }
    for &id in reachable {
        if let Some(Term::Try { operation: Fallible::Call(target, _), .. }) = &function.blocks[id.0].end
            && field_record(&earlier[*target].result, classes)
        {
            let owner = OwnerSlot::Returned(id);
            let owns = earlier[*target].memory.result == ReturnAbi::SharedHeap;
            let valid = plan.owner_slots.contains(&owner) == owns
                && plan.shared_slots.contains(&owner) == owns
                && !plan.call_slots.contains_key(&id) && !plan.out_calls.contains(&id)
                && (!owns || plan.cleanups.get(&id)
                    .is_some_and(|cleanup| (plan.recycled.contains(&owner) || !cleanup.owners.contains(&owner))
                        && cleanup.transfer.is_none()));
            if !valid {
                return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                    "reference field call must publish its returned owner only on success"));
            }
        }
    }
    let (recycled, drops) = field_iterations(function, earlier, reachable, live, live_in, plan)?;
    let (locals, borrowed_locals) = if stack.is_empty() && !stable {
        independent_field_locals(function, earlier, reachable, live, live_in, classes)
    } else {
        Default::default()
    };
    if !stack.is_empty() && plan.owner_slots.iter().any(|owner| match owner {
        OwnerSlot::Constructor(place) => stack.contains(place),
        OwnerSlot::Loaded(value) => matches!(function.values[value.0], Ty::Record(_)),
        OwnerSlot::Local(local) => matches!(function.locals[local.0], Ty::Record(_)),
        _ => false,
    }) {
        return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
            "a stack record cannot carry a heap cleanup obligation"));
    }
    if plan.borrowed_field_locals != borrowed_locals
        || borrowed_locals.iter().any(|&local| plan.owner_slots.contains(&OwnerSlot::Local(local)))
        || !locals.is_subset(&plan.owner_slots) || !locals.is_subset(&plan.shared_slots)
        || !recycled.is_subset(&plan.recycled) || drops != plan.field_iteration_drops
        || expected.intersection(&plan.recycled).any(|owner| !recycled.contains(owner))
    {
        return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
            "repeatable reference field operation lacks independent lifetimes"));
    }
    if field_record(&function.result, classes) {
        if field_return_abi(function, reachable, from, classes)? != Some(plan.result) {
            return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                "reference field return ABI does not match its record origins"));
        }
        for &id in reachable {
            let Some(Term::Return(value)) = &function.blocks[id.0].end else { continue };
            let origins = &from.values[value.0];
            let actual = plan.cleanups.get(&id);
            let transfer = if origins.len() == 1 {
                origins.first().copied().and_then(Source::candidate_owner_slot).filter(|owner| !recycled.contains(owner))
            } else {
                None
            };
            let valid = actual.and_then(|cleanup| cleanup.transfer) == transfer
                && origins.iter().filter_map(|origin| origin.candidate_owner_slot()).all(|owner| {
                    plan.shared_slots.contains(&owner) && (recycled.contains(&owner)
                        || actual.is_some_and(|cleanup| cleanup.owners.contains(&owner)))
                })
                && (plan.result != ReturnAbi::SharedHeap || actual.is_some());
            if !valid {
                return Err(Diagnostic::new("E1610 InvalidMir", Span(0),
                    "reference field return lacks a live shared owner or verified transfer"));
            }
        }
    }
    Ok(())
}

fn container_field_pins(function: &Function, earlier: &[Function], reachable: &BTreeSet<BlockId>,
    types: &[Ty], from: &Provenance, live: &[LiveReferences], live_in: &[LiveReferences],
) -> Result<Vec<(OwnerSlot, Ty)>, Diagnostic> {
    if types.is_empty() {
        return Ok(Vec::new());
    }
    let tracked = |ty: &Ty| types.contains(ty);
    let aliases = field_ssa_aliases(function, earlier, reachable, tracked);
    let nested_borrows = borrowed_nested_dicts(function, reachable, live, live_in);
    let field_keys = borrowed_field_keys(function, reachable, live_in);
    let quiet_lists = quiet_list_fields(function, reachable);
    let recurrent: BTreeSet<_> = reachable.iter().copied()
        .filter(|&site| downstream(function, site).contains(&site)).collect();
    let mut bindings = BTreeMap::<LocalId, Option<(BlockId, ValueId)>>::new();
    for &site in reachable {
        for (_, op) in &function.blocks[site.0].ops {
            if let Op::Store(local, value) = op && tracked(&function.locals[local.0]) {
                bindings.entry(*local).and_modify(|binding| *binding = None)
                    .or_insert_with(|| (!recurrent.contains(&site)).then_some((site, *value)));
            }
        }
    }
    let mut borrowed_locals = BTreeSet::new();
    // A never-reused producer can protect a single-binding local until frame
    // exit, even when the container field that produced it is later replaced.
    for (&local, &binding) in &bindings {
        if local.0 < function.params.len() {
            continue;
        }
        let Some((site, value)) = binding else { continue };
        let origins = &from.values[value.0];
        let Some(&origin) = origins.first().filter(|_| origins.len() == 1) else { continue };
        let anchored = match origin {
            Source::FreshCall(source) => !recurrent.contains(&source)
                && matches!(function.blocks[source.0].end, Some(Term::Try {
                    operation: Fallible::ListNew(..) | Fallible::ListSlice(..)
                        | Fallible::DictNew(..) | Fallible::Call(..), ..
                })),
            Source::FieldRead(read) => function.blocks[site.0].ops.iter().any(|(id, op)| {
                *id == read && matches!(op, Op::Field(..))
            }) && read == value,
            _ => false,
        };
        if anchored {
            borrowed_locals.insert(local);
        }
    }
    let mut borrowed_loads = BTreeSet::new();
    for &site in reachable {
        let Some(Term::Try { operation: Fallible::Call(callee, _), success, .. }) =
            function.blocks[site.0].end else { continue; };
        let block = &function.blocks[success.0];
        let Some((_, Op::Store(local, item))) = block.ops.first() else { continue; };
        if block.params.as_slice() != [*item] || !tracked(&function.values[item.0])
            || earlier[callee].memory.result != ReturnAbi::SharedHeap
        {
            continue;
        }
        let accesses = reachable.iter().flat_map(|id| &function.blocks[id.0].ops).filter(|(_, op)| {
            matches!(op, Op::Store(target, _) | Op::Load(target) if target == local)
        });
        if accesses.count() != 2 { continue; }
        let Some((index, (loaded, _))) = block.ops.iter().enumerate().find(|(_, (_, op))| {
            matches!(op, Op::Load(target) if target == local)
        }) else { continue; };
        if !block.ops[1..index].iter().all(|(_, op)| matches!(op, Op::Const(..) | Op::Load(..)))
            || !immediate_container_field_read(function, block, index, *loaded, live, live_in)
        {
            continue;
        }
        // The call-result slot stays live across the only local load, even
        // on a back edge that will replace both with the next call result.
        borrowed_locals.insert(*local);
        borrowed_loads.insert(*loaded);
    }
    let mut pins = Vec::new();
    for &id in reachable {
        let block = &function.blocks[id.0];
        let pin = |value: ValueId, owner: OwnerSlot| -> Result<Option<(OwnerSlot, Ty)>, Diagnostic> {
            let ty = &function.values[value.0];
            if tracked(ty) {
                if recurrent.contains(&id) && live_in[id.0].values.iter().any(|alias| aliases[alias.0].contains(&value)) {
                    return Err(Diagnostic::new("E1720 ContainerFieldLifetime", Span(0),
                        "a container field reference survives another execution of its producer"));
                }
                return Ok(Some((owner, ty.clone())));
            }
            Ok(None)
        };
        for (index, (value, op)) in block.ops.iter().enumerate() {
            match op {
                Op::Load(local) if (local.0 < function.params.len() && !bindings.contains_key(local))
                    || (local.0 >= function.params.len() && bindings.get(local).is_some_and(Option::is_some)) => {}
                Op::Load(_) if borrowed_loads.contains(value) => {}
                Op::Field(..) if immediate_container_field_read(function, block, index, *value, live, live_in) => {}
                Op::Field(..) if quiet_lists.contains(value) => {}
                Op::Field(..) if field_keys.iter().any(|(&lookup, &(source, _, _))| {
                    if source != id { return false; }
                    let Some(Term::Try { operation: Fallible::DictRead(dict, _), success, .. }) =
                        function.blocks[lookup.0].end else { return false; };
                    dict == *value && !live_in[success.0].values.contains(value)
                        && block.ops[index + 1..].iter().all(|(_, op)| {
                            matches!(op, Op::Load(_) | Op::Const(_))
                        })
                }) => {}
                Op::Load(_) | Op::Field(..) => pins.extend(pin(*value, OwnerSlot::Loaded(*value))?),
                Op::Store(local, incoming) if tracked(&function.locals[local.0]) && !borrowed_locals.contains(local) => {
                    pins.push((OwnerSlot::Local(*local), function.values[incoming.0].clone()));
                }
                _ => {}
            }
        }
        if let Some(Term::Try { operation, success, .. }) = &block.end
            && (matches!(operation, Fallible::ListNew(..) | Fallible::ListSlice(..)
                | Fallible::DictNew(..) | Fallible::Call(..))
                || nested_container_access(function, operation) && !nested_borrows.contains_key(&id))
        {
            pins.extend(pin(function.blocks[success.0].params[0], OwnerSlot::Returned(id))?);
        }
    }
    Ok(pins)
}

fn borrowed_nested_dicts(function: &Function, reachable: &BTreeSet<BlockId>,
    live: &[LiveReferences], live_in: &[LiveReferences]) -> BTreeMap<BlockId, ValueId>
{
    reachable.iter().filter_map(|&site| {
        let Some(Term::Try { operation: Fallible::ListRead(outer, _), success, .. })
            = function.blocks[site.0].end else { return None };
        if !matches!(function.values[outer.0], Ty::List(ListElement::StrRecordDict(_))) {
            return None;
        }
        let block = &function.blocks[success.0];
        let dict = block.params[0];
        let Some(Term::Try { operation: Fallible::DictRead(receiver, key), success: after, .. })
            = block.end else { return None };
        if receiver != dict || live_in[after.0].values.contains(&dict)
            || record_lists::immediate_field_use(function, after, &live[after.0])
            || !block.ops.iter().any(|(value, op)| *value == key && matches!(op, Op::String(_)))
            || !block.ops.iter().all(|(value, op)| matches!(op, Op::String(_) | Op::Const(_))
                || (function.values[value.0].scalar() && matches!(op, Op::Load(_) | Op::Unary(..) | Op::Binary(..))))
        {
            return None;
        }
        // No operation between the two reads can rebind the outer slot or
        // change the dictionary. The checked dictionary read owns its record.
        Some((site, dict))
    }).collect()
}

fn nested_container_access(function: &Function, operation: &Fallible) -> bool {
    match operation {
        Fallible::ListRead(receiver, _) | Fallible::ListPop(receiver, _)
        | Fallible::ListPopLast(receiver) | Fallible::DictRead(receiver, _)
        | Fallible::DictReadRefPresent(receiver, ..) => function.values[receiver.0].nested_element().is_some(),
        _ => false,
    }
}

fn replaced_container_returns(function: &Function, reachable: &BTreeSet<BlockId>,
    types: &[Ty]) -> BTreeMap<ValueId, ValueId> {
    let mut moves = BTreeMap::new();
    if !types.contains(&function.result) {
        return moves;
    }
    for &site in reachable {
        let block = &function.blocks[site.0];
        let Some(Term::Try {
            operation: Fallible::ListNew(..) | Fallible::DictNew(..), success, ..
        }) = block.end else { continue };
        let following = &function.blocks[success.0];
        let [new] = following.params.as_slice() else { continue };
        let [(base, Op::Load(parent)), (write, Op::StoreField(address, field, incoming)),
             (result, Op::Load(saved))] = following.ops.as_slice()
        else { continue };
        if address != base || incoming != new || !matches!(following.end, Some(Term::Return(value)) if value == *result)
            || saved == parent || saved.0 < function.params.len() || downstream(function, site).contains(&site)
        {
            continue;
        }
        let bindings = reachable.iter().flat_map(|id| &function.blocks[id.0].ops)
            .filter(|(_, op)| matches!(op, Op::Store(local, _) if local == saved)).count();
        if bindings != 1 {
            continue;
        }
        for window in block.ops.windows(3) {
            let [(old_base, Op::Load(old_parent)), (old, Op::Field(receiver, old_field)),
                 (binding, Op::Store(local, old_value))] = window
            else { continue };
            if old_parent != parent || old_base != receiver || old_field != field || local != saved
                || old_value != old || function.values[old.0] != function.result
            {
                continue;
            }
            // The old descriptor stays in the field until a fresh allocation
            // succeeds. Scalar preparation cannot rebind the receiver or
            // replace the field. The next block publishes and returns directly.
            let suffix = block.ops.iter().skip_while(|(id, _)| id != binding).skip(1);
            if suffix.into_iter().all(|(id, op)| function.values[id.0].scalar()
                && matches!(op, Op::Const(_) | Op::Load(_) | Op::Binary(..) | Op::Unary(..)))
            {
                moves.insert(*write, *old);
            }
        }
    }
    moves
}

fn immediate_container_field_read(function: &Function, block: &Block, position: usize, value: ValueId,
    live: &[LiveReferences], live_in: &[LiveReferences]) -> bool {
    // A scalar result creates no second, element-level lifetime. The parent
    // still owns the descriptor if only scalar operations precede this read.
    let Some(Term::Try { operation, success, .. }) = &block.end else { return false; };
    let scalar_read = match operation {
        Fallible::ListRead(list, _) => *list == value
            && match function.values[value.0] {
                Ty::List(ListElement::Int | ListElement::Float | ListElement::Bool) => true,
                Ty::List(ListElement::Record(_)) => {
                    !record_lists::borrow_read(function, *success, live, live_in)
                        || (record_lists::immediate_field_use(function, *success, &live[success.0])
                            && function.blocks[success.0].ops.iter().all(|(result, op)| {
                                function.values[result.0].scalar() && match op {
                                    Op::Store(_, value) | Op::StoreField(_, _, value) => function.values[value.0].scalar(),
                                    Op::Const(_) | Op::Load(_) | Op::Field(..) | Op::StringFieldLength(..)
                                        | Op::Binary(..) | Op::Unary(..) => true,
                                    _ => false,
                                }
                            }))
                }
                _ => false,
            },
        Fallible::DictRead(dict, _) => *dict == value
            && matches!(function.values[value.0], Ty::Dict(DictValue::Int | DictValue::Float
                | DictValue::StrInt | DictValue::StrFloat)),
        _ => false,
    };
    scalar_read && !live_in[success.0].values.contains(&value)
        && block.ops[position + 1..].iter().all(|(out, op)| function.values[out.0].scalar()
            && matches!(op, Op::Const(_) | Op::Load(_) | Op::Unary(..) | Op::Binary(..)))
}

fn borrowed_field_keys(function: &Function, reachable: &BTreeSet<BlockId>,
    live_in: &[LiveReferences]) -> BTreeMap<BlockId, (BlockId, ValueId, usize)>
{
    reachable.iter().filter_map(|&source| {
        let block = &function.blocks[source.0];
        let Some(Term::Try { operation: Fallible::StringFieldRead(parent, field), success, .. }) =
            block.end else { return None };
        let lookup = &function.blocks[success.0];
        let Some(Term::Try { operation: Fallible::DictRead(dict, key), success: done, .. }) =
            lookup.end else { return None };
        // The checked successor accepts only the string field result. No
        // operation before the lookup may mutate or release the field owner.
        if !lookup.ops.is_empty() || lookup.params.as_slice() != [key]
            || live_in[done.0].values.contains(&key)
            || !matches!(function.values[dict.0], Ty::Dict(DictValue::StrInt | DictValue::StrFloat))
            || !block.ops.iter().any(|(id, op)| *id == dict && matches!(op, Op::Field(..)))
        {
            return None;
        }
        Some((success, (source, parent, field)))
    }).collect()
}

fn quiet_list_fields(function: &Function, reachable: &BTreeSet<BlockId>) -> BTreeSet<ValueId> {
    if !function.result.scalar() || !function.params.iter().any(|ty| matches!(ty, Ty::Record(_)))
        || !function.values.iter().any(|ty| matches!(ty, Ty::List(ListElement::Record(_))))
        || !reachable.iter().all(|id| {
            let block = &function.blocks[id.0];
            block.ops.iter().all(|(_, op)| match op {
                Op::Store(local, _) => local.0 >= function.params.len(),
                Op::StoreField(_, _, value) => function.values[value.0].scalar(),
                Op::DictWritePresent(..) | Op::Record(..) => false,
                _ => true,
            }) && !matches!(block.end, Some(Term::Try { operation:
                Fallible::Call(..) | Fallible::Record(..)
                | Fallible::ListWrite(..) | Fallible::ListAppend(..) | Fallible::ListPop(..)
                | Fallible::ListPopLast(..) | Fallible::DictSet(..) | Fallible::DictDelete(..)
                | Fallible::DictReplacePresent(..) | Fallible::OptionalFieldWrite(..), .. }))
        })
    {
        return BTreeSet::new();
    }
    // A live caller supplies the unmodified parent. In a closed visitor,
    // neither the field nor the existing list slots can relinquish ownership.
    let inputs = reachable.iter().flat_map(|id| &function.blocks[id.0].ops)
        .filter_map(|(id, op)| match op {
            Op::Load(local) if matches!(function.params.get(local.0), Some(Ty::Record(_))) => Some(*id),
            _ => None,
        }).collect::<BTreeSet<_>>();
    reachable.iter().flat_map(|id| &function.blocks[id.0].ops).filter_map(|(id, op)| {
        (matches!(op, Op::Field(parent, _) if inputs.contains(parent))
            && matches!(function.values[id.0], Ty::List(ListElement::Record(_)))).then_some(*id)
    }).collect()
}

#[cfg(test)]
pub(super) fn verify_container_field_owners(function: &Function, earlier: &[Function],
    reachable: &BTreeSet<BlockId>, field_containers: &[Ty]) -> Result<(), Diagnostic> {
    let facts = ReferenceFacts::new(function, earlier, reachable);
    verify_container_field_owners_with_facts(function, earlier, reachable, field_containers, &facts)
}

fn verify_container_field_owners_with_facts(function: &Function, earlier: &[Function],
    reachable: &BTreeSet<BlockId>, field_containers: &[Ty], facts: &ReferenceFacts,
) -> Result<(), Diagnostic> {
    let plan = &function.memory;
    let invalid = || Diagnostic::new("E1610 InvalidMir", Span(0),
        "container field reference lacks a shared descriptor or a verified owner");
    let (live, live_in) = (&facts.at_terminator, &facts.at_entry);
    if plan.field_containers != field_containers
        || plan.borrowed_nested_dicts != borrowed_nested_dicts(function, reachable, live, live_in)
        || plan.borrowed_nested_dicts.keys().any(|site| plan.owner_slots.contains(&OwnerSlot::Returned(*site)))
        || plan.replaced_container_returns != replaced_container_returns(function, reachable, field_containers)
        || plan.moved_container_replacements != moved_container_replacements(function, reachable, plan)
        || field_containers.contains(&function.result) && plan.result != ReturnAbi::SharedHeap
        || field_containers.iter().filter_map(record_lists::container_class).any(|class| {
            function.values.iter().chain(&function.params).chain(std::iter::once(&function.result))
                .any(|ty| record_lists::container_class(ty) == Some(class))
                && plan.record_list_modes.get(&class) != Some(&Mode::Shared)
        })
    {
        return Err(invalid());
    }
    for (owner, ty) in container_field_pins(function, earlier, reachable, field_containers, &facts.base_origins, live, live_in)? {
        let correct_storage = match ty {
            Ty::List(_) => plan.list_owners.contains(&owner) && !plan.dict_owners.contains(&owner),
            Ty::Dict(_) => plan.dict_owners.contains(&owner) && !plan.list_owners.contains(&owner),
            _ => false,
        };
        if !correct_storage || !plan.owner_slots.contains(&owner) || !plan.shared_slots.contains(&owner) {
            return Err(invalid());
        }
        if let OwnerSlot::Returned(site) = owner {
            if plan.stack_lists.contains_key(&site) || plan.managed_stack_lists.contains_key(&site)
                || plan.fixed_dicts.contains_key(&site) || plan.list_call_slots.contains(&site)
                || plan.list_out == Some(site) || plan.list_buffer_owners.contains(&owner)
                || (downstream(function, site).contains(&site) && !plan.recycled.contains(&owner))
            {
                return Err(invalid());
            }
            if let Some(Term::Try { operation: Fallible::Call(target, _), .. }) = &function.blocks[site.0].end
                && earlier[*target].memory.result != ReturnAbi::SharedHeap
            {
                return Err(invalid());
            }
        }
    }
    Ok(())
}

fn moved_container_replacements(function: &Function, reachable: &BTreeSet<BlockId>,
    plan: &MemoryPlan) -> BTreeMap<ValueId, BlockId>
{
    reachable.iter().filter_map(|&site| {
        let Some(Term::Try { operation: Fallible::ListNew(..) | Fallible::DictNew(..), success, .. }) =
            function.blocks[site.0].end else { return None };
        let block = &function.blocks[success.0];
        let incoming = *block.params.first()?;
        let slot = OwnerSlot::Returned(site);
        let [(_, Op::Load(_)), (id, Op::StoreField(_, _, replacement)), (_, Op::Load(_))] = block.ops.as_slice()
            else { return None };
        if incoming != *replacement || !plan.replaced_container_returns.contains_key(id)
            || !plan.owner_slots.contains(&slot) || !plan.shared_slots.contains(&slot) || plan.recycled.contains(&slot)
            || !(plan.list_owners.contains(&slot) || plan.dict_owners.contains(&slot))
        {
            return None;
        }
        Some((*id, site))
    }).collect()
}

pub(super) fn plan(
    function: &Function,
    earlier: &[Function],
    reachable: &BTreeSet<BlockId>,
    shared_result: bool,
    record_list_modes: &BTreeMap<usize, Mode>,
    field_classes: &BTreeSet<usize>,
    field_containers: &[Ty],
    records: &[hir::Record],
) -> Result<MemoryPlan, Diagnostic> {
    let record_calls = reachable
        .iter()
        .filter_map(|&id| match function.blocks[id.0].end.as_ref().unwrap() {
            Term::Try {
                operation: Fallible::Call(target, args),
                span,
                ..
            } if earlier[*target].memory.result != ReturnAbi::Value
                && !field_record(&earlier[*target].result, field_classes) => {
                Some((id, *target, args, *span))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let mut result = MemoryPlan { record_list_modes: record_list_modes.clone(),
        field_classes: field_classes.clone(), field_containers: field_containers.to_vec(),
        ..MemoryPlan::default() };
    result.call_slot_stack_bytes = callee_record_call_storage(function, earlier, reachable);
    result.stack_string_parent = stack_string_parent(function, reachable, records);
    result.replaced_container_returns = replaced_container_returns(function, reachable, field_containers);
    let initial_field_owners = local_field_owners(function, earlier, reachable, field_classes)?;
    let has_strings = function.values.contains(&Ty::Str) || function.result == Ty::Str;
    let has_bytes = function.values.contains(&Ty::Bytes) || function.result == Ty::Bytes;
    let has_optional_references = function.values.iter().any(|ty| ty.optional_payload().is_some() && ty.reference());
    let has_lists = function.values.iter().any(|ty| matches!(ty, Ty::List(_)));
    let has_dicts = function.values.iter().any(|ty| matches!(ty, Ty::Dict(_)));
    if !has_strings
        && !has_bytes
        && !has_lists
        && !has_dicts
        && !has_optional_references
        && record_calls.is_empty()
        && initial_field_owners.is_empty()
        && !matches!(function.result, Ty::Record(_))
        && !function.records.iter().any(|class| record_list_modes.contains_key(class))
    {
        return Ok(result);
    }
    let (live, live_in) = reference_liveness(function, reachable);
    result.borrowed_nested_dicts = borrowed_nested_dicts(function, reachable, &live, &live_in);
    result.borrowed_field_keys = borrowed_field_keys(function, reachable, &live_in);
    let quiet_lists = quiet_list_fields(function, reachable);
    let iteration_borrows = record_lists::iteration_field_borrows(function, reachable, &live);
    let base_origins = provenance(function, earlier, reachable, &BTreeSet::new());
    if has_strings {
        result.detached_strings = detached_string_views(function, reachable, &base_origins, &live_in);
    }
    let detached_origins = (!result.detached_strings.is_empty())
        .then(|| provenance(function, earlier, reachable, &result.detached_strings));
    let from = detached_origins.as_ref().unwrap_or(&base_origins);
    if !field_classes.is_empty() {
        if field_containers.is_empty() {
            (result.stack_field_places, result.stack_field_collections) =
                stack_field_records(function, earlier, reachable, from, &live, field_classes);
            result.stable_field_storage = stable_field_storage(function, earlier, reachable, field_classes);
        }
        (result.borrowed_field_reads, result.self_record_field_writes) =
            immediate_field_borrows(function, reachable, &live, result.stable_field_storage);
    }
    let (field_owners, field_locals) = if result.stack_field_places.is_empty() {
        let owners = initial_field_owners.into_iter()
            .filter(|slot| !matches!(slot, OwnerSlot::Loaded(value) if result.borrowed_field_reads.contains(value)))
            .collect::<BTreeSet<_>>();
        let (locals, borrowed) = if result.stable_field_storage { Default::default() }
            else { independent_field_locals(function, earlier, reachable, &live, &live_in, field_classes) };
        result.borrowed_field_locals = borrowed;
        (owners, locals)
    } else {
        (BTreeSet::new(), BTreeSet::new())
    };
    result.owner_slots.extend(&field_owners);
    result.owner_slots.extend(&field_locals);
    result.shared_slots.extend(&field_owners);
    result.shared_slots.extend(&field_locals);
    let values = &from.values;
    if has_lists {
        plan_list_string_operations(function, reachable, from, &live, &live_in, &mut result);
        plan_lists(
            function,
            earlier,
            reachable,
            from,
            &live,
            shared_result,
            &mut result,
        )?;
    }
    if has_dicts {
        plan_dict_string_borrows(function, reachable, &live, &live_in, &mut result);
        dicts::plan_dicts(
            function,
            earlier,
            reachable,
            from,
            &live,
            &live_in,
            shared_result,
            &mut result,
        )?;
    }
    for (owner, ty) in container_field_pins(function, earlier, reachable, field_containers, &base_origins, &live, &live_in)? {
        let nested_result = if let OwnerSlot::Returned(site) = owner {
            let Some(Term::Try { operation, .. }) = &function.blocks[site.0].end else { unreachable!() };
            let nested = nested_container_access(function, operation);
            if nested && downstream(function, site).contains(&site) {
                result.recycled.insert(owner);
            }
            nested
        } else {
            false
        };
        if !matches!(owner, OwnerSlot::Returned(_)) || nested_result {
            result.owner_slots.insert(owner);
            result.shared_slots.insert(owner);
            if matches!(ty, Ty::List(_)) {
                result.list_owners.insert(owner);
            } else {
                result.dict_owners.insert(owner);
            }
        }
    }
    result.moved_container_replacements = moved_container_replacements(function, reachable, &result);
    let mut local_blocks = BTreeMap::new();
    for (&class, &mode) in record_list_modes {
        if mode == Mode::Owned {
            result.record_slot_moves.extend(record_lists::owned_writes(function, class)
                .ok_or_else(|| unsupported(Span(0), "record container has an unverified ownership move"))?);
        }
    }
    for &id in reachable {
        let block = &function.blocks[id.0];
        for (_, op) in &block.ops {
            if let Op::Record(place, _) = op {
                if matches!(record_list_modes.get(&function.records[place.0]), Some(Mode::Owned | Mode::Shared)) {
                    return Err(unsupported(Span(0), "owning record container requires a heap constructor"));
                }
                local_blocks.insert(*place, id);
            }
        }
        if let Term::Try {
            operation: Fallible::Record(place, _),
            span,
            ..
        } = block.end.as_ref().unwrap()
        {
            if result.stack_field_places.contains(place) {
                local_blocks.insert(*place, id);
                continue;
            }
            let mode = record_list_modes.get(&function.records[place.0]);
            let cyclic = downstream(function, id).contains(&id);
            if matches!(mode, Some(Mode::Owned | Mode::Shared)) {
                let owner = OwnerSlot::Constructor(*place);
                result.owner_slots.insert(owner);
                if mode == Some(&Mode::Shared) {
                    result.shared_slots.insert(owner);
                }
                if cyclic {
                    result.recycled.insert(owner);
                }
            } else if cyclic && !field_classes.contains(&function.records[place.0]) {
                return Err(unsupported(
                    *span,
                    "recurrent constructor in a record-returning function needs a verified heap lifetime",
                ));
            }
            local_blocks.insert(*place, id);
        }
        if let Some(Term::Try { operation, success, .. }) = &block.end {
            if let Fallible::DictRead(dict, _) | Fallible::DictReadRefPresent(dict, ..) = operation
                && matches!(function.values[dict.0], Ty::Dict(kind)
                    if result.record_dict_mode(kind) == Some(Mode::Shared))
                && result.stack_field_collections.is_empty()
                && !record_lists::immediate_field_use(function, *success, &live[success.0])
            {
                let owner = OwnerSlot::Returned(id);
                result.owner_slots.insert(owner);
                result.shared_slots.insert(owner);
                if downstream(function, id).contains(&id) {
                    result.recycled.insert(owner);
                }
            }
            let list = match operation {
                Fallible::ListRead(list, _) if result.record_list_mode(&function.values[list.0]) == Some(Mode::Shared)
                    && result.stack_field_collections.is_empty()
                    && !quiet_lists.contains(list)
                    && !iteration_borrows.get(&id).is_some_and(|local| result.borrowed_field_locals.contains(local))
                    && !record_lists::borrow_read(function, *success, &live, &live_in) => Some((*list, false)),
                Fallible::ListPop(list, _) | Fallible::ListPopLast(list) => Some((*list, true)),
                _ => None,
            };
            if let Some((list, pop)) = list {
                let mode = result.record_list_mode(&function.values[list.0]);
                if mode == Some(Mode::Shared) || pop && mode == Some(Mode::Owned) {
                    let owner = OwnerSlot::Returned(id);
                    result.owner_slots.insert(owner);
                    if mode == Some(Mode::Shared) {
                        result.shared_slots.insert(owner);
                    }
                    if downstream(function, id).contains(&id) {
                        result.recycled.insert(owner);
                    }
                }
            }
        }
    }
    if let Some(abi) = field_return_abi(function, reachable, from, field_classes)? {
        result.result = abi;
    } else if let Ty::Record(result_class) = function.result {
        let mut returned = Sources::new();
        for &id in reachable {
            if let Term::Return(value) = function.blocks[id.0].end.as_ref().unwrap() {
                if values[value.0].is_empty() {
                    return Err(unsupported(Span(0), "record return has no verified origin"));
                }
                returned.extend(&values[value.0]);
            }
        }
        if let [Source::Argument(index)] = returned.iter().copied().collect::<Vec<_>>().as_slice() {
            result.result = ReturnAbi::BorrowedFromArg(*index);
        } else if record_list_modes.get(&result_class) == Some(&Mode::Shared) {
            result.result = ReturnAbi::SharedHeap;
        } else if returned.is_empty() {
            result.result = ReturnAbi::OwnedHeap;
        } else if returned
                .iter()
                .any(|source| matches!(source, Source::Argument(_)))
        {
            return Err(unsupported(
                Span(0),
                "record return must be fresh or always borrow from the same argument",
            ));
        } else {
            let mut producers = Vec::new();
            for source in returned {
                match source {
                    Source::Local(place) => {
                        result.out_places.insert(place);
                        producers.push(local_blocks[&place]);
                    }
                    Source::FreshCall(block) => {
                        result.out_calls.insert(block);
                        producers.push(block);
                    }
                    Source::FieldRead(_) => return Err(unsupported(Span(0),
                        "field-derived record cannot use the legacy record return ABI")),
                    Source::Argument(_) | Source::Static => unreachable!(),
                }
            }
            let mut overlapping = false;
            for (index, &block) in producers.iter().enumerate() {
                let after = downstream(function, block);
                if producers.iter().enumerate().any(|(other, producer)| {
                    after.contains(producer) || (other != index && producer == &block)
                }) {
                    overlapping = true;
                }
            }
            let heap_calls = record_calls
                .iter()
                .filter(|(id, target, _, _)| {
                    result.out_calls.contains(id)
                        && matches!(
                            earlier[*target].memory.result,
                            ReturnAbi::OwnedHeap | ReturnAbi::SharedHeap
                        )
                })
                .count();
            let shared_calls = record_calls
                .iter()
                .filter(|(id, target, _, _)| {
                    result.out_calls.contains(id)
                        && earlier[*target].memory.result == ReturnAbi::SharedHeap
                })
                .count();
            let shared = shared_result || shared_calls != 0
                || (function.local_exception_flow && overlapping);
            if overlapping || heap_calls != 0 || shared {
                if shared && shared_calls != result.out_calls.len() {
                    result.shared_targets.extend(record_calls.iter().filter_map(
                        |(id, target, _, _)| result.out_calls.contains(id).then_some(*target),
                    ));
                } else if heap_calls != result.out_calls.len() {
                    return Err(unsupported(
                        Span(0),
                        "mixed caller storage and heap return needs a single verified ownership ABI",
                    ));
                }
                result.owner_slots.extend(
                    result
                        .out_places
                        .iter()
                        .copied()
                        .map(OwnerSlot::Constructor),
                );
                if shared {
                    result.shared_slots.extend(
                        result
                            .out_places
                            .iter()
                            .copied()
                            .map(OwnerSlot::Constructor),
                    );
                }
                result.out_places.clear();
                result.out_calls.clear();
                result.result = if shared {
                    ReturnAbi::SharedHeap
                } else {
                    ReturnAbi::OwnedHeap
                };
            } else {
                result.result = ReturnAbi::CallerSlot;
            }
        }
    }
    if has_strings || has_bytes {
        plan_strings(function, earlier, reachable, from, &live_in, &mut result)?;
    }
    if has_strings {
        plan_list_string_moves(function, earlier, reachable, from, &live_in, &mut result);
        result.moved_string_field_writes = string_field_writes(function, reachable, &result, &live_in);
        result.moved_string_field_returns = string_field_returns(function, reachable, &result);
        (result.moved_local_string_reads, result.length_only_field_concats) =
            local_string_field_replacement(function, reachable, from, &result);
    }
    if has_optional_references {
        result.borrowed_optional_records = borrowed_optional_records(function, reachable, &live);
        plan_optional_owners(function, reachable, from, &live_in, &mut result)?;
        result.moved_optional_records = moved_optional_records(function, reachable, from, &live_in, &result);
        result.moved_optional_field_reads = moved_optional_field_reads(function, reachable, from);
    }
    let mut shared_sources = result
        .shared_slots
        .iter()
        .filter_map(|slot| match slot {
            OwnerSlot::Constructor(place) if !field_classes.contains(&function.records[place.0]) => {
                Some(Source::Local(*place))
            }
            OwnerSlot::Returned(block) if !field_owners.contains(slot) => Some(Source::FreshCall(*block)),
            _ => None,
        })
        .collect::<Sources>();
    for (index, ty) in function.params.iter().enumerate() {
        if result.record_list_mode(ty) == Some(Mode::Shared)
            || matches!(ty, Ty::Record(class) if record_list_modes.get(class) == Some(&Mode::Shared))
        {
            shared_sources.insert(Source::Argument(index));
        }
    }
    for (id, target, args, span) in record_calls {
        match earlier[target].memory.result {
            ReturnAbi::CallerSlot if matches!(earlier[target].result, Ty::List(_)) => {}
            ReturnAbi::CallerSlot if !result.out_calls.contains(&id) => {
                let Ty::Record(class) = earlier[target].result else {
                    unreachable!()
                };
                let bytes = record_call_storage(&records[class])
                    .and_then(|slot| result.call_slot_stack_bytes.checked_add(slot))
                    .filter(|bytes| *bytes <= RECORD_CALL_STACK_BYTES);
                if bytes.is_none() || downstream(function, id).contains(&id)
                    && overlaps_at_call(id, &live[id.0], from)
                {
                    result.shared_targets.insert(target);
                    continue;
                }
                result.call_slot_stack_bytes = bytes.unwrap();
                result.call_slots.insert(id, class);
            }
            ReturnAbi::BorrowedFromArg(index) => {
                if matches!(earlier[target].result, Ty::List(_) | Ty::Dict(_)) {
                    continue;
                }
                for source in &values[args[index].0] {
                    if let Source::Local(place) = source {
                        let block = local_blocks[place];
                        if downstream(function, block).contains(&block) {
                            return Err(unsupported(
                                span,
                                "a recurrent stack record cannot gain an unverified returned alias",
                            ));
                        }
                    }
                }
            }
            ReturnAbi::OwnedHeap => {
                if matches!(earlier[target].result, Ty::List(_) | Ty::Dict(_)) {
                    continue;
                }
                let owner = OwnerSlot::Returned(id);
                if downstream(function, id).contains(&id) {
                    if overlaps_at_call(id, &live[id.0], from) {
                        result.shared_targets.insert(target);
                    } else {
                        result.recycled.insert(owner);
                    }
                }
                result.owner_slots.insert(owner);
            }
            ReturnAbi::SharedHeap => {
                if matches!(earlier[target].result, Ty::List(_) | Ty::Dict(_)) {
                    continue;
                }
                let owner = OwnerSlot::Returned(id);
                result.owner_slots.insert(owner);
                result.shared_slots.insert(owner);
                if downstream(function, id).contains(&id) {
                    result.recycled.insert(owner);
                }
                shared_sources.insert(Source::FreshCall(id));
            }
            _ => {}
        }
    }
    if result.shared_targets.is_empty() && !shared_sources.is_empty() {
        let mut locals = vec![Sources::new(); function.locals.len()];
        let mut assigned = BTreeSet::new();
        let mut rebound = BTreeSet::new();
        for (index, ty) in function.params.iter().enumerate() {
            if ty.identity_reference() {
                locals[index].insert(Source::Argument(index));
            }
        }
        for id in reachable {
            for (_, op) in &function.blocks[id.0].ops {
                if let Op::Store(local, value) = op {
                    if !assigned.insert(*local) || (!record_list_modes.is_empty()
                        && downstream(function, *id).contains(id)) {
                        rebound.insert(*local);
                    }
                    locals[local.0].extend(&values[value.0]);
                }
            }
        }
        for (index, sources) in locals.iter().enumerate() {
            if !field_locals.contains(&OwnerSlot::Local(LocalId(index)))
                && !field_containers.contains(&function.locals[index])
                && !result.borrowed_field_locals.contains(&LocalId(index))
                && !(result.stable_field_storage && field_record(&function.locals[index], field_classes))
                && !sources.is_disjoint(&shared_sources) {
                let ty = &function.locals[index];
                if index < function.params.len() && !assigned.contains(&LocalId(index))
                    && (result.record_list_mode(ty) == Some(Mode::Shared)
                        || matches!(ty, Ty::Record(class) if record_list_modes.get(class) == Some(&Mode::Shared)))
                {
                    continue;
                }
                if !sources.is_subset(&shared_sources) {
                    return Err(unsupported(
                        Span(0),
                        "a local cannot mix counted storage and borrowed storage",
                    ));
                }
                let owner = OwnerSlot::Local(LocalId(index));
                result.shared_slots.insert(owner);
                result.owner_slots.insert(owner);
                if matches!(function.locals[index], Ty::List(_)) {
                    result.list_owners.insert(owner);
                }
                if matches!(function.locals[index], Ty::Dict(_)) {
                    result.dict_owners.insert(owner);
                }
            }
        }
        for id in reachable {
            let mut loads = BTreeMap::new();
            let mut stores = BTreeMap::new();
            let mut owned = BTreeSet::new();
            for (position, (value, op)) in function.blocks[id.0].ops.iter().enumerate() {
                for input in reference_inputs(op).into_iter().flatten() {
                    if let Some((local, before)) = loads.get(&input)
                        && stores.get(local).is_some_and(|after| after > before)
                    {
                        owned.insert(input);
                    }
                }
                match op {
                    Op::Load(local) if result.shared_slots.contains(&OwnerSlot::Local(*local)) => {
                        if field_locals.contains(&OwnerSlot::Local(*local)) {
                            continue;
                        }
                        let ty = &function.locals[local.0];
                        let managed_record = result.record_list_mode(ty) == Some(Mode::Shared)
                            || matches!(ty, Ty::Record(class) if record_list_modes.get(class) == Some(&Mode::Shared));
                        if managed_record && !rebound.contains(local) {
                            // An initial argument is held by its caller. A single
                            // nonrecurrent store installs an owner until function exit.
                            continue;
                        }
                        loads.insert(*value, (*local, position));
                        if live[id.0].values.contains(value) {
                            owned.insert(*value);
                        }
                    }
                    Op::Store(local, _) => {
                        stores.insert(*local, position);
                    }
                    _ => {}
                }
            }
            result
                .shared_slots
                .extend(owned.iter().copied().map(OwnerSlot::Loaded));
            result.list_owners.extend(owned.iter().filter_map(|&value| {
                matches!(function.values[value.0], Ty::List(_)).then_some(OwnerSlot::Loaded(value))
            }));
            result.dict_owners.extend(owned.iter().filter_map(|&value| {
                matches!(function.values[value.0], Ty::Dict(_)).then_some(OwnerSlot::Loaded(value))
            }));
            result
                .owner_slots
                .extend(owned.into_iter().map(OwnerSlot::Loaded));
        }
    }
    let (recycled, drops) = field_iterations(function, earlier, reachable, &live, &live_in, &result)?;
    result.recycled.extend(recycled);
    result.field_iteration_drops = drops;
    if !record_list_modes.is_empty() {
        result.shared_record_dict_moves = shared_record_dict_moves(function, reachable, &live_in, &result);
        result.shared_record_list_moves = shared_record_list_moves(function, reachable, &live_in, &result);
        result.record_appends_with_spare = record_appends_with_spare(function, earlier, from, &result);
    }
    if !record_list_modes.is_empty() || !field_classes.is_empty() {
        result.record_local_moves = record_local_moves(function, reachable, &live, &result);
        result.nonfinal_record_replacements = nonfinal_record_replacements(function, earlier, reachable, &result);
    }
    if (!result.owner_slots.is_empty() || result.result == ReturnAbi::SharedHeap)
        && result.shared_targets.is_empty() {
        result.cleanups = cleanup_plan(function, reachable, from, &result);
    }
    Ok(result)
}

fn bounded_record_capacity(
    function: &Function,
    from: &Provenance,
    site: BlockId,
    initial: usize,
) -> Option<(usize, BTreeSet<BlockId>)> {
    const MAX_SLOTS: usize = 64;
    if initial > MAX_SLOTS {
        return None;
    }
    let origin = Source::FreshCall(site);
    let refers_to_list = |value: ValueId| from.values[value.0].contains(&origin);
    let mut bounds = vec![None; function.blocks.len()];
    let mut pending = successors(function, site)
        .map(|block| (block, initial)).collect::<Vec<_>>();
    let mut capacity = initial;
    let mut appends = BTreeSet::new();
    while let Some((block, mut upper)) = pending.pop() {
        // A later execution of the creation site starts a new list. The caller
        // separately proves that the prior list is no longer live there.
        if block == site || bounds[block.0].is_some_and(|known| known >= upper) {
            continue;
        }
        bounds[block.0] = Some(upper);
        let term = function.blocks[block.0].end.as_ref()?;
        if let Term::Try { operation, .. } = term {
            match operation {
                Fallible::Call(_, args) if args.iter().copied().any(refers_to_list) => return None,
                Fallible::ListAppend(list, _) if refers_to_list(*list) => {
                    if from.values[list.0].len() != 1 || upper == MAX_SLOTS {
                        return None;
                    }
                    upper += 1;
                    capacity = capacity.max(upper);
                    appends.insert(block);
                }
                Fallible::ListPop(list, _) | Fallible::ListPopLast(list) if refers_to_list(*list) => {
                    if from.values[list.0].len() != 1 {
                        return None;
                    }
                    // Only a successful removal reaches the successor.
                    let Some(reduced) = upper.checked_sub(1) else { continue };
                    upper = reduced;
                }
                _ => {}
            }
        }
        pending.extend(successors(function, block).map(|next| (next, upper)));
    }
    Some((capacity, appends))
}

fn record_slice_return_capacity(function: &Function, site: BlockId) -> Option<usize> {
    let Some(Term::Try { operation: Fallible::ListSlice(_, lower, upper, 1), success, .. }) =
        &function.blocks[site.0].end else { return None; };
    let returned = &function.blocks[success.0];
    if !returned.ops.is_empty()
        || !matches!(&returned.end, Some(Term::Return(value)) if *value == returned.params[0])
    {
        return None;
    }
    let ops = || function.blocks.iter().flat_map(|block| &block.ops);
    let literal = |value| ops().find_map(|(id, op)| match op {
        Op::Const(Constant::Int(n)) if *id == value => Some(*n),
        _ => None,
    });
    let param = |value| ops().find_map(|(id, op)| match op {
        Op::Load(local) if *id == value && local.0 < function.params.len()
            && !ops().any(|(_, op)| matches!(op, Op::Store(changed, _) if changed == local)) => Some(*local),
        _ => None,
    });
    let size = if let Some((lower, upper)) = literal(*lower).zip(literal(*upper)) {
        // Opposite signs in this order can span an arbitrarily large list.
        if lower >= 0 && upper < 0 { return None; }
        upper.checked_sub(lower)?
    } else {
        let (base, offset) = function.blocks.iter().find_map(|block| match &block.end {
            Some(Term::Try { operation: Fallible::Binary(Binary::Add, base, offset), success, .. })
                if function.blocks[success.0].params.first() == Some(upper) => Some((*base, *offset)),
            _ => None,
        })?;
        if base != *lower && !param(base).zip(param(*lower)).is_some_and(|(a, b)| a == b) {
            return None;
        }
        literal(offset)?
    };
    (1..=64).contains(&size).then_some(size as usize)
}

#[derive(Clone, Copy)]
enum RecordLengthEffect {
    Pop(ValueId),
    Append(ValueId, ValueId),
    Call,
    Unchanged,
}

fn leaf_record_list_effect(callee: &Function, arguments: &[ValueId]) -> RecordLengthEffect {
    let entry = &callee.blocks[0];
    let Some(Term::Try { operation, success, .. }) = &entry.end else {
        return RecordLengthEffect::Call;
    };
    let next = &callee.blocks[success.0];
    let argument = |value| entry.ops.iter().find_map(|(id, op)| match op {
        Op::Load(local) if *id == value => arguments.get(local.0).copied(),
        _ => None,
    });
    if entry.ops.iter().any(|(_, op)| !matches!(op, Op::Const(_))
        && !matches!(op, Op::Load(local) if local.0 < arguments.len()))
        || next.ops.iter().any(|(_, op)| !matches!(op, Op::Const(_)))
        || !matches!(&next.end, Some(Term::Return(_)))
    {
        return RecordLengthEffect::Call;
    }
    match operation {
        Fallible::ListPopLast(list) if matches!(callee.result, Ty::Record(_)) =>
            argument(*list).map_or(RecordLengthEffect::Call, RecordLengthEffect::Pop),
        Fallible::ListAppend(list, item) if callee.result == Ty::None => argument(*list)
            .zip(argument(*item))
            .map_or(RecordLengthEffect::Call, |(list, item)| RecordLengthEffect::Append(list, item)),
        _ => RecordLengthEffect::Call,
    }
}

fn record_appends_with_spare(
    function: &Function, earlier: &[Function], from: &Provenance, memory: &MemoryPlan,
) -> BTreeMap<BlockId, (ValueId, ValueId, BlockId, ValueId)> {
    let effect = |term: &Term| match term {
        Term::Try { operation, .. } => match operation {
            Fallible::ListPopLast(list) | Fallible::ListPop(list, _) => RecordLengthEffect::Pop(*list),
            Fallible::ListAppend(list, item) => RecordLengthEffect::Append(*list, *item),
            Fallible::Call(target, args) => leaf_record_list_effect(&earlier[*target], args),
            _ => RecordLengthEffect::Unchanged,
        },
        _ => RecordLengthEffect::Unchanged,
    };
    let origin = |value: ValueId| {
        let sources = &from.values[value.0];
        (sources.len() == 1).then(|| *sources.first().unwrap())
    };
    let mut entries = vec![None::<BTreeMap<Source, (BlockId, ValueId)>>; function.blocks.len()];
    entries[0] = Some(BTreeMap::new());
    let mut pending = vec![BlockId(0)];
    while let Some(block) = pending.pop() {
        let mut outgoing = entries[block.0].as_ref().unwrap().clone();
        let term = function.blocks[block.0].end.as_ref().unwrap();
        match effect(term) {
            RecordLengthEffect::Pop(list) => {
                // A second removal can change the length of an aliased list.
                outgoing.clear();
                if let Some(source) = origin(list) {
                    outgoing.insert(source, (block, list));
                }
            }
            // An append can consume a spare slot of an aliased argument.
            RecordLengthEffect::Append(..) | RecordLengthEffect::Call => outgoing.clear(),
            RecordLengthEffect::Unchanged => {}
        }
        if matches!(term, Term::Try { operation: Fallible::ListNew(..) | Fallible::ListSlice(..), .. }) {
            outgoing.remove(&Source::FreshCall(block));
        }
        for next in successors(function, block) {
            match &mut entries[next.0] {
                Some(old) => {
                    let length = old.len();
                    old.retain(|source, pop| outgoing.get(source) == Some(pop));
                    if old.len() != length {
                        pending.push(next);
                    }
                }
                slot => {
                    *slot = Some(outgoing.clone());
                    pending.push(next);
                }
            }
        }
    }
    entries.into_iter().enumerate().filter_map(|(index, entry)| {
        let RecordLengthEffect::Append(list, item) = effect(function.blocks[index].end.as_ref()?)
        else { return None; };
        // A caller-owned move has additional bookkeeping in its existing ABI.
        let (pop, receiver) = *entry?.get(&origin(list)?)?;
        matches!(memory.record_list_mode(&function.values[list.0]), Some(Mode::Shared | Mode::Borrowed))
            .then_some((BlockId(index), (list, item, pop, receiver)))
    }).collect()
}

fn plan_lists(
    function: &Function,
    earlier: &[Function],
    reachable: &BTreeSet<BlockId>,
    from: &Provenance,
    live: &[LiveReferences],
    shared_result: bool,
    plan: &mut MemoryPlan,
) -> Result<(), Diagnostic> {
    let mut grows = false;
    let mut writes_nonstatic_elements = false;
    let mut add_effects = |list: ValueId, effects: ListEffects| {
        let origins = &from.values[list.0];
        grows |= effects.may_replace_buffer;
        if origins.is_empty() {
            for (index, ty) in function.params.iter().enumerate() {
                if matches!(ty, Ty::List(_)) {
                    plan.list_effects.entry(index).or_default().merge(effects);
                }
            }
        }
        for origin in origins {
            if let Source::Argument(index) = origin {
                plan.list_effects.entry(*index).or_default().merge(effects);
            }
        }
    };
    for &id in reachable {
        let Some(Term::Try { operation, .. }) = &function.blocks[id.0].end else {
            continue;
        };
        match operation {
            Fallible::ListAppend(list, _) => add_effects(
                *list,
                ListEffects {
                    writes_elements: true,
                    may_grow: true,
                    may_replace_buffer: true,
                    ..ListEffects::default()
                },
            ),
            Fallible::ListPop(list, _) | Fallible::ListPopLast(list) => add_effects(
                *list,
                ListEffects {
                    writes_elements: true,
                    may_shrink: true,
                    ..ListEffects::default()
                },
            ),
            Fallible::ListWrite(list, _, value) => {
                writes_nonstatic_elements |= function.values[list.0] == Ty::List(ListElement::Str)
                    && !plan.static_list_strings.contains(value);
                add_effects(
                    *list,
                    ListEffects {
                        writes_elements: true,
                        ..ListEffects::default()
                    },
                );
            }
            Fallible::Call(target, args) => {
                for (index, effects) in &earlier[*target].memory.list_effects {
                    writes_nonstatic_elements |= effects.writes_elements
                        && function.values[args[*index].0] == Ty::List(ListElement::Str);
                    add_effects(args[*index], *effects);
                }
            }
            _ => {}
        }
    }
    let returns_list = matches!(function.result, Ty::List(_));
    let mut stack_budget = 16 * 1024;
    let mut call_owners = BTreeMap::new();
    let mut record_list_locals = BTreeMap::<LocalId, Sources>::new();
    if !plan.record_list_modes.is_empty() && !returns_list {
        for (index, ty) in function.params.iter().enumerate() {
            if plan.record_list_mode(ty) == Some(Mode::Shared) {
                record_list_locals.entry(LocalId(index)).or_default().insert(Source::Argument(index));
            }
        }
        for (_, op) in reachable.iter().flat_map(|id| &function.blocks[id.0].ops) {
            if let Op::Store(local, value) = op
                && plan.record_list_mode(&function.locals[local.0]) == Some(Mode::Shared)
            {
                record_list_locals.entry(*local).or_default().extend(&from.values[value.0]);
            }
        }
    }
    let constants = reachable
        .iter()
        .flat_map(|id| &function.blocks[id.0].ops)
        .filter_map(|(id, op)| match op {
            Op::Const(Constant::Int(n)) => Some((*id, *n)),
            _ => None,
        })
        .collect::<BTreeMap<_, _>>();
    let static_items = |items: &[ValueId]| items.iter().all(|value| plan.static_list_strings.contains(value));
    let static_list = |value: ValueId| {
        !from.values[value.0].is_empty() && from.values[value.0].iter().all(|source| {
            let Source::FreshCall(site) = source else { return false; };
            matches!(&function.blocks[site.0].end, Some(Term::Try {
                operation: Fallible::ListNew(ListElement::Str, items), ..
            }) if static_items(items))
        })
    };
    for &id in reachable {
        let Some(Term::Try { operation, .. }) = &function.blocks[id.0].end else {
            continue;
        };
        let record_mode = match operation {
            Fallible::ListNew(ListElement::Record(class), _) => plan.record_list_modes.get(class).copied(),
            Fallible::ListSlice(list, ..) => plan.record_list_mode(&function.values[list.0]),
            _ => None,
        };
        let field_shared = match operation {
            Fallible::ListNew(element, _) => plan.field_containers.contains(&Ty::List(*element)),
            Fallible::ListSlice(list, ..) => plan.field_containers.contains(&function.values[list.0]),
            _ => false,
        };
        if plan.stack_field_collections.contains(&id)
            && let Fallible::ListNew(_, items) = operation
        {
            plan.stack_lists.insert(id, items.len());
            continue;
        }
        if !field_shared && grows && !returns_list
            && matches!(operation, Fallible::ListNew(ListElement::Int, _))
            && (!downstream(function, id).contains(&id)
                || !overlaps_at_call(id, &live[id.0], from))
            && let Some(capacity) = bounded_list_call::eligible_capacity(function, earlier, id, from, reachable)
            && 24 + capacity * 8 <= stack_budget
        {
            plan.bounded_argument_lists.insert(id, capacity);
            stack_budget -= 24 + capacity * 8;
            continue;
        }
        if grows && !returns_list && record_mode == Some(Mode::Borrowed)
            && let Fallible::ListNew(ListElement::Record(_), items) = operation
            && (!downstream(function, id).contains(&id)
                || !overlaps_at_call(id, &live[id.0], from))
            && let Some((capacity, appends)) = bounded_record_capacity(function, from, id, items.len())
            && 24 + capacity * 8 <= stack_budget
        {
            plan.stack_lists.insert(id, capacity);
            plan.bounded_record_appends.extend(appends);
            stack_budget -= 24 + capacity * 8;
            continue;
        }
        if !field_shared && record_mode == Some(Mode::Shared) && !grows && !returns_list
            && let Fallible::ListNew(ListElement::Record(_), items) = operation
            && items.len() <= 64 && 24 + items.len() * 8 <= stack_budget
            && !downstream(function, id).contains(&id)
            && !record_list_locals.values().any(|origins|
                origins.len() > 1 && origins.contains(&Source::FreshCall(id)))
            && !reachable.iter().any(|block| matches!(&function.blocks[block.0].end,
                Some(Term::Try { operation: Fallible::Call(_, args), .. })
                if args.iter().any(|argument| from.values[argument.0].contains(&Source::FreshCall(id)))))
        {
            plan.managed_stack_lists.insert(id, items.len());
            stack_budget -= 24 + items.len() * 8;
        }
        if !field_shared && !grows && !returns_list && !matches!(record_mode, Some(Mode::Owned | Mode::Shared)) {
            let layout = match operation {
                Fallible::ListNew(element, items) if items.len() <= 64
                    && (*element != ListElement::Str || (!writes_nonstatic_elements && static_items(items))) =>
                {
                    Some((items.len(), if *element == ListElement::Str { element.bytes() as usize } else { 8 }))
                }
                Fallible::ListSlice(list, lower, upper, 1)
                    if function.values[list.0] != Ty::List(ListElement::Str)
                        || (!writes_nonstatic_elements && static_list(*list)) => constants
                    .get(lower)
                    .zip(constants.get(upper))
                    .filter(|&(&lower, &upper)| lower >= 0 && upper >= lower && upper - lower <= 64)
                    .map(|(&lower, &upper)| {
                        let stride = if function.values[list.0] == Ty::List(ListElement::Str) {
                            ListElement::Str.bytes() as usize
                        } else {
                            8
                        };
                        ((upper - lower) as usize, stride)
                    }),
                _ => None,
            };
            if let Some((capacity, stride)) = layout
                && 24 + capacity * stride <= stack_budget
                && (!downstream(function, id).contains(&id)
                    || !overlaps_at_call(id, &live[id.0], from))
            {
                plan.stack_lists.insert(id, capacity);
                stack_budget -= 24 + capacity * stride;
                continue;
            }
            if let Fallible::ListNew(ListElement::Str, items) = operation
                && items.len() <= 64
                && !downstream(function, id).contains(&id)
            {
                let bytes = 24 + items.len() * ListElement::Str.bytes() as usize;
                if bytes <= stack_budget {
                    plan.managed_stack_lists.insert(id, items.len());
                    stack_budget -= bytes;
                }
            }
        }
        let call = match operation {
            Fallible::ListNew(..) | Fallible::ListSlice(..) => None,
            Fallible::Call(target, _)
                if matches!(earlier[*target].result, Ty::List(_))
                    && matches!(
                        earlier[*target].memory.result,
                        ReturnAbi::CallerSlot | ReturnAbi::OwnedHeap | ReturnAbi::SharedHeap
                    ) =>
            {
                Some(*target)
            }
            _ => continue,
        };
        let owner = OwnerSlot::Returned(id);
        let already_shared =
            call.is_some_and(|target| earlier[target].memory.result == ReturnAbi::SharedHeap);
        if let Some(target) = call {
            call_owners.insert(id, target);
            if earlier[target].memory.result == ReturnAbi::CallerSlot {
                plan.list_call_slots.insert(id);
                if plan.record_list_mode(&earlier[target].result) == Some(Mode::Shared) {
                    let capacity = earlier[target].memory.list_out_stack_capacity.unwrap();
                    if returns_list || 24 + capacity * 8 > stack_budget
                        || downstream(function, id).contains(&id) && overlaps_at_call(id, &live[id.0], from)
                        || record_list_locals.values().any(|origins|
                            origins.len() > 1 && origins.contains(&Source::FreshCall(id)))
                        || !bounded_record_capacity(function, from, id, capacity)
                            .is_some_and(|(_, appends)| appends.is_empty())
                    {
                        plan.shared_targets.insert(target);
                    } else {
                        plan.list_stack_call_slots.insert(id, capacity);
                        plan.record_slice_call_slots.insert(id);
                        stack_budget -= 24 + capacity * 8;
                    }
                    plan.list_buffer_owners.insert(owner);
                } else {
                    if !grows
                        && !returns_list
                        && let Some(capacity) = earlier[target].memory.list_out_stack_capacity
                        && 24 + capacity * 8 <= stack_budget
                        && (!downstream(function, id).contains(&id)
                            || !overlaps_at_call(id, &live[id.0], from))
                    {
                        plan.list_stack_call_slots.insert(id, capacity);
                        stack_budget -= 24 + capacity * 8;
                        continue;
                    }
                    plan.list_buffer_owners.insert(owner);
                }
            }
        }
        if field_shared || already_shared || record_mode == Some(Mode::Shared) && !plan.managed_stack_lists.contains_key(&id) {
            plan.shared_slots.insert(owner);
        }
        if downstream(function, id).contains(&id) {
            if overlaps_at_call(id, &live[id.0], from) && !plan.shared_slots.contains(&owner) {
                if let Some(target) = call {
                    plan.shared_targets.insert(target);
                } else {
                    plan.shared_slots.insert(owner);
                }
            }
            plan.recycled.insert(owner);
        }
        plan.owner_slots.insert(owner);
        plan.list_owners.insert(owner);
    }
    if returns_list {
        if plan.field_containers.contains(&function.result) {
            plan.result = ReturnAbi::SharedHeap;
            return Ok(());
        }
        let mut returned = Sources::new();
        for &id in reachable {
            if let Some(Term::Return(value)) = function.blocks[id.0].end.as_ref() {
                if from.values[value.0].is_empty() {
                    return Err(unsupported(Span(0), "list return has no verified origin"));
                }
                returned.extend(&from.values[value.0]);
            }
        }
        plan.result = if returned.is_empty() {
            if shared_result { ReturnAbi::SharedHeap } else { ReturnAbi::OwnedHeap }
        } else if let Some(Source::Argument(index)) = returned.first().copied()
            && returned.len() == 1
        {
            ReturnAbi::BorrowedFromArg(index)
        } else if returned.iter().all(|source| {
                matches!(source, Source::FreshCall(site)
                if plan.list_owners.contains(&OwnerSlot::Returned(*site)))
            })
        {
            let caller_slot = if function.result != Ty::List(ListElement::Str)
                && record_lists::list_class(&function.result).is_none() && !shared_result && returned.len() == 1 {
                match returned.first() {
                    Some(Source::FreshCall(id))
                        if !plan.recycled.contains(&OwnerSlot::Returned(*id))
                            && matches!(
                                function.blocks[id.0].end,
                                Some(Term::Try {
                                    operation: Fallible::ListNew(..),
                                    ..
                                })
                            ) =>
                    {
                        Some(*id)
                    }
                    _ => None,
                }
            } else {
                None
            };
            let shared = shared_result || returned.iter().any(|source| {
                matches!(source, Source::FreshCall(site)
                    if plan.shared_slots.contains(&OwnerSlot::Returned(*site)) || plan.list_call_slots.contains(site))
            });
            let shared_slice = if !shared_result && returned.len() == 1
                && plan.record_list_mode(&function.result) == Some(Mode::Shared)
                && let Some(Source::FreshCall(site)) = returned.first()
                && let Some(capacity) = record_slice_return_capacity(function, *site)
            {
                Some((*site, capacity))
            } else { None };
            if let Some((site, capacity)) = shared_slice {
                plan.list_out = Some(site);
                plan.list_out_stack_capacity = Some(capacity);
                plan.list_buffer_owners.insert(OwnerSlot::Returned(site));
                plan.shared_slots.remove(&OwnerSlot::Returned(site));
                ReturnAbi::CallerSlot
            } else if let Some(site) = caller_slot {
                plan.list_out = Some(site);
                if !grows
                    && let Some(Term::Try {
                        operation: Fallible::ListNew(_, values),
                        ..
                    }) = &function.blocks[site.0].end
                    && !values.is_empty()
                    && values.len() <= 64
                {
                    plan.list_out_stack_capacity = Some(values.len());
                }
                plan.list_buffer_owners.insert(OwnerSlot::Returned(site));
                ReturnAbi::CallerSlot
            } else if shared {
                for source in &returned {
                    let Source::FreshCall(site) = source else {
                        unreachable!()
                    };
                    let owner = OwnerSlot::Returned(*site);
                    if let Some(target) = call_owners.get(site)
                        && !plan.shared_slots.contains(&owner)
                    {
                        plan.shared_targets.insert(*target);
                    }
                    plan.shared_slots.insert(owner);
                }
                ReturnAbi::SharedHeap
            } else {
                ReturnAbi::OwnedHeap
            }
        } else {
            return Err(unsupported(
                Span(0),
                "list return must be fresh or borrow from exactly one input",
            ));
        };
    }
    Ok(())
}
