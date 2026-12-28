//! Representation proofs for reference elements at list creation and call boundaries.
use super::*;

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
#[repr(u8)]
pub(crate) enum RefListLayout {
    #[default]
    Wide,
    Static,
    Whole,
    Range,
    Packed,
}

impl RefListLayout {
    pub fn stride(self) -> i64 {
        match self {
            Self::Static | Self::Whole => 8,
            Self::Range => 16,
            Self::Packed => 24,
            Self::Wide => 40,
        }
    }

    pub fn needs_runtime(self) -> bool {
        self != Self::Static
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Wide => "Wide40",
            Self::Static => "Static8",
            Self::Whole => "Whole8",
            Self::Range => "Range16",
            Self::Packed => "Packed24",
        }
    }
}

const LIST: Ty = Ty::List(ListElement::Str);
const LITERAL: u8 = 1;
const SHARED: u8 = 2;
const RANGE: u8 = 4;
const OTHER: u8 = 8;
const PACKED_MAX: u64 = (1 << 29) - 1;
// A direct UTF-8 root may need a scan to reconstruct both byte boundaries.
const SMALL_RANGE_ROOT: u64 = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct StringFact {
    forms: u8,
    extent: u64,
    exact: Option<(usize, usize)>,
}

impl StringFact {
    const UNKNOWN: Self = Self { forms: OTHER, extent: u64::MAX, exact: None };

    fn join(self, other: Self) -> Self {
        Self {
            forms: self.forms | other.forms,
            extent: self.extent.max(other.extent),
            exact: if self.exact == other.exact { self.exact } else { None },
        }
    }
}

#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct FunctionLayouts {
    pub values: Vec<RefListLayout>,
    pub locals: Vec<RefListLayout>,
    pub result: RefListLayout,
    pub field_list: RefListLayout,
    pub literal_views: BTreeSet<ValueId>,
    pub literal_locals: BTreeSet<LocalId>,
    pub small_concats: BTreeMap<BlockId, (usize, usize, usize)>,
    pub small_static_reserve: BTreeSet<BlockId>,
}

struct StringFlow {
    values: Vec<Option<StringFact>>,
    locals: Vec<Option<StringFact>>,
    result: Option<StringFact>,
}

fn add(target: &mut Option<StringFact>, incoming: Option<StringFact>) -> bool {
    let Some(incoming) = incoming else {
        return false;
    };
    let merged = target.map_or(incoming, |current| current.join(incoming));
    let changed = *target != Some(merged);
    *target = Some(merged);
    changed
}

fn edges(term: &Term) -> impl Iterator<Item = &Edge> {
    match term {
        Term::Jump(target) => [Some(target), None],
        Term::If(_, yes, no) => [Some(yes), Some(no)],
        _ => [None, None],
    }
    .into_iter()
    .flatten()
}

fn concat_extent(
    function: &Function,
    block: BlockId,
    left: ValueId,
    right: ValueId,
    a: StringFact,
    b: StringFact,
) -> Option<(usize, usize, usize)> {
    if function.strings.build_index.contains(&block)
        || function.strings.concat_windows.contains_key(&block)
    {
        return None;
    }
    let left = function.strings.values[left.0];
    let right = function.strings.values[right.0];
    if !((left.utf8_bytes() && right.utf8_bytes()) || (left.fixed() && left == right)) {
        return None;
    }
    let ((an, ab), (bn, bb)) = a.exact.zip(b.exact)?;
    (1..=32).contains(&ab.checked_add(bb)?).then(|| (ab, bb, an + bn))
}

fn string_facts(
    functions: &[&Function],
    reachable: &[BTreeSet<BlockId>],
    live: &BTreeSet<usize>,
    groups: &[Vec<usize>],
    contents: &mut [Option<StringFact>],
    field_lists: bool,
) -> Vec<StringFlow> {
    let mut flow: Vec<_> = functions.iter().map(|function| StringFlow {
        values: vec![None; function.values.len()],
        locals: vec![None; function.locals.len()],
        result: None,
    }).collect();
    // Extents only increase. A bounded pass protects compile time on cyclic
    // concatenations, with an unknown proof on exhaustion.
    for _ in 0..128 {
        let mut changed = false;
        for &index in live {
            let function = functions[index];
            let (earlier, current) = flow.split_at_mut(index);
            let here = &mut current[0];
            for &id in &reachable[index] {
                let block = &function.blocks[id.0];
                for (value, op) in &block.ops {
                    if function.values[value.0] == Ty::Str {
                        let incoming = match op {
                            Op::String(literal) => Some(StringFact {
                                forms: LITERAL,
                                extent: literal.bytes.len() as u64,
                                exact: (literal.representation != string::Representation::Indexed)
                                    .then_some((literal.length, literal.bytes.len())),
                            }),
                            Op::Load(local) => here.locals[local.0],
                            _ => Some(StringFact::UNKNOWN),
                        };
                        changed |= add(&mut here.values[value.0], incoming);
                    }
                    if let Op::Store(local, value) = op
                        && function.locals[local.0] == Ty::Str
                    {
                        changed |= add(&mut here.locals[local.0], here.values[value.0]);
                    }
                }
                let term = block.end.as_ref().unwrap();
                for edge in edges(term) {
                    for (&param, &arg) in function.blocks[edge.target.0].params.iter().zip(&edge.args) {
                        let incoming = here.values[arg.0];
                        changed |= add(&mut here.values[param.0], incoming);
                    }
                }
                match term {
                    Term::Return(value) => changed |= add(&mut here.result, here.values[value.0]),
                    Term::Try { operation, success, .. } => {
                        let output = function.blocks[success.0].params[0];
                        let stores = match operation {
                            Fallible::ListNew(ListElement::Str, items) => Some((output, items.as_slice())),
                            Fallible::ListWrite(list, _, item) | Fallible::ListAppend(list, item)
                                if function.values[list.0] == LIST => Some((*list, std::slice::from_ref(item))),
                            _ => None,
                        };
                        if let Some((list, items)) = stores {
                            for item in items {
                                changed |= add(&mut contents[groups[index][list.0]], here.values[item.0]);
                            }
                        }
                        let incoming = if let Fallible::Call(callee, args) = operation {
                            let callee = &mut earlier[*callee];
                            for (param, &arg) in args.iter().enumerate() {
                                changed |= add(&mut callee.locals[param], here.values[arg.0]);
                            }
                            callee.result
                        } else if function.values[output.0] == Ty::Str {
                            match operation {
                                Fallible::StringConcat(left, right) => here.values[left.0]
                                    .zip(here.values[right.0])
                                    .map(|(a, b)| StringFact {
                                        forms: if function.memory.shared_element_concats.contains(&id)
                                            && !function.strings.concat_windows.contains_key(&id)
                                        { SHARED } else { OTHER },
                                        // Every code point needs at most four bytes,
                                        // independent of the output encoding selected.
                                        extent: a.extent.saturating_add(b.extent).saturating_mul(4),
                                        exact: concat_extent(function, id, *left, *right, a, b)
                                            .map(|(ab, bb, points)| (points, ab + bb)),
                                    }),
                                Fallible::StringSlice(input, ..) | Fallible::StringIndex(input, _) => {
                                    here.values[input.0].map(|input| StringFact {
                                        forms: if input.forms & !(SHARED | RANGE) == 0
                                            && !function.memory.detached_strings.contains(&id)
                                            && !function.strings.suffix_offsets.contains_key(&id)
                                            && !function.strings.scalar_indexes.contains(&id)
                                        { RANGE } else { OTHER },
                                        extent: input.extent,
                                        exact: None,
                                    })
                                }
                                Fallible::ListRead(list, _)
                                | Fallible::ListPop(list, _)
                                | Fallible::ListPopLast(list) => {
                                    // A field can alias a different representative list.
                                    // A value written back from a read is conservatively unknown.
                                    if field_lists { Some(StringFact::UNKNOWN) }
                                    else { contents[groups[index][list.0]] }
                                }
                                _ => Some(StringFact::UNKNOWN),
                            }
                        } else {
                            None
                        };
                        changed |= add(&mut here.values[output.0], incoming);
                    }
                    _ => {}
                }
            }
        }
        if !changed {
            return flow;
        }
    }
    for item in &mut flow {
        item.values.fill(Some(StringFact::UNKNOWN));
        item.locals.fill(Some(StringFact::UNKNOWN));
    }
    contents.fill(Some(StringFact::UNKNOWN));
    flow
}

struct Nodes {
    base: usize,
    values: usize,
    locals: usize,
}

impl Nodes {
    fn value(&self, value: ValueId) -> usize { self.base + value.0 }
    fn local(&self, local: LocalId) -> usize { self.base + self.values + local.0 }
    fn result(&self) -> usize { self.base + self.values + self.locals }
}

struct Groups(Vec<usize>);

impl Groups {
    fn root(&mut self, mut id: usize) -> usize {
        while self.0[id] != id {
            self.0[id] = self.0[self.0[id]];
            id = self.0[id];
        }
        id
    }

    fn connect(&mut self, first: usize, second: usize) {
        let first = self.root(first);
        let second = self.root(second);
        self.0[first.max(second)] = first.min(second);
    }
}

pub(super) fn select(
    functions: &[Function],
    entry: &Function,
    reachable: &[BTreeSet<BlockId>],
    live: &BTreeSet<usize>,
    static_inputs: &[BTreeSet<ValueId>],
    external_functions: &[usize],
) -> (Vec<FunctionLayouts>, bool, bool) {
    let functions: Vec<_> = functions.iter().chain(std::iter::once(entry)).collect();
    let mut output: Vec<_> = functions.iter().map(|_| FunctionLayouts::default()).collect();
    let has_lists = live.iter().any(|&index| functions[index].values.contains(&LIST));
    let has_dicts = live.iter().any(|&index| functions[index].values.contains(&Ty::Dict(DictValue::StrStr)));
    // Field aliases share a storage ABI across the entire native module.
    let field_lists = entry.memory.field_containers.contains(&LIST);
    let field_dicts = entry.memory.field_containers.contains(&Ty::Dict(DictValue::StrStr));
    if !has_lists && !has_dicts {
        return (output, false, false);
    }
    let mut next = 0;
    let nodes: Vec<_> = functions.iter().map(|function| {
        let row = Nodes { base: next, values: function.values.len(), locals: function.locals.len() };
        next = row.result() + 1;
        row
    }).collect();
    let mut groups = Groups((0..next).collect());
    for &index in live {
        let function = functions[index];
        let node = &nodes[index];
        for &id in &reachable[index] {
            let block = &function.blocks[id.0];
            for (value, op) in &block.ops {
                match op {
                    Op::Load(local) if function.values[value.0] == LIST => {
                        groups.connect(node.value(*value), node.local(*local));
                    }
                    Op::Store(local, source) if function.locals[local.0] == LIST => {
                        groups.connect(node.local(*local), node.value(*source));
                    }
                    _ => {}
                }
            }
            let term = block.end.as_ref().unwrap();
            for edge in edges(term) {
                for (&param, &arg) in function.blocks[edge.target.0].params.iter().zip(&edge.args) {
                    if function.values[arg.0] == LIST {
                        groups.connect(node.value(param), node.value(arg));
                    }
                }
            }
            match term {
                Term::Return(value) if function.result == LIST => {
                    groups.connect(node.result(), node.value(*value));
                }
                Term::Try { operation, success, .. } => {
                    let result = function.blocks[success.0].params[0];
                    match operation {
                        Fallible::Call(callee, args) => {
                            let target = &nodes[*callee];
                            for (param, &arg) in args.iter().enumerate() {
                                if function.values[arg.0] == LIST {
                                    groups.connect(node.value(arg), target.local(LocalId(param)));
                                }
                            }
                            if function.values[result.0] == LIST {
                                groups.connect(node.value(result), target.result());
                            }
                        }
                        Fallible::ListSlice(list, ..) if function.values[result.0] == LIST => {
                            groups.connect(node.value(result), node.value(*list));
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }
    let mut contents = vec![None::<StringFact>; next];
    for &index in external_functions {
        for (parameter, ty) in functions[index].params.iter().enumerate() {
            if *ty == LIST {
                let group = groups.root(nodes[index].local(LocalId(parameter)));
                contents[group] = Some(StringFact::UNKNOWN);
            }
        }
    }
    let value_groups: Vec<Vec<_>> = nodes.iter().map(|node| {
        (0..node.values).map(|index| groups.root(node.value(ValueId(index)))).collect()
    }).collect();
    let mut facts = string_facts(&functions, reachable, live, &value_groups, &mut contents, field_lists);
    let mut stack = BTreeSet::new();
    let mut growing = BTreeSet::new();
    let mut incomplete = false;
    for &index in live {
        let function = functions[index];
        let node = &nodes[index];
        for &id in &reachable[index] {
            let Some(Term::Try { operation, success, .. }) = &function.blocks[id.0].end else {
                continue;
            };
            let list = match operation {
                Fallible::ListNew(ListElement::Str, items) => {
                    let list = function.blocks[success.0].params[0];
                    incomplete |= items.iter().any(|item| facts[index].values[item.0].is_none());
                    list
                }
                Fallible::ListAppend(list, item) | Fallible::ListWrite(list, _, item)
                    if function.values[list.0] == LIST => {
                    incomplete |= facts[index].values[item.0].is_none();
                        *list
                    }
                Fallible::ListSlice(list, ..) if function.values[list.0] == LIST => *list,
                _ => continue,
            };
            let group = groups.root(node.value(list));
            if matches!(operation, Fallible::ListAppend(..)) {
                growing.insert(group);
            }
            if function.memory.stack_lists.contains_key(&id) {
                stack.insert(group);
            }
        }
    }
    if incomplete {
        // A missing input could contribute through a subsequent list read.
        // Do not preserve a narrower proof from only the other incoming edges.
        contents.fill(Some(StringFact::UNKNOWN));
        for flow in &mut facts {
            flow.values.fill(Some(StringFact::UNKNOWN));
            flow.locals.fill(Some(StringFact::UNKNOWN));
        }
    }
    let field_layout = if field_lists && stack.is_empty() && external_functions.is_empty()
        && contents.iter().flatten().all(|fact| fact.extent <= PACKED_MAX)
    {
        RefListLayout::Packed
    } else {
        RefListLayout::Wide
    };
    for function in &mut output {
        function.field_list = field_layout;
    }
    let layout = |group| match contents[group] {
        _ if field_lists => field_layout,
        None | Some(StringFact { forms: LITERAL, .. }) => RefListLayout::Static,
        _ if stack.contains(&group) => RefListLayout::Wide,
        Some(fact) if fact.forms & !(LITERAL | SHARED) == 0 => RefListLayout::Whole,
        Some(fact) if fact.forms & !(SHARED | RANGE) == 0 && fact.extent <= SMALL_RANGE_ROOT => {
            RefListLayout::Range
        }
        Some(fact) if fact.extent <= PACKED_MAX => RefListLayout::Packed,
        _ => RefListLayout::Wide,
    };
    for &index in live.iter().filter(|_| has_lists) {
        let node = &nodes[index];
        let function = functions[index];
        output[index].values = function.values.iter().enumerate().map(|(id, ty)| {
            if *ty == LIST { layout(groups.root(node.value(ValueId(id)))) } else { RefListLayout::Wide }
        }).collect();
        output[index].locals = function.locals.iter().enumerate().map(|(id, ty)| {
            if *ty == LIST { layout(groups.root(node.local(LocalId(id)))) } else { RefListLayout::Wide }
        }).collect();
        if function.result == LIST {
            output[index].result = layout(groups.root(node.result()));
        }
        output[index].literal_views = facts[index].values.iter().enumerate().filter_map(|(id, fact)| {
            fact.is_some_and(|fact| fact.forms == LITERAL).then_some(ValueId(id))
        }).collect();
        output[index].literal_locals = facts[index].locals.iter().enumerate().filter_map(|(id, fact)| {
            fact.is_some_and(|fact| fact.forms == LITERAL).then_some(LocalId(id))
        }).collect();
        output[index].small_static_reserve = reachable[index].iter().filter_map(|&block| {
            let Some(Term::Try { operation: Fallible::ListNew(ListElement::Str, items), success, .. }) =
                &function.blocks[block.0].end else { return None; };
            let list = function.blocks[success.0].params[0];
            let group = value_groups[index][list.0];
            ((1..4).contains(&items.len()) && layout(group) == RefListLayout::Static
                && growing.contains(&group)).then_some(block)
        }).collect();
        output[index].small_concats = reachable[index].iter().filter_map(|&block| {
            let Some(Term::Try { operation: Fallible::StringConcat(a, b), .. }) =
                &function.blocks[block.0].end else {
                    return None;
                };
            let sizes = concat_extent(function, block, *a, *b,
                facts[index].values[a.0]?, facts[index].values[b.0]?)?;
            Some((block, sizes))
        }).collect();
    }
    // Reference dictionaries in one native module share a storage ABI. Prove
    // every reachable write before selecting the narrow row for that module.
    // The byte extent bounds the point count, byte count after acquisition,
    // and any point offset into an indexed root. All native view tags fit 5 bits.
    let mut packed_dict_values = has_dicts && !field_dicts;
    let mut static_dict_values = has_dicts && !field_dicts;
    if has_dicts {
        // Entry has no incoming dictionaries, and every live call is verified
        // within this program. Cover every value write, including through aliases.
        for &index in live {
            let function = functions[index];
            let mut observe_write = |item: ValueId| {
                packed_dict_values &= facts[index].values[item.0]
                    .is_some_and(|fact| fact.extent <= PACKED_MAX);
                static_dict_values &= function.memory.static_dict_keys.contains(&item)
                    || static_inputs[index].contains(&item);
            };
            for &id in &reachable[index] {
                let Some(Term::Try { operation, .. }) = &function.blocks[id.0].end else {
                    continue;
                };
                match operation {
                    Fallible::DictNew(DictValue::StrStr, pairs) => {
                        for &(_, item) in pairs {
                            observe_write(item);
                        }
                    }
                    Fallible::DictSet(dict, _, item) | Fallible::DictReplacePresent(dict, _, item, _)
                        if function.values[dict.0] == Ty::Dict(DictValue::StrStr) => observe_write(*item),
                    _ => {}
                }
            }
        }
    }
    (output, packed_dict_values, static_dict_values)
}

pub(super) fn boundaries_agree(
    functions: &[Function],
    entry: &Function,
    reachable: &[BTreeSet<BlockId>],
    live: &BTreeSet<usize>,
    layouts: &[FunctionLayouts],
) -> bool {
    let field_layout = layouts[functions.len()].field_list;
    for &index in live {
        let function = functions.get(index).unwrap_or(entry);
        let current = &layouts[index];
        let value = |id: ValueId| current.values[id.0];
        if entry.memory.field_containers.contains(&LIST)
            && (function.values.contains(&LIST) || function.locals.contains(&LIST) || function.result == LIST)
            && (function.values.len() != current.values.len() || function.locals.len() != current.locals.len()
                || current.field_list != field_layout
                || function.values.iter().zip(&current.values).any(|(ty, layout)| *ty == LIST && *layout != field_layout)
                || function.locals.iter().zip(&current.locals).any(|(ty, layout)| *ty == LIST && *layout != field_layout)
                || function.result == LIST && current.result != field_layout)
        {
            return false;
        }
        for &id in &reachable[index] {
            let block = &function.blocks[id.0];
            for (output, op) in &block.ops {
                let (local, item) = match op {
                    Op::Load(local) => (*local, *output),
                    Op::Store(local, item) => (*local, *item),
                    _ => continue,
                };
                if function.locals[local.0] == LIST && current.locals[local.0] != value(item) {
                    return false;
                }
            }
            let term = block.end.as_ref().unwrap();
            for edge in edges(term) {
                for (&param, &arg) in function.blocks[edge.target.0].params.iter().zip(&edge.args) {
                    if function.values[arg.0] == LIST && value(param) != value(arg) {
                        return false;
                    }
                }
            }
            match term {
                Term::Return(item) if function.result == LIST && current.result != value(*item) => {
                    return false;
                }
                Term::Try { operation, success, .. } => {
                    let result = function.blocks[success.0].params[0];
                    match operation {
                        Fallible::Call(callee, args) => {
                            let target = &layouts[*callee];
                            if args.iter().enumerate().any(|(param, &arg)| {
                                function.values[arg.0] == LIST && value(arg) != target.locals[param]
                            }) || (function.values[result.0] == LIST && value(result) != target.result) {
                                return false;
                            }
                        }
                        Fallible::ListSlice(list, ..)
                            if function.values[result.0] == LIST && value(result) != value(*list) =>
                        {
                            return false;
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }
    true
}
