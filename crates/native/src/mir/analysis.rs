//! Range facts are discovered on the original checked CFG and replayed before use.
use super::*;
use std::collections::VecDeque;

mod effects;
pub(super) use effects::{EffectSummary, summarize_effects};

const WIDEN_AFTER: usize = 4;
const BLOCK_BUDGET: usize = 50_000;
const FUNCTION_BUDGET: usize = 4_096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Range {
    lo: i64,
    hi: i64,
}

impl Range {
    const TOP: Self = Self {
        lo: i64::MIN,
        hi: i64::MAX,
    };

    fn exact(n: i64) -> Self {
        Self { lo: n, hi: n }
    }

    fn contains(self, inner: Self) -> bool {
        self.lo <= inner.lo && inner.hi <= self.hi
    }

    fn excludes(self, value: i64) -> bool {
        value < self.lo || value > self.hi
    }

    fn join(self, other: Self, widen: bool) -> Self {
        Self {
            lo: if widen && other.lo < self.lo {
                i64::MIN
            } else {
                self.lo.min(other.lo)
            },
            hi: if widen && other.hi > self.hi {
                i64::MAX
            } else {
                self.hi.max(other.hi)
            },
        }
    }

    fn restrict(self, lo: i128, hi: i128) -> Option<Self> {
        let lo = lo.max(i128::from(self.lo));
        let hi = hi.min(i128::from(self.hi));
        (lo <= hi).then(|| Self {
            lo: lo as i64,
            hi: hi as i64,
        })
    }

    fn without(self, n: i64) -> Option<Self> {
        match (self.lo == n, self.hi == n) {
            (true, _) => self.restrict(i128::from(n) + 1, i128::MAX),
            (_, true) => self.restrict(i128::MIN, i128::from(n) - 1),
            _ => Some(self),
        }
    }

    fn arithmetic(self, op: Binary, other: Self) -> (i128, i128) {
        let (a, b) = (i128::from(self.lo), i128::from(self.hi));
        let (c, d) = (i128::from(other.lo), i128::from(other.hi));
        match op {
            Binary::Add => (a + c, b + d),
            Binary::Sub => (a - d, b - c),
            Binary::Mul => {
                let values = [a * c, a * d, b * c, b * d];
                (*values.iter().min().unwrap(), *values.iter().max().unwrap())
            }
            _ => unreachable!("integer range operation"),
        }
    }

    fn fits(bounds: (i128, i128)) -> bool {
        bounds.0 >= i128::from(i64::MIN) && bounds.1 <= i128::from(i64::MAX)
    }
}

#[derive(Clone, PartialEq, Eq)]
struct State {
    values: Vec<Range>,
    slots: Vec<Range>,
    loads: Vec<Option<LocalId>>,
}

impl State {
    fn entry(function: &Function, args: &[Range]) -> Self {
        let mut slots = vec![Range::TOP; function.locals.len()];
        slots[..args.len()].copy_from_slice(args);
        Self {
            values: vec![Range::TOP; function.values.len()],
            slots,
            loads: vec![None; function.values.len()],
        }
    }

    fn join(&mut self, incoming: &Self, widen: Option<&LoopWidening>) -> bool {
        let mut changed = merge_selected(&mut self.values, &incoming.values, |id| {
            widen.is_some_and(|loop_| loop_.params.contains(&ValueId(id)))
        });
        changed |= merge_selected(&mut self.slots, &incoming.slots, |id| {
            widen.is_some_and(|loop_| loop_.writes.contains(&LocalId(id)))
        });
        for (old, new) in self.loads.iter_mut().zip(&incoming.loads) {
            if old.is_some() && old != new {
                *old = None;
                changed = true;
            }
        }
        changed
    }

    fn contains(&self, state: &Self) -> bool {
        self.values
            .iter()
            .zip(&state.values)
            .chain(self.slots.iter().zip(&state.slots))
            .all(|(old, incoming)| old.contains(*incoming))
            && self
                .loads
                .iter()
                .zip(&state.loads)
                .all(|(old, incoming)| old.is_none() || old == incoming)
    }

    fn narrow(&mut self, id: ValueId, range: Range) -> bool {
        let Some(value) = self.values[id.0].restrict(range.lo.into(), range.hi.into()) else {
            return false;
        };
        self.values[id.0] = value;
        if let Some(local) = self.loads[id.0] {
            let Some(current) = self.slots[local.0].restrict(range.lo.into(), range.hi.into())
            else {
                return false;
            };
            self.slots[local.0] = current;
            for (value, slot) in self.values.iter_mut().zip(&self.loads) {
                if *slot == Some(local) {
                    let Some(refined) = value.restrict(current.lo.into(), current.hi.into()) else {
                        return false;
                    };
                    *value = refined;
                }
            }
        }
        true
    }

    fn execute(&mut self, block: &Block, dict_range: Option<Range>) {
        // Some backedges visit the same static instructions for a new instance.
        for (id, op) in &block.ops {
            self.loads[id.0] = None;
            self.values[id.0] = match op {
                Op::Const(Constant::Int(n)) => Range::exact(*n),
                Op::Load(slot) => {
                    self.loads[id.0] = Some(*slot);
                    self.slots[slot.0]
                }
                Op::Store(slot, value) => {
                    self.slots[slot.0] = self.values[value.0];
                    for origin in &mut self.loads {
                        if *origin == Some(*slot) {
                            *origin = None;
                        }
                    }
                    self.loads[value.0] = Some(*slot);
                    Range::TOP
                }
                Op::DictReadPresent(..) => dict_range.unwrap_or(Range::TOP),
                _ => Range::TOP,
            };
        }
    }
}

fn merge_ranges(into: &mut [Range], from: &[Range], widen: bool) -> bool {
    merge_selected(into, from, |_| widen)
}

fn merge_selected(into: &mut [Range], from: &[Range], widen: impl Fn(usize) -> bool) -> bool {
    let mut changed = false;
    for (id, (current, next)) in into.iter_mut().zip(from).enumerate() {
        let merged = current.join(*next, widen(id));
        changed |= *current != merged;
        *current = merged;
    }
    changed
}

#[derive(Clone, Copy)]
enum Condition {
    Unknown,
    Constant(bool),
    Compare(Binary, ValueId, ValueId),
    Copy(ValueId, bool),
}

struct Cfg<'a> {
    function: &'a Function,
    conditions: Vec<Condition>,
    loops: BTreeMap<BlockId, LoopWidening>,
    dict_range: Option<Range>,
}

struct LoopWidening {
    params: BTreeSet<ValueId>,
    writes: BTreeSet<LocalId>,
}

fn loop_widening(function: &Function) -> BTreeMap<BlockId, LoopWidening> {
    if function.loop_latches.is_empty() {
        return BTreeMap::new();
    }
    let mut incoming = vec![vec![]; function.blocks.len()];
    for (source, block) in function.blocks.iter().enumerate() {
        let targets = match block.end.as_ref().unwrap() {
            Term::Jump(edge) => vec![edge.target],
            Term::If(_, a, b) => vec![a.target, b.target],
            Term::Try { success, .. } => vec![*success],
            Term::Return(_) | Term::Throw { .. } | Term::Propagate { .. } => vec![],
        };
        for target in targets {
            incoming[target.0].push(BlockId(source));
        }
        if let Some(target) = function.failure_targets.get(&BlockId(source)) {
            incoming[target.0].push(BlockId(source));
        }
    }
    let mut loops = BTreeMap::new();
    for (&latch, &header) in &function.loop_latches {
        let item = loops.entry(header).or_insert_with(|| LoopWidening {
            params: function.blocks[header.0].params.iter().copied().collect(),
            writes: BTreeSet::new(),
        });
        let mut work = vec![latch];
        let mut visited = BTreeSet::from([header]);
        let stores = |block: BlockId| {
            function.blocks[block.0].ops.iter().filter_map(|(_, op)| {
                if let Op::Store(local, _) = op {
                    Some(*local)
                } else {
                    None
                }
            })
        };
        item.writes.extend(stores(header));
        while let Some(block) = work.pop() {
            if visited.insert(block) {
                item.writes.extend(stores(block));
                work.extend(&incoming[block.0]);
            }
        }
    }
    loops
}

impl<'a> Cfg<'a> {
    fn new(function: &'a Function) -> Self {
        let mut conditions = vec![Condition::Unknown; function.values.len()];
        for (id, op) in function.blocks.iter().flat_map(|block| &block.ops) {
            conditions[id.0] = match op {
                Op::Const(Constant::Bool(value)) => Condition::Constant(*value),
                Op::Truth(value) if function.values[value.0] == Ty::Bool => {
                    Condition::Copy(*value, false)
                }
                Op::Unary(Unary::Not, value) if function.values[value.0] == Ty::Bool => {
                    Condition::Copy(*value, true)
                }
                Op::Binary(op, a, b)
                    if op.comparison()
                        && function.values[a.0] == Ty::Int
                        && function.values[b.0] == Ty::Int =>
                {
                    Condition::Compare(*op, *a, *b)
                }
                _ => Condition::Unknown,
            };
        }
        Self {
            function,
            conditions,
            loops: loop_widening(function),
            dict_range: None,
        }
    }

    fn refine(&self, mut condition: ValueId, mut yes: bool, state: &mut State) -> bool {
        // Copy chains follow verified dominating SSA definitions.
        loop {
            match self.conditions[condition.0] {
                Condition::Unknown => return true,
                Condition::Constant(value) => return value == yes,
                Condition::Copy(value, invert) => {
                    condition = value;
                    yes ^= invert;
                }
                Condition::Compare(op, a, b) => {
                    let op = if yes {
                        op
                    } else {
                        match op {
                            Binary::Eq => Binary::Ne,
                            Binary::Ne => Binary::Eq,
                            Binary::Lt => Binary::Ge,
                            Binary::Le => Binary::Gt,
                            Binary::Gt => Binary::Le,
                            Binary::Ge => Binary::Lt,
                            _ => unreachable!("comparison"),
                        }
                    };
                    return Self::compare(op, a, b, state);
                }
            }
        }
    }

    fn compare(op: Binary, a: ValueId, b: ValueId, state: &mut State) -> bool {
        if a == b {
            return matches!(op, Binary::Eq | Binary::Le | Binary::Ge);
        }
        let (x, y) = (state.values[a.0], state.values[b.0]);
        let (left, right) = match op {
            Binary::Eq => (
                x.restrict(y.lo.into(), y.hi.into()),
                y.restrict(x.lo.into(), x.hi.into()),
            ),
            Binary::Ne => (
                if y.lo == y.hi {
                    x.without(y.lo)
                } else {
                    Some(x)
                },
                if x.lo == x.hi {
                    y.without(x.lo)
                } else {
                    Some(y)
                },
            ),
            Binary::Gt => return Self::compare(Binary::Lt, b, a, state),
            Binary::Ge => return Self::compare(Binary::Le, b, a, state),
            Binary::Lt | Binary::Le => {
                let strict = i128::from(op == Binary::Lt);
                (
                    x.restrict(i128::MIN, i128::from(y.hi) - strict),
                    y.restrict(i128::from(x.lo) + strict, i128::MAX),
                )
            }
            _ => unreachable!("comparison"),
        };
        left.zip(right)
            .is_some_and(|(x, y)| state.narrow(a, x) && state.narrow(b, y))
    }

    fn edge(&self, edge: &Edge, mut state: State) -> (BlockId, State) {
        let args = edge
            .args
            .iter()
            .map(|id| state.values[id.0])
            .collect::<Vec<_>>();
        for (param, value) in self.function.blocks[edge.target.0].params.iter().zip(args) {
            state.values[param.0] = value;
            state.loads[param.0] = None;
        }
        (edge.target, state)
    }

    fn exit(&self, block: BlockId, state: State, returns: &[Option<Range>]) -> Exit {
        let mut result = Exit::default();
        if let Some(&target) = self.function.failure_targets.get(&block) {
            let mut failure = state.clone();
            for value in &self.function.blocks[target.0].params {
                failure.values[value.0] = Range::TOP;
                failure.loads[value.0] = None;
            }
            result.edges.push((target, failure));
        }
        match self.function.blocks[block.0].end.as_ref().unwrap() {
            Term::Jump(edge) => result.edges.push(self.edge(edge, state)),
            Term::If(condition, a, b) => {
                for (yes, edge) in [(true, a), (false, b)] {
                    let mut branch = state.clone();
                    if self.refine(*condition, yes, &mut branch) {
                        result.edges.push(self.edge(edge, branch));
                    }
                }
            }
            Term::Try {
                operation, success, ..
            } => {
                let range = if let Fallible::Call(callee, args) = operation {
                    result.call = Some((
                        *callee,
                        args.iter().map(|arg| state.values[arg.0]).collect(),
                    ));
                    returns[*callee]
                } else {
                    normal_result(operation, &state, self.dict_range)
                };
                if let Some(range) = range {
                    let mut state = state;
                    let value = self.function.blocks[success.0].params[0];
                    state.values[value.0] = range;
                    state.loads[value.0] = None;
                    result.edges.push((*success, state));
                }
            }
            Term::Return(value) => result.returned = Some(state.values[value.0]),
            Term::Throw { .. } | Term::Propagate { .. } => {}
        }
        result
    }
}

#[derive(Default)]
struct Exit {
    edges: Vec<(BlockId, State)>,
    call: Option<(usize, Vec<Range>)>,
    returned: Option<Range>,
}

fn bounds(op: &Fallible, state: &State) -> Option<(i128, i128)> {
    let value = |id: &ValueId| state.values[id.0];
    match op {
        Fallible::Binary(op @ (Binary::Add | Binary::Sub | Binary::Mul), a, b) => {
            Some(value(a).arithmetic(*op, value(b)))
        }
        Fallible::Negate(id) => Some(Range::exact(0).arithmetic(Binary::Sub, value(id))),
        _ => None,
    }
}

fn normal_result(operation: &Fallible, state: &State, dict_range: Option<Range>) -> Option<Range> {
    if let Some((lo, hi)) = bounds(operation, state) {
        return Range::TOP.restrict(lo, hi);
    }
    match operation {
        Fallible::Raise(_) => None,
        Fallible::Binary(Binary::FloorDivide | Binary::Modulo, _, b)
        | Fallible::IntDivide(_, b, _)
            if state.values[b.0] == Range::exact(0) =>
        {
            None
        }
        Fallible::DictRead(..) => Some(dict_range.unwrap_or(Range::TOP)),
        Fallible::Binary(Binary::Modulo, _, b)
            if dict_range.is_some() && state.values[b.0].lo > 0 =>
        {
            Range::TOP.restrict(0, i128::from(state.values[b.0].hi) - 1)
        }
        _ => Some(Range::TOP),
    }
}

fn join_optional(old: &mut Option<Range>, incoming: Range, widen: bool) -> bool {
    let merged = Some(old.map_or(incoming, |value| value.join(incoming, widen)));
    let changed = *old != merged;
    *old = merged;
    changed
}

fn enqueue<T: Copy + Into<usize>>(id: T, queued: &mut [bool], work: &mut VecDeque<T>) {
    let slot = &mut queued[id.into()];
    if !*slot {
        *slot = true;
        work.push_back(id);
    }
}

impl From<BlockId> for usize {
    fn from(id: BlockId) -> Self {
        id.0
    }
}

fn function_states(
    cfg: &Cfg<'_>,
    args: &[Range],
    summaries: &[Option<Range>],
    stats: &mut AnalysisStats,
) -> Option<Vec<Option<State>>> {
    let count = cfg.function.blocks.len();
    let mut states = vec![None; count];
    states[0] = Some(State::entry(cfg.function, args));
    let mut queued = vec![false; count];
    let mut work = VecDeque::new();
    let mut updates = vec![0; count];
    enqueue(BlockId(0), &mut queued, &mut work);
    while let Some(block) = work.pop_front() {
        queued[block.0] = false;
        stats.block_visits += 1;
        if stats.block_visits > BLOCK_BUDGET {
            return None;
        }
        let mut before = states[block.0].clone().unwrap();
        before.execute(&cfg.function.blocks[block.0], cfg.dict_range);
        for (next, incoming) in cfg.exit(block, before, summaries).edges {
            let widen = if cfg.function.loop_latches.get(&block) == Some(&next)
                && updates[next.0] >= WIDEN_AFTER
            {
                cfg.loops.get(&next)
            } else {
                None
            };
            let changed = if let Some(state) = &mut states[next.0] {
                state.join(&incoming, widen)
            } else {
                states[next.0] = Some(incoming);
                true
            };
            if changed {
                updates[next.0] += 1;
                stats.widenings += usize::from(widen.is_some());
                enqueue(next, &mut queued, &mut work);
            }
        }
    }
    Some(states)
}

struct Solution {
    entries: Vec<Option<Vec<Range>>>,
    returns: Vec<Option<Range>>,
    blocks: Vec<Vec<Option<State>>>,
}

fn solve(cfgs: &[Cfg<'_>], stats: &mut AnalysisStats) -> Option<Solution> {
    let count = cfgs.len();
    let root = count - 1;
    let mut result = Solution {
        entries: vec![None; count],
        returns: vec![None; count],
        blocks: vec![vec![]; count],
    };
    result.entries[root] = Some(vec![]);
    let mut callers = vec![BTreeSet::new(); count];
    let mut entry_updates = vec![0; count];
    let mut return_updates = vec![0; count];
    let mut queued = vec![false; count];
    let mut work = VecDeque::new();
    enqueue(root, &mut queued, &mut work);
    while let Some(index) = work.pop_front() {
        queued[index] = false;
        stats.function_visits += 1;
        if stats.function_visits > FUNCTION_BUDGET {
            return None;
        }
        let cfg = &cfgs[index];
        let states = function_states(
            cfg,
            result.entries[index].as_ref().unwrap(),
            &result.returns,
            stats,
        )?;
        let mut returned = None;
        for (id, start) in states.iter().enumerate() {
            let Some(mut before) = start.clone() else {
                continue;
            };
            before.execute(&cfg.function.blocks[id], cfg.dict_range);
            let exit = cfg.exit(BlockId(id), before, &result.returns);
            if let Some(value) = exit.returned {
                join_optional(&mut returned, value, false);
            }
            if let Some((target, args)) = exit.call {
                callers[target].insert(index);
                let widen = entry_updates[target] >= WIDEN_AFTER;
                let changed = if let Some(entry) = &mut result.entries[target] {
                    merge_ranges(entry, &args, widen)
                } else {
                    result.entries[target] = Some(args);
                    true
                };
                if changed {
                    entry_updates[target] += 1;
                    stats.widenings += usize::from(widen);
                    enqueue(target, &mut queued, &mut work);
                }
            }
        }
        let widen = return_updates[index] >= WIDEN_AFTER;
        if returned.is_some_and(|value| join_optional(&mut result.returns[index], value, widen)) {
            return_updates[index] += 1;
            stats.widenings += usize::from(widen);
            for &caller in &callers[index] {
                enqueue(caller, &mut queued, &mut work);
            }
        }
        result.blocks[index] = states;
    }
    Some(result)
}

fn proof_error(message: &str) -> Diagnostic {
    Diagnostic::new("E1610 InvalidMir", Span(0), message)
}

fn replay(cfgs: &[Cfg<'_>], solution: &Solution) -> Result<Vec<Vec<Option<State>>>, Diagnostic> {
    if solution.entries.last().and_then(Option::as_deref) != Some(&[]) {
        return Err(proof_error(
            "module entry cannot have a missing or narrowed context",
        ));
    }
    let mut verified = Vec::new();
    for (index, cfg) in cfgs.iter().enumerate() {
        let mut before_ops = vec![None; cfg.function.blocks.len()];
        if let Some(input) = &solution.entries[index] {
            let states = &solution.blocks[index];
            if !states[0]
                .as_ref()
                .is_some_and(|s| s.contains(&State::entry(cfg.function, input)))
            {
                return Err(proof_error(
                    "entry input range does not imply its invariant",
                ));
            }
            for (id, start) in states.iter().enumerate() {
                let Some(mut before) = start.clone() else {
                    continue;
                };
                before.execute(&cfg.function.blocks[id], cfg.dict_range);
                let exit = cfg.exit(BlockId(id), before.clone(), &solution.returns);
                for (block, edge) in exit.edges {
                    if !states[block.0].as_ref().is_some_and(|s| s.contains(&edge)) {
                        return Err(proof_error("incoming edge violates the range invariant"));
                    }
                }
                if let Some((callee, args)) = exit.call {
                    if !solution.entries[callee].as_ref().is_some_and(|expected| {
                        expected
                            .iter()
                            .zip(args)
                            .all(|(formal, actual)| formal.contains(actual))
                    }) {
                        return Err(proof_error(
                            "call does not establish the callee entry range",
                        ));
                    }
                }
                if let Some(value) = exit.returned {
                    if !solution.returns[index].is_some_and(|range| range.contains(value)) {
                        return Err(proof_error("return violates the function range summary"));
                    }
                }
                before_ops[id] = Some(before);
            }
        }
        verified.push(before_ops);
    }
    Ok(verified)
}

fn contains_dictionary(ty: &Ty) -> bool {
    match ty {
        Ty::Dict(_) => true,
        Ty::Tuple(items) => items.iter().any(contains_dictionary),
        Ty::Projection(fields) => fields.iter().any(|(_, item)| contains_dictionary(item)),
        _ => false,
    }
}

fn local_dict_range(function: &Function, states: &[Option<State>]) -> Option<Range> {
    // The first analysis treats every read as unconstrained. Only native integer
    // dictionaries created and modified entirely in this function qualify.
    if function.memory.field_containers.iter().any(contains_dictionary)
        || function.params.iter().any(contains_dictionary)
        || contains_dictionary(&function.result)
        || function.values.iter().any(|ty| matches!(ty, Ty::Dict(DictValue::Float | DictValue::StrFloat | DictValue::StrStr)))
        || !function.values.iter().any(|ty| matches!(ty, Ty::Dict(DictValue::Int | DictValue::StrInt)))
    {
        return None;
    }
    let mut range = None;
    for (block, pre) in function.blocks.iter().zip(states) {
        let Some(pre) = pre else { continue };
        for (_, op) in &block.ops {
            if let Op::DictWritePresent(_, _, value, _) = op {
                join_optional(&mut range, pre.values[value.0], false);
            }
        }
        if let Some(Term::Try {
            operation, success, ..
        }) = &block.end
        {
            match operation {
                Fallible::Call(_, args)
                    if args
                        .iter()
                        .any(|value| contains_dictionary(&function.values[value.0]))
                        || contains_dictionary(
                            &function.values[function.blocks[success.0].params[0].0],
                        ) =>
                {
                    return None;
                }
                Fallible::DictNew(_, entries) => {
                    for (_, value) in entries {
                        join_optional(&mut range, pre.values[value.0], false);
                    }
                }
                Fallible::DictSet(_, _, value) => {
                    join_optional(&mut range, pre.values[value.0], false);
                }
                _ => {}
            }
        }
    }
    range.filter(|range| *range != Range::TOP)
}

pub(super) fn analyze(
    functions: &mut [Function],
    entry: &mut Function,
    language: Language,
    structural: &[BTreeSet<BlockId>],
) -> Result<AnalysisStats, Diagnostic> {
    let mut stats = AnalysisStats::default();
    let mut cfgs = functions
        .iter()
        .chain(std::iter::once(&*entry))
        .map(Cfg::new)
        .collect::<Vec<_>>();
    let root = cfgs.len() - 1;
    let solution = solve(&cfgs, &mut stats);
    stats.budget_exhausted = solution.is_none();
    let mut checked = solution
        .as_ref()
        .map(|solution| replay(&cfgs, solution))
        .transpose()?;
    let mut has_local_ranges = false;
    if let Some(first) = &checked {
        for (cfg, states) in cfgs.iter_mut().zip(first) {
            cfg.dict_range = local_dict_range(cfg.function, states);
            has_local_ranges |= cfg.dict_range.is_some();
        }
    }
    if has_local_ranges {
        let mut extra = AnalysisStats::default();
        if let Some(solution) = solve(&cfgs, &mut extra) {
            checked = Some(replay(&cfgs, &solution)?);
        } else {
            stats.budget_exhausted = true;
            has_local_ranges = false;
        }
        stats.function_visits += extra.function_visits;
        stats.block_visits += extra.block_visits;
        stats.widenings += extra.widenings;
    }
    let dictionary_ranges = cfgs
        .iter()
        .map(|cfg| has_local_ranges && cfg.dict_range.is_some())
        .collect::<Vec<_>>();
    let mut active = BTreeSet::from([root]);
    let mut pending = vec![root];
    while let Some(index) = pending.pop() {
        for block in &structural[index] {
            if let Some(Term::Try {
                operation: Fallible::Call(target, _),
                ..
            }) = &cfgs[index].function.blocks[block.0].end
                && active.insert(*target)
            {
                pending.push(*target);
            }
        }
    }
    for (index, function) in functions
        .iter_mut()
        .chain(std::iter::once(entry))
        .enumerate()
    {
        function.facts.proven_overflow_checks.clear();
        function.facts.unsigned_remainders.clear();
        let record_list = function.values.iter().any(|ty| record_lists::list_class(ty).is_some());
        let mut literals = State::entry(function, &vec![Range::TOP; function.params.len()]);
        for (id, op) in function.blocks.iter().flat_map(|block| &block.ops) {
            if let Op::Const(Constant::Int(n)) = op {
                literals.values[id.0] = Range::exact(*n);
            }
        }
        for block in &structural[index] {
            let Some(Term::Try {
                operation, span, ..
            }) = &function.blocks[block.0].end
            else {
                continue;
            };
            let state = checked
                .as_ref()
                .and_then(|proofs| proofs[index][block.0].as_ref());
            let pre = state.unwrap_or(&literals);
            if (dictionary_ranges[index] || record_list)
                && state.is_some()
                && let Fallible::Binary(Binary::Modulo, a, b) = operation
                && pre.values[a.0].lo >= 0
                && pre.values[b.0].lo > 0
            {
                function.facts.unsigned_remainders.insert(*block);
            }
            let unreachable = checked.is_some() && state.is_none() && active.contains(&index);
            let arithmetic = bounds(operation, pre);
            let fit = arithmetic.is_some_and(Range::fits);
            let obligatory = match operation {
                Fallible::IntDivide(..) => true,
                Fallible::Binary(Binary::FloorDivide, ..) => language == Language::PythonSubset,
                _ => arithmetic.is_some() && language == Language::PythonSubset,
            };
            if obligatory {
                stats.range_obligations += 1;
                let safe = unreachable
                    || match operation {
                        Fallible::IntDivide(a, b, proof) => {
                            let limit = Range {
                                lo: -(1 << 53),
                                hi: 1 << 53,
                            };
                            proof.is_some()
                                || (limit.contains(pre.values[a.0])
                                    && limit.contains(pre.values[b.0]))
                        }
                        Fallible::Binary(Binary::FloorDivide, a, b) => {
                            pre.values[a.0].excludes(i64::MIN) || pre.values[b.0].excludes(-1)
                        }
                        _ => fit,
                    };
                if !safe {
                    return Err(Diagnostic::new(
                        "E1601 IntegerRangeUnproven",
                        *span,
                        "the integer operation's representation is not proved on every reachable path",
                    ));
                }
                stats.proved_obligations += 1;
            }
            if state.is_some() && fit {
                function.facts.proven_overflow_checks.insert(*block);
                stats.eliminated_overflow_checks += 1;
            }
        }
    }
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CompileOptions, analyze as parse};

    fn compile(source: &str) -> VerifiedMir {
        lower(
            parse(
                source,
                "ranges.py",
                CompileOptions {
                    language: Language::Native,
                    bridge_probe: false,
                },
            )
            .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn empty_intersection_and_signed_extremes() {
        assert_eq!(Range::exact(i64::MIN).without(i64::MIN), None);
        assert_eq!(Range::exact(i64::MAX).without(i64::MAX), None);
        assert!(!Range::fits(
            Range::exact(i64::MIN).arithmetic(Binary::Mul, Range::exact(-1))
        ));
        assert!(!Range::fits(
            Range::exact(i64::MAX).arithmetic(Binary::Add, Range::exact(1))
        ));
    }

    #[test]
    fn replay_rejects_an_invariant_that_omits_an_incoming_value() {
        let mir = compile("print(int(input()) + 1)\n");
        let cfgs = [Cfg::new(&mir.entry)];
        let mut solved = solve(&cfgs, &mut AnalysisStats::default()).unwrap();
        let argument = mir.entry.blocks[1].params[0];
        solved.blocks[0][1].as_mut().unwrap().values[argument.0] = Range::exact(0);
        assert!(
            replay(&cfgs, &solved)
                .err()
                .unwrap()
                .message
                .contains("incoming edge")
        );
    }

    #[test]
    fn success_payload_cannot_prove_its_own_overflow_guard() {
        let mir = compile("def add(i: int) -> int:\n    return i + 1\nprint(add(int(input())))\n");
        assert!(mir.functions[0].facts.proven_overflow_checks.is_empty());
        assert!(mir.functions[0].effects.may_fail);
    }

    #[test]
    fn alias_reports_keep_formal_parameters_conservative() {
        let mir = compile(
            "class C:\n    n: int\n    def __init__(self, n: int) -> None:\n        self.n = n\ndef write(a: C, b: C) -> None:\n    a.n = 1\n    b.n = 3\ndef forward(a: C, b: C) -> None:\n    write(a, b)\nx = C(0)\ny = C(0)\nwrite(x, x)\nforward(x, y)\n",
        );
        use effects::Alias::*;
        assert!(
            mir.functions[1]
                .effects
                .call_aliases
                .values()
                .any(|alias| *alias == MayAlias)
        );
        assert!(
            mir.entry
                .effects
                .call_aliases
                .values()
                .any(|alias| *alias == MustAlias)
        );
        assert!(
            mir.entry
                .effects
                .call_aliases
                .values()
                .any(|alias| *alias == NoAlias)
        );
        assert_eq!(mir.functions[1].effects.record_writes.len(), 2);
        assert!(!mir.functions[1].effects.may_fail);
    }
}
