//! Domain-specific regular-expression plan. No Python source/AST/bytecode execution.
use super::unicode_data as unicode;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Malformed {
        offset: usize,
        message: &'static str,
    },
    Unsupported {
        offset: usize,
        feature: &'static str,
    },
    ResourceLimit(&'static str),
}
type Result<T> = std::result::Result<T, Error>;
fn bad(offset: usize, message: &'static str) -> Error {
    Error::Malformed { offset, message }
}
fn unsupported(offset: usize, feature: &'static str) -> Error {
    Error::Unsupported { offset, feature }
}

#[derive(Clone, Copy, Debug)]
enum Fold {
    Exact,
    Ascii,
    Unicode,
}
impl Fold {
    fn lower(self, cp: u32) -> u32 {
        match self {
            Self::Exact => cp,
            Self::Ascii => {
                if (65..=90).contains(&cp) {
                    cp + 32
                } else {
                    cp
                }
            }
            Self::Unicode => unicode::map(unicode::LOWER, cp),
        }
    }
}
#[derive(Clone, Debug)]
enum SetAtom {
    Literal(u32),
    Range(u32, u32),
    UnicodeRange(u32, u32),
    Category(u32),
    Bitmap([u32; 8]),
    BigBitmap { mapping: Vec<u8>, blocks: Vec<u32> },
}
#[derive(Clone, Debug)]
enum Character {
    Literal {
        cp: u32,
        negated: bool,
        fold: Fold,
    },
    Any(bool),
    Set {
        atoms: Vec<SetAtom>,
        negated: bool,
        fold: Fold,
    },
}
fn category(kind: u32, cp: u32) -> bool {
    let base = kind & !1;
    let yes = match base {
        0 => (48..=57).contains(&cp),
        2 => matches!(cp, 9..=13 | 32),
        4 => {
            (48..=57).contains(&cp)
                || (65..=90).contains(&cp)
                || (97..=122).contains(&cp)
                || cp == 95
        }
        6 => cp == 10,
        10 => unicode::member(unicode::DECIMAL, cp),
        12 => unicode::member(unicode::SPACE, cp),
        14 => unicode::member(unicode::WORD, cp),
        16 => matches!(cp,10..=13|28..=30|0x85|0x2028|0x2029),
        _ => unreachable!("validated category"),
    };
    yes ^ (kind & 1 != 0)
}
impl Character {
    fn matches(&self, cp: u32) -> bool {
        match self {
            Self::Literal {
                cp: literal,
                negated,
                fold,
            } => (fold.lower(cp) == *literal) ^ negated,
            Self::Any(dotall) => *dotall || cp != 10,
            Self::Set {
                atoms,
                negated,
                fold,
            } => {
                let cp = fold.lower(cp);
                let yes = atoms.iter().any(|atom| match atom {
                    SetAtom::Literal(value) => cp == *value,
                    SetAtom::Range(start, end) => (*start..=*end).contains(&cp),
                    SetAtom::UnicodeRange(start, end) => {
                        (*start..=*end).contains(&cp)
                            || (*start..=*end).contains(&unicode::map(unicode::UPPER, cp))
                    }
                    SetAtom::Category(kind) => category(*kind, cp),
                    SetAtom::Bitmap(bits) => {
                        cp < 256 && (bits[cp as usize / 32] & (1 << (cp % 32))) != 0
                    }
                    SetAtom::BigBitmap { mapping, blocks } => {
                        cp < 65536 && {
                            let block = mapping[cp as usize >> 8] as usize;
                            blocks[block * 8 + ((cp as usize & 255) / 32)] & (1 << (cp % 32)) != 0
                        }
                    }
                });
                yes ^ negated
            }
        }
    }
}
#[derive(Clone, Debug)]
enum Node {
    Character(Character),
    Anchor(u32),
    Mark(usize),
    Branch(Vec<Vec<Node>>),
    Repeat {
        min: u32,
        max: u32,
        greedy: bool,
        body: Vec<Node>,
    },
    Assert {
        negative: bool,
        behind: usize,
        body: Vec<Node>,
    },
    Fail,
}
struct Parser<'a> {
    code: &'a [u32],
    groups: usize,
}
impl<'a> Parser<'a> {
    fn word(&self, pc: usize) -> Result<u32> {
        self.code
            .get(pc)
            .copied()
            .ok_or_else(|| bad(pc, "truncated instruction"))
    }
    fn target(&self, argument: usize, end: usize) -> Result<usize> {
        let target = argument
            .checked_add(self.word(argument)? as usize)
            .ok_or_else(|| bad(argument, "jump overflow"))?;
        if target > end || target <= argument {
            return Err(bad(argument, "invalid jump destination"));
        }
        Ok(target)
    }
    fn charset(&self, start: usize, end: usize) -> Result<(Vec<SetAtom>, bool)> {
        let mut pc = start;
        let mut atoms = vec![];
        let mut negated = false;
        while pc < end {
            let at = pc;
            let op = self.word(pc)?;
            pc += 1;
            match op {
                0 => {
                    if pc != end {
                        return Err(bad(at, "charset has trailing words"));
                    }
                    return Ok((atoms, negated));
                }
                21 => {
                    if at != start {
                        return Err(bad(at, "misplaced charset negation"));
                    }
                    negated = true;
                }
                16 => {
                    atoms.push(SetAtom::Literal(self.word(pc)?));
                    pc += 1;
                }
                22 | 42 => {
                    let a = self.word(pc)?;
                    let b = self.word(pc + 1)?;
                    if a > b {
                        return Err(bad(at, "reversed character range"));
                    }
                    atoms.push(if op == 22 {
                        SetAtom::Range(a, b)
                    } else {
                        SetAtom::UnicodeRange(a, b)
                    });
                    pc += 2;
                }
                8 => {
                    let kind = self.word(pc)?;
                    if kind >= 18 {
                        return Err(bad(pc, "unknown character category"));
                    }
                    if matches!(kind, 8 | 9) {
                        return Err(unsupported(pc, "locale character categories"));
                    }
                    atoms.push(SetAtom::Category(kind));
                    pc += 1;
                }
                9 => {
                    let mut bits = [0; 8];
                    for b in &mut bits {
                        *b = self.word(pc)?;
                        pc += 1;
                    }
                    atoms.push(SetAtom::Bitmap(bits));
                }
                10 => {
                    let blocks = self.word(pc)? as usize;
                    pc += 1;
                    if blocks == 0 || blocks > 256 {
                        return Err(bad(at, "invalid big charset block count"));
                    }
                    let mut mapping = Vec::with_capacity(256);
                    for _ in 0..64 {
                        mapping.extend(self.word(pc)?.to_ne_bytes());
                        pc += 1;
                    }
                    if mapping.iter().any(|&v| v as usize >= blocks) {
                        return Err(bad(at, "big charset block index out of range"));
                    }
                    let mut bits = Vec::with_capacity(blocks * 8);
                    for _ in 0..blocks * 8 {
                        bits.push(self.word(pc)?);
                        pc += 1;
                    }
                    atoms.push(SetAtom::BigBitmap {
                        mapping,
                        blocks: bits,
                    });
                }
                _ => return Err(unsupported(at, "character-set opcode")),
            }
            if pc >= end {
                return Err(bad(at, "unterminated character set"));
            }
        }
        Err(bad(end, "unterminated character set"))
    }
    fn sequence(&self, start: usize, end: usize, depth: usize) -> Result<Vec<Node>> {
        if depth > 64 {
            return Err(Error::ResourceLimit("regex plan nesting exceeds 64"));
        }
        let mut pc = start;
        let mut nodes = vec![];
        while pc < end {
            let at = pc;
            let op = self.word(pc)?;
            pc += 1;
            let node = match op {
                0 => Node::Fail,
                2 | 3 => Node::Character(Character::Any(op == 3)),
                16 | 20 | 32 | 33 | 40 | 41 => {
                    let cp = self.word(pc)?;
                    pc += 1;
                    Node::Character(Character::Literal {
                        cp,
                        negated: matches!(op, 20 | 33 | 41),
                        fold: match op {
                            32 | 33 => Fold::Ascii,
                            40 | 41 => Fold::Unicode,
                            _ => Fold::Exact,
                        },
                    })
                }
                13 | 31 | 39 => {
                    let target = self.target(pc, end)?;
                    let (atoms, negated) = self.charset(pc + 1, target)?;
                    pc = target;
                    Node::Character(Character::Set {
                        atoms,
                        negated,
                        fold: match op {
                            31 => Fold::Ascii,
                            39 => Fold::Unicode,
                            _ => Fold::Exact,
                        },
                    })
                }
                6 => {
                    let anchor = self.word(pc)?;
                    pc += 1;
                    if anchor >= 12 {
                        return Err(bad(at, "unknown anchor"));
                    }
                    if matches!(anchor, 8 | 9) {
                        return Err(unsupported(at, "locale boundary anchors"));
                    }
                    Node::Anchor(anchor)
                }
                17 => {
                    let mark = self.word(pc)? as usize;
                    pc += 1;
                    if mark >= self.groups * 2 {
                        return Err(bad(at, "capture mark out of range"));
                    }
                    Node::Mark(mark)
                }
                7 => {
                    let mut branches = vec![];
                    let mut join = None;
                    loop {
                        let skip = self.word(pc)? as usize;
                        if skip == 0 {
                            pc += 1;
                            break;
                        }
                        let next = self.target(pc, end)?;
                        if skip < 3 || self.word(next - 2)? != 15 {
                            return Err(bad(pc, "branch must end in JUMP"));
                        }
                        let destination = self.target(next - 1, end)?;
                        if let Some(previous) = join {
                            if previous != destination {
                                return Err(bad(pc, "branches have different continuations"));
                            }
                        } else {
                            join = Some(destination);
                        }
                        branches.push(self.sequence(pc + 1, next - 2, depth + 1)?);
                        pc = next;
                    }
                    if join != Some(pc) {
                        return Err(bad(at, "branch continuation differs from sentinel"));
                    }
                    Node::Branch(branches)
                }
                23 | 24 | 26 => {
                    let target = self.target(pc, end)?;
                    let min = self.word(pc + 1)?;
                    let max = self.word(pc + 2)?;
                    if min > max {
                        return Err(bad(at, "repeat minimum exceeds maximum"));
                    }
                    let body_start = pc + 3;
                    let (body_end, greedy, next) = if op == 23 {
                        let until = self.word(target)?;
                        if !matches!(until, 18 | 19) {
                            return Err(bad(at, "repeat has no UNTIL"));
                        }
                        (target, until == 18, target + 1)
                    } else {
                        if target <= body_start || self.word(target - 1)? != 1 {
                            return Err(bad(at, "repeat-one has no SUCCESS"));
                        }
                        (target - 1, op == 24, target)
                    };
                    if body_start > body_end || next > end {
                        return Err(bad(at, "invalid repeat extent"));
                    }
                    let body = self.sequence(body_start, body_end, depth + 1)?;
                    pc = next;
                    Node::Repeat {
                        min,
                        max,
                        greedy,
                        body,
                    }
                }
                4 | 5 => {
                    let target = self.target(pc, end)?;
                    let behind = self.word(pc + 1)? as usize;
                    if target < pc + 3 || self.word(target - 1)? != 1 {
                        return Err(bad(at, "assertion has no SUCCESS"));
                    }
                    let body = self.sequence(pc + 2, target - 1, depth + 1)?;
                    pc = target;
                    Node::Assert {
                        negative: op == 5,
                        behind,
                        body,
                    }
                }
                11 | 12 | 30 | 38 => {
                    return Err(unsupported(at, "group references and conditionals"));
                }
                27 | 28 | 29 => return Err(unsupported(at, "atomic and possessive groups")),
                34..=37 => return Err(unsupported(at, "locale case matching")),
                _ => return Err(bad(at, "unexpected or unknown instruction")),
            };
            if pc > end {
                return Err(bad(at, "instruction crosses its block boundary"));
            }
            nodes.push(node);
        }
        Ok(nodes)
    }
}

#[derive(Clone, Debug)]
enum Instruction {
    Character(Character),
    Anchor(u32),
    Mark(usize),
    Choices(Vec<usize>),
    Jump(usize),
    Repeat {
        id: usize,
        min: u32,
        max: u32,
        greedy: bool,
        body: usize,
        end: usize,
    },
    Loop {
        id: usize,
        entry: usize,
    },
    Assert {
        negative: bool,
        behind: usize,
        body: usize,
        tail: usize,
    },
    AssertionAccept,
    Accept,
    Fail,
}
#[derive(Clone, Debug)]
pub struct RegexPlan {
    instructions: Vec<Instruction>,
    groups: usize,
    repeats: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchResult {
    pub span: (usize, usize),
    pub marks: Vec<Option<usize>>,
    pub lastindex: Option<usize>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Match,
    Search,
    FullMatch,
}
#[derive(Clone, Debug)]
struct Repetition {
    count: u32,
    last_position: usize,
    empty: bool,
}
#[derive(Clone, Debug)]
struct State {
    pc: usize,
    position: usize,
    marks: Vec<Option<usize>>,
    lastindex: Option<usize>,
    repeats: Vec<Option<Repetition>>,
}
struct Assertion {
    parent: State,
    choices: Vec<State>,
    negative: bool,
    expected_end: Option<usize>,
}
impl RegexPlan {
    pub fn compile(code: &[u32], flags: u32, groups: usize) -> Result<Self> {
        if code.is_empty() {
            return Err(bad(0, "regex has no final SUCCESS"));
        }
        if code.len() > 1_000_000 {
            return Err(Error::ResourceLimit(
                "regex code word count must be 1..=1000000",
            ));
        }
        if groups > 32768 {
            return Err(Error::ResourceLimit("regex capture count exceeds 32768"));
        }
        if flags & 4 != 0 {
            return Err(unsupported(0, "locale regex flags"));
        }
        if flags & !(2 | 8 | 16 | 32 | 64 | 128 | 256) != 0 {
            return Err(unsupported(0, "regex flags"));
        }
        let parser = Parser { code, groups };
        let mut start = 0;
        if code[0] == 14 {
            let target = parser.target(1, code.len())?;
            if target < 5 {
                return Err(bad(0, "truncated INFO"));
            }
            let mask = parser.word(2)?;
            if mask & !7 != 0 {
                return Err(bad(2, "invalid INFO flags"));
            }
            if (mask & 2 != 0 && mask & 1 == 0) || (mask & 4 != 0 && mask & 3 != 0) {
                return Err(bad(2, "conflicting INFO flags"));
            }
            if mask & 1 != 0 {
                let length = parser.word(5)? as usize;
                let skip = parser.word(6)? as usize;
                if skip > length || 7usize.checked_add(length * 2) != Some(target) {
                    return Err(bad(0, "invalid INFO prefix extent"));
                }
            } else if mask & 4 != 0 {
                parser.charset(5, target)?;
            } else if target != 5 {
                return Err(bad(0, "unexpected INFO payload"));
            }
            start = target;
        }
        if code.last() != Some(&1) || start >= code.len() {
            return Err(bad(code.len() - 1, "regex has no final SUCCESS"));
        }
        let nodes = parser.sequence(start, code.len() - 1, 0)?;
        let mut plan = Self {
            instructions: vec![],
            groups,
            repeats: 0,
        };
        plan.lower(&nodes);
        plan.instructions.push(Instruction::Accept);
        Ok(plan)
    }
    fn lower(&mut self, nodes: &[Node]) {
        for node in nodes {
            match node {
                Node::Character(c) => self.instructions.push(Instruction::Character(c.clone())),
                Node::Anchor(a) => self.instructions.push(Instruction::Anchor(*a)),
                Node::Mark(n) => self.instructions.push(Instruction::Mark(*n)),
                Node::Fail => self.instructions.push(Instruction::Fail),
                Node::Branch(branches) => {
                    let entry = self.instructions.len();
                    self.instructions.push(Instruction::Fail);
                    let mut targets = vec![];
                    let mut ends = vec![];
                    for branch in branches {
                        targets.push(self.instructions.len());
                        self.lower(branch);
                        ends.push(self.instructions.len());
                        self.instructions.push(Instruction::Fail);
                    }
                    let tail = self.instructions.len();
                    for at in ends {
                        self.instructions[at] = Instruction::Jump(tail);
                    }
                    self.instructions[entry] = Instruction::Choices(targets);
                }
                Node::Repeat {
                    min,
                    max,
                    greedy,
                    body,
                } => {
                    let id = self.repeats;
                    self.repeats += 1;
                    let entry = self.instructions.len();
                    self.instructions.push(Instruction::Fail);
                    self.lower(body);
                    self.instructions.push(Instruction::Loop { id, entry });
                    let end = self.instructions.len();
                    self.instructions[entry] = Instruction::Repeat {
                        id,
                        min: *min,
                        max: *max,
                        greedy: *greedy,
                        body: entry + 1,
                        end,
                    };
                }
                Node::Assert {
                    negative,
                    behind,
                    body,
                } => {
                    let entry = self.instructions.len();
                    self.instructions.push(Instruction::Fail);
                    self.lower(body);
                    self.instructions.push(Instruction::AssertionAccept);
                    let tail = self.instructions.len();
                    self.instructions[entry] = Instruction::Assert {
                        negative: *negative,
                        behind: *behind,
                        body: entry + 1,
                        tail,
                    };
                }
            }
        }
    }
    pub fn execute(
        &self,
        text: &[u32],
        position: usize,
        endpos: usize,
        mode: Mode,
    ) -> Result<Option<MatchResult>> {
        self.execute_advancing(text, position, endpos, mode, false)
    }
    pub fn execute_advancing(
        &self,
        text: &[u32],
        position: usize,
        endpos: usize,
        mode: Mode,
        must_advance: bool,
    ) -> Result<Option<MatchResult>> {
        let position = position.min(text.len());
        let end = endpos.min(text.len());
        if position > end {
            return Ok(None);
        }
        let mut budget = 10_000_000usize;
        for start in position..=end {
            if let Some(found) = self.run(
                text,
                start,
                end,
                mode == Mode::FullMatch,
                must_advance && start == position,
                &mut budget,
            )? {
                return Ok(Some(found));
            }
            if mode != Mode::Search {
                break;
            }
        }
        Ok(None)
    }
    fn run(
        &self,
        text: &[u32],
        start: usize,
        end: usize,
        full: bool,
        must_advance: bool,
        budget: &mut usize,
    ) -> Result<Option<MatchResult>> {
        let mut state = State {
            pc: 0,
            position: start,
            marks: vec![None; self.groups * 2],
            lastindex: None,
            repeats: vec![None; self.repeats],
        };
        let mut choices: Vec<State> = vec![];
        let mut assertions: Vec<Assertion> = vec![];
        let mut pending_states = 0usize;
        let max_states =
            (1_000_000usize / (self.groups * 2 + self.repeats * 3 + 1)).clamp(1, 65536);
        loop {
            if *budget == 0 {
                return Err(Error::ResourceLimit(
                    "regex matching exceeds 10000000 native steps",
                ));
            }
            *budget -= 1;
            let mut failed = false;
            match &self.instructions[state.pc] {
                Instruction::Accept => {
                    if (full && state.position != end) || (must_advance && state.position == start)
                    {
                        failed = true;
                    } else {
                        return Ok(Some(MatchResult {
                            span: (start, state.position),
                            marks: state.marks,
                            lastindex: state.lastindex,
                        }));
                    }
                }
                Instruction::Fail => failed = true,
                Instruction::Character(character) => {
                    if state.position < end && character.matches(text[state.position]) {
                        state.position += 1;
                        state.pc += 1;
                    } else {
                        failed = true;
                    }
                }
                Instruction::Anchor(kind) => {
                    if anchor(*kind, text, state.position, end) {
                        state.pc += 1;
                    } else {
                        failed = true;
                    }
                }
                Instruction::Mark(mark) => {
                    state.marks[*mark] = Some(state.position);
                    if mark & 1 != 0 {
                        state.lastindex = Some(mark / 2 + 1);
                    }
                    state.pc += 1;
                }
                Instruction::Jump(target) => state.pc = *target,
                Instruction::Choices(targets) => {
                    if let Some((first, rest)) = targets.split_first() {
                        for target in rest.iter().rev() {
                            if pending_states >= max_states {
                                return Err(Error::ResourceLimit(
                                    "regex backtracking snapshot memory limit",
                                ));
                            }
                            let mut alternate = state.clone();
                            alternate.pc = *target;
                            choices.push(alternate);
                            pending_states += 1;
                        }
                        state.pc = *first;
                    } else {
                        failed = true;
                    }
                }
                Instruction::Repeat {
                    id,
                    min,
                    max,
                    greedy,
                    body,
                    end: tail,
                } => {
                    let repetition = state.repeats[*id].get_or_insert(Repetition {
                        count: 0,
                        last_position: state.position,
                        empty: false,
                    });
                    let can_exit = repetition.count >= *min;
                    let can_repeat = repetition.count < *max && (!repetition.empty || !can_exit);
                    if can_repeat {
                        repetition.last_position = state.position;
                    }
                    match (can_exit, can_repeat) {
                        (true, true) => {
                            if pending_states >= max_states {
                                return Err(Error::ResourceLimit(
                                    "regex backtracking snapshot memory limit",
                                ));
                            }
                            let mut alternate = state.clone();
                            if *greedy {
                                alternate.pc = *tail;
                                alternate.repeats[*id] = None;
                                choices.push(alternate);
                                state.pc = *body;
                            } else {
                                alternate.pc = *body;
                                choices.push(alternate);
                                state.pc = *tail;
                                state.repeats[*id] = None;
                            }
                            pending_states += 1;
                        }
                        (false, true) => state.pc = *body,
                        (true, false) => {
                            state.pc = *tail;
                            state.repeats[*id] = None;
                        }
                        (false, false) => failed = true,
                    }
                }
                Instruction::Loop { id, entry } => {
                    let repetition = state.repeats[*id]
                        .as_mut()
                        .expect("repeat loop is structurally validated");
                    repetition.count += 1;
                    repetition.empty = repetition.last_position == state.position;
                    state.pc = *entry;
                }
                Instruction::Assert {
                    negative,
                    behind,
                    body,
                    tail,
                } => {
                    if *behind > state.position {
                        if *negative {
                            state.pc = *tail;
                        } else {
                            failed = true;
                        }
                    } else {
                        let mut parent = state.clone();
                        parent.pc = *tail;
                        assertions.push(Assertion {
                            parent,
                            choices: std::mem::take(&mut choices),
                            negative: *negative,
                            expected_end: if *behind == 0 {
                                None
                            } else {
                                Some(state.position)
                            },
                        });
                        state.pc = *body;
                        state.position -= *behind;
                    }
                }
                Instruction::AssertionAccept => {
                    let frame = assertions.last().expect("structured assertion success");
                    if frame
                        .expected_end
                        .is_some_and(|expected| state.position != expected)
                    {
                        failed = true;
                    } else {
                        let mut frame = assertions.pop().unwrap();
                        pending_states -= choices.len();
                        choices = frame.choices;
                        if frame.negative {
                            state = frame.parent;
                            failed = true;
                        } else {
                            frame.parent.marks = state.marks;
                            frame.parent.lastindex = state.lastindex;
                            state = frame.parent;
                        }
                    }
                }
            }
            if failed {
                loop {
                    if let Some(alternate) = choices.pop() {
                        pending_states -= 1;
                        state = alternate;
                        break;
                    }
                    if let Some(frame) = assertions.pop() {
                        state = frame.parent;
                        choices = frame.choices;
                        if frame.negative {
                            break;
                        }
                    } else {
                        return Ok(None);
                    }
                }
            }
        }
    }
}
fn anchor(kind: u32, text: &[u32], position: usize, end: usize) -> bool {
    match kind {
        0 | 2 => position == 0,
        1 => position == 0 || text[position - 1] == 10,
        5 => position == end || (position + 1 == end && text[position] == 10),
        6 => position == end || (position < end && text[position] == 10),
        7 => position == end,
        3 | 4 | 10 | 11 => {
            let cat = if kind >= 10 { 14 } else { 4 };
            let before = position > 0 && category(cat, text[position - 1]);
            let after = position < end && category(cat, text[position]);
            (before != after) ^ (kind == 4 || kind == 11)
        }
        _ => unreachable!("validated anchor"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_instruction_shapes_never_panic_or_escape_checked_blocks() {
        let mut seed = 0x123456789abcdefu64;
        for len in 0..80 {
            for _ in 0..80 {
                let mut words = Vec::with_capacity(len);
                for _ in 0..len {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    words.push((seed >> 32) as u32 % 70);
                }
                let result = std::panic::catch_unwind(|| {
                    if let Ok(plan) = RegexPlan::compile(&words, 32, 4) {
                        let _ = plan.execute(&[97, 98, 10], 0, 3, Mode::Search);
                    }
                });
                assert!(result.is_ok(), "malformed plan panicked: {words:?}");
            }
        }
    }
    #[test]
    fn unimplemented_semantics_are_rejected_before_matching() {
        for (code, flags) in [
            (vec![11, 0, 1], 32),
            (vec![27, 2, 1, 1], 32),
            (vec![16, 97, 1], 4),
        ] {
            assert!(matches!(
                RegexPlan::compile(&code, flags, 1),
                Err(Error::Unsupported { .. })
            ));
        }
    }
}
