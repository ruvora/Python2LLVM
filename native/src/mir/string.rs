//! String representation analysis runs on verified control flow before MIR is frozen.
use super::*;

pub(crate) const INDEX_STEP: usize = 64;
pub(crate) const RECORD_HASH_MIN_BYTES: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UnitWidth {
    One = 1,
    Two = 2,
    Four = 4,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Representation {
    Ascii,
    Fixed(UnitWidth),
    Utf8,
    Indexed,
    Carrier,
}

impl Representation {
    pub fn kind(self) -> Option<i64> {
        match self {
            Self::Ascii => Some(9),
            Self::Fixed(width) => Some(width as i64),
            Self::Utf8 => Some(16),
            Self::Indexed => Some(17),
            Self::Carrier => None,
        }
    }

    pub fn fixed(self) -> bool {
        matches!(self, Self::Ascii | Self::Fixed(_))
    }

    pub fn utf8_bytes(self) -> bool {
        matches!(self, Self::Ascii | Self::Utf8)
    }
}

#[derive(Debug, Default)]
pub(crate) struct StringPlan {
    pub values: Vec<Representation>,
    pub params: Vec<Representation>,
    pub result: Option<Representation>,
    pub build_index: BTreeSet<BlockId>,
    pub concat_windows: BTreeMap<BlockId, ConcatWindow>,
    pub forwarded_windows: BTreeSet<BlockId>,
    pub sequential: BTreeSet<BlockId>,
    pub suffix_offsets: BTreeMap<BlockId, Vec<u16>>,
    pub literal_window_offsets: BTreeMap<BlockId, Vec<u16>>,
    pub scalar_indexes: BTreeSet<BlockId>,
    pub scalar_results: BTreeSet<ValueId>,
    pub scalar_matches: BTreeMap<ValueId, (ValueId, u32)>,
    pub small_concats: BTreeMap<BlockId, (usize, usize, usize)>,
    pub short_record_hash_keys: BTreeSet<ValueId>,
}

fn select_record_hash_bounds(unit: &mut [&mut Function], reachable: &[BTreeSet<BlockId>]) {
    if !unit.iter().any(|f| f.values.iter().any(|ty| matches!(ty,
        Ty::Dict(kind) if kind.string_key() && kind.pointer_value()))) {
        return;
    }
    const SHORT: u8 = 1;
    const UNKNOWN: u8 = 2;
    let mut results: Vec<(u8, memory::StringReturn)> = Vec::new();
    for (function, blocks) in unit.iter_mut().zip(reachable) {
        let mut values = vec![0; function.values.len()];
        let mut locals = vec![0; function.locals.len()];
        for (slot, ty) in locals.iter_mut().zip(&function.params) {
            if *ty == Ty::Str {
                *slot = UNKNOWN;
            }
        }
        let mut literals = BTreeMap::new();
        for &id in blocks {
            for (value, op) in &function.blocks[id.0].ops {
                if let Op::String(literal) = op {
                    // Hashing uses the actual carrier bytes. A fixed-width
                    // literal can also be emitted as UTF-8 at the key boundary.
                    let short = literal.bytes.len() < RECORD_HASH_MIN_BYTES
                        && (!matches!(literal.representation, Representation::Fixed(_))
                            || literal.canonical_utf8().len() < RECORD_HASH_MIN_BYTES);
                    literals.insert(*value, if short { SHORT } else { UNKNOWN });
                }
            }
        }
        loop {
            let mut changed = false;
            for &id in blocks {
                let block = &function.blocks[id.0];
                for (value, op) in &block.ops {
                    if let Op::Store(local, input) = op && function.locals[local.0] == Ty::Str {
                        changed |= merge(&mut locals[local.0], values[input.0]);
                    } else if function.values[value.0] == Ty::Str {
                        let fact = match op {
                            Op::String(_) => literals[value],
                            Op::Load(local) => locals[local.0],
                            _ => UNKNOWN,
                        };
                        changed |= merge(&mut values[value.0], fact);
                    }
                }
                match block.end.as_ref().unwrap() {
                    Term::Jump(edge) => changed |= join_edge(&mut values, function, edge),
                    Term::If(_, yes, no) => {
                        changed |= join_edge(&mut values, function, yes);
                        changed |= join_edge(&mut values, function, no);
                    }
                    Term::Try { operation, success, .. } => {
                        let returned = function.blocks[success.0].params[0];
                        if function.values[returned.0] == Ty::Str {
                            let fact = match operation {
                                Fallible::Call(target, args) => match results[*target] {
                                    (_, memory::StringReturn::BorrowedFromParam(index)) => values[args[index].0],
                                    (result, _) if result != 0 => result,
                                    _ => UNKNOWN,
                                },
                                _ => UNKNOWN,
                            };
                            changed |= merge(&mut values[returned.0], fact);
                        }
                    }
                    Term::Return(_) | Term::Throw { .. } | Term::Propagate { .. } => {}
                }
            }
            if !changed {
                break;
            }
        }
        let returned = blocks.iter().fold(0, |facts, id| match function.blocks[id.0].end {
            Some(Term::Return(value)) if function.result == Ty::Str => facts | values[value.0],
            _ => facts,
        });
        results.push((returned, function.memory.string_result));
        function.strings.short_record_hash_keys = values.into_iter().enumerate()
            .filter_map(|(index, facts)| (facts == SHORT).then_some(ValueId(index))).collect();
    }
}

fn small_concats(
    function: &Function,
    blocks: &BTreeSet<BlockId>,
) -> BTreeMap<BlockId, (usize, usize, usize)> {
    // These facts come from SSA definitions on successful edges. Mutable locals
    // and joins need an independent length proof before they can contribute.
    let mut lengths = BTreeMap::<ValueId, (usize, usize)>::new();
    let mut plans = BTreeMap::new();
    for &id in blocks {
        let block = &function.blocks[id.0];
        for (value, op) in &block.ops {
            if let Op::String(literal) = op
                && literal.representation != Representation::Indexed
            {
                lengths.insert(*value, (literal.length, literal.bytes.len()));
            }
        }
        let Some(Term::Try {
            operation, success, ..
        }) = &block.end
        else {
            continue;
        };
        let result = function.blocks[success.0].params[0];
        match operation {
            Fallible::StringIndex(source, _)
                if !function.memory.detached_strings.contains(&id)
                    && !function.strings.scalar_indexes.contains(&id) =>
            {
                let bytes = match function.strings.values[source.0] {
                    Representation::Ascii => 1,
                    Representation::Fixed(width) => width as usize,
                    _ => continue,
                };
                lengths.insert(result, (1, bytes));
            }
            Fallible::StringConcat(a, b)
                if !function.strings.build_index.contains(&id)
                    && !function.strings.concat_windows.contains_key(&id) =>
            {
                let left = function.strings.values[a.0];
                let right = function.strings.values[b.0];
                if !((left.utf8_bytes() && right.utf8_bytes()) || (left.fixed() && left == right)) {
                    continue;
                }
                let (Some(&(an, ab)), Some(&(bn, bb))) = (lengths.get(a), lengths.get(b)) else {
                    continue;
                };
                let Some(bytes @ 1..=32) = ab.checked_add(bb) else {
                    continue;
                };
                let points = an + bn;
                lengths.insert(result, (points, bytes));
                plans.insert(id, (ab, bb, points));
            }
            _ => {}
        }
    }
    plans
}

fn singleton(literal: &StringLiteral) -> Option<u32> {
    if literal.length != 1 {
        return None;
    }
    match literal.representation {
        Representation::Fixed(_) => {
            let mut bytes = [0; 4];
            bytes[..literal.bytes.len()].copy_from_slice(&literal.bytes);
            Some(u32::from_le_bytes(bytes))
        }
        _ => std::str::from_utf8(&literal.bytes)
            .ok()?
            .chars()
            .next()
            .map(u32::from),
    }
}

fn scalar_matches(function: &mut Function, reachable: &BTreeSet<BlockId>) {
    let mut uses = vec![0usize; function.values.len()];
    let mut defs = BTreeMap::new();
    let mut bindings = BTreeMap::<LocalId, Option<ValueId>>::new();
    let mut add = |value: ValueId| uses[value.0] += 1;
    for &id in reachable {
        let block = &function.blocks[id.0];
        for (value, op) in &block.ops {
            defs.insert(*value, op);
            match op {
                Op::Store(local, value) => {
                    add(*value);
                    bindings
                        .entry(*local)
                        .and_modify(|entry| *entry = None)
                        .or_insert(Some(*value));
                }
                Op::Field(value, _)
                | Op::StringFieldLength(value, _)
                | Op::Truth(value)
                | Op::Unary(_, value)
                | Op::StringLength(value)
                | Op::Extract(value, _) => add(*value),
                Op::StoreField(a, _, b)
                | Op::Binary(_, a, b)
                | Op::Identity(a, b, _)
                | Op::DictContains(a, b, _) => {
                    add(*a);
                    add(*b);
                }
                Op::Record(_, values) | Op::Aggregate(values) => {
                    values.iter().copied().for_each(&mut add)
                }
                _ => {}
            }
        }
        match block.end.as_ref().unwrap() {
            Term::Return(value) => add(*value),
            Term::Throw { message, .. } => {
                if let Some(value) = message { add(*value); }
            }
            Term::Propagate { .. } => {}
            Term::Jump(edge) => edge.args.iter().copied().for_each(&mut add),
            Term::If(condition, yes, no) => {
                add(*condition);
                yes.args.iter().chain(&no.args).copied().for_each(&mut add);
            }
            Term::Try { operation, .. } => match operation {
                Fallible::StringConcat(a, b)
                | Fallible::StringFieldWrite(a, _, b)
                | Fallible::StringIndex(a, b)
                | Fallible::Binary(_, a, b)
                | Fallible::IntDivide(a, b, _) => {
                    add(*a);
                    add(*b);
                }
                Fallible::StringSlice(a, b, c, _) => {
                    add(*a);
                    add(*b);
                    add(*c);
                }
                Fallible::Negate(value) | Fallible::Print(value) | Fallible::Bridge(value, _)
                | Fallible::StringFieldRead(value, _) => {
                    add(*value)
                }
                Fallible::Record(_, values) | Fallible::Call(_, values) => {
                    values.iter().copied().for_each(&mut add)
                }
                Fallible::DictRead(_, key)
                | Fallible::DictSet(_, key, _)
                | Fallible::DictDelete(_, key) => add(*key),
                Fallible::DictNew(_, pairs) => {
                    pairs.iter().for_each(|(key, _)| add(*key));
                }
                _ => {}
            },
        }
    }
    let mut indexes = BTreeSet::new();
    let mut results = BTreeSet::new();
    let mut matches = BTreeMap::new();
    for &id in reachable {
        let Some(Term::Try {
            operation: Fallible::StringIndex(source, index),
            success,
            ..
        }) = &function.blocks[id.0].end
        else {
            continue;
        };
        let checked = &function.blocks[success.0];
        let scalar = checked.params[0];
        if uses[scalar.0] != 1
            || matches!(defs.get(index), Some(Op::Const(_)))
            || function.strings.values[source.0].fixed()
            || function.strings.sequential.contains(&id)
            || function.memory.detached_strings.contains(&id)
        {
            continue;
        }
        for (comparison, op) in &checked.ops {
            let Op::Binary(Binary::Eq | Binary::Ne, left, right) = op else {
                continue;
            };
            let other = if *left == scalar {
                *right
            } else if *right == scalar {
                *left
            } else {
                continue;
            };
            let Some(mut definition) = defs.get(&other) else {
                continue;
            };
            if let Op::Load(local) = definition
                && local.0 >= function.params.len()
                && let Some(Some(value)) = bindings.get(local)
                && let Some(root) = defs.get(value)
            {
                definition = root;
            }
            if let Op::String(literal) = definition
                && let Some(point) = singleton(literal)
            {
                indexes.insert(id);
                results.insert(scalar);
                matches.insert(*comparison, (scalar, point));
            }
        }
    }
    function.strings.scalar_indexes = indexes;
    function.strings.scalar_results = results;
    function.strings.scalar_matches = matches;
}

fn short_suffix_tables(
    function: &Function,
    reachable: &BTreeSet<BlockId>,
    full_window: bool,
) -> BTreeMap<BlockId, Vec<u16>> {
    let mut bindings = BTreeMap::<LocalId, Option<ValueId>>::new();
    let mut defs = BTreeMap::new();
    let mut remainders = BTreeMap::new();
    for &id in reachable {
        let block = &function.blocks[id.0];
        for (value, op) in &block.ops {
            defs.insert(*value, op);
            if let Op::Store(local, input) = op {
                bindings
                    .entry(*local)
                    .and_modify(|previous| *previous = None)
                    .or_insert(Some(*input));
            }
        }
        if let Some(Term::Try {
            operation: Fallible::Binary(Binary::Modulo, _, divisor),
            success,
            ..
        }) = &block.end
        {
            remainders.insert(function.blocks[success.0].params[0], *divisor);
        }
    }
    reachable
        .iter()
        .filter_map(|&id| {
            let Term::Try {
                operation: Fallible::StringSlice(source, lower, upper, 1),
                ..
            } = function.blocks[id.0].end.as_ref()?
            else {
                return None;
            };
            let limit = if full_window {
                // Both clamped bounds can use the complete short literal table.
                65
            } else {
                match defs.get(upper)? {
                    Op::StringLength(full) if full == source => {}
                    Op::Const(Constant::Int(i64::MAX)) => {}
                    _ => return None,
                }
                let Op::Const(Constant::Int(divisor)) = defs.get(remainders.get(lower)?)? else {
                    return None;
                };
                if !(1..=64).contains(divisor) {
                    return None;
                }
                *divisor as usize
            };
            let mut root = *source;
            let mut visited = BTreeSet::new();
            let literal = loop {
                if !visited.insert(root) {
                    return None;
                }
                match defs.get(&root)? {
                    Op::String(literal) => break literal,
                    Op::Load(local) if local.0 >= function.params.len() => {
                        root = (*bindings.get(local)?)?
                    }
                    _ => return None,
                }
            };
            if literal.representation != Representation::Utf8
                || (full_window && literal.length > 64)
            {
                return None;
            }
            let text = std::str::from_utf8(&literal.bytes).ok()?;
            let offsets = text
                .char_indices()
                .map(|(byte, _)| byte)
                .chain(std::iter::once(text.len()))
                .take(limit)
                .map(|byte| byte as u16)
                .collect();
            Some((id, offsets))
        })
        .collect()
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ConcatWindow {
    pub slice: BlockId,
    pub lower: i64,
    pub upper: i64,
    pub site: Span,
}

/// Both allocations stay checked in order. Only a single detached slice can
/// observe the result, so the temporary concat never needs its whole payload.
pub(super) fn concat_window(function: &Function, id: BlockId) -> Option<ConcatWindow> {
    let Term::Try {
        operation: Fallible::StringConcat(..),
        success,
        ..
    } = function.blocks[id.0].end.as_ref()?
    else {
        return None;
    };
    let block = &function.blocks[success.0];
    let Term::Try {
        operation: Fallible::StringSlice(value, low, high, 1),
        success: observed,
        span,
    } = block.end.as_ref()?
    else {
        return None;
    };
    let [
        (.., Op::Store(local, original)),
        (loaded, Op::Load(from)),
        (lower, Op::Const(Constant::Int(start))),
        (upper, Op::Const(Constant::Int(stop))),
    ] = block.ops.as_slice()
    else {
        return None;
    };
    let observed = &function.blocks[observed.0];
    let payload_allocation_site = match observed.end.as_ref() {
        Some(Term::Try { operation: Fallible::DictSet(_, _, item), span, .. })
            if observed.params.first() == Some(item) => *span,
        _ => *span,
    };
    (local == from
        && original == &block.params[0]
        && loaded == value
        && lower == low
        && upper == high
        && *start >= 0
        && *stop >= *start
        && *stop <= 256)
        .then_some(ConcatWindow {
            slice: *success,
            lower: *start,
            upper: *stop,
            site: payload_allocation_site,
        })
}

#[derive(Debug)]
pub(crate) struct StringLiteral {
    pub bytes: Vec<u8>,
    pub length: usize,
    pub representation: Representation,
    pub offsets: Vec<u64>,
}

fn smallest_width(text: &str) -> UnitWidth {
    match text.chars().max().map_or(0, u32::from) {
        0..=0xff => UnitWidth::One,
        0x100..=0xffff => UnitWidth::Two,
        _ => UnitWidth::Four,
    }
}

fn units(text: &str, width: UnitWidth) -> Vec<u8> {
    text.chars()
        .flat_map(|char| {
            u32::from(char)
                .to_le_bytes()
                .into_iter()
                .take(width as usize)
        })
        .collect()
}

impl StringLiteral {
    pub(crate) fn canonical_utf8(&self) -> Vec<u8> {
        if let Representation::Fixed(width) = self.representation {
            self.bytes
                .chunks_exact(width as usize)
                .flat_map(|unit| {
                    let mut bytes = [0; 4];
                    bytes[..unit.len()].copy_from_slice(unit);
                    let point =
                        char::from_u32(u32::from_le_bytes(bytes)).expect("verified literal");
                    let mut utf8 = [0; 4];
                    let len = point.encode_utf8(&mut utf8).len();
                    utf8.into_iter().take(len)
                })
                .collect()
        } else {
            self.bytes.clone()
        }
    }
    pub fn new(text: &str) -> Self {
        let length = text.chars().count();
        let width = smallest_width(text);
        let representation = if text.is_ascii() {
            Representation::Ascii
        } else if length
            .checked_mul(width as usize)
            .is_some_and(|bytes| bytes <= text.len())
        {
            Representation::Fixed(width)
        } else {
            Representation::Utf8
        };
        let bytes = if let Representation::Fixed(width) = representation {
            units(text, width)
        } else {
            text.as_bytes().to_vec()
        };
        Self {
            bytes,
            length,
            representation,
            offsets: vec![],
        }
    }

    fn prepare_random_access(&mut self) {
        if self.representation != Representation::Utf8 {
            return;
        }
        let text = std::str::from_utf8(&self.bytes).expect("verified literal");
        if self.length <= 512 {
            let width = smallest_width(text);
            self.bytes = units(text, width);
            self.representation = Representation::Fixed(width);
        } else {
            self.offsets = text
                .char_indices()
                .step_by(INDEX_STEP)
                .map(|(byte, _)| byte as u64)
                .collect();
            self.representation = Representation::Indexed;
        }
    }

    pub fn verified(&self) -> bool {
        if self.bytes.len() > isize::MAX as usize {
            return false;
        }
        match self.representation {
            Representation::Ascii => {
                self.offsets.is_empty() && self.bytes.len() == self.length && self.bytes.is_ascii()
            }
            Representation::Fixed(width) => {
                let width = width as usize;
                self.offsets.is_empty()
                    && self.length.checked_mul(width) == Some(self.bytes.len())
                    && self.bytes.chunks_exact(width).all(|unit| {
                        let mut bytes = [0; 4];
                        bytes[..width].copy_from_slice(unit);
                        char::from_u32(u32::from_le_bytes(bytes)).is_some()
                    })
            }
            Representation::Utf8 | Representation::Indexed => std::str::from_utf8(&self.bytes)
                .is_ok_and(|text| {
                    text.chars().count() == self.length
                        && if self.representation == Representation::Indexed {
                            text.char_indices()
                                .step_by(INDEX_STEP)
                                .map(|(byte, _)| byte as u64)
                                .eq(self.offsets.iter().copied())
                        } else {
                            self.offsets.is_empty()
                        }
                }),
            Representation::Carrier => false,
        }
    }
}

#[derive(Clone, Copy)]
enum Source {
    Literal(ValueId),
    Concat(BlockId),
}

// Follow a single root through simple local bindings and slices. A rebinding,
// an argument, or an owned return from another function ends this proof.
fn find_demand(
    function: &Function,
    reachable: &BTreeSet<BlockId>,
) -> (BTreeSet<ValueId>, BTreeSet<BlockId>, BTreeSet<BlockId>) {
    let mut bindings = BTreeMap::<LocalId, Option<ValueId>>::new();
    let mut loads = BTreeMap::new();
    let mut constants = BTreeSet::new();
    let mut sources = BTreeMap::new();
    let mut views = BTreeMap::new();
    for &id in reachable {
        let block = &function.blocks[id.0];
        for (value, op) in &block.ops {
            match op {
                Op::String(_) => {
                    sources.insert(*value, Source::Literal(*value));
                }
                Op::Load(local) => {
                    loads.insert(*value, *local);
                }
                Op::Store(local, value) => {
                    bindings
                        .entry(*local)
                        .and_modify(|slot| *slot = None)
                        .or_insert(Some(*value));
                }
                Op::Const(Constant::Int(_)) => {
                    constants.insert(*value);
                }
                _ => {}
            }
        }
        if let Some(Term::Try {
            operation, success, ..
        }) = &block.end
        {
            let result = function.blocks[success.0].params[0];
            match operation {
                Fallible::StringConcat(..) => {
                    sources.insert(result, Source::Concat(id));
                }
                Fallible::StringSlice(source, ..) => {
                    views.insert(result, *source);
                }
                _ => {}
            }
        }
    }
    let mut literals = BTreeSet::new();
    let mut concats = BTreeSet::new();
    let mut sequential = BTreeSet::new();
    if function.loop_latches.is_empty() {
        return (literals, concats, sequential);
    }
    let cursors: BTreeSet<_> = function
        .loop_latches
        .values()
        .filter_map(|header| function.blocks[header.0].params.first())
        .copied()
        .collect();
    let mut repeats = BTreeMap::new();
    for &id in reachable {
        let Some(Term::Try {
            operation: Fallible::StringIndex(source, index),
            ..
        }) = &function.blocks[id.0].end
        else {
            continue;
        };
        if constants.contains(index) || !memory::downstream(function, id).contains(&id) {
            continue;
        }
        let mut visited = BTreeSet::new();
        let mut value = *source;
        let ordered = loads
            .get(index)
            .and_then(|local| bindings.get(local))
            .and_then(|value| *value)
            .is_some_and(|value| cursors.contains(&value));
        let mut same_view = true;
        while visited.insert(value) {
            if let Some(origin) = sources.get(&value) {
                match origin {
                    Source::Literal(literal) => {
                        if ordered && same_view {
                            sequential.insert(id);
                        } else if !ordered {
                            literals.insert(*literal);
                        }
                    }
                    Source::Concat(site)
                        if !*repeats.entry(*site).or_insert_with(|| {
                            memory::downstream(function, *site).contains(site)
                        }) =>
                    {
                        if ordered && same_view {
                            sequential.insert(id);
                        } else if !ordered {
                            concats.insert(*site);
                        }
                    }
                    _ => {}
                }
                break;
            }
            if let Some(root) = views.get(&value) {
                same_view = false;
                value = *root;
            } else if let Some(local) = loads.get(&value)
                && local.0 >= function.params.len()
                && let Some(Some(root)) = bindings.get(local)
            {
                value = *root;
            } else {
                break;
            }
        }
    }
    (literals, concats, sequential)
}

const KINDS: [Representation; 6] = [
    Representation::Ascii,
    Representation::Fixed(UnitWidth::One),
    Representation::Fixed(UnitWidth::Two),
    Representation::Fixed(UnitWidth::Four),
    Representation::Utf8,
    Representation::Indexed,
];

fn bit(rep: Representation) -> u8 {
    1 << KINDS
        .iter()
        .position(|&candidate| rep == candidate)
        .expect("concrete representation")
}

fn members(mask: u8) -> impl Iterator<Item = Representation> {
    KINDS
        .into_iter()
        .enumerate()
        .filter_map(move |(i, rep)| (mask & (1 << i) != 0).then_some(rep))
}

fn exact(mask: u8) -> Representation {
    if mask.count_ones() == 1 {
        members(mask).next().unwrap()
    } else {
        Representation::Carrier
    }
}

fn concat(a: u8, b: u8, indexed: bool) -> u8 {
    let mut result = 0;
    for a in members(a) {
        for b in members(b) {
            result |= if a == Representation::Ascii && b == a {
                bit(a)
            } else if indexed {
                bit(Representation::Utf8) | bit(Representation::Indexed)
            } else if a == b && a.fixed() {
                bit(a)
            } else {
                bit(Representation::Utf8)
            };
        }
    }
    result
}

fn merge(target: &mut u8, incoming: u8) -> bool {
    let before = *target;
    *target |= incoming;
    *target != before
}

#[derive(Debug)]
struct Flow {
    values: Vec<u8>,
    locals: Vec<u8>,
    result: u8,
}

fn join_edge(values: &mut [u8], function: &Function, edge: &Edge) -> bool {
    let mut changed = false;
    for (&input, &param) in edge.args.iter().zip(&function.blocks[edge.target.0].params) {
        let incoming = values[input.0];
        changed |= merge(&mut values[param.0], incoming);
    }
    changed
}

pub(super) fn select_representations(
    functions: &mut [Function],
    entry: &mut Function,
    reachable: &[BTreeSet<BlockId>],
) -> Result<(), Diagnostic> {
    let mut unit: Vec<_> = functions.iter_mut().chain(std::iter::once(entry)).collect();
    let mut flow = Vec::with_capacity(unit.len());
    for (function, blocks) in unit.iter_mut().zip(reachable) {
        let (literals, build_index, sequential) = find_demand(function, blocks);
        function.strings.sequential = sequential;
        function.strings.build_index = build_index;
        function.strings.concat_windows = blocks
            .iter()
            .filter_map(|&id| {
                (!function.strings.build_index.contains(&id))
                    .then(|| concat_window(function, id))
                    .flatten()
                    .filter(|window| function.memory.detached_strings.contains(&window.slice))
                    .map(|prefix| (id, prefix))
            })
            .collect();
        function.strings.forwarded_windows = function
            .strings
            .concat_windows
            .values()
            .map(|window| window.slice)
            .collect();
        for block in &mut function.blocks {
            for (value, op) in &mut block.ops {
                if let Op::String(literal) = op {
                    if literals.contains(value) {
                        literal.prepare_random_access();
                    }
                    if !literal.verified() {
                        return Err(Diagnostic::new(
                            "E1610 InvalidMir",
                            Span(0),
                            "invalid prepared string storage",
                        ));
                    }
                }
            }
        }
        function.strings.suffix_offsets = short_suffix_tables(function, blocks, false);
        if function.values.contains(&Ty::Dict(DictValue::StrStr)) {
            function.strings.literal_window_offsets = short_suffix_tables(function, blocks, true);
        }
        flow.push(Flow {
            values: vec![0; function.values.len()],
            locals: vec![0; function.locals.len()],
            result: 0,
        });
    }
    // Locals join all reaching representations conservatively, including aliases
    // across branches. Every iteration only adds a bit to a finite set.
    let mut changed = true;
    while changed {
        changed = false;
        for (id, (function, blocks)) in unit.iter().zip(reachable).enumerate() {
            let (earlier, current) = flow.split_at_mut(id);
            let here = &mut current[0];
            for &block_id in blocks {
                let block = &function.blocks[block_id.0];
                for (value, op) in &block.ops {
                    match op {
                        Op::String(literal) => {
                            changed |= merge(&mut here.values[value.0], bit(literal.representation))
                        }
                        Op::Store(local, value) => {
                            changed |= merge(&mut here.locals[local.0], here.values[value.0])
                        }
                        Op::Load(local) => {
                            changed |= merge(&mut here.values[value.0], here.locals[local.0])
                        }
                        _ => {}
                    }
                }
                match block.end.as_ref().unwrap() {
                    Term::Jump(edge) => changed |= join_edge(&mut here.values, function, edge),
                    Term::If(_, yes, no) => {
                        changed |= join_edge(&mut here.values, function, yes);
                        changed |= join_edge(&mut here.values, function, no);
                    }
                    Term::Return(value) => changed |= merge(&mut here.result, here.values[value.0]),
                    Term::Throw { .. } | Term::Propagate { .. } => {}
                    Term::Try {
                        operation, success, ..
                    } => {
                        let incoming = match operation {
                            Fallible::Call(target, args) => {
                                let callee = &mut earlier[*target];
                                for (index, arg) in args.iter().enumerate() {
                                    changed |= merge(&mut callee.locals[index], here.values[arg.0]);
                                }
                                callee.result
                            }
                            Fallible::StringIndex(source, _)
                            | Fallible::StringSlice(source, ..) => {
                                let mut shapes = here.values[source.0];
                                if function.memory.detached_strings.contains(&block_id)
                                    && shapes & bit(Representation::Indexed) != 0
                                {
                                    shapes = (shapes & !bit(Representation::Indexed))
                                        | bit(Representation::Utf8);
                                }
                                shapes
                            }
                            Fallible::StringConcat(a, b) => concat(
                                here.values[a.0],
                                here.values[b.0],
                                function.strings.build_index.contains(&block_id),
                            ),
                            Fallible::DictStringKey(..) => {
                                bit(Representation::Utf8)
                                    | bit(Representation::Fixed(UnitWidth::One))
                                    | bit(Representation::Fixed(UnitWidth::Two))
                                    | bit(Representation::Fixed(UnitWidth::Four))
                            }
                            Fallible::OptionalGet(..) | Fallible::StringFieldRead(..)
                            | Fallible::DictRead(..) | Fallible::DictReadRefPresent(..)
                            | Fallible::ListRead(..) | Fallible::ListPop(..) | Fallible::ListPopLast(..)
                                if function.values[function.blocks[success.0].params[0].0] == Ty::Str =>
                            {
                                bit(Representation::Ascii)
                                    | bit(Representation::Utf8)
                                    | bit(Representation::Indexed)
                                    | bit(Representation::Fixed(UnitWidth::One))
                                    | bit(Representation::Fixed(UnitWidth::Two))
                                    | bit(Representation::Fixed(UnitWidth::Four))
                            }
                            _ => 0,
                        };
                        changed |= merge(
                            &mut here.values[function.blocks[success.0].params[0].0],
                            incoming,
                        );
                    }
                }
            }
        }
    }
    select_record_hash_bounds(&mut unit, reachable);
    for ((function, flow), blocks) in unit.into_iter().zip(flow).zip(reachable) {
        function.strings.params = flow
            .locals
            .iter()
            .take(function.params.len())
            .copied()
            .map(exact)
            .collect();
        function.strings.result = (function.result == Ty::Str).then(|| exact(flow.result));
        function.strings.values = flow.values.into_iter().map(exact).collect();
        scalar_matches(function, blocks);
        function.strings.small_concats = small_concats(function, blocks);
        for (i, ty) in function.values.iter().enumerate() {
            if *ty == Ty::Str {
                function.physical[i] = if function.strings.scalar_results.contains(&ValueId(i)) {
                    PhysicalType::StringCodePoint
                } else {
                    match function.strings.values[i] {
                        Representation::Indexed => PhysicalType::RootedString,
                        Representation::Carrier => PhysicalType::StringCarrier,
                        _ => PhysicalType::DirectString,
                    }
                };
            }
        }
    }
    Ok(())
}
