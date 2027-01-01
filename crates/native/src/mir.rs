//! Typed control flow. The backend can only receive the verifier's frozen snapshot.
use crate::hir::{self, Binary, Constant, Expr, Fault, IoKind, LocalId, Statement, Unary};
use crate::{Diagnostic, DictValue, Language, ListElement, PhysicalType, SemanticType as Ty, Span};
use std::collections::{BTreeMap, BTreeSet};

mod analysis;
pub(crate) mod list_layout;
pub(crate) mod memory;
#[cfg(feature = "llvm")]
pub(crate) mod optional_presence;
pub(crate) mod record_lists;
pub(crate) mod string;
pub(crate) mod suspension;
mod http_host;
mod http_timer;
pub mod service;
mod verify;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ValueId(pub usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct BlockId(pub usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PlaceId(pub usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProofId(pub usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RuntimeService {
    CompatBridgeV1,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IntegerProof {
    pub revision: u64,
    pub value: ValueId,
    pub min: i64,
    pub max: i64,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct InfallibleFieldInitialization {
    pub retains: BTreeMap<usize, usize>,
    pub moves: BTreeMap<usize, PlaceId>,
    pub prepared_strings: BTreeMap<usize, usize>,
    pub moved_strings: BTreeMap<usize, BlockId>,
    pub moved_returned_owners: BTreeMap<usize, BlockId>,
    pub shared_count_ceiling: u64,
}

#[derive(Debug, Default)]
pub(crate) struct AnalysisFacts {
    pub revision: u64,
    pub integer: Vec<IntegerProof>,
    pub proven_overflow_checks: BTreeSet<BlockId>,
    pub unsigned_remainders: BTreeSet<BlockId>,
}

#[derive(Debug, Default)]
pub struct AnalysisStats {
    pub function_visits: usize,
    pub block_visits: usize,
    pub widenings: usize,
    pub budget_exhausted: bool,
    pub range_obligations: usize,
    pub proved_obligations: usize,
    pub eliminated_overflow_checks: usize,
    pub eliminated_call_checks: usize,
}

#[derive(Debug)]
pub(crate) enum Op {
    ResetError(BlockId),
    Const(Constant),
    OptionalNone(Ty),
    OptionalValue(ValueId),
    OptionalTest(ValueId, bool),
    OptionalGet(ValueId, ValueId),
    String(string::StringLiteral),
    Bytes(Vec<u8>),
    BytesLength(ValueId),
    JsonSyntaxOffset(ValueId),
    StringLength(ValueId),
    StringFieldLength(ValueId, usize),
    ListLength(ValueId),
    ListHasIndex(ValueId, ValueId),
    ListReadGuarded(ValueId, ValueId, ValueId),
    ListAdvance(ValueId, ValueId),
    DictLength(ValueId),
    DictContains(ValueId, ValueId, bool),
    DictScan(ValueId),
    DictNext(ValueId, ValueId, ValueId),
    DictIteratorNext(ValueId, ValueId),
    DictHasEntry(ValueId, ValueId),
    DictKeyAt(ValueId, ValueId, ValueId),
    DictReadPresent(ValueId, ValueId, ValueId),
    DictWritePresent(ValueId, ValueId, ValueId, ValueId),
    Load(LocalId),
    Store(LocalId, ValueId),
    Truth(ValueId),
    Binary(Binary, ValueId, ValueId),
    Identity(ValueId, ValueId, bool),
    Unary(Unary, ValueId),
    Record(PlaceId, Vec<ValueId>),
    Field(ValueId, usize),
    StoreField(ValueId, usize, ValueId),
    Aggregate(Vec<ValueId>),
    Extract(ValueId, usize),
}

#[derive(Debug)]
pub(crate) enum Fallible {
    OptionalValue(ValueId),
    OptionalClone(ValueId),
    OptionalGet(ValueId, ValueId),
    OptionalFieldRead(ValueId, usize),
    OptionalFieldWrite(ValueId, usize, ValueId),
    StringConcat(ValueId, ValueId),
    StringFieldRead(ValueId, usize),
    StringFieldWrite(ValueId, usize, ValueId),
    StringIndex(ValueId, ValueId),
    BytesIndex(ValueId, ValueId),
    BytesSlice(ValueId, ValueId, ValueId, u8),
    BytesConcat(ValueId, ValueId),
    BytesFromArray(ValueId),
    BytesBase64(ValueId),
    ServiceCheckpoint,
    ServiceAwait(hir::ServiceOperation, Vec<ValueId>),
    StartupEnvironment(hir::StartupEnvironment),
    JsonScalarRecordArgs(ValueId, usize, Option<ValueId>),
    JsonArrayNext(ValueId, ValueId, ValueId),
    JsonEncode(ValueId, hir::JsonOutput),
    NativeIo(IoKind, Vec<ValueId>),
    JsonMaterializeString(ValueId, ValueId, bool),
    StringSlice(ValueId, ValueId, ValueId, u8),
    ListNew(ListElement, Vec<ValueId>),
    ListRead(ValueId, ValueId),
    ListWrite(ValueId, ValueId, ValueId),
    ListAppend(ValueId, ValueId),
    ListPop(ValueId, ValueId),
    ListPopLast(ValueId),
    ListSlice(ValueId, ValueId, ValueId, u8),
    DictNew(DictValue, Vec<(ValueId, ValueId)>),
    DictRead(ValueId, ValueId),
    DictReadRefPresent(ValueId, ValueId, ValueId),
    DictSet(ValueId, ValueId, ValueId),
    DictReplacePresent(ValueId, ValueId, ValueId, ValueId),
    DictDelete(ValueId, ValueId),
    DictStringKey(ValueId, ValueId, ValueId),
    Binary(Binary, ValueId, ValueId),
    Negate(ValueId),
    IntDivide(ValueId, ValueId, Option<(ProofId, ProofId)>),
    Record(PlaceId, Vec<ValueId>),
    Call(usize, Vec<ValueId>),
    Print(ValueId),
    Input,
    Bridge(ValueId, hir::BridgeMode),
    Raise(Fault),
}

#[derive(Debug)]
pub(crate) struct Edge {
    pub target: BlockId,
    pub args: Vec<ValueId>,
}

#[derive(Debug)]
pub(crate) enum Term {
    Jump(Edge),
    If(ValueId, Edge, Edge),
    // The first argument of `success` is defined only on this edge.
    // The error continuation returns the initialized (status, site) pair.
    Try {
        operation: Fallible,
        success: BlockId,
        span: Span,
    },
    Return(ValueId),
    Throw { fault: Fault, span: Span, message: Option<ValueId> },
    Propagate { status: ValueId, site: ValueId },
}

#[derive(Debug, Default)]
pub(crate) struct Block {
    pub params: Vec<ValueId>,
    pub ops: Vec<(ValueId, Op)>,
    pub end: Option<Term>,
}

#[derive(Debug)]
pub(crate) struct Function {
    pub name: String,
    pub params: Vec<Ty>,
    pub result: Ty,
    pub locals: Vec<Ty>,
    pub values: Vec<Ty>,
    pub physical: Vec<PhysicalType>,
    pub records: Vec<usize>,
    pub constructs_string_fields: bool,
    pub blocks: Vec<Block>,
    pub loop_latches: BTreeMap<BlockId, BlockId>,
    pub failure_targets: BTreeMap<BlockId, BlockId>,
    pub local_exception_flow: bool,
    pub facts: AnalysisFacts,
    pub strings: string::StringPlan,
    pub effects: analysis::EffectSummary,
    pub key_error_payload: bool,
    pub string_key_error: bool,
    pub explicit_error_message: bool,
    pub memory: memory::MemoryPlan,
    pub revision: u64,
}

#[derive(Debug)]
pub struct VerifiedMir {
    language: Language,
    functions: Vec<Function>,
    records: Vec<hir::Record>,
    record_field_modes: Vec<BTreeMap<usize, record_lists::Mode>>,
    entry: Function,
    services: BTreeSet<RuntimeService>,
    live_functions: BTreeSet<usize>,
    static_list_inputs: Vec<BTreeSet<ValueId>>,
    reference_list_layouts: Vec<list_layout::FunctionLayouts>,
    packed_dict_values: bool,
    static_dict_values: bool,
    analysis: AnalysisStats,
}

impl VerifiedMir {
    pub fn emit_http_host(&self) -> Result<String, String> {
        http_host::emit(self)
    }

    pub fn emit_http_timer(&self) -> Result<String, String> {
        http_timer::emit(self)
    }

    pub fn has_http_host_await(&self) -> bool {
        self.functions.iter().any(|function| function.blocks.iter().any(|block| matches!(
            &block.end,
            Some(Term::Try { operation: Fallible::NativeIo(IoKind::AwaitHttpRead | IoKind::AwaitHttpWrite | IoKind::AwaitHttpSleep, _), .. })
        )))
    }

    pub fn language(&self) -> Language {
        self.language
    }
    pub fn runtime_services(&self) -> &BTreeSet<RuntimeService> {
        &self.services
    }
    pub fn analysis(&self) -> &AnalysisStats {
        &self.analysis
    }
    pub fn suspension_layouts(&self) -> String {
        use std::fmt::Write;
        let may_suspend = suspension::transitive(&self.functions);
        let mut result = String::new();
        for function in self.functions.iter().chain(std::iter::once(&self.entry)) {
            for site in suspension::sites(function, &may_suspend) {
                writeln!(result, "{} {:?} bb{} -> bb{} failure {:?} live {:?} owned_bytes {:?}",
                    function.name, site.kind, site.waiting.0, site.resume.0, site.failure,
                    site.live, site.bytes_cleanup).expect("write suspension layout");
            }
        }
        result
    }
    #[cfg(feature = "llvm")]
    pub(crate) fn functions(&self) -> &[Function] {
        &self.functions
    }
    #[cfg(feature = "llvm")]
    pub(crate) fn records(&self) -> &[hir::Record] {
        &self.records
    }
    #[cfg(feature = "llvm")]
    pub(crate) fn record_field_modes(&self) -> &[BTreeMap<usize, record_lists::Mode>] {
        &self.record_field_modes
    }
    #[cfg(feature = "llvm")]
    pub(crate) fn entry(&self) -> &Function {
        &self.entry
    }
    #[cfg(feature = "llvm")]
    pub(crate) fn is_live(&self, index: usize) -> bool {
        self.live_functions.contains(&index)
    }
    #[cfg(feature = "llvm")]
    pub(crate) fn static_list_inputs(&self, index: usize) -> &BTreeSet<ValueId> {
        &self.static_list_inputs[index]
    }
    #[cfg(feature = "llvm")]
    pub(crate) fn reference_list_layouts(&self, index: usize) -> &list_layout::FunctionLayouts {
        &self.reference_list_layouts[index]
    }
    #[cfg(feature = "llvm")]
    pub(crate) fn packed_dict_values(&self) -> bool {
        self.packed_dict_values
    }
    #[cfg(feature = "llvm")]
    pub(crate) fn static_dict_values(&self) -> bool {
        self.static_dict_values
    }
}

struct Builder {
    function: Function,
    current: Option<BlockId>,
    loops: Vec<(BlockId, BlockId)>,
    failure_target: Option<BlockId>,
    active_exceptions: Vec<(ValueId, ValueId)>,
    finalizers: Vec<FinallyScope>,
    exact_ints: BTreeMap<ValueId, i64>,
    exact_locals: BTreeMap<LocalId, i64>,
    dict_iterations: Vec<DictIteration>,
    heap_record_classes: BTreeSet<usize>,
    optional_guards: BTreeMap<usize, (ValueId, ValueId)>,
}

struct FinallyScope {
    loop_depth: usize,
    returned: Option<BlockId>,
    loop_exits: BTreeMap<BlockId, BlockId>,
}

struct DictIteration {
    dict_local: Option<LocalId>,
    key_local: Option<LocalId>,
    dict: ValueId,
    key: ValueId,
    row: ValueId,
    guard: ValueId,
}

fn assigns_local(body: &[Statement], local: LocalId) -> bool {
    body.iter().any(|statement| match statement {
        Statement::Assign(target, _) => *target == local,
        Statement::If { yes, no, .. } => assigns_local(yes, local) || assigns_local(no, local),
        Statement::While { body, .. } => assigns_local(body, local),
        Statement::Try { body, handlers, otherwise, finally, .. } => {
            assigns_local(body, local) || assigns_local(otherwise, local)
                || assigns_local(finally, local)
                || handlers.iter().any(|handler| assigns_local(&handler.body, local))
        }
        Statement::For { target, body, otherwise, .. }
        | Statement::ForList { target, body, otherwise, .. }
        | Statement::ForDict { target, body, otherwise, .. }
        | Statement::ForContainerIterator { target, body, otherwise, .. } => {
            *target == local || assigns_local(body, local) || assigns_local(otherwise, local)
        }
        _ => false,
    })
}

impl Builder {
    fn new(function: &hir::Function) -> Self {
        Self {
            function: Function {
                name: function.name.clone(),
                params: function.params.clone(),
                result: function.result.clone(),
                locals: function.locals.clone(),
                values: vec![],
                physical: vec![],
                records: vec![],
                constructs_string_fields: false,
                blocks: vec![Block::default()],
                loop_latches: BTreeMap::new(),
                failure_targets: BTreeMap::new(),
                local_exception_flow: false,
                facts: AnalysisFacts {
                    revision: 1,
                    ..AnalysisFacts::default()
                },
                effects: analysis::EffectSummary::default(),
                key_error_payload: false,
                string_key_error: false,
                explicit_error_message: false,
                strings: string::StringPlan::default(),
                memory: memory::MemoryPlan::default(),
                revision: 1,
            },
            current: Some(BlockId(0)),
            loops: vec![],
            failure_target: None,
            active_exceptions: vec![],
            finalizers: vec![],
            exact_ints: BTreeMap::new(),
            exact_locals: BTreeMap::new(),
            dict_iterations: Vec::new(),
            heap_record_classes: BTreeSet::new(),
            optional_guards: BTreeMap::new(),
        }
    }

    fn value(&mut self, ty: Ty) -> ValueId {
        let id = ValueId(self.function.values.len());
        self.function.physical.push(PhysicalType::from(&ty));
        self.function.values.push(ty);
        id
    }

    fn block(&mut self, params: Vec<Ty>) -> BlockId {
        let id = BlockId(self.function.blocks.len());
        let params = params.into_iter().map(|ty| self.value(ty)).collect();
        self.function.blocks.push(Block {
            params,
            ..Block::default()
        });
        id
    }

    fn emit(&mut self, ty: Ty, op: Op) -> ValueId {
        let id = self.value(ty);
        if let Op::Const(Constant::Int(n)) = op {
            self.exact_ints.insert(id, n);
        }
        self.function.blocks[self.current.unwrap().0]
            .ops
            .push((id, op));
        id
    }

    fn end(&mut self, end: Term) {
        let current = self.current.take().unwrap();
        if let Some(target) = self.failure_target
            && matches!(end, Term::Try { .. } | Term::Throw { .. } | Term::Propagate { .. })
        {
            self.function.failure_targets.insert(current, target);
        }
        self.function.blocks[current.0].end = Some(end);
    }

    fn jump(&mut self, target: BlockId, args: Vec<ValueId>) {
        self.end(Term::Jump(Edge { target, args }));
    }

    fn branches(&mut self, condition: ValueId, yes: BlockId, no: BlockId) {
        self.end(Term::If(
            condition,
            Edge {
                target: yes,
                args: vec![],
            },
            Edge {
                target: no,
                args: vec![],
            },
        ));
    }

    fn checked(&mut self, ty: Ty, operation: Fallible, span: Span) -> ValueId {
        let success = self.block(vec![ty]);
        self.end(Term::Try {
            operation,
            success,
            span,
        });
        self.current = Some(success);
        self.function.blocks[success.0].params[0]
    }

    fn ty(&self, value: ValueId) -> &Ty {
        &self.function.values[value.0]
    }

    fn division_proof(&mut self, value: ValueId) -> Option<ProofId> {
        let n = self
            .exact_ints
            .get(&value)
            .filter(|value| value.unsigned_abs() <= (1 << 53))?;
        let id = ProofId(self.function.facts.integer.len());
        self.function.facts.integer.push(IntegerProof {
            revision: self.function.revision,
            value,
            min: *n,
            max: *n,
        });
        Some(id)
    }

    fn binary(
        &mut self,
        op: Binary,
        left: ValueId,
        right: ValueId,
        at: Span,
    ) -> Result<ValueId, Diagnostic> {
        let left_ty = self.ty(left).clone();
        let result = hir::binary_type(op, &left_ty, self.ty(right), at)?;
        if left_ty == Ty::Str && op == Binary::Add {
            return Ok(self.checked(result, Fallible::StringConcat(left, right), at));
        }
        if left_ty == Ty::Bytes && op == Binary::Add {
            return Ok(self.checked(result, Fallible::BytesConcat(left, right), at));
        }
        if op == Binary::Divide && left_ty == Ty::Int {
            let proofs = self.division_proof(left).zip(self.division_proof(right));
            return Ok(self.checked(result, Fallible::IntDivide(left, right, proofs), at));
        }
        if left_ty == Ty::Int
            && matches!(
                op,
                Binary::Add | Binary::Sub | Binary::Mul | Binary::FloorDivide | Binary::Modulo
            )
        {
            // Folding checks each source operation independently. Its parent never
            // receives a constant for an overflowing or failing operation.
            let integer = self
                .exact_ints
                .get(&left)
                .zip(self.exact_ints.get(&right))
                .and_then(|(&a, &b)| match op {
                    Binary::Add => a.checked_add(b),
                    Binary::Sub => a.checked_sub(b),
                    Binary::Mul => a.checked_mul(b),
                    Binary::Modulo if a == i64::MIN && b == -1 => Some(0),
                    Binary::FloorDivide | Binary::Modulo => {
                        let q = a.checked_div(b)?;
                        let r = a.checked_rem(b)?;
                        let adjust = r != 0 && (r < 0) != (b < 0);
                        if op == Binary::Modulo {
                            Some(if adjust { r + b } else { r })
                        } else {
                            Some(if adjust { q - 1 } else { q })
                        }
                    }
                    _ => None,
                });
            if let Some(value) = integer {
                return Ok(self.emit(Ty::Int, Op::Const(Constant::Int(value))));
            }
            return Ok(self.checked(result, Fallible::Binary(op, left, right), at));
        }
        if op == Binary::Divide {
            return Ok(self.checked(result, Fallible::Binary(op, left, right), at));
        }
        Ok(self.emit(result, Op::Binary(op, left, right)))
    }

    fn expression(&mut self, expr: &hir::Expression) -> Result<ValueId, Diagnostic> {
        let ty = expr.ty.clone();
        let at = expr.span;
        let result = match &expr.kind {
            Expr::Constant(value) => self.emit(ty, Op::Const(*value)),
            Expr::ContainerIteratorNext(iterator) => {
                let exhausted = self.block(vec![]);
                let element = self.container_iterator_item(*iterator, exhausted, at);
                let resume = self.current.take().unwrap();
                self.current = Some(exhausted);
                self.end(Term::Throw { fault: hir::Fault::StopIteration, span: at, message: None });
                self.current = Some(resume);
                element
            }
            Expr::OptionalNone => {
                let payload = ty.optional_payload().unwrap().clone();
                self.emit(ty, Op::OptionalNone(payload))
            }
            Expr::OptionalValue(source) => {
                let source = self.expression(source)?;
                if ty.reference() { self.checked(ty, Fallible::OptionalValue(source), at) }
                else { self.emit(ty, Op::OptionalValue(source)) }
            }
            Expr::OptionalTest { value, invert, guard } => {
                let value = self.expression(value)?;
                let test = self.emit(Ty::Bool, Op::OptionalTest(value, *invert));
                if let Some(guard) = guard { self.optional_guards.insert(*guard, (value, test)); }
                test
            }
            Expr::OptionalNarrowed(guard) => {
                let (value, test) = self.optional_guards[guard];
                if ty.reference() { self.checked(ty, Fallible::OptionalGet(value, test), at) }
                else { self.emit(ty, Op::OptionalGet(value, test)) }
            }
            Expr::String(text) => self.emit(ty, Op::String(string::StringLiteral::new(text))),
            Expr::Bytes(bytes) => self.emit(ty, Op::Bytes(bytes.clone())),
            Expr::BytesLength(input) => {
                let input = self.expression(input)?;
                self.emit(ty, Op::BytesLength(input))
            }
            Expr::ServiceCheckpoint => self.checked(ty, Fallible::ServiceCheckpoint, at),
            Expr::ServiceAwait(operation, args) => {
                let args = args.iter().map(|arg| self.expression(arg)).collect::<Result<Vec<_>, _>>()?;
                self.checked(ty, Fallible::ServiceAwait(*operation, args), at)
            }
            Expr::StartupEnvironment(read) => self.checked(ty, Fallible::StartupEnvironment(read.clone()), at),
            Expr::BytesBase64(input) => {
                let input = self.expression(input)?;
                self.checked(ty, Fallible::BytesBase64(input), at)
            }
            Expr::BytesFromArray(input) => {
                let input = self.expression(input)?;
                self.checked(ty, Fallible::BytesFromArray(input), at)
            }
            Expr::JsonSyntaxOffset(input) => {
                let input = self.expression(input)?;
                self.emit(ty, Op::JsonSyntaxOffset(input))
            }
            Expr::BytesIndex(input, index) => {
                let input = self.expression(input)?;
                let index = self.expression(index)?;
                self.checked(ty, Fallible::BytesIndex(input, index), at)
            }
            Expr::BytesSlice(input, lower, upper, step) => {
                let input = self.expression(input)?;
                let lower = self.expression(lower)?;
                let upper = self.expression(upper)?;
                self.checked(ty, Fallible::BytesSlice(input, lower, upper, *step), at)
            }
            Expr::StringLength(value) => {
                if let Expr::Field(record, field) = &value.kind {
                    let base = self.expression(record)?;
                    self.emit(ty, Op::StringFieldLength(base, *field))
                } else {
                    let value = self.expression(value)?;
                    self.emit(ty, Op::StringLength(value))
                }
            }
            Expr::List(items) => {
                let Ty::List(element) = ty else {
                    unreachable!()
                };
                let values = items
                    .iter()
                    .map(|item| self.expression(item))
                    .collect::<Result<Vec<_>, _>>()?;
                self.checked(ty, Fallible::ListNew(element, values), at)
            }
            Expr::ListLength(list) => {
                let list = self.expression(list)?;
                self.emit(ty, Op::ListLength(list))
            }
            Expr::ListIndex(list, arg) | Expr::ListPop(list, arg) | Expr::ListAppend(list, arg) => {
                let list = self.expression(list)?;
                let arg = self.expression(arg)?;
                let operation = match expr.kind {
                    Expr::ListIndex(..) => Fallible::ListRead(list, arg),
                    Expr::ListPop(..) if self.exact_ints.get(&arg) == Some(&-1) => {
                        Fallible::ListPopLast(list)
                    }
                    Expr::ListPop(..) => Fallible::ListPop(list, arg),
                    _ => Fallible::ListAppend(list, arg),
                };
                self.checked(ty, operation, at)
            }
            Expr::ListSlice(list, lower, upper, step) => {
                let list = self.expression(list)?;
                let lower = self.expression(lower)?;
                let upper = self.expression(upper)?;
                self.checked(ty, Fallible::ListSlice(list, lower, upper, *step), at)
            }
            Expr::Dict(pairs) => {
                let Ty::Dict(item) = ty else { unreachable!() };
                let values = pairs
                    .iter()
                    .map(|(key, value)| Ok((self.expression(key)?, self.expression(value)?)))
                    .collect::<Result<Vec<_>, Diagnostic>>()?;
                self.checked(ty, Fallible::DictNew(item, values), at)
            }
            Expr::DictLength(dict) => {
                let dict = self.expression(dict)?;
                self.emit(Ty::Int, Op::DictLength(dict))
            }
            Expr::DictContains(key, dict, invert) => {
                let key = self.expression(key)?;
                let dict = self.expression(dict)?;
                self.emit(Ty::Bool, Op::DictContains(dict, key, *invert))
            }
            Expr::DictRead(dict, key) => {
                let dict = self.expression(dict)?;
                let key = self.expression(key)?;
                if let Some((row, guard)) = self.current_dict_entry(dict, key) {
                    if ty.reference() {
                        self.checked(ty, Fallible::DictReadRefPresent(dict, row, guard), at)
                    } else {
                        self.emit(ty, Op::DictReadPresent(dict, row, guard))
                    }
                } else {
                    self.checked(ty, Fallible::DictRead(dict, key), at)
                }
            }
            Expr::DictGet { dict, key, default } => {
                let dict = self.expression(dict)?;
                let key = self.expression(key)?;
                let default = self.expression(default)?;
                let found = self.emit(Ty::Bool, Op::DictContains(dict, key, false));
                let read = self.block(vec![]);
                let merge = self.block(vec![ty.clone()]);
                self.end(Term::If(
                    found,
                    Edge { target: read, args: vec![] },
                    Edge { target: merge, args: vec![default] },
                ));
                self.current = Some(read);
                let payload = ty.optional_payload().unwrap_or(&ty).clone();
                let value = self.checked(payload, Fallible::DictRead(dict, key), at);
                let value = if ty.optional_payload().is_some() {
                    self.emit(ty, Op::OptionalValue(value))
                } else {
                    value
                };
                self.jump(merge, vec![value]);
                self.current = Some(merge);
                self.function.blocks[merge.0].params[0]
            }
            Expr::StringIndex(value, index) => {
                let value = self.expression(value)?;
                let index = self.expression(index)?;
                self.checked(ty, Fallible::StringIndex(value, index), at)
            }
            Expr::Slice {
                value,
                lower,
                upper,
                step,
            } => {
                let value = self.expression(value)?;
                let lower = self.expression(lower)?;
                let upper = self.expression(upper)?;
                self.checked(ty, Fallible::StringSlice(value, lower, upper, *step), at)
            }
            Expr::Read(id) if self.iteration_binding(*id).is_some() => {
                self.iteration_binding(*id).unwrap()
            }
            Expr::Read(id) => match self.exact_locals.get(id).copied() {
                Some(value) => self.emit(ty, Op::Const(Constant::Int(value))),
                None => self.emit(ty, Op::Load(*id)),
            },
            Expr::Binary(op, left, right) => {
                if *op == Binary::Add && matches!(&left.kind, Expr::String(text) if text.is_empty())
                {
                    return self.expression(right);
                }
                if *op == Binary::Add
                    && matches!(&right.kind, Expr::String(text) if text.is_empty())
                {
                    return self.expression(left);
                }
                let left = self.expression(left)?;
                let right = self.expression(right)?;
                self.binary(*op, left, right, at)?
            }
            Expr::Identity(left, right, invert) => {
                let left = self.expression(left)?;
                let right = self.expression(right)?;
                self.emit(ty, Op::Identity(left, right, *invert))
            }
            Expr::Unary(op, value) => {
                let value = self.expression(value)?;
                if *op == Unary::Negate && ty == Ty::Int {
                    if let Some(value) = self.exact_ints.get(&value).and_then(|v| v.checked_neg()) {
                        self.emit(ty, Op::Const(Constant::Int(value)))
                    } else {
                        self.checked(ty, Fallible::Negate(value), at)
                    }
                } else {
                    self.emit(ty, Op::Unary(*op, value))
                }
            }
            Expr::ShortCircuit { and, parts } => {
                let merge = self.block(vec![ty]);
                let (last, rest) = parts.split_last().unwrap();
                for part in rest {
                    let value = self.expression(part)?;
                    let condition = self.emit(Ty::Bool, Op::Truth(value));
                    let next = self.block(vec![]);
                    let stop = Edge {
                        target: merge,
                        args: vec![value],
                    };
                    let more = Edge {
                        target: next,
                        args: vec![],
                    };
                    self.end(if *and {
                        Term::If(condition, more, stop)
                    } else {
                        Term::If(condition, stop, more)
                    });
                    self.current = Some(next);
                }
                let value = self.expression(last)?;
                self.jump(merge, vec![value]);
                self.current = Some(merge);
                self.function.blocks[merge.0].params[0]
            }
            Expr::Call { function, args } => {
                match self.call_arguments(args)? {
                    Some(args) => self.checked(ty, Fallible::Call(*function, args), at),
                    None => self.checked(ty, Fallible::Raise(Fault::CallBinding), at),
                }
            }
            Expr::Record { class, args } => {
                let Some(args) = self.call_arguments(args)? else {
                    return Ok(self.checked(ty, Fallible::Raise(Fault::CallBinding), at));
                };
                self.construct_record(*class, args, at)
            }
            Expr::JsonRecord { class, input, shape } => {
                let input = self.expression(input)?;
                self.decode_json_record(*class, shape, input, None, at)
            }
            Expr::JsonEncode(input, output) => {
                let input = self.expression(input)?;
                self.checked(Ty::Bytes, Fallible::JsonEncode(input, *output), at)
            }
            Expr::NativeIo(operation, args) => {
                let args = args.iter().map(|value| self.expression(value)).collect::<Result<Vec<_>, _>>()?;
                self.checked(ty, Fallible::NativeIo(*operation, args), at)
            }
            Expr::Field(record, field) => {
                let record = self.expression(record)?;
                self.read_field(ty, record, *field, at)
            }
            Expr::Aggregate(fields) => {
                let fields = fields
                    .iter()
                    .map(|field| self.expression(field))
                    .collect::<Result<_, _>>()?;
                self.emit(ty, Op::Aggregate(fields))
            }
            Expr::EvaluateThen(value, result) => {
                self.expression(value)?;
                self.expression(result)?
            }
            Expr::Index(value, field) => {
                let value = self.expression(value)?;
                if *field == usize::MAX {
                    self.checked(ty, Fallible::Raise(Fault::Index), at)
                } else {
                    self.emit(ty, Op::Extract(value, *field))
                }
            }
            Expr::Input => self.checked(ty, Fallible::Input, at),
            Expr::Print(value) => {
                let value = self.expression(value)?;
                self.checked(ty, Fallible::Print(value), at)
            }
            Expr::Bridge { value, mode } => {
                let value = self.expression(value)?;
                self.checked(ty, Fallible::Bridge(value, *mode), at)
            }
            Expr::Raise(error) => self.checked(ty, Fallible::Raise(*error), at),
        };
        Ok(result)
    }

    fn construct_record(&mut self, class: usize, args: Vec<ValueId>, at: Span) -> ValueId {
        let place = PlaceId(self.function.records.len());
        self.function.records.push(class);
        if matches!(self.function.result, Ty::Record(_)) || self.heap_record_classes.contains(&class) {
            self.checked(Ty::Record(class), Fallible::Record(place, args), at)
        } else {
            self.emit(Ty::Record(class), Op::Record(place, args))
        }
    }

    fn decode_json_record(&mut self, class: usize, shape: &hir::JsonShape, input: ValueId,
                          window: Option<ValueId>, at: Span) -> ValueId {
        let transport = shape.transport_types();
        let bound = self.checked(Ty::Tuple(transport.clone()), Fallible::JsonScalarRecordArgs(input, class, window), at);
        let leaves = transport.into_iter().enumerate()
            .map(|(i, ty)| self.emit(ty, Op::Extract(bound, i))).collect::<Vec<_>>();
        self.construct_json_record(shape, &mut leaves.into_iter(), input, at)
    }

    fn construct_json_record(
        &mut self, shape: &hir::JsonShape, leaves: &mut impl Iterator<Item = ValueId>, input: ValueId, at: Span,
    ) -> ValueId {
        match shape {
            hir::JsonShape::Leaf(ty) if *ty == Ty::Str || ty.optional_payload() == Some(&Ty::Str) => {
                let range = leaves.next().expect("one bound string range");
                self.checked(ty.clone(), Fallible::JsonMaterializeString(input, range,
                    ty.optional_payload().is_some()), at)
            }
            hir::JsonShape::Leaf(_) => leaves.next().expect("one bound value for each schema leaf"),
            hir::JsonShape::Record(class, fields) => {
                let args = fields.iter().map(|field| self.construct_json_record(field, leaves, input, at)).collect();
                self.construct_record(*class, args, at)
            }
            hir::JsonShape::RecordList(class, item) => {
                let range = leaves.next().expect("one bound list range");
                let element = ListElement::Record(*class);
                let list = self.checked(Ty::List(element), Fallible::ListNew(element, vec![]), at);
                let zero = self.emit(Ty::Int, Op::Const(Constant::Int(0)));
                let next = self.block(vec![Ty::Int]);
                let append = self.block(vec![]);
                let done = self.block(vec![]);
                self.jump(next, vec![zero]);
                self.current = Some(next);
                let cursor = self.function.blocks[next.0].params[0];
                let pair = self.checked(Ty::Tuple(vec![Ty::Int, Ty::Int]), Fallible::JsonArrayNext(input, range, cursor), at);
                let token = self.emit(Ty::Int, Op::Extract(pair, 0));
                let cursor = self.emit(Ty::Int, Op::Extract(pair, 1));
                let has_item = self.emit(Ty::Bool, Op::Binary(Binary::Ne, token, zero));
                self.branches(has_item, append, done);
                self.current = Some(append);
                let item = self.decode_json_record(*class, item, input, Some(token), at);
                self.checked(Ty::None, Fallible::ListAppend(list, item), at);
                self.jump(next, vec![cursor]);
                self.current = Some(done);
                list
            }
        }
    }

    fn call_arguments(&mut self, args: &hir::CallArguments) -> Result<Option<Vec<ValueId>>, Diagnostic> {
        let mut values = args.source_order.iter().map(|arg| self.expression(arg).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        let Some(order) = &args.parameter_order else { return Ok(None) };
        let invalid = || Diagnostic::new("E1610 InvalidMir", Span(0),
            "call binding must select each evaluated argument exactly once");
        if order.len() != values.len() {
            return Err(invalid());
        }
        let bound = order.iter().map(|&index| values.get_mut(index).and_then(Option::take).ok_or_else(invalid))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some(bound))
    }

    fn try_except(
        &mut self,
        body: &[Statement],
        handlers: &[hir::ExceptionHandler],
        otherwise: &[Statement],
        at: Span,
    ) -> Result<(), Diagnostic> {
        if handlers.is_empty() {
            return self.statements(body);
        }
        self.function.local_exception_flow = true;
        let dispatch = self.block(vec![Ty::Int, Ty::Int]);
        self.emit(Ty::None, Op::ResetError(dispatch));
        let old_target = self.failure_target.replace(dispatch);
        self.statements(body)?;
        self.failure_target = old_target;
        if self.current.is_some() {
            self.statements(otherwise)?;
        }
        let mut joins: Vec<_> = self.current.take().into_iter().collect();
        let status = self.function.blocks[dispatch.0].params[0];
        let site = self.function.blocks[dispatch.0].params[1];
        self.current = Some(dispatch);
        for handler in handlers {
            self.exact_locals.clear();
            let fallback = handler.faults.as_ref().map(|faults| {
                let matched = self.block(vec![]);
                for fault in faults {
                    let tag = self.emit(Ty::Int, Op::Const(Constant::Int(*fault as i64)));
                    let test = self.binary(Binary::Eq, status, tag, at)?;
                    let fallthrough = self.block(vec![]);
                    self.branches(test, matched, fallthrough);
                    self.current = Some(fallthrough);
                }
                Ok::<_, Diagnostic>(self.current.replace(matched).unwrap())
            }).transpose()?;
            self.active_exceptions.push((status, site));
            self.statements(&handler.body)?;
            self.active_exceptions.pop();
            joins.extend(self.current.take());
            self.current = fallback;
            if fallback.is_none() {
                break;
            }
        }
        if self.current.is_some() {
            self.end(Term::Propagate { status, site });
        }
        self.exact_locals.clear();
        if !joins.is_empty() {
            let join = self.block(vec![]);
            for end in joins {
                self.current = Some(end);
                self.jump(join, vec![]);
            }
            self.current = Some(join);
        }
        Ok(())
    }

    fn return_value(&mut self, value: ValueId) {
        let Some(scope) = self.finalizers.last() else {
            self.end(Term::Return(value));
            return;
        };
        let target = scope.returned.unwrap_or_else(|| {
            let target = self.block(vec![self.function.result.clone()]);
            self.finalizers.last_mut().unwrap().returned = Some(target);
            target
        });
        self.jump(target, vec![value]);
    }

    fn loop_exit(&mut self, target: BlockId) {
        let Some(index) = self.finalizers.iter().rposition(|scope| scope.loop_depth >= self.loops.len()) else {
            self.jump(target, vec![]);
            return;
        };
        let handler = self.finalizers[index].loop_exits.get(&target).copied().unwrap_or_else(|| {
            let handler = self.block(vec![]);
            self.finalizers[index].loop_exits.insert(target, handler);
            handler
        });
        self.jump(handler, vec![]);
    }

    fn try_finally(
        &mut self,
        body: &[Statement],
        handlers: &[hir::ExceptionHandler],
        otherwise: &[Statement],
        finally: &[Statement],
        at: Span,
    ) -> Result<(), Diagnostic> {
        if finally.is_empty() {
            return self.try_except(body, handlers, otherwise, at);
        }
        self.function.local_exception_flow = true;
        let exceptional = self.block(vec![Ty::Int, Ty::Int]);
        self.emit(Ty::None, Op::ResetError(exceptional));
        let outer_failure = self.failure_target.replace(exceptional);
        self.finalizers.push(FinallyScope {
            loop_depth: self.loops.len(),
            returned: None,
            loop_exits: BTreeMap::new(),
        });
        self.try_except(body, handlers, otherwise, at)?;
        let scope = self.finalizers.pop().unwrap();
        self.failure_target = outer_failure;
        self.exact_locals.clear();
        if self.current.is_some() {
            self.statements(finally)?;
        }
        let normal = self.current.take();
        if let Some(returned) = scope.returned {
            self.exact_locals.clear();
            self.current = Some(returned);
            let value = self.function.blocks[returned.0].params[0];
            self.statements(finally)?;
            if self.current.is_some() {
                self.return_value(value);
            }
        }
        for (target, route) in scope.loop_exits {
            self.exact_locals.clear();
            self.current = Some(route);
            self.statements(finally)?;
            if self.current.is_some() {
                self.loop_exit(target);
            }
        }
        self.exact_locals.clear();
        self.current = Some(exceptional);
        let status = self.function.blocks[exceptional.0].params[0];
        let site = self.function.blocks[exceptional.0].params[1];
        if self.function.failure_targets.values().any(|target| *target == exceptional) {
            self.active_exceptions.push((status, site));
            self.statements(finally)?;
            self.active_exceptions.pop();
        }
        if self.current.is_some() {
            self.end(Term::Propagate { status, site });
        }
        self.exact_locals.clear();
        self.current = normal;
        Ok(())
    }

    fn iteration_binding(&self, local: LocalId) -> Option<ValueId> {
        self.dict_iterations.iter().rev().find_map(|context| {
            if context.key_local == Some(local) {
                Some(context.key)
            } else if context.dict_local == Some(local) {
                Some(context.dict)
            } else {
                None
            }
        })
    }

    fn current_dict_entry(&self, dict: ValueId, key: ValueId) -> Option<(ValueId, ValueId)> {
        self.dict_iterations.iter().rev().find_map(|context| {
            (context.dict == dict && context.key == key).then_some((context.row, context.guard))
        })
    }

    fn statement(&mut self, statement: &Statement) -> Result<(), Diagnostic> {
        match statement {
            Statement::StoreDict { dict, key, value } => {
                let at = dict.span;
                // Local reference loads and literal keys have no user effects.
                // Keep the right-hand lookup so absence still reports KeyError.
                if matches!(dict.ty, Ty::Dict(item) if item.managed_value())
                    && let Expr::DictRead(source, index) = &value.kind
                    && matches!((&dict.kind, &source.kind), (Expr::Read(a), Expr::Read(b)) if a == b)
                    && (matches!((&key.kind, &index.kind), (Expr::Read(a), Expr::Read(b)) if a == b)
                        || matches!((&key.kind, &index.kind), (Expr::String(a), Expr::String(b)) if a == b)
                        || matches!((&key.kind, &index.kind),
                            (Expr::Constant(Constant::Int(a)), Expr::Constant(Constant::Int(b))) if a == b))
                {
                    self.expression(value)?;
                    return Ok(());
                }
                let value = self.expression(value)?;
                let dict = self.expression(dict)?;
                let key = self.expression(key)?;
                if let Some((row, guard)) = self.current_dict_entry(dict, key) {
                    if self.function.values[value.0].reference() {
                        self.checked(Ty::None, Fallible::DictReplacePresent(dict, row, value, guard), at);
                    } else {
                        self.emit(Ty::None, Op::DictWritePresent(dict, row, value, guard));
                    }
                } else {
                    self.checked(Ty::None, Fallible::DictSet(dict, key, value), at);
                }
            }
            Statement::DeleteDict { dict, key } => {
                let at = dict.span;
                let dict = self.expression(dict)?;
                let key = self.expression(key)?;
                self.checked(Ty::None, Fallible::DictDelete(dict, key), at);
            }
            Statement::StartContainerIterator { iterator, source } => {
                let source = self.expression(source)?;
                let initial = if matches!(self.ty(source), Ty::Dict(_)) { -1 } else { 0 };
                self.emit(Ty::None, Op::Store(iterator.container, source));
                let first = self.emit(Ty::Int, Op::Const(Constant::Int(initial)));
                self.emit(Ty::None, Op::Store(iterator.cursor, first));
            }
            Statement::ForContainerIterator { iterator, target, body, otherwise } => {
                self.exact_locals.clear();
                let test = self.block(vec![]);
                let done = self.block(vec![]);
                let exhausted = if otherwise.is_empty() { done } else { self.block(vec![]) };
                self.jump(test, vec![]);
                self.current = Some(test);
                let item = self.container_iterator_item(*iterator, exhausted, Span(0));
                self.emit(Ty::None, Op::Store(*target, item));
                self.loops.push((test, done));
                self.statements(body)?;
                self.loops.pop();
                if self.current.is_some() {
                    self.jump(test, vec![]);
                }
                self.finish_for(exhausted, done, otherwise)?;
            }
            Statement::ForDict { target, dict, body, otherwise } => {
                let at = dict.span;
                let dict_local = match dict.kind {
                    Expr::Read(local) if !assigns_local(body, local) => Some(local),
                    _ => None,
                };
                let dict = self.expression(dict)?;
                self.exact_locals.clear();
                let scan = self.emit(Ty::Tuple(vec![Ty::Int, Ty::Bool]), Op::DictScan(dict));
                let first = self.emit(Ty::Int, Op::Const(Constant::Int(-1)));
                let test = self.block(vec![Ty::Int]);
                let run = self.block(vec![]);
                let next = self.block(vec![]);
                let done = self.block(vec![]);
                let exhausted = if otherwise.is_empty() { done } else { self.block(vec![]) };
                self.jump(test, vec![first]);
                self.current = Some(test);
                let previous = self.function.blocks[test.0].params[0];
                let row = self.emit(Ty::Int, Op::DictNext(dict, previous, scan));
                let guard = self.emit(Ty::Bool, Op::DictHasEntry(dict, row));
                self.branches(guard, run, exhausted);
                self.current = Some(run);
                let Ty::Dict(item) = self.ty(dict) else {
                    unreachable!()
                };
                let key = if item.string_key() {
                    self.checked(Ty::Str, Fallible::DictStringKey(dict, row, guard), at)
                } else {
                    self.emit(Ty::Int, Op::DictKeyAt(dict, row, guard))
                };
                self.emit(Ty::None, Op::Store(*target, key));
                self.dict_iterations.push(DictIteration {
                    dict_local,
                    key_local: (!assigns_local(body, *target)).then_some(*target),
                    dict,
                    key,
                    row,
                    guard,
                });
                self.loops.push((next, done));
                self.statements(body)?;
                self.loops.pop();
                self.dict_iterations.pop();
                if self.current.is_some() {
                    self.jump(next, vec![]);
                }
                self.current = Some(next);
                self.jump(test, vec![row]);
                self.finish_for(exhausted, done, otherwise)?;
            }
            Statement::StoreElement {
                list,
                index,
                value,
                update,
            } => {
                let at = list.span;
                let (list, index, value) = if let Some(op) = update {
                    let list = self.expression(list)?;
                    let index = self.expression(index)?;
                    let Ty::List(element) = self.ty(list) else {
                        unreachable!()
                    };
                    let old = self.checked(element.ty(), Fallible::ListRead(list, index), at);
                    let rhs = self.expression(value)?;
                    (list, index, self.binary(*op, old, rhs, at)?)
                } else {
                    let value = self.expression(value)?;
                    (self.expression(list)?, self.expression(index)?, value)
                };
                self.checked(Ty::None, Fallible::ListWrite(list, index, value), at);
            }
            Statement::Assign(id, expression) => {
                let value = self.expression(expression)?;
                self.emit(Ty::None, Op::Store(*id, value));
                match self.exact_ints.get(&value).copied() {
                    Some(value) => {
                        self.exact_locals.insert(*id, value);
                    }
                    None => {
                        self.exact_locals.remove(id);
                    }
                }
            }
            Statement::StoreField {
                record,
                field,
                value,
                update,
            } => {
                let (address, scalar) = if let Some(op) = update {
                    let address = self.expression(record)?;
                    let previous = self.read_field(value.ty.clone(), address, *field, value.span);
                    let incoming = self.expression(value)?;
                    (address, self.binary(*op, previous, incoming, value.span)?)
                } else {
                    let scalar = self.expression(value)?;
                    (self.expression(record)?, scalar)
                };
                if self.function.values[scalar.0].optional_payload().is_some()
                    && self.function.values[scalar.0].reference()
                {
                    self.checked(Ty::None, Fallible::OptionalFieldWrite(address, *field, scalar), value.span);
                } else if self.function.values[scalar.0] == Ty::Str {
                    self.checked(Ty::None, Fallible::StringFieldWrite(address, *field, scalar), value.span);
                } else {
                    self.emit(Ty::None, Op::StoreField(address, *field, scalar));
                }
            }
            Statement::Evaluate(expression) => {
                self.expression(expression)?;
            }
            Statement::Return(expression) => {
                let mut value = self.expression(expression)?;
                if expression.ty.optional_payload().is_some() && expression.ty.reference() {
                    value = self.checked(expression.ty.clone(), Fallible::OptionalClone(value), expression.span);
                }
                self.return_value(value);
            }
            Statement::Raise { fault, span, message } => {
                let message = message.as_ref().map(|value| self.expression(value)).transpose()?;
                self.end(Term::Throw { fault: *fault, span: *span, message });
            }
            Statement::Reraise(span) => {
                if let Some(&(status, site)) = self.active_exceptions.last() {
                    self.end(Term::Propagate { status, site });
                } else {
                    self.end(Term::Throw { fault: Fault::NoActiveException, span: *span, message: None });
                }
            }
            Statement::Try { body, handlers, otherwise, finally, span } =>
                self.try_finally(body, handlers, otherwise, finally, *span)?,
            Statement::If { condition, yes, no } => {
                let direct_test = matches!(condition.kind, Expr::OptionalTest { .. });
                let condition = self.expression(condition)?;
                let truth = if direct_test { condition } else { self.emit(Ty::Bool, Op::Truth(condition)) };
                let (then_block, else_block) = (self.block(vec![]), self.block(vec![]));
                self.branches(truth, then_block, else_block);
                let before = self.exact_locals.clone();
                self.current = Some(then_block);
                self.statements(yes)?;
                let then_end = self.current;
                let then_facts = std::mem::replace(&mut self.exact_locals, before);
                self.current = Some(else_block);
                self.statements(no)?;
                let else_end = self.current;
                match (then_end, else_end) {
                    (Some(_), Some(_)) => self
                        .exact_locals
                        .retain(|id, value| then_facts.get(id) == Some(value)),
                    (Some(_), None) => self.exact_locals = then_facts,
                    _ => {}
                }
                if then_end.is_some() || else_end.is_some() {
                    let join = self.block(vec![]);
                    for end in [then_end, else_end].into_iter().flatten() {
                        self.current = Some(end);
                        self.jump(join, vec![]);
                    }
                    self.current = Some(join);
                }
            }
            Statement::While { condition, body } => {
                // A back-edge can change every local. Do not propagate preheader
                // values into the test or propagate body values to a zero-trip exit.
                self.exact_locals.clear();
                let (test, run, done) =
                    (self.block(vec![]), self.block(vec![]), self.block(vec![]));
                self.jump(test, vec![]);
                self.current = Some(test);
                let condition = self.expression(condition)?;
                let truth = self.emit(Ty::Bool, Op::Truth(condition));
                self.branches(truth, run, done);
                self.current = Some(run);
                self.loops.push((test, done));
                self.statements(body)?;
                self.loops.pop();
                if self.current.is_some() {
                    self.jump(test, vec![]);
                }
                self.current = Some(done);
                self.exact_locals.clear();
            }
            Statement::For { target, stop, body, otherwise }
            | Statement::ForList {
                target,
                list: stop,
                body,
                otherwise,
            } => {
                let is_list = matches!(statement, Statement::ForList { .. });
                let stop = self.expression(stop)?;
                self.exact_locals.clear();
                let zero = self.emit(Ty::Int, Op::Const(Constant::Int(0)));
                let (test, run, next, done) = (
                    self.block(vec![Ty::Int]),
                    self.block(vec![]),
                    self.block(vec![]),
                    self.block(vec![]),
                );
                let exhausted = if otherwise.is_empty() { done } else { self.block(vec![]) };
                self.jump(test, vec![zero]);
                self.current = Some(test);
                let cursor = self.function.blocks[test.0].params[0];
                let condition = if is_list {
                    self.emit(Ty::Bool, Op::ListHasIndex(stop, cursor))
                } else {
                    self.emit(Ty::Bool, Op::Binary(Binary::Lt, cursor, stop))
                };
                self.branches(condition, run, exhausted);
                self.current = Some(run);
                let item = if is_list {
                    let ty = self.function.locals[target.0].clone();
                    if ty.reference() {
                        self.checked(ty, Fallible::ListRead(stop, cursor), Span(0))
                    } else {
                        self.emit(ty, Op::ListReadGuarded(stop, cursor, condition))
                    }
                } else {
                    cursor
                };
                self.emit(Ty::None, Op::Store(*target, item));
                self.loops.push((next, done));
                self.statements(body)?;
                self.loops.pop();
                if self.current.is_some() {
                    self.jump(next, vec![]);
                }
                self.current = Some(next);
                let successor = if is_list {
                    self.emit(Ty::Int, Op::ListAdvance(cursor, condition))
                } else {
                    let one = self.emit(Ty::Int, Op::Const(Constant::Int(1)));
                    self.checked(Ty::Int, Fallible::Binary(Binary::Add, cursor, one), Span(0))
                };
                self.jump(test, vec![successor]);
                self.finish_for(exhausted, done, otherwise)?;
            }
            Statement::Break => self.loop_exit(self.loops.last().unwrap().1),
            Statement::Continue => self.loop_exit(self.loops.last().unwrap().0),
        }
        Ok(())
    }

    fn container_iterator_item(
        &mut self,
        iterator: hir::ContainerIterator,
        exhausted: BlockId,
        at: Span,
    ) -> ValueId {
        let inspect = self.block(vec![]);
        let item = self.block(vec![]);
        let mark_exhausted = self.block(vec![]);
        let cursor = self.emit(Ty::Int, Op::Load(iterator.cursor));
        let ty = self.function.locals[iterator.container.0].clone();
        let marker = if matches!(ty, Ty::Dict(_)) { -2 } else { -1 };
        let marker = self.emit(Ty::Int, Op::Const(Constant::Int(marker)));
        let stopped = self.emit(Ty::Bool, Op::Binary(Binary::Eq, cursor, marker));
        self.branches(stopped, exhausted, inspect);
        self.current = Some(inspect);
        let container = self.emit(ty.clone(), Op::Load(iterator.container));
        let (row, has_item) = if matches!(ty, Ty::Dict(_)) {
            let row = self.emit(Ty::Int, Op::DictIteratorNext(container, cursor));
            (row, self.emit(Ty::Bool, Op::DictHasEntry(container, row)))
        } else {
            (cursor, self.emit(Ty::Bool, Op::ListHasIndex(container, cursor)))
        };
        self.branches(has_item, item, mark_exhausted);
        self.current = Some(mark_exhausted);
        self.emit(Ty::None, Op::Store(iterator.cursor, marker));
        self.jump(exhausted, vec![]);
        self.current = Some(item);
        let (value, successor) = match ty {
            Ty::List(element) => {
                let ty = element.ty();
                let value = if ty.reference() {
                    self.checked(ty, Fallible::ListRead(container, row), at)
                } else {
                    self.emit(ty, Op::ListReadGuarded(container, row, has_item))
                };
                let successor = self.emit(Ty::Int, Op::ListAdvance(cursor, has_item));
                (value, successor)
            }
            Ty::Dict(layout) => {
                let key = if layout.string_key() {
                    self.checked(Ty::Str, Fallible::DictStringKey(container, row, has_item), at)
                } else {
                    self.emit(Ty::Int, Op::DictKeyAt(container, row, has_item))
                };
                (key, row)
            }
            _ => unreachable!(),
        };
        self.emit(Ty::None, Op::Store(iterator.cursor, successor));
        value
    }

    fn finish_for(&mut self, exhausted: BlockId, done: BlockId, otherwise: &[Statement])
        -> Result<(), Diagnostic>
    {
        self.exact_locals.clear();
        if exhausted != done {
            self.current = Some(exhausted);
            self.statements(otherwise)?;
            if self.current.is_some() {
                self.jump(done, vec![]);
            }
        }
        self.current = Some(done);
        self.exact_locals.clear();
        Ok(())
    }

    fn read_field(&mut self, ty: Ty, base: ValueId, field: usize, at: Span) -> ValueId {
        if ty == Ty::Str {
            self.checked(ty, Fallible::StringFieldRead(base, field), at)
        } else if ty.optional_payload().is_some() && ty.reference() {
            self.checked(ty, Fallible::OptionalFieldRead(base, field), at)
        } else {
            self.emit(ty, Op::Field(base, field))
        }
    }

    fn statements(&mut self, statements: &[Statement]) -> Result<(), Diagnostic> {
        for statement in statements {
            if self.current.is_none() {
                break;
            }
            self.statement(statement)?;
        }
        Ok(())
    }
}

fn field_record_classes(records: &[hir::Record]) -> BTreeSet<usize> {
    let mut classes = BTreeSet::new();
    for (class, declaration) in records.iter().enumerate() {
        for (_, field) in &declaration.fields {
            let payload = field.optional_payload().unwrap_or(field);
            if let Ty::Record(child) = payload {
                classes.extend([class, *child]);
            } else if *payload == Ty::Str || payload.container_field_layout().is_some() {
                classes.insert(class);
                classes.extend(storage_record_class(payload));
            }
        }
    }
    classes
}

pub(crate) fn storage_record_class(ty: &Ty) -> Option<usize> {
    let ty = ty.optional_payload().unwrap_or(ty);
    record_lists::container_class(ty)
        .or_else(|| ty.nested_element().as_ref().and_then(record_lists::container_class))
}

fn optional_payloads<'a>(unit: impl Iterator<Item = &'a Function> + 'a) -> impl Iterator<Item = &'a Ty> + 'a {
    unit.flat_map(|function| function.values.iter().chain(&function.locals).chain(std::iter::once(&function.result)))
        .filter_map(Ty::optional_payload)
}

fn nested_container_types<'a>(unit: impl Iterator<Item = &'a Function> + 'a)
    -> impl Iterator<Item = Ty> + 'a {
    unit.flat_map(|function| function.values.iter().chain(&function.locals).chain(std::iter::once(&function.result)))
        .filter_map(|ty| ty.nested_element().map(|element| (ty.clone(), element)))
        .flat_map(|(outer, inner)| [outer, inner])
}

pub fn lower(program: hir::Program) -> Result<VerifiedMir, Diagnostic> {
    lower_with_export(program, None)
}

fn lower_with_export(program: hir::Program, export: Option<&str>) -> Result<VerifiedMir, Diagnostic> {
    lower_with_exports(program, export.as_slice())
}

fn lower_with_exports(program: hir::Program, exports: &[&str]) -> Result<VerifiedMir, Diagnostic> {
    let lower_functions = |classes: &BTreeSet<usize>| {
        let lower_function = |hir: &hir::Function| {
            let mut builder = Builder::new(hir);
            builder.heap_record_classes.clone_from(classes);
            builder.statements(&hir.body)?;
            Ok::<_, Diagnostic>(builder.function)
        };
        let mut functions = program.functions.iter().map(lower_function).collect::<Result<Vec<_>, _>>()?;
        let mut entry = lower_function(&program.entry)?;
        order_callees_first(&mut functions, &mut entry)?;
        Ok::<_, Diagnostic>((functions, entry))
    };
    let (mut functions, mut entry) = lower_functions(&BTreeSet::new())?;
    let mut classes = field_record_classes(&program.records);
    classes.extend(nested_container_types(functions.iter().chain(std::iter::once(&entry)))
        .filter_map(|ty| storage_record_class(&ty)));
    classes.extend(optional_payloads(functions.iter().chain(std::iter::once(&entry)))
        .filter_map(|ty| match ty { Ty::Record(class) => Some(*class), _ => storage_record_class(ty) }));
    let modes = record_lists::select(&functions, &entry, &classes);
    for (class, span) in program.functions.iter().chain(std::iter::once(&program.entry))
        .flat_map(|function| &function.recurrent_records)
    {
        if !classes.contains(class) && modes.get(class) != Some(&record_lists::Mode::Shared) {
            return Err(Diagnostic::new("E1607 RecordLiveAcrossIteration", *span,
                "record alias may outlive an iteration without independent ownership"));
        }
    }
    classes.extend(modes.into_iter()
        .filter_map(|(class, mode)| (mode != record_lists::Mode::Borrowed).then_some(class)));
    if !classes.is_empty() {
        (functions, entry) = lower_functions(&classes)?;
    }
    if exports.is_empty() {
        verify::freeze(program.language, functions, program.records, entry)
    } else {
        let roots = exports.iter().map(|&name| {
            functions.iter().position(|function| function.name == name)
                .ok_or_else(|| Diagnostic::new("E1610 InvalidMir", Span(0), "service export is missing"))
        }).collect::<Result<Vec<_>, _>>()?;
        verify::freeze_with_exports(program.language, functions, program.records, entry, &roots)
    }
}

fn order_callees_first(functions: &mut Vec<Function>, entry: &mut Function) -> Result<(), Diagnostic> {
    let dependencies: Vec<BTreeSet<usize>> = functions.iter().map(|function| {
        function.blocks.iter().filter_map(|block| match block.end {
            Some(Term::Try { operation: Fallible::Call(id, _), .. }) => Some(id),
            _ => None,
        }).collect()
    }).collect();
    if dependencies.iter().enumerate().all(|(id, deps)| deps.iter().all(|&callee| callee < id)) {
        return Ok(());
    }
    let mut callers = vec![Vec::new(); functions.len()];
    let mut remaining: Vec<_> = dependencies.iter().map(BTreeSet::len).collect();
    let mut ready = BTreeSet::new();
    for (id, deps) in dependencies.iter().enumerate() {
        if deps.is_empty() {
            ready.insert(id);
        }
        for &callee in deps {
            callers.get_mut(callee).ok_or_else(|| {
                Diagnostic::new("E1610 InvalidMir", Span(0), "call target does not exist")
            })?.push(id);
        }
    }
    let mut order = Vec::new();
    while let Some(id) = ready.pop_first() {
        order.push(id);
        for &caller in &callers[id] {
            remaining[caller] -= 1;
            if remaining[caller] == 0 {
                ready.insert(caller);
            }
        }
    }
    if order.len() != functions.len() {
        let site = functions.iter().zip(&remaining).filter(|(_, count)| **count > 0)
            .flat_map(|(function, _)| &function.blocks)
            .find_map(|block| match block.end {
                Some(Term::Try { operation: Fallible::Call(id, _), span, .. }) if remaining[id] > 0 => Some(span),
                _ => None,
            }).unwrap_or(Span(0));
        return Err(Diagnostic::new("E1602 DynamicBinding", site, "recursive native calls are unsupported"));
    }
    let mut permutation = vec![0; functions.len()];
    for (new, &old) in order.iter().enumerate() {
        permutation[old] = new;
    }
    let mut old: Vec<_> = std::mem::take(functions).into_iter().map(Some).collect();
    functions.extend(order.into_iter().map(|id| old[id].take().unwrap()));
    for function in functions.iter_mut().chain(std::iter::once(entry)) {
        for block in &mut function.blocks {
            if let Some(Term::Try { operation: Fallible::Call(id, _), .. }) = &mut block.end {
                *id = *permutation.get(*id).ok_or_else(|| {
                    Diagnostic::new("E1610 InvalidMir", Span(0), "call target does not exist")
                })?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CompileOptions, analyze};

    fn hir(source: &str) -> hir::Program {
        analyze(
            source,
            "test.py",
            CompileOptions {
                language: Language::Native,
                bridge_probe: false,
            },
        )
        .unwrap()
    }

    fn plan(source: &str) -> VerifiedMir {
        lower(hir(source)).unwrap()
    }

    const RECORD_LIST_CLASS: &str = "class Item:\n    value: int\n    def __init__(self, value: int) -> None:\n        self.value = value\n";

    const CONTAINER_FIELD_CLASS: &str = "class Bag:\n    items: list[int]\n    def __init__(self, items: list[int]) -> None:\n        self.items = items\n";

    #[test]
    fn container_field_layout_requires_a_shared_descriptor_and_return() {
        let source = format!("{CONTAINER_FIELD_CLASS}\ndef extract(bag: Bag) -> list[int]:\n    return bag.items\nbag = Bag([1])\nprint(extract(bag)[0])\n");
        let verified = plan(&source);
        assert_eq!(verified.entry.memory.field_containers, vec![Ty::List(ListElement::Int)]);
        assert_eq!(verified.functions[0].memory.result, memory::ReturnAbi::SharedHeap);
        assert!(verified.entry.memory.stack_lists.is_empty());
        assert_eq!(verified.record_field_modes[0][&0], record_lists::Mode::Shared);
    }

    #[test]
    fn container_field_verifier_rejects_a_nonshared_return_descriptor() {
        let source = format!("{CONTAINER_FIELD_CLASS}\ndef extract(bag: Bag) -> list[int]:\n    return bag.items\nbag = Bag([1])\nprint(extract(bag)[0])\n");
        let mut verified = plan(&source);
        let function = &mut verified.functions[0];
        function.memory.result = memory::ReturnAbi::BorrowedFromArg(0);
        let verified_blocks = BTreeSet::from_iter(std::iter::once(BlockId(0))
            .chain(memory::downstream(function, BlockId(0))));
        assert!(memory::verify_container_field_owners(function, &[], &verified_blocks,
            &[Ty::List(ListElement::Int)]).is_err());
    }

    #[test]
    fn container_return_can_move_the_replaced_field_owner() {
        let source = format!("{CONTAINER_FIELD_CLASS}\ndef exchange(bag: Bag) -> list[int]:\n    saved = bag.items\n    bag.items = [5]\n    return saved\nprint(exchange(Bag([1]))[0])\n");
        let mut verified = plan(&source);
        let function = &mut verified.functions[0];
        assert_eq!(function.memory.replaced_container_returns.len(), 1);
        let read = *function.memory.replaced_container_returns.values().next().unwrap();
        assert!(function.memory.cleanups.values()
            .any(|cleanup| cleanup.transfer == Some(memory::OwnerSlot::Loaded(read))));
        function.memory.replaced_container_returns.clear();
        let blocks = BTreeSet::from_iter(std::iter::once(BlockId(0))
            .chain(memory::downstream(function, BlockId(0))));
        assert!(memory::verify_container_field_owners(function, &[], &blocks,
            &[Ty::List(ListElement::Int)]).is_err());
    }

    #[test]
    fn string_field_read_requires_an_independent_token() {
        let mut verified = plan("class Text:\n    label: str\n    def __init__(self, label: str) -> None:\n        self.label = label\ndef save(parent: Text) -> str:\n    return parent.label\nprint(save(Text('a')))\n");
        let function = &mut verified.functions[0];
        assert!(function.memory.string_result.owns());
        let read = function.blocks.iter().position(|block| matches!(block.end, Some(Term::Try {
            operation: Fallible::StringFieldRead(..), ..
        }))).unwrap();
        assert!(function.memory.owner_slots.remove(&memory::OwnerSlot::Returned(BlockId(read))));
        let blocks = BTreeSet::from_iter(std::iter::once(BlockId(0))
            .chain(memory::downstream(function, BlockId(0))));
        assert!(memory::verify_cleanups(function, &[], &blocks).is_err());
    }

    #[test]
    fn nested_pop_transfers_a_shared_descriptor() {
        let mut verified = plan("def take() -> list[int]:\n    outer: list[list[int]] = [[3]]\n    return outer.pop()\nprint(take()[0])\n");
        let function = &mut verified.functions[0];
        let site = function.blocks.iter().position(|block| matches!(block.end, Some(Term::Try {
            operation: Fallible::ListPopLast(..), ..
        }))).unwrap();
        let owner = memory::OwnerSlot::Returned(BlockId(site));
        assert!(function.memory.list_owners.contains(&owner));
        assert!(function.memory.shared_slots.remove(&owner));
        let blocks = BTreeSet::from_iter(std::iter::once(BlockId(0))
            .chain(memory::downstream(function, BlockId(0))));
        assert!(memory::verify_container_field_owners(function, &[], &blocks,
            &[Ty::List(ListElement::IntList), Ty::List(ListElement::Int)]).is_err());
    }

    #[test]
    fn string_container_field_rejects_a_different_slot_layout() {
        let mut verified = plan("class Bag:\n    items: list[str]\n    def __init__(self, items: list[str]) -> None:\n        self.items = items\nbag = Bag([\"value\"])\nprint(bag.items[0])\n");
        let index = verified.entry.values.iter().position(|ty| *ty == Ty::List(ListElement::Str)).unwrap();
        assert_eq!(verified.reference_list_layouts[0].values[index], list_layout::RefListLayout::Packed);
        verified.reference_list_layouts[0].values[index] = list_layout::RefListLayout::Wide;
        let reachable = vec![BTreeSet::from_iter(std::iter::once(BlockId(0))
            .chain(memory::downstream(&verified.entry, BlockId(0))))];
        assert!(!list_layout::boundaries_agree(&[], &verified.entry, &reachable,
            &verified.live_functions, &verified.reference_list_layouts));
    }

    #[test]
    fn string_container_field_keeps_wide_slots_for_unbounded_writes_from_an_alias() {
        let verified = plan("class Bag:\n    items: list[str]\n    def __init__(self, items: list[str]) -> None:\n        self.items = items\nvalues = [\"value\"]\nbag = Bag(values)\nvalues.append(bag.items[0])\nprint(bag.items[1])\n");
        assert_eq!(verified.reference_list_layouts[0].field_list, list_layout::RefListLayout::Wide);
    }

    #[test]
    fn record_container_field_rejects_borrowed_element_cleanup() {
        let source = format!("{RECORD_LIST_CLASS}\nclass Bag:\n    items: list[Item]\n    def __init__(self, items: list[Item]) -> None:\n        self.items = items\nbag = Bag([Item(1)])\nprint(bag.items[0].value)\n");
        let mut verified = plan(&source);
        let function = &mut verified.entry;
        assert_eq!(function.memory.record_list_modes[&0], record_lists::Mode::Shared);
        function.memory.record_list_modes.insert(0, record_lists::Mode::Borrowed);
        let reachable = BTreeSet::from_iter(std::iter::once(BlockId(0))
            .chain(memory::downstream(function, BlockId(0))));
        assert!(memory::verify_container_field_owners(function, &[], &reachable,
            &[Ty::List(ListElement::Record(0))]).is_err());
    }

    #[test]
    fn record_list_slots_have_verified_borrow_move_or_shared_contracts() {
        use record_lists::Mode;
        let ty = Ty::List(ListElement::Record(0));
        let borrowed = plan(&format!("{RECORD_LIST_CLASS}\nitem = Item(1)\nxs = [item, item]\nitem.value = 2\nprint(xs[0].value)\n"));
        assert_eq!(borrowed.entry.memory.record_list_mode(&ty), Some(Mode::Borrowed));
        assert!(borrowed.entry.memory.owner_slots.is_empty());

        let owned = plan(&format!("{RECORD_LIST_CLASS}\nxs: list[Item] = []\nfor i in range(3):\n    xs.append(Item(i))\nprint(xs.pop().value)\n"));
        assert_eq!(owned.entry.memory.record_list_mode(&ty), Some(Mode::Owned));
        assert!(owned.entry.memory.record_slot_moves.values().any(|places| places.len() == 1));
        assert!(owned.entry.memory.shared_slots.is_empty());

        let shared = plan(&format!("{RECORD_LIST_CLASS}\ndef take(xs: list[Item]) -> Item:\n    return xs.pop()\nxs = [Item(1)]\nprint(take(xs).value)\n"));
        assert_eq!(shared.entry.memory.record_list_mode(&ty), Some(Mode::Shared));
        assert_eq!(shared.functions[0].memory.result, memory::ReturnAbi::SharedHeap);
        assert!(shared.entry.memory.shared_slots.iter().any(|slot| matches!(slot, memory::OwnerSlot::Constructor(_))));
    }

    #[test]
    fn record_dictionary_sharing_reaches_list_and_record_return() {
        let verified = plan(&format!("{RECORD_LIST_CLASS}\ndef get(d: dict[str, Item]) -> Item:\n    return d['x']\nitem = Item(1)\nxs = [item]\na: dict[int, Item] = {{1: item}}\nb: dict[str, Item] = {{'x': a[1]}}\nxs.append(get(b))\nprint(xs[0].value)\n"));
        assert_eq!(verified.entry.memory.record_list_mode(&Ty::List(ListElement::Record(0))),
            Some(record_lists::Mode::Shared));
        assert_eq!(verified.functions[0].memory.result, memory::ReturnAbi::SharedHeap);
        let blocks = (0..verified.entry.blocks.len()).map(BlockId).collect();
        assert!(record_lists::calls_agree(&verified.entry, &verified.functions, &blocks));
    }

    #[test]
    fn record_dictionary_read_rejects_missing_owner_across_deletion() {
        let mut verified = plan(&format!("{RECORD_LIST_CLASS}\ndef make(n: int) -> Item:\n    return Item(n)\nd: dict[int, Item] = {{1: make(9)}}\nsaved = d[1]\ndel d[1]\nprint(saved.value)\n"));
        let read = verified.entry.blocks.iter().position(|block| matches!(&block.end,
            Some(Term::Try { operation: Fallible::DictRead(..), .. }))).unwrap();
        let owner = memory::OwnerSlot::Returned(BlockId(read));
        assert!(verified.entry.memory.owner_slots.remove(&owner));
        assert!(verified.entry.memory.shared_slots.remove(&owner));
        verified.entry.memory.record_local_moves.retain(|_, origin| *origin != BlockId(read));
        let reachable = (0..verified.entry.blocks.len()).map(BlockId).collect();
        let error = memory::verify_cleanups(&verified.entry, &verified.functions, &reachable).unwrap_err();
        assert!(error.message.contains("record dictionary read has an inconsistent ownership proof"), "{error}");
    }

    #[test]
    fn record_dictionary_borrowed_projection_and_single_owner_move() {
        let fixed = plan(&format!("{RECORD_LIST_CLASS}\nitem = Item(2)\nd: dict[str, Item] = {{'a': item}}\nprint(d['a'].value)\n"));
        assert_eq!(fixed.entry.memory.record_dict_mode(DictValue::StrRecord(0)), Some(record_lists::Mode::Borrowed));
        assert_eq!(fixed.entry.memory.fixed_dicts.len(), 1);
        assert!(fixed.entry.memory.owner_slots.is_empty());

        let unique = plan(&format!("{RECORD_LIST_CLASS}\nd: dict[int, Item] = {{}}\nfor i in range(4):\n    xs = [Item(i)]\n    d[i] = xs.pop()\nprint(d[2].value)\n"));
        assert_eq!(unique.entry.memory.record_dict_mode(DictValue::IntRecord(0)), Some(record_lists::Mode::Owned));
        assert!(unique.entry.memory.record_slot_moves.values().flatten()
            .any(|owner| matches!(owner, memory::OwnerSlot::Returned(_))));
        assert!(unique.entry.memory.shared_slots.is_empty());
    }

    #[test]
    fn record_dictionary_rechecks_shared_pop_donation() {
        let mut verified = plan(&format!("{RECORD_LIST_CLASS}\ndef make(n: int) -> Item:\n    return Item(n)\nxs = [make(3)]\nd: dict[str, Item] = {{}}\nd['one'] = xs.pop()\nprint(d['one'].value)\n"));
        assert_eq!(verified.entry.memory.record_dict_mode(DictValue::StrRecord(0)), Some(record_lists::Mode::Shared));
        assert_eq!(verified.entry.memory.shared_record_dict_moves.len(), 1);
        verified.entry.memory.shared_record_dict_moves.clear();
        let reachable = (0..verified.entry.blocks.len()).map(BlockId).collect();
        let error = memory::verify_cleanups(&verified.entry, &verified.functions, &reachable).unwrap_err();
        assert!(error.message.contains("record dictionary move does not consume a verified shared owner"), "{error}");
    }

    #[test]
    fn record_dictionary_rechecks_local_key_list_and_immediate_use() {
        let mut checked = plan(&format!(
            "{RECORD_LIST_CLASS}\ndef lookup(s: str) -> int:\n    keys: list[str] = []\n    keys.append(s + 'tail')\n    d: dict[str, Item] = {{'x': Item(2)}}\n    return d[keys[0]].value\nprint(lookup('prefix'))\n"
        ));
        let lookup = &mut checked.functions[0];
        assert_eq!(lookup.memory.borrowed_record_dict_keys.len(), 1);
        lookup.memory.borrowed_record_dict_keys.clear();
        let reachable = (0..lookup.blocks.len()).map(BlockId).collect();
        assert!(memory::verify_cleanups(lookup, &[], &reachable).unwrap_err()
            .message.contains("valid element lifetime proof"));

        let external = plan(&format!(
            "{RECORD_LIST_CLASS}\ndef lookup(keys: list[str]) -> int:\n    d: dict[str, Item] = {{'x': Item(2)}}\n    return d[keys[0]].value\nkeys: list[str] = ['x']\nprint(lookup(keys))\n"
        ));
        assert!(external.functions[0].memory.borrowed_record_dict_keys.is_empty());
    }

    #[test]
    fn fixed_record_dictionary_rechecks_owner_transfer_and_deletion() {
        let mut checked = plan(&format!(
            "{RECORD_LIST_CLASS}\ndef take(n: int) -> Item:\n    d: dict[str, Item] = {{'x': Item(n)}}\n    saved = d['x']\n    del d['x']\n    return saved\nprint(take(3).value)\n"
        ));
        let take = &mut checked.functions[0];
        assert_eq!(take.memory.fixed_record_transfers.len(), 1);
        take.memory.fixed_record_transfers.clear();
        let reachable = (0..take.blocks.len()).map(BlockId).collect();
        assert!(memory::verify_cleanups(take, &[], &reachable).unwrap_err()
            .message.contains("valid owner transfer"));

        let aliased = plan(&format!(
            "{RECORD_LIST_CLASS}\ndef take(item: Item) -> Item:\n    d: dict[str, Item] = {{'x': item}}\n    saved = d['x']\n    del d['x']\n    return saved\nprint(take(Item(3)).value)\n"
        ));
        assert!(aliased.functions[0].memory.fixed_record_transfers.is_empty());
    }

    #[test]
    fn fixed_record_dictionary_runtime_lookup_rechecks_key_set() {
        let mut checked = plan(&format!(
            "{RECORD_LIST_CLASS}\ndef lookup(key: int) -> int:\n    item = Item(3)\n    d: dict[int, Item] = {{7: item}}\n    return d[key].value\nprint(lookup(7))\n"
        ));
        let lookup = &mut checked.functions[0];
        assert_eq!(lookup.memory.fixed_dicts.len(), 1);
        *lookup.memory.dict_constant_keys.values_mut().find(|key| **key == memory::FixedKey::Int(7)).unwrap() =
            memory::FixedKey::Int(8);
        let reachable = (0..lookup.blocks.len()).map(BlockId).collect();
        assert!(memory::verify_cleanups(lookup, &[], &reachable).unwrap_err()
            .message.contains("fixed and non-escaping key set"));
    }

    #[test]
    fn record_dictionary_mutation_key_borrow_rejects_list_interference() {
        let make = |interference: &str| plan(&format!(
            "{RECORD_LIST_CLASS}\ndef replace(s: str) -> None:\n    item = Item(3)\n    keys: list[str] = []\n    keys.append(s + 'z')\n    d: dict[str, Item] = {{s + 'z': item}}\n    key = keys[0]\n    del d[key]\n{interference}    d[key] = item\nreplace('a')\n"
        ));
        let mut verified = make("");
        let replace = &mut verified.functions[0];
        assert_eq!(replace.memory.borrowed_record_dict_keys.len(), 1);
        replace.memory.borrowed_record_dict_keys.clear();
        let reachable = (0..replace.blocks.len()).map(BlockId).collect();
        assert!(memory::verify_cleanups(replace, &[], &reachable).unwrap_err()
            .message.contains("valid element lifetime proof"));
        let changed = make("    keys[0] = 'changed'\n");
        assert!(changed.functions[0].memory.borrowed_record_dict_keys.is_empty());
    }

    #[test]
    fn record_dictionary_rechecks_dense_scan_after_structural_changes() {
        let make = |body: &str| plan(&format!(
            "{RECORD_LIST_CLASS}\na = Item(1)\nb = Item(2)\nd: dict[int, Item] = {{1: a, 2: b, 1: b}}\n{body}for k in d:\n    d[k].value += 1\n"
        ));
        let mut dense = make("");
        assert_eq!(dense.entry.memory.dense_record_dict_scans.values().copied().collect::<Vec<_>>(), vec![2]);
        *dense.entry.memory.dense_record_dict_scans.values_mut().next().unwrap() = 3;
        let reachable = (0..dense.entry.blocks.len()).map(BlockId).collect();
        assert!(memory::verify_cleanups(&dense.entry, &[], &reachable).unwrap_err()
            .message.contains("unchanged live row set"));
        assert!(make("alias = d\ndel alias[1]\n").entry.memory.dense_record_dict_scans.is_empty());
    }

    #[test]
    fn record_dictionary_class_uses_complete_release_for_list_replacements() {
        let body = format!("{RECORD_LIST_CLASS}\ndef take(xs: list[Item]) -> Item:\n    return xs.pop()\ndef put(xs: list[Item], item: Item) -> None:\n    xs.append(item)\nroot = Item(1)\na: dict[int, Item] = {{1: root}}\nxs = [a[1]]\nfor i in range(3):\n    saved = take(xs)\n    put(xs, root)\n    print(saved.value)\n");
        let verified = plan(&body);
        assert!(!verified.entry.memory.record_local_moves.is_empty());
        assert!(verified.entry.memory.nonfinal_record_replacements.is_empty());
    }

    #[test]
    fn record_list_rejects_missing_read_owner_at_a_mutating_boundary() {
        let mut verified = plan(&format!("{RECORD_LIST_CLASS}\ndef preserve(xs: list[Item]) -> Item:\n    old = xs[0]\n    xs[0] = Item(2)\n    return old\nxs = [Item(1)]\nprint(preserve(xs).value)\n"));
        let function = &mut verified.functions[0];
        let block = function.blocks.iter().position(|block| matches!(&block.end,
            Some(Term::Try { operation: Fallible::ListRead(..), .. }))).unwrap();
        let owner = memory::OwnerSlot::Returned(BlockId(block));
        assert!(function.memory.owner_slots.remove(&owner));
        function.memory.shared_slots.remove(&owner);
        let reachable = (0..function.blocks.len()).map(BlockId).collect();
        let error = memory::verify_cleanups(function, &[], &reachable).unwrap_err();
        assert!(error.message.contains("inconsistent ownership proof"));
    }

    #[test]
    fn record_replacement_needs_a_separate_constructor_owner() {
        let body = format!("{RECORD_LIST_CLASS}\ndef take(xs: list[Item]) -> Item:\n    return xs.pop()\ndef put(xs: list[Item], item: Item) -> None:\n    xs.append(item)\nroot = Item(1)\nxs = [root]\nfor i in range(3):\n    saved = take(xs)\n    put(xs, root)\n    print(saved.value)\n");
        let mut verified = plan(&body);
        assert!(!verified.entry.memory.nonfinal_record_replacements.is_empty());
        let owner = verified.entry.memory.shared_slots.iter().copied()
            .find(|slot| matches!(slot, memory::OwnerSlot::Constructor(_))).unwrap();
        verified.entry.memory.shared_slots.remove(&owner);
        let reachable = (0..verified.entry.blocks.len()).map(BlockId).collect();
        let error = memory::verify_cleanups(&verified.entry, &verified.functions, &reachable).unwrap_err();
        assert!(error.message.contains("independent live owner"));

        let repeated = body.replace("    put(xs, root)", "    put(xs, Item(i))");
        let verified = plan(&repeated);
        assert!(!verified.entry.memory.record_local_moves.is_empty());
        assert!(verified.entry.memory.nonfinal_record_replacements.is_empty());
    }

    #[test]
    fn record_list_rejects_a_same_width_wrong_mode_at_a_call() {
        let mut verified = plan(&format!("{RECORD_LIST_CLASS}\ndef take(xs: list[Item]) -> Item:\n    return xs.pop()\nxs = [Item(1)]\nprint(take(xs).value)\n"));
        let blocks = (0..verified.entry.blocks.len()).map(BlockId).collect();
        assert!(record_lists::calls_agree(&verified.entry, &verified.functions, &blocks));
        verified.functions[0].memory.record_list_modes.insert(0, record_lists::Mode::Borrowed);
        assert!(!record_lists::calls_agree(&verified.entry, &verified.functions, &blocks));
    }

    #[test]
    fn fixed_record_list_recycles_only_unaliased_loop_storage() {
        let ty = Ty::List(ListElement::Record(0));
        let local = plan(&format!("{RECORD_LIST_CLASS}\nvalue = 0\nfor i in range(5):\n    a = Item(i)\n    b = Item(i + 1)\n    xs = [a, b]\n    value = xs[0].value + xs[1].value\nprint(value)\n"));
        assert_eq!(local.entry.memory.record_list_mode(&ty), Some(record_lists::Mode::Borrowed));
        assert!(!local.entry.memory.stack_lists.is_empty());
        let carried = plan(&format!("{RECORD_LIST_CLASS}\nprevious = [Item(0)]\nfor i in range(5):\n    item = Item(i)\n    print(previous[0].value)\n    previous = [item]\n"));
        assert_eq!(carried.entry.memory.record_list_mode(&ty), Some(record_lists::Mode::Shared));
    }

    #[test]
    fn record_list_append_requires_a_bound_on_every_path() {
        let source = format!("{RECORD_LIST_CLASS}\na = Item(1)\nb = Item(2)\nxs = [a]\nfor i in range(5):\n    xs.pop()\n    xs.append(b)\nprint(xs[0].value)\n");
        let mut verified = plan(&source);
        let (&site, &capacity) = verified.entry.memory.stack_lists.first_key_value().unwrap();
        assert_eq!(capacity, 1);
        assert_eq!(verified.entry.memory.bounded_record_appends.len(), 1);
        verified.entry.memory.stack_lists.insert(site, 0);
        let blocks = (0..verified.entry.blocks.len()).map(BlockId).collect();
        let error = memory::verify_cleanups(&verified.entry, &[], &blocks).unwrap_err();
        assert!(error.message.contains("fixed size"));

        let growing = plan(&source.replace("    xs.pop()\n", "    if i == 0:\n        xs.pop()\n"));
        assert!(growing.entry.memory.stack_lists.is_empty());
        assert!(growing.entry.memory.bounded_record_appends.is_empty());
    }

    #[test]
    fn record_slice_caller_storage_rejects_growth_and_prior_live_results() {
        let header = format!("{RECORD_LIST_CLASS}\ndef window(xs: list[Item], start: int) -> list[Item]:\n    return xs[start:start + 2]\na = Item(1)\nb = Item(2)\nxs = [a, b]\n");
        let local = plan(&format!("{header}for i in range(2):\n    sliced = window(xs, 0)\n    sliced[0] = b\n    print(sliced[0].value)\n"));
        assert_eq!(local.functions[0].memory.list_out_stack_capacity, Some(2));
        assert_eq!(local.entry.memory.record_slice_call_slots.len(), 1);
        let growing = plan(&format!("{header}sliced = window(xs, 0)\nsliced.append(a)\nprint(sliced[0].value)\n"));
        assert!(growing.functions[0].memory.list_out.is_none());
        assert!(growing.entry.memory.record_slice_call_slots.is_empty());
        let carried = plan(&format!("{header}sliced = window(xs, 0)\nfor i in range(2):\n    previous = sliced\n    sliced = window(xs, 0)\n    print(previous[0].value)\n"));
        assert!(carried.functions[0].memory.list_out.is_none());
    }

    #[test]
    fn record_list_rejects_an_element_class_without_a_native_layout() {
        let mut verified = plan(&format!("{RECORD_LIST_CLASS}\nxs = [Item(1)]\nprint(xs[0].value)\n"));
        let list = verified.entry.values.iter().position(|ty| matches!(ty, Ty::List(ListElement::Record(_)))).unwrap();
        verified.entry.values[list] = Ty::List(ListElement::Record(99));
        verified.entry.physical[list] = PhysicalType::from(&verified.entry.values[list]);
        rejects(verified, "record list element has no exact native class");
    }

    fn rejects(plan: VerifiedMir, expected: &str) {
        let error =
            verify::freeze(plan.language, plan.functions, plan.records, plan.entry).unwrap_err();
        assert!(error.message.contains(expected), "{error}");
    }

    #[test]
    fn optional_projection_rejects_an_unrelated_presence_proof() {
        let mut plan = plan("def score(a: int | None, b: int | None) -> int:\n    if a is not None:\n        if b is not None:\n            return a + b\n    return 0\nprint(score(1, 2))\n");
        let blocks = &mut plan.functions[0].blocks;
        let [first_proof, other_proof] = blocks.iter()
            .flat_map(|block| &block.ops)
            .filter_map(|(proof, op)| matches!(op, Op::OptionalTest(..)).then_some(*proof))
            .collect::<Vec<_>>().try_into().unwrap();
        let projection = blocks.iter_mut().flat_map(|block| &mut block.ops)
            .find_map(|(_, op)| match op {
                Op::OptionalGet(_, proof) if *proof == first_proof => Some(proof),
                _ => None,
            }).unwrap();
        *projection = other_proof;
        rejects(plan, "optional projection requires a dominating active alternative");
    }

    #[test]
    fn list_verifier_rejects_scalar_as_descriptor() {
        let mut plan = plan("xs = [7]\nprint(xs[0])\n");
        let scalar = plan
            .entry
            .blocks
            .iter()
            .flat_map(|block| &block.ops)
            .find_map(|(id, op)| matches!(op, Op::Const(Constant::Int(7))).then_some(*id))
            .unwrap();
        for block in &mut plan.entry.blocks {
            if let Some(Term::Try {
                operation: Fallible::ListRead(list, _),
                ..
            }) = &mut block.end
            {
                *list = scalar;
            }
        }
        rejects(
            plan,
            "list operation requires an initialized list reference",
        );
    }

    #[test]
    fn list_verifier_rejects_replaying_a_bounds_proof_on_the_false_edge() {
        let mut plan = plan("xs = [7]\nfor item in xs:\n    print(item)\n");
        for block in &mut plan.entry.blocks {
            if matches!(block.ops.last(), Some((_, Op::ListHasIndex(..))))
                && let Some(Term::If(_, yes, no)) = &mut block.end
            {
                std::mem::swap(yes, no);
            }
        }
        rejects(plan, "list read requires the current bounds proof");
    }

    #[test]
    fn list_owner_cleanup_is_replayed_on_error_edges() {
        let mut plan = plan("xs: list[int] = []\nxs.append(1)\nprint(xs[0])\n");
        let blocks = plan
            .entry
            .blocks
            .iter()
            .enumerate()
            .filter(|(_, block)| {
                matches!(
                    block.end,
                    Some(Term::Try {
                        operation: Fallible::ListRead(..),
                        ..
                    })
                )
            })
            .map(|(id, _)| BlockId(id))
            .collect::<Vec<_>>();
        for id in blocks {
            plan.entry
                .memory
                .cleanups
                .get_mut(&id)
                .unwrap()
                .owners
                .clear();
        }
        let reachable = plan
            .entry
            .blocks
            .iter()
            .enumerate()
            .map(|(index, _)| BlockId(index))
            .collect();
        let error = memory::verify_cleanups(&plan.entry, &[], &reachable).unwrap_err();
        assert!(error.message.contains("live ownership slots"));
    }

    #[test]
    fn reference_list_cannot_borrow_a_value_across_mutation() {
        let mut unit = plan(
            "def change(xs: list[str]) -> int:\n    xs[0] = 'changed'\n    return 1\n\
             xs: list[str] = ['old', 'next']\nxs[change(xs)] = xs[0]\n",
        );
        let function = &mut unit.entry;
        let read = function.blocks.iter().enumerate().find_map(|(index, block)| {
            matches!(&block.end, Some(Term::Try { operation: Fallible::ListRead(..), .. }))
                .then_some(BlockId(index))
        }).unwrap();
        assert!(!function.memory.borrowed_list_strings.contains(&read));
        function.memory.borrowed_list_strings.insert(read);
        let reachable = (0..function.blocks.len()).map(BlockId).collect();
        let error = memory::verify_cleanups(function, &unit.functions, &reachable).unwrap_err();
        assert!(error.message.contains("element lifetime proof"), "{error}");
    }

    #[test]
    fn reference_dictionary_cannot_borrow_a_value_across_key_evaluation() {
        let mut unit = plan(
            "def change(xs: dict[str, str]) -> str:\n    xs['a'] = 'changed'\n    return 'b'\n\
             xs: dict[str, str] = {'a': 'old'}\nxs[change(xs)] = xs['a']\n",
        );
        let function = &mut unit.entry;
        let read = function.blocks.iter().enumerate().find_map(|(index, block)| {
            matches!(&block.end, Some(Term::Try { operation: Fallible::DictRead(..), .. }))
                .then_some(BlockId(index))
        }).unwrap();
        assert!(!function.memory.borrowed_dict_strings.contains(&read));
        function.memory.borrowed_dict_strings.insert(read);
        let reachable = (0..function.blocks.len()).map(BlockId).collect();
        let error = memory::verify_cleanups(function, &unit.functions, &reachable).unwrap_err();
        assert!(error.message.contains("element lifetime proof"), "{error}");
    }

    #[test]
    fn reference_dictionary_read_requires_an_independent_owner_after_escape() {
        let mut unit = plan(
            "d: dict[str, str] = {'a': 'first'}\nvalue = d['a']\ndel d['a']\nprint(value)\n",
        );
        let function = &mut unit.entry;
        let read = function.blocks.iter().enumerate().find_map(|(index, block)| {
            matches!(&block.end, Some(Term::Try { operation: Fallible::DictRead(..), .. }))
                .then_some(BlockId(index))
        }).unwrap();
        assert!(function.memory.owner_slots.remove(&memory::OwnerSlot::Returned(read)));
        let reachable = (0..function.blocks.len()).map(BlockId).collect();
        let error = memory::verify_cleanups(function, &[], &reachable).unwrap_err();
        assert!(error.message.contains("inconsistent result owner"), "{error}");
    }

    #[test]
    fn reference_dictionary_projection_requires_static_values_and_local_read_only_use() {
        let unit = plan(
            "def read(key: str) -> str:\n    d: dict[str, str] = {'a': 'old', 'a': 'new'}\n    return d[key]\nprint(read('a'))\n",
        );
        assert_eq!(unit.functions[0].memory.fixed_dicts.len(), 1);
        let mut unit = plan(
            "def send() -> dict[str, str]:\n    return {'a': 'old'}\nprint(send()['a'])\n",
        );
        let function = &mut unit.functions[0];
        assert!(function.memory.fixed_dicts.is_empty());
        let site = function.blocks.iter().position(|block| {
            matches!(block.end, Some(Term::Try { operation: Fallible::DictNew(..), .. }))
        }).unwrap();
        function.memory.fixed_dicts.insert(BlockId(site), vec![memory::FixedKey::String(b"a".to_vec())]);
        let reachable = (0..function.blocks.len()).map(BlockId).collect();
        let error = memory::verify_cleanups(function, &[], &reachable).unwrap_err();
        assert!(error.message.contains("non-escaping key set"), "{error}");
    }

    #[test]
    fn reference_dictionary_rejects_static_proof_for_a_dynamic_parameter() {
        let mut unit = plan(
            "def add(d: dict[str, str], text: str) -> None:\n    d['value'] = text\n\
             d: dict[str, str] = {}\nadd(d, 'value')\n",
        );
        let function = &mut unit.functions[0];
        let value = function.blocks.iter().find_map(|block| match &block.end {
            Some(Term::Try { operation: Fallible::DictSet(_, _, value), .. }) => Some(*value),
            _ => None,
        }).unwrap();
        assert!(!function.memory.static_dict_keys.contains(&value));
        function.memory.static_dict_keys.insert(value);
        let reachable = (0..function.blocks.len()).map(BlockId).collect();
        let error = memory::verify_cleanups(function, &[], &reachable).unwrap_err();
        assert!(error.message.contains("static origin proof"), "{error}");
    }

    #[test]
    fn reference_list_verifies_static_element_provenance() {
        let mut unit = plan(
            "def make(text: str) -> list[str]:\n    return [text]\n\
             print(make('hello')[0])\n",
        );
        let function = &mut unit.functions[0];
        let item = function.blocks.iter().find_map(|block| {
            match &block.end {
                Some(Term::Try { operation: Fallible::ListNew(ListElement::Str, items), .. }) => Some(items[0]),
                _ => None,
            }
        }).unwrap();
        assert!(!function.memory.static_list_strings.contains(&item));
        function.memory.static_list_strings.insert(item);
        let reachable = (0..function.blocks.len()).map(BlockId).collect();
        let error = memory::verify_cleanups(function, &[], &reachable).unwrap_err();
        assert!(error.message.contains("element lifetime proof"), "{error}");
    }

    #[test]
    fn reference_stack_list_rejects_a_forged_capacity() {
        let mut unit = plan(
            "def take(prefix: str) -> str:\n    xs: list[str] = [prefix + '!']\n    return xs.pop()\n\
             print(take('hello'))\n",
        );
        let function = &mut unit.functions[0];
        let capacity = function.memory.managed_stack_lists.values_mut().next().unwrap();
        *capacity = 0;
        let reachable = (0..function.blocks.len()).map(BlockId).collect();
        let error = memory::verify_cleanups(function, &[], &reachable).unwrap_err();
        assert!(error.message.contains("fixed size and unique cleanup site"), "{error}");
    }

    #[test]
    fn short_concat_dictionary_slice_keeps_an_observable_root() {
        let cases = [
            ("", true),
            ("    print(root)\n", false),
        ];
        for (after, detached) in cases {
            let source = format!(
                "def set_value(prefix: str) -> None:\n    d: dict[str, str] = {{}}\n    root = prefix + '😀tail'\n    d['key'] = root[:1]\n{after}    print(d['key'])\nset_value('é')\n"
            );
            let unit = plan(&source);
            assert_eq!(!unit.functions[0].memory.detached_strings.is_empty(), detached);
            if detached {
                let function = &unit.functions[0];
                let window = function.strings.concat_windows.values().next().unwrap();
                let Term::Try { success, .. } = function.blocks[window.slice.0].end.as_ref().unwrap()
                    else { panic!("missing slice result"); };
                let Term::Try { span, .. } = function.blocks[success.0].end.as_ref().unwrap()
                    else { panic!("missing dictionary store"); };
                assert_eq!(window.site, *span);
            }
        }
        let unit = plan(
            "def replace(d: dict[str, str]) -> str:\n    d['old'] = 'changed'\n    return 'key'\n\
             d: dict[str, str] = {'old': 'keep'}\nroot = 'é' + '😀tail'\n\
             d[replace(d)] = root[:1]\nprint(d['key'])\n",
        );
        assert!(unit.entry.memory.detached_strings.is_empty());
    }

    #[test]
    fn reference_dict_packed_values_require_bounded_writes_across_calls() {
        let bounded = plan(
            "def put(d: dict[str, str], value: str) -> None:\n    d['key'] = value\n\
             d: dict[str, str] = {}\nput(d, '한😀'[:1])\nprint(d['key'])\n",
        );
        assert!(bounded.packed_dict_values);
        let unbounded = plan(
            "def put(d: dict[str, str], value: str) -> None:\n    d['key'] = value\n\
             d: dict[str, str] = {'key': 'static'}\nput(d, d['key'])\nprint(d['key'])\n",
        );
        assert!(!unbounded.packed_dict_values);
        assert!(!unbounded.static_dict_values);
        let replaced = plan(
            "d: dict[str, str] = {'key': 'static'}\nfor k in d:\n    d[k] = 'updated'\nprint(d['key'])\n",
        );
        assert!(replaced.packed_dict_values);
        assert!(replaced.static_dict_values);
        let replaced = plan(
            "d: dict[str, str] = {'key': 'static'}\nfor k in d:\n    d[k] = d['key']\nprint(d['key'])\n",
        );
        assert!(!replaced.packed_dict_values);
    }

    #[test]
    fn equal_stride_does_not_make_reference_list_layouts_interchangeable() {
        use list_layout::RefListLayout;
        let mut unit = plan(
            "def put(xs: list[str], item: str) -> None:\n    xs.append(item)\n\
             xs: list[str] = ['first']\nput(xs, 'second')\nprint(xs[1])\n",
        );
        let reachable = unit.functions.iter().chain(std::iter::once(&unit.entry))
            .map(|function| (0..function.blocks.len()).map(BlockId).collect())
            .collect::<Vec<_>>();
        assert!(list_layout::boundaries_agree(&unit.functions, &unit.entry, &reachable,
            &unit.live_functions, &unit.reference_list_layouts));
        assert_eq!(RefListLayout::Static.stride(), RefListLayout::Whole.stride());
        let callee = &mut unit.reference_list_layouts[0];
        assert_eq!(callee.locals[0], RefListLayout::Static);
        for layout in callee.locals.iter_mut().chain(&mut callee.values) {
            if *layout == RefListLayout::Static {
                *layout = RefListLayout::Whole;
            }
        }
        assert!(!list_layout::boundaries_agree(&unit.functions, &unit.entry, &reachable,
            &unit.live_functions, &unit.reference_list_layouts));
    }

    #[test]
    fn reference_list_sharing_is_selected_at_the_callers_string_creation() {
        let unit = plan(
            "def put(xs: list[str], text: str) -> None:\n    xs.append(text)\n\
             def make(seed: str) -> list[str]:\n    xs: list[str] = []\n    put(xs, seed + '!')\n    return xs\n\
             print(make('hello')[0])\n",
        );
        assert_eq!(unit.functions[0].memory.shared_string_params, BTreeSet::from([1]));
        assert_eq!(unit.functions[1].memory.shared_element_concats.len(), 1);
    }

    #[test]
    fn reference_list_storage_uses_all_live_callers_of_a_static_parameter() {
        let source = "
def add(xs: list[str], text: str) -> None:
    xs.append(text)
def forward(xs: list[str], text: str) -> None:
    add(xs, text)
def select(flag: bool) -> str:
    if flag:
        return 'alice'
    return '한글'
def unused(xs: list[str], prefix: str) -> None:
    forward(xs, prefix + '!')
xs: list[str] = []
forward(xs, select(int(input()) > 0))
";
        let verified = plan(source);
        assert_eq!(verified.static_list_inputs[0].len(), 1);
        assert!(verified.functions[0].memory.static_list_strings.is_empty());

        let mixed = plan(&format!("{source}unused(xs, 'hi')\n"));
        assert!(mixed.static_list_inputs[0].is_empty());
    }

    #[test]
    fn malformed_string_layout_never_reaches_codegen() {
        let mut plan = plan("print(len('한'))\n");
        let literal = plan
            .entry
            .blocks
            .iter_mut()
            .flat_map(|block| &mut block.ops)
            .find_map(|(_, op)| {
                if let Op::String(literal) = op {
                    Some(literal)
                } else {
                    None
                }
            })
            .unwrap();
        literal.length += 1;
        rejects(plan, "invalid static string storage");
    }

    #[test]
    fn static_string_payload_cannot_smuggle_a_surrogate() {
        let mut plan = plan("print(len('한'))\n");
        let literal = plan
            .entry
            .blocks
            .iter_mut()
            .flat_map(|block| &mut block.ops)
            .find_map(|(_, op)| {
                if let Op::String(literal) = op {
                    Some(literal)
                } else {
                    None
                }
            })
            .unwrap();
        literal.bytes = vec![0, 0xd8];
        rejects(plan, "invalid static string storage");
    }

    #[test]
    fn indexed_literal_rejects_an_offset_inside_a_code_point() {
        let mut plan = plan("print(len('A🙂é'))\n");
        let literal = plan
            .entry
            .blocks
            .iter_mut()
            .flat_map(|block| &mut block.ops)
            .find_map(|(_, op)| match op {
                Op::String(literal) => Some(literal),
                _ => None,
            })
            .unwrap();
        literal.representation = string::Representation::Indexed;
        literal.offsets = vec![2];
        rejects(plan, "invalid static string storage");
    }

    #[test]
    fn string_dictionary_capture_requires_the_matching_row_guard() {
        let mut unit = plan("d: dict[str, int] = {}\nd['a'] = 1\nfor key in d:\n    print(key)\n");
        let wrong_row = unit
            .entry
            .blocks
            .iter()
            .flat_map(|block| &block.ops)
            .find_map(|(value, op)| matches!(op, Op::Const(Constant::Int(1))).then_some(*value))
            .unwrap();
        let capture = unit
            .entry
            .blocks
            .iter_mut()
            .find_map(|block| match &mut block.end {
                Some(Term::Try {
                    operation: Fallible::DictStringKey(_, row, _),
                    ..
                }) => Some(row),
                _ => None,
            })
            .unwrap();
        *capture = wrong_row;
        rejects(unit, "dominating current-row proof");
    }

    #[test]
    fn an_explicit_failure_cannot_fabricate_a_string_key_error() {
        let mut unit = plan("print(1 + int(input()))\n");
        let term = unit
            .entry
            .blocks
            .iter_mut()
            .find_map(|block| match &mut block.end {
                Some(Term::Try { operation, .. }) => Some(operation),
                _ => None,
            })
            .unwrap();
        *term = Fallible::Raise(Fault::StringKey);
        rejects(unit, "initialized original key");
    }

    #[test]
    fn an_error_exit_cannot_omit_an_owned_string() {
        let mut unit = plan(
            "def prefix(s: str) -> str:\n    value = s + '🙂'\n    return value[1:2]\nprint(prefix('Aé'))\n",
        );
        let function = &mut unit.functions[0];
        let detach = *function.memory.detached_strings.first().unwrap();
        let cleanup = function.memory.cleanups.get_mut(&detach).unwrap();
        assert!(!cleanup.owners.is_empty());
        cleanup.owners.clear();
        let reachable = (0..function.blocks.len()).map(BlockId).collect();
        let error = memory::verify_cleanups(function, &[], &reachable).unwrap_err();
        assert!(error.message.contains("cleanup does not match"), "{error}");
    }

    #[test]
    fn short_concat_intermediates_stay_local_but_the_result_is_owned() {
        let unit = plan(
            "def key(i: int) -> str:\n    s = 'abcd'\n    return s[i] + s[1] + s[2] + s[3]\nprint(key(0))\n",
        );
        let f = &unit.functions[0];
        assert_eq!(f.strings.small_concats.len(), 3);
        assert_eq!(f.memory.transient_concats.len(), 2);
        assert_eq!(f.memory.string_result, memory::StringReturn::OwnedBuffer);
    }

    #[test]
    fn string_dictionary_reuses_a_read_row_only_across_scalar_evaluation() {
        let prefix = "d: dict[str, int] = {}\nd['a'] = 10\n";
        let direct = plan(&format!("{prefix}d['a'] = d['a'] + 2\nprint(d['a'])\n"));
        assert_eq!(direct.entry.memory.dict_update_reads.len(), 1);
        let mutation = format!(
            "def change(m: dict[str, int]) -> int:\n    del m['a']\n    m['a'] = 20\n    return 5\n{prefix}d['a'] = d['a'] + change(d)\nprint(d['a'])\n"
        );
        assert!(plan(&mutation).entry.memory.dict_update_reads.is_empty());
    }

    const CELL: &str = "class Cell:\n    value: int\n    def __init__(self, value: int) -> None:\n        self.value = value\n";

    #[test]
    fn identity_cannot_compare_a_scalar_as_an_address() {
        let mut unit = plan(&format!("{CELL}a = Cell(1)\nb = Cell(2)\nprint(a is b)\n"));
        let scalar = unit.entry.blocks[0].ops[0].0;
        for block in &mut unit.entry.blocks {
            for (_, op) in &mut block.ops {
                if let Op::Identity(a, _, _) = op {
                    *a = scalar;
                }
            }
        }
        rejects(
            unit,
            "identity comparison requires initialized object references",
        );
    }

    #[test]
    fn two_constructors_cannot_share_an_unverified_place() {
        let mut unit = plan(&format!("{CELL}a = Cell(1)\nb = Cell(2)\nprint(a is b)\n"));
        for block in &mut unit.entry.blocks {
            for (_, op) in &mut block.ops {
                if let Op::Record(place, _) = op {
                    *place = PlaceId(0);
                }
            }
        }
        rejects(unit, "multiple allocations share a record place");
    }

    #[test]
    fn an_error_exit_cannot_omit_a_live_owner() {
        let source = format!(
            "{CELL}def choose(flag: bool) -> Cell:\n    a = Cell(1)\n    b = Cell(2)\n    if flag:\n        return a\n    return b\na = choose(True)\nprint(a.value)\n"
        );
        let mut unit = plan(&source);
        let function = &mut unit.functions[0];
        let cleanup = function
            .memory
            .cleanups
            .values_mut()
            .find(|cleanup| cleanup.transfer.is_none() && !cleanup.owners.is_empty())
            .unwrap();
        cleanup.owners.clear();
        let reachable = (0..function.blocks.len()).map(BlockId).collect();
        let error = memory::verify_cleanups(function, &[], &reachable).unwrap_err();
        assert!(error.message.contains("cleanup does not match"), "{error}");
    }

    #[test]
    fn stale_proof_is_rejected() {
        let mut plan = plan("print(8 / 2 == 4.0)\n");
        plan.entry.revision += 1;
        rejects(plan, "stale arithmetic proof");
    }

    #[test]
    fn checked_operation_payload_must_match() {
        let mut plan = plan("print(int(input()))\n");
        let value = plan.entry.blocks[1].params[0].0;
        plan.entry.values[value] = Ty::Float;
        plan.entry.physical[value] = PhysicalType::F64;
        rejects(plan, "wrong checked success payload type");
    }

    #[test]
    fn dictionary_iteration_rejects_an_unrelated_row_proof() {
        let mut unit = plan("flag = True\nd = {1: 2}\nfor k in d:\n    print(d[k])\nprint(flag)\n");
        let unrelated = unit.entry.blocks[0]
            .ops
            .iter()
            .find_map(|(id, op)| matches!(op, Op::Const(Constant::Bool(true))).then_some(*id))
            .unwrap();
        let read = unit
            .entry
            .blocks
            .iter_mut()
            .flat_map(|block| &mut block.ops)
            .find_map(|(_, op)| match op {
                Op::DictReadPresent(_, _, proof) => Some(proof),
                _ => None,
            })
            .unwrap();
        *read = unrelated;
        rejects(
            unit,
            "dictionary row access requires a dominating current-row proof",
        );
    }

    #[test]
    fn key_error_requires_a_payload_producer() {
        let mut unit = plan("print(int(input()))\n");
        let Some(Term::Try { operation, .. }) = &mut unit.entry.blocks[0].end else {
            unreachable!();
        };
        *operation = Fallible::Raise(Fault::Key);
        rejects(unit, "KeyError requires an initialized original key");
    }

    #[test]
    fn normal_payload_cannot_gain_an_unchecked_predecessor() {
        let mut plan = plan("print(int(input()))\n");
        let source = ValueId(plan.entry.values.len());
        plan.entry.values.push(Ty::Int);
        plan.entry.physical.push(PhysicalType::I64);
        plan.entry.blocks.push(Block {
            params: vec![],
            ops: vec![(source, Op::Const(Constant::Int(2)))],
            end: Some(Term::Jump(Edge {
                target: BlockId(1),
                args: vec![source],
            })),
        });
        rejects(plan, "checked result has a second predecessor");
    }

    #[test]
    fn definition_from_one_branch_cannot_be_used_in_the_other() {
        let entry = hir("pass\n").entry;
        let mut builder = Builder::new(&entry);
        let condition = builder.emit(Ty::Bool, Op::Const(Constant::Bool(true)));
        let yes = builder.block(vec![]);
        let no = builder.block(vec![]);
        let join = builder.block(vec![]);
        builder.branches(condition, yes, no);
        builder.current = Some(yes);
        let value = builder.emit(Ty::Int, Op::Const(Constant::Int(42)));
        builder.jump(join, vec![]);
        builder.current = Some(no);
        builder.jump(join, vec![]);
        builder.current = Some(join);
        let result = builder.checked(Ty::None, Fallible::Print(value), Span(0));
        builder.end(Term::Return(result));
        let error = verify::freeze(Language::Native, vec![], vec![], builder.function).unwrap_err();
        assert!(
            error
                .message
                .contains("SSA definition does not dominate use"),
            "{error}"
        );
    }

    #[test]
    fn missing_definition_cannot_reach_lowering() {
        let mut plan = plan("print(7)\n");
        plan.entry.blocks[0].ops.clear();
        rejects(plan, "undefined SSA value");
    }

    #[test]
    fn local_must_be_initialized_even_in_synthetic_mir() {
        let mut plan = plan("x = int(input())\nprint(x)\n");
        plan.entry.blocks[1].ops[0].1 = Op::Const(Constant::None);
        rejects(plan, "load from an uninitialized place");
    }

    #[cfg(feature = "llvm")]
    #[test]
    fn distinct_edges_to_same_block_produce_valid_llvm_phi() {
        let entry = hir("pass\n").entry;
        let mut builder = Builder::new(&entry);
        let condition = builder.emit(Ty::Bool, Op::Const(Constant::Bool(true)));
        let first = builder.emit(Ty::Int, Op::Const(Constant::Int(7)));
        let second = builder.emit(Ty::Int, Op::Const(Constant::Int(8)));
        let merge = builder.block(vec![Ty::Int]);
        builder.end(Term::If(
            condition,
            Edge {
                target: merge,
                args: vec![first],
            },
            Edge {
                target: merge,
                args: vec![second],
            },
        ));
        builder.current = Some(merge);
        let value = builder.function.blocks[merge.0].params[0];
        let done = builder.checked(Ty::None, Fallible::Print(value), Span(0));
        builder.end(Term::Return(done));
        let plan = verify::freeze(Language::Native, vec![], vec![], builder.function).unwrap();
        let folder =
            std::env::temp_dir().join(format!("pyrustc-native-phi-test-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let object = folder.join("case.o");
        let result =
            crate::backend::emit(&plan, "", "edge.py", false, &object, &folder.join("case.s"))
                .unwrap();
        assert!(result.llvm.lines().any(|line| line.contains("phi i64")
            && line.contains("[ 7, %edge")
            && line.contains("[ 8, %edge")));
        let app = folder.join("case");
        assert!(
            std::process::Command::new("cc")
                .arg(&object)
                .arg("-o")
                .arg(&app)
                .status()
                .unwrap()
                .success()
        );
        let run = std::process::Command::new(app).output().unwrap();
        assert!(run.status.success());
        assert_eq!(run.stdout, b"7\n");
        std::fs::remove_dir_all(folder).unwrap();
    }
}
