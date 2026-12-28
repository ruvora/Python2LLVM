//! Finite native itertools iterators. No source replay or Python VM is used.
use crate::*;
use num_bigint::BigInt;
use num_traits::{One, ToPrimitive};
use std::cell::RefCell;
use std::rc::Rc;
mod batched;
mod cycle;
mod filter_zip;
mod groupby;
mod protocol;
mod tee;
pub use protocol::initialize_itertools;
pub(crate) use protocol::itertools_definition;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItertoolsKind {
    Count,
    Repeat,
    Cycle,
    Chain,
    Islice,
    Starmap,
    FilterFalse,
    Batched,
    ZipLongest,
    Permutations,
    Product,
    Accumulate,
    Tee,
    GroupBy,
    Grouper,
}
impl ItertoolsKind {
    pub(crate) fn builtin(self) -> BuiltinType {
        match self {
            Self::Count => BuiltinType::ItertoolsCount,
            Self::Repeat => BuiltinType::ItertoolsRepeat,
            Self::Cycle => BuiltinType::ItertoolsCycle,
            Self::Chain => BuiltinType::ItertoolsChain,
            Self::Islice => BuiltinType::ItertoolsIslice,
            Self::Starmap => BuiltinType::ItertoolsStarmap,
            Self::FilterFalse => BuiltinType::ItertoolsFilterFalse,
            Self::Batched => BuiltinType::ItertoolsBatched,
            Self::ZipLongest => BuiltinType::ItertoolsZipLongest,
            Self::Permutations => BuiltinType::ItertoolsPermutations,
            Self::Product => BuiltinType::ItertoolsProduct,
            Self::Accumulate => BuiltinType::ItertoolsAccumulate,
            Self::Tee => BuiltinType::ItertoolsTee,
            Self::GroupBy => BuiltinType::ItertoolsGroupBy,
            Self::Grouper => BuiltinType::ItertoolsGrouper,
        }
    }
}
#[derive(Clone, Debug)]
pub(crate) enum ItertoolsState {
    Count {
        current: Value,
        step: Value,
        omit_step: bool,
    },
    Repeat {
        value: Value,
        remaining: Option<usize>,
    },
    Cycle(Rc<cycle::Cycle>),
    Chain {
        outer: Option<Value>,
        active: Option<Value>,
    },
    Islice {
        source: Option<Value>,
        next: usize,
        stop: Option<usize>,
        step: usize,
        consumed: usize,
    },
    Starmap {
        function: Value,
        source: Value,
    },
    FilterFalse {
        function: Option<Value>,
        source: Value,
    },
    Batched {
        source: Option<Value>,
        size: usize,
        strict: bool,
    },
    ZipLongest(Rc<filter_zip::ZipLongest>),
    Permutations {
        pool: Rc<[Value]>,
        cursor: Rc<RefCell<PermutationCursor>>,
    },
    Product {
        pools: Rc<[Vec<Value>]>,
        cursor: Rc<RefCell<ProductCursor>>,
    },
    Accumulate {
        source: Value,
        function: Option<Value>,
        initial: Option<Value>,
        total: Option<Value>,
    },
    Tee(Rc<tee::TeeBranch>),
    GroupBy(Rc<groupby::GroupBy>),
    Grouper(groupby::Grouper),
}
impl ItertoolsState {
    pub(crate) fn edges(&self) -> Vec<Value> {
        match self {
            Self::Count { current, step, .. } => vec![current.clone(), step.clone()],
            Self::Repeat { value, .. } => vec![value.clone()],
            Self::Cycle(state) => state.edges(),
            Self::Chain { outer, active } => outer.iter().chain(active).cloned().collect(),
            Self::Islice { source, .. } => source.iter().cloned().collect(),
            Self::Starmap { function, source } => vec![function.clone(), source.clone()],
            Self::FilterFalse { function, source } => {
                std::iter::once(source).chain(function).cloned().collect()
            }
            Self::Batched { source, .. } => source.iter().cloned().collect(),
            Self::ZipLongest(state) => state.edges(),
            Self::Permutations { pool, .. } => pool.to_vec(),
            Self::Product { pools, .. } => pools.iter().flatten().cloned().collect(),
            Self::Tee(branch) => branch.edges(),
            Self::GroupBy(state) => state.edges(),
            Self::Grouper(state) => state.edges(),
            Self::Accumulate {
                source,
                function,
                initial,
                total,
            } => std::iter::once(source)
                .chain(function)
                .chain(initial)
                .chain(total)
                .cloned()
                .collect(),
        }
    }
}

#[derive(Debug)]
pub(crate) struct PermutationCursor {
    indices: Vec<usize>,
    cycles: Vec<usize>,
    pending: bool,
    exhausted: bool,
}

impl PermutationCursor {
    fn new(size: usize, width: usize) -> Option<Self> {
        // CPython's counter allocation rejects sizes outside its signed byte
        // range even when the requested permutation width exceeds the pool.
        if width > isize::MAX as usize / std::mem::size_of::<usize>() {
            return None;
        }
        if width > size {
            return Some(Self {
                indices: Vec::new(),
                cycles: Vec::new(),
                pending: false,
                exhausted: true,
            });
        }
        let mut indices = Vec::new();
        indices.try_reserve_exact(size).ok()?;
        indices.extend(0..size);
        let mut cycles = Vec::new();
        cycles.try_reserve_exact(width).ok()?;
        cycles.extend((0..width).map(|position| size - position));
        Some(Self {
            indices,
            cycles,
            pending: true,
            exhausted: false,
        })
    }

    fn advance(&mut self) -> bool {
        let size = self.indices.len();
        for (position, cycle) in self.cycles.iter_mut().enumerate().rev() {
            *cycle -= 1;
            if *cycle == 0 {
                self.indices[position..].rotate_left(1);
                *cycle = size - position;
            } else {
                self.indices.swap(position, size - *cycle);
                return true;
            }
        }
        false
    }

    fn selected(&mut self) -> Option<&[usize]> {
        if self.exhausted || (!self.pending && !self.advance()) {
            self.exhausted = true;
            return None;
        }
        self.pending = true;
        Some(&self.indices[..self.cycles.len()])
    }
}

#[derive(Debug)]
pub(crate) struct ProductCursor {
    width: usize,
    // The rightmost digit advances first. Leading zeroes need no saved state.
    indices: Vec<usize>,
    pending: bool,
    exhausted: bool,
}

impl ProductCursor {
    fn new(width: usize) -> Option<Self> {
        let mut indices = Vec::new();
        indices.try_reserve_exact(width).ok()?;
        Some(Self {
            width,
            indices,
            pending: true,
            exhausted: false,
        })
    }

    fn advance(&mut self, pools: &[Vec<Value>]) -> bool {
        for offset in 0..self.width {
            let position = self.width - offset - 1;
            let pool = &pools[position % pools.len()];
            if self.indices.len() == offset {
                self.indices.push(0);
            }
            let index = &mut self.indices[offset];
            *index += 1;
            if *index < pool.len() {
                return true;
            }
            *index = 0;
        }
        false
    }

    fn selected(&mut self, pools: &[Vec<Value>]) -> bool {
        if self.exhausted || (!self.pending && !self.advance(pools)) {
            self.exhausted = true;
            return false;
        }
        self.pending = true;
        true
    }
}
#[derive(Clone, Debug)]
pub struct NativeItertoolsInfo {
    pub kind: ItertoolsKind,
    pub(crate) state: ItertoolsState,
    pub(crate) running: bool,
    pub(crate) repr_running: bool,
}
impl NativeItertoolsInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        self.state.edges()
    }
}
fn stop(heap: &Heap) -> RuntimeResult<RootGuard> {
    let error = heap.builtin_exception(BuiltinType::StopIteration, vec![], None)?;
    Err(heap.raise(error)?)
}
fn advance(heap: &Heap, value: &Value) -> RuntimeResult<Option<RootGuard>> {
    heap.native_host_scope(|heap| iterator_next(heap, value))
}
fn snapshot(heap: &Heap, value: &RootGuard) -> RuntimeResult<Value> {
    heap.native_host_scope(|_| value.get())
}
fn snapshot_pool(heap: &Heap, iterable: Value) -> RuntimeResult<(RootGuard, Vec<Value>)> {
    let tuple = heap.tuple_construct(heap.builtin_type(BuiltinType::Tuple)?, Some(iterable))?;
    let pool = heap.root(tuple)?;
    let items = heap.tuple_items(pool.get()?.object().expect("tuple constructor result"))?;
    Ok((pool, items))
}
fn memory_error(heap: &Heap) -> RuntimeResult<RuntimeError> {
    heap.raise(heap.builtin_exception(BuiltinType::MemoryError, vec![], None)?)
}
fn index(heap: &Heap, value: &Value) -> RuntimeResult<BigInt> {
    let _value = heap.root(value.clone())?;
    if let Some(value) = heap.native_integer(value)? {
        return Ok(value);
    }
    if let Some(result) = invoke_special(heap, value, "__index__", &[])? {
        return heap
            .native_integer(&result.get()?)?
            .ok_or_else(|| RuntimeError::TypeError("__index__ returned non-int".into()));
    }
    Err(RuntimeError::TypeError(format!(
        "'{}' object cannot be interpreted as an integer",
        crate::async_protocol::type_name(heap, value)?
    )))
}
fn number(heap: &Heap, value: &Value) -> RuntimeResult<bool> {
    if matches!(value, Value::Float(_)) || heap.native_integer(value)?.is_some() {
        return Ok(true);
    }
    if let Some(class) = heap.special_class(value)? {
        for name in ["__int__", "__float__", "__index__"] {
            if heap.lookup_type_attr(class, name)?.is_some() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
fn bound_index(heap: &Heap, value: &Value, role: &str) -> RuntimeResult<Option<usize>> {
    if *value == Value::None {
        return Ok(None);
    }
    let message = match role {
        "start" => "Indices for islice() must be None or an integer: 0 <= x <= sys.maxsize.",
        "stop" => "Stop argument for islice() must be None or an integer: 0 <= x <= sys.maxsize.",
        _ => "Step for islice() must be a positive integer or None.",
    };
    let converted = match index(heap, value) {
        Ok(value) => value.to_usize().filter(|n| *n <= isize::MAX as usize),
        Err(error) => match heap.prepare_error(error)? {
            RuntimeError::Raised(error) => {
                heap.clear_exception(error)?;
                None
            }
            internal => return Err(internal),
        },
    };
    match converted {
        Some(0) if role == "step" => Err(RuntimeError::ValueError(message.into())),
        Some(n) => Ok(Some(n)),
        None => Err(RuntimeError::ValueError(message.into())),
    }
}
impl Heap {
    pub fn itertools_accumulate(
        &self,
        iterable: Value,
        function: Value,
        initial: Value,
    ) -> RuntimeResult<ObjectHandle> {
        let _roots = [
            self.root(iterable.clone())?,
            self.root(function.clone())?,
            self.root(initial.clone())?,
        ];
        let source = self.native_host_scope(|heap| get_iterator(heap, iterable))?;
        self.allocate_itertools(NativeItertoolsInfo {
            kind: ItertoolsKind::Accumulate,
            state: ItertoolsState::Accumulate {
                source: snapshot(self, &source)?,
                function: (function != Value::None).then_some(function),
                initial: (initial != Value::None).then_some(initial),
                total: None,
            },
            running: false,
            repr_running: false,
        })
    }

    pub fn itertools_product(
        &self,
        iterables: Vec<Value>,
        repeat: Value,
    ) -> RuntimeResult<ObjectHandle> {
        let _repeat = self.root(repeat.clone())?;
        let _iterables = iterables
            .iter()
            .cloned()
            .map(|value| self.root(value))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let repeat = index(self, &repeat)?.to_isize().ok_or_else(|| {
            RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into())
        })?;
        let repeat = usize::try_from(repeat).map_err(|_| {
            RuntimeError::ValueError("repeat argument cannot be negative".into())
        })?;
        let width = iterables
            .len()
            .checked_mul(repeat)
            .filter(|width| *width <= isize::MAX as usize / std::mem::size_of::<usize>())
            .ok_or_else(|| RuntimeError::OverflowError("repeat argument too large".into()))?;
        let Some(mut cursor) = ProductCursor::new(width) else {
            return Err(memory_error(self)?);
        };
        let mut pools = Vec::new();
        let mut pool_roots = Vec::new();
        if repeat != 0 {
            if pools.try_reserve_exact(iterables.len()).is_err()
                || pool_roots.try_reserve_exact(iterables.len()).is_err()
            {
                return Err(memory_error(self)?);
            }
            for iterable in iterables {
                let (root, items) = snapshot_pool(self, iterable)?;
                cursor.exhausted |= items.is_empty();
                pool_roots.push(root);
                pools.push(items);
            }
        }
        self.allocate_itertools(NativeItertoolsInfo {
            kind: ItertoolsKind::Product,
            state: ItertoolsState::Product {
                pools: pools.into(),
                cursor: Rc::new(RefCell::new(cursor)),
            },
            running: false,
            repr_running: false,
        })
    }

    pub fn itertools_permutations(&self, iterable: Value, r: Value) -> RuntimeResult<ObjectHandle> {
        let _r = self.root(r.clone())?;
        let (_pool, items) = snapshot_pool(self, iterable)?;
        let width = if r == Value::None {
            items.len()
        } else {
            let width = self
                .native_integer(&r)?
                .ok_or_else(|| RuntimeError::TypeError("Expected int as r".into()))?
                .to_isize()
                .ok_or_else(|| {
                    RuntimeError::OverflowError(
                        "Python int too large to convert to C ssize_t".into(),
                    )
                })?;
            usize::try_from(width)
                .map_err(|_| RuntimeError::ValueError("r must be non-negative".into()))?
        };
        let Some(cursor) = PermutationCursor::new(items.len(), width) else {
            return Err(memory_error(self)?);
        };
        self.allocate_itertools(NativeItertoolsInfo {
            kind: ItertoolsKind::Permutations,
            state: ItertoolsState::Permutations {
                pool: items.into(),
                cursor: Rc::new(RefCell::new(cursor)),
            },
            running: false,
            repr_running: false,
        })
    }

    pub fn itertools_starmap(
        &self,
        function: Value,
        iterable: Value,
    ) -> RuntimeResult<ObjectHandle> {
        let _roots = [self.root(function.clone())?, self.root(iterable.clone())?];
        let source = self.native_host_scope(|heap| get_iterator(heap, iterable))?;
        self.allocate_itertools(NativeItertoolsInfo {
            kind: ItertoolsKind::Starmap,
            state: ItertoolsState::Starmap {
                function,
                source: snapshot(self, &source)?,
            },
            running: false,
            repr_running: false,
        })
    }
    pub fn itertools_count(&self, mut current: Value, step: Value) -> RuntimeResult<ObjectHandle> {
        let _roots = [self.root(current.clone())?, self.root(step.clone())?];
        if !number(self, &current)? || !number(self, &step)? {
            return Err(RuntimeError::TypeError("a number is required".into()));
        }
        let omit_step = self
            .native_integer(&step)?
            .is_some_and(|n| n == BigInt::one());
        if omit_step {
            if let Some(start) = self
                .native_integer(&current)?
                .filter(|n| n.to_isize().is_some())
            {
                current = Value::Int(start);
            }
        }
        self.allocate_itertools(NativeItertoolsInfo {
            kind: ItertoolsKind::Count,
            state: ItertoolsState::Count {
                current,
                step,
                omit_step,
            },
            running: false,
            repr_running: false,
        })
    }
    pub fn itertools_repeat(
        &self,
        value: Value,
        times: Option<Value>,
    ) -> RuntimeResult<ObjectHandle> {
        let _value = self.root(value.clone())?;
        let remaining = times
            .map(|value| {
                index(self, &value)
                    .and_then(|n| {
                        n.to_isize().ok_or_else(|| {
                            RuntimeError::OverflowError(
                                "Python int too large to convert to C ssize_t".into(),
                            )
                        })
                    })
                    .map(|n| n.max(0) as usize)
            })
            .transpose()?;
        self.allocate_itertools(NativeItertoolsInfo {
            kind: ItertoolsKind::Repeat,
            state: ItertoolsState::Repeat { value, remaining },
            running: false,
            repr_running: false,
        })
    }
    pub fn itertools_chain(&self, values: Vec<Value>) -> RuntimeResult<ObjectHandle> {
        let values = self.tuple(values)?;
        let _values = self.root(Value::Object(values))?;
        self.itertools_chain_from_iterable(Value::Object(values))
    }
    pub fn itertools_chain_from_iterable(&self, values: Value) -> RuntimeResult<ObjectHandle> {
        let source = self.native_host_scope(|heap| get_iterator(heap, values))?;
        self.allocate_itertools(NativeItertoolsInfo {
            kind: ItertoolsKind::Chain,
            state: ItertoolsState::Chain {
                outer: Some(snapshot(self, &source)?),
                active: None,
            },
            running: false,
            repr_running: false,
        })
    }
    pub fn itertools_islice(
        &self,
        source: Value,
        start: Value,
        stop: Value,
        step: Value,
    ) -> RuntimeResult<ObjectHandle> {
        let _roots = [
            self.root(source.clone())?,
            self.root(start.clone())?,
            self.root(stop.clone())?,
            self.root(step.clone())?,
        ];
        let start = bound_index(self, &start, "start")?.unwrap_or(0);
        let stop = bound_index(self, &stop, "stop")?;
        let step = bound_index(self, &step, "step")?.unwrap_or(1);
        let iterator = self.native_host_scope(|heap| get_iterator(heap, source))?;
        self.allocate_itertools(NativeItertoolsInfo {
            kind: ItertoolsKind::Islice,
            state: ItertoolsState::Islice {
                source: Some(snapshot(self, &iterator)?),
                next: start,
                stop,
                step,
                consumed: 0,
            },
            running: false,
            repr_running: false,
        })
    }
    pub fn itertools_next(&self, handle: ObjectHandle) -> RuntimeResult<RootGuard> {
        let _owner = self.root(Value::Object(handle))?;
        let info = self.itertools_snapshot(handle)?;
        // These constructors let a callback consume another item from the
        // same object; their state is never mutably borrowed across a call.
        let _step = if matches!(
            info.kind,
            ItertoolsKind::Starmap
                | ItertoolsKind::FilterFalse
                | ItertoolsKind::Batched
                | ItertoolsKind::ZipLongest
                | ItertoolsKind::Accumulate
                | ItertoolsKind::Tee
                | ItertoolsKind::Cycle
        ) {
            None
        } else {
            Some(self.begin_itertools_operation(handle, false)?)
        };
        match info.state {
            ItertoolsState::Tee(branch) => branch.next(self),
            ItertoolsState::Cycle(state) => state.next(self),
            ItertoolsState::GroupBy(state) => state.next(self, handle),
            ItertoolsState::Grouper(state) => state.next(self, handle),
            ItertoolsState::FilterFalse { function, source } => {
                filter_zip::next_filterfalse(self, function.as_ref(), &source)
            }
            ItertoolsState::Batched { source, size, strict } => {
                batched::next_batch(self, handle, source, size, strict)
            }
            ItertoolsState::ZipLongest(state) => state.next(self),
            ItertoolsState::Accumulate {
                source,
                function,
                initial,
                ..
            } => {
                let result = if let Some(initial) = initial {
                    self.root(initial)?
                } else {
                    let item = self.native_host_scope(|heap| next_value(heap, &source))?;
                    // Advancing the source may itself have reentered this
                    // accumulator, so read its total after that operation.
                    let ItertoolsState::Accumulate { total, .. } =
                        self.itertools_snapshot(handle)?.state
                    else {
                        unreachable!("accumulate iterator state has a fixed kind");
                    };
                    if let Some(total) = total {
                        let _total = self.root(total.clone())?;
                        self.native_host_scope(|heap| {
                            let item = item.get()?;
                            if let Some(function) = &function {
                                let mut args = CallArgs::default();
                                args.positional(total);
                                args.positional(item);
                                heap.call_value(function.clone(), args)
                            } else {
                                let value = binary_operation(heap, total, item, BinaryOperator::Add)?;
                                heap.root(value)
                            }
                        })?
                    } else {
                        item
                    }
                };
                self.store_itertools_state(
                    handle,
                    ItertoolsState::Accumulate {
                        source,
                        function,
                        initial: None,
                        total: Some(snapshot(self, &result)?),
                    },
                )?;
                Ok(result)
            }
            ItertoolsState::Product { pools, cursor } => {
                let items = {
                    let mut cursor = cursor.borrow_mut();
                    if !cursor.selected(&pools) {
                        drop(cursor);
                        return stop(self);
                    }
                    let mut items = Vec::new();
                    if items.try_reserve_exact(cursor.width).is_err() {
                        cursor.exhausted = true;
                        drop(cursor);
                        return Err(memory_error(self)?);
                    }
                    for (position, pool) in pools.iter().cycle().take(cursor.width).enumerate() {
                        let offset = cursor.width - position - 1;
                        let index = cursor.indices.get(offset).copied().unwrap_or(0);
                        items.push(pool[index].clone());
                    }
                    items
                };
                let result = self.root(Value::Object(self.tuple(items)?))?;
                cursor.borrow_mut().pending = false;
                Ok(result)
            }
            ItertoolsState::Permutations { pool, cursor } => {
                let items = {
                    let mut cursor = cursor.borrow_mut();
                    cursor.selected().map(|indices| {
                        indices.iter().map(|&index| pool[index].clone()).collect()
                    })
                };
                let Some(items) = items else {
                    return stop(self);
                };
                let result = self.root(Value::Object(self.tuple(items)?))?;
                cursor.borrow_mut().pending = false;
                Ok(result)
            }
            ItertoolsState::Starmap { function, source } => {
                let _roots = [self.root(function.clone())?, self.root(source.clone())?];
                let arguments = self.native_host_scope(|heap| next_value(heap, &source))?;
                let converted = self.native_host_scope(|heap| {
                    // PySequence_Tuple: exact tuples bypass user iteration;
                    // subtype/custom argument containers execute it once.
                    let converted = heap.tuple_construct(
                        heap.builtin_type(BuiltinType::Tuple)?,
                        Some(arguments.get()?),
                    )?;
                    heap.root(converted)
                })?;
                // The original non-tuple argument container is no longer part
                // of the call. It must be collectable inside the user function.
                drop(arguments);
                self.native_host_scope(|heap| {
                    let values = heap.tuple_items(
                        converted.get()?.object().expect("tuple constructor result"),
                    )?;
                    let Some(callable) = function.object() else {
                        return Err(RuntimeError::TypeError(format!(
                            "'{}' object is not callable",
                            heap.type_metadata(heap.type_of(&function)?)?.name
                        )));
                    };
                    heap.call(
                        callable,
                        CallArgs {
                            arguments: values.into_iter().map(Argument::Positional).collect(),
                        },
                    )
                })
            }
            ItertoolsState::Count {
                current,
                step,
                omit_step,
            } => {
                let _current = self.root(current.clone())?;
                let _step = self.root(step.clone())?;
                let next = self.native_host_scope(|heap| {
                    let value =
                        binary_operation(heap, current.clone(), step.clone(), BinaryOperator::Add)?;
                    heap.root(value)
                })?;
                self.store_itertools_state(
                    handle,
                    ItertoolsState::Count {
                        current: snapshot(self, &next)?,
                        step,
                        omit_step,
                    },
                )?;
                self.root(current)
            }
            ItertoolsState::Repeat { value, remaining } => {
                if remaining == Some(0) {
                    return stop(self);
                }
                self.store_itertools_state(
                    handle,
                    ItertoolsState::Repeat {
                        value: value.clone(),
                        remaining: remaining.map(|n| n - 1),
                    },
                )?;
                self.root(value)
            }
            ItertoolsState::Chain { .. } => loop {
                let ItertoolsState::Chain { outer, active } =
                    self.itertools_snapshot(handle)?.state
                else {
                    unreachable!()
                };
                let Some(outer) = outer else {
                    return stop(self);
                };
                let _outer = self.root(outer.clone())?;
                if let Some(active) = active {
                    match advance(self, &active) {
                        Ok(Some(value)) => return Ok(value),
                        Err(error) => return Err(error),
                        Ok(None) => self.store_itertools_state(
                            handle,
                            ItertoolsState::Chain {
                                outer: Some(outer.clone()),
                                active: None,
                            },
                        )?,
                    }
                }
                let next = match advance(self, &outer) {
                    Ok(Some(value)) => value,
                    result => {
                        self.store_itertools_state(
                            handle,
                            ItertoolsState::Chain {
                                outer: None,
                                active: None,
                            },
                        )?;
                        match result {
                            Err(error) => return Err(error),
                            _ => return stop(self),
                        }
                    }
                };
                match self.native_host_scope(|heap| get_iterator(heap, next.get()?)) {
                    Ok(active) => self.store_itertools_state(
                        handle,
                        ItertoolsState::Chain {
                            outer: Some(outer),
                            active: Some(snapshot(self, &active)?),
                        },
                    )?,
                    Err(error) => {
                        self.store_itertools_state(
                            handle,
                            ItertoolsState::Chain {
                                outer: None,
                                active: None,
                            },
                        )?;
                        return Err(error);
                    }
                }
            },
            ItertoolsState::Islice {
                source,
                next,
                stop: limit,
                step,
                mut consumed,
            } => {
                let Some(source) = source else {
                    return stop(self);
                };
                while consumed < next {
                    match advance(self, &source) {
                        Ok(Some(_)) => {
                            consumed += 1;
                            self.store_itertools_state(
                                handle,
                                ItertoolsState::Islice {
                                    source: Some(source.clone()),
                                    next,
                                    stop: limit,
                                    step,
                                    consumed,
                                },
                            )?;
                        }
                        result => {
                            self.clear_itertools_islice(handle)?;
                            match result {
                                Err(error) => return Err(error),
                                _ => return stop(self),
                            }
                        }
                    }
                }
                if limit.is_some_and(|stop| consumed >= stop) {
                    self.clear_itertools_islice(handle)?;
                    return stop(self);
                }
                match advance(self, &source) {
                    Ok(Some(value)) => {
                        consumed = consumed.saturating_add(1);
                        let next = next
                            .saturating_add(step)
                            .min(limit.unwrap_or(isize::MAX as usize));
                        self.store_itertools_state(
                            handle,
                            ItertoolsState::Islice {
                                source: Some(source),
                                next,
                                stop: limit,
                                step,
                                consumed,
                            },
                        )?;
                        Ok(value)
                    }
                    result => {
                        self.clear_itertools_islice(handle)?;
                        match result {
                            Err(error) => Err(error),
                            _ => stop(self),
                        }
                    }
                }
            }
        }
    }
    pub(crate) fn itertools_repr(&self, handle: ObjectHandle) -> RuntimeResult<String> {
        let _owner = self.root(Value::Object(handle))?;
        let _guard = self.begin_itertools_operation(handle, true)?;
        let info = self.itertools_snapshot(handle)?;
        let _roots = info
            .edges()
            .into_iter()
            .map(|v| self.root(v))
            .collect::<RuntimeResult<Vec<_>>>()?;
        match info.state {
            ItertoolsState::Count {
                current,
                step,
                omit_step,
            } => {
                let current = representation_value(self, &current)?;
                if omit_step {
                    Ok(format!("count({current})"))
                } else {
                    Ok(format!(
                        "count({current}, {})",
                        representation_value(self, &step)?
                    ))
                }
            }
            ItertoolsState::Repeat { value, remaining } => {
                let value = representation_value(self, &value)?;
                Ok(match remaining {
                    Some(n) => format!("repeat({value}, {n})"),
                    None => format!("repeat({value})"),
                })
            }
            _ => Err(RuntimeError::Unsupported(
                "private itertools repr helper only supports count and repeat",
            )),
        }
    }
}
