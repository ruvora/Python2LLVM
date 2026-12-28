//! AOT suspension state. PC values identify statically compiled Rust match arms;
//! no bytecode, AST, source interpreter, or captured Rust closure is stored.
use crate::{Heap, ObjectHandle, RootGuard, RuntimeError, RuntimeResult, Value};

pub type NativeResume = fn(&mut Heap, ObjectHandle, ResumeInput) -> RuntimeResult<ResumeOutcome>;
#[derive(Clone, Debug)]
pub enum ResumeInput {
    Send(Value),
    Throw(ObjectHandle),
}
#[derive(Clone, Debug)]
pub enum ResumeOutcome {
    Yield(Value),
    AwaitYield(Value),
    AsyncYield(Value),
    Return(Value),
}
impl ResumeOutcome {
    pub(crate) fn value(&self) -> &Value {
        match self {
            Self::Yield(v) | Self::AwaitYield(v) | Self::AsyncYield(v) | Self::Return(v) => v,
        }
    }
}
/// A plain, tracing cleanup outcome retained by an AOT resumable object.
/// This never owns a RootGuard: the owning generator/coroutine traces its
/// values while finally/with cleanup is suspended.
#[derive(Clone, Debug)]
pub enum ResumableFlow {
    Jump { pc: u32, depth: u32 },
    Return(Value),
    Raise(RuntimeError),
}
impl ResumableFlow {
    pub(crate) fn edges(&self) -> Vec<Value> {
        match self {
            Self::Return(value) => vec![value.clone()],
            Self::Raise(RuntimeError::Raised(handle)) => vec![Value::Object(*handle)],
            Self::Raise(RuntimeError::AttributeMissing { object, .. }) => {
                vec![Value::Object(*object)]
            }
            // StaleHandle/ForeignHeap/WrongThread describe a rejected access;
            // their diagnostic handles are deliberately not tracing edges.
            Self::Jump { .. } | Self::Raise(_) => vec![],
        }
    }
}
/// A snapshot is not itself a tracing root. APIs pin returned values to the
/// current native call frame; external Rust callers use explicit RootGuards.
#[derive(Clone, Debug)]
pub struct NativeResumableInfo {
    pub pc: u32,
    pub temps: Vec<Option<Value>>,
    pub awaiting: Option<Value>,
    pub delegate: Option<Value>,
    pub pending_flows: Vec<ResumableFlow>,
    pub(crate) resume: NativeResume,
    pub(crate) exceptions: Vec<(u64, ObjectHandle)>,
}
impl NativeResumableInfo {
    pub(crate) fn new(resume: NativeResume, temp_count: usize) -> Self {
        Self {
            pc: 0,
            temps: vec![None; temp_count],
            awaiting: None,
            delegate: None,
            pending_flows: vec![],
            resume,
            exceptions: vec![],
        }
    }
    pub(crate) fn edges(&self) -> Vec<Value> {
        self.temps
            .iter()
            .flatten()
            .cloned()
            .chain(self.awaiting.iter().cloned())
            .chain(self.delegate.iter().cloned())
            .chain(self.exceptions.iter().map(|(_, h)| Value::Object(*h)))
            .chain(self.pending_flows.iter().flat_map(ResumableFlow::edges))
            .collect()
    }
}
pub fn resume_input_value(heap: &Heap, input: ResumeInput) -> RuntimeResult<Value> {
    match input {
        ResumeInput::Send(v) => {
            heap.validate(&v)?;
            Ok(v)
        }
        ResumeInput::Throw(h) => Err(heap.raise_explicit(h)?),
    }
}
/// Acquisition for an ordinary synchronous generator's `yield from`.
/// Iterable-coroutine flag/decorator support is a distinct compiler feature.
pub fn get_yield_from_iterator(heap: &Heap, value: Value) -> RuntimeResult<RootGuard> {
    let _root = heap.root(value.clone())?;
    if matches!(value.object(),Some(h)if heap.kind(h)==Ok(crate::ObjectKind::Coroutine)) {
        return Err(RuntimeError::TypeError(
            "cannot 'yield from' a coroutine object in a non-coroutine generator".into(),
        ));
    }
    crate::get_iterator(heap, value)
}
fn optional_delegate_attribute(
    heap: &Heap,
    iterator: &Value,
    name: &str,
) -> RuntimeResult<Option<RootGuard>> {
    match heap.clone().get_attribute(iterator.clone(), name) {
        Ok(value) => Ok(Some(value)),
        Err(error) if heap.error_matches(&error, crate::BuiltinType::AttributeError)? => {
            if let RuntimeError::Raised(h) = error {
                heap.clear_exception(h)?;
            }
            Ok(None)
        }
        Err(error) => Err(error),
    }
}
/// Perform exactly one delegated await step. None uses type-level __next__;
/// send/throw/close use normal attribute access, with the original exception
/// object as one positional throw argument. StopIteration is left untouched
/// so AOT control flow can consume its actual .value.
pub fn resume_await_iterator(
    heap: &Heap,
    iterator: &Value,
    input: ResumeInput,
) -> RuntimeResult<Value> {
    let _iterator = heap.root(iterator.clone())?;
    let _input = root_input(heap, &input)?;
    match input {
        ResumeInput::Send(Value::None) => {
            crate::async_protocol::next_await_iterator(heap, iterator)?.get()
        }
        ResumeInput::Send(value) => {
            let send = heap.clone().get_attribute(iterator.clone(), "send")?;
            crate::contexts::call_bound(heap, &send, vec![value])?.get()
        }
        ResumeInput::Throw(exception) => {
            heap.exception_info(exception)?;
            if heap.exception_matches(
                exception,
                heap.builtin_type(crate::BuiltinType::GeneratorExit)?,
            )? {
                if let Some(close) = optional_delegate_attribute(heap, iterator, "close")? {
                    crate::contexts::call_bound(heap, &close, vec![])?;
                }
            } else if let Some(throw) = optional_delegate_attribute(heap, iterator, "throw")? {
                return crate::contexts::call_bound(heap, &throw, vec![Value::Object(exception)])?
                    .get();
            }
            Err(heap.raise(exception)?)
        }
    }
}

#[derive(Clone, Debug)]
pub enum AwaitStep {
    Yield(Value),
    Return(Value),
}
/// One-step wrapper that acknowledges only a typed StopIteration completion.
/// Return aliases its original .value; .args is deliberately not consulted.
pub fn resume_await_step(
    heap: &Heap,
    iterator: &Value,
    input: ResumeInput,
) -> RuntimeResult<AwaitStep> {
    match resume_await_iterator(heap, iterator, input) {
        Ok(value) => Ok(AwaitStep::Yield(value)),
        Err(error) if heap.error_matches(&error, crate::BuiltinType::StopIteration)? => {
            let RuntimeError::Raised(exception) = error else {
                return Err(RuntimeError::Unsupported(
                    "await completion has no native exception identity",
                ));
            };
            let value = heap.root(heap.exception_info(exception)?.value)?;
            heap.clear_exception(exception)?;
            Ok(AwaitStep::Return(value.get()?))
        }
        Err(error) => Err(error),
    }
}
pub(crate) fn root_input(heap: &Heap, input: &ResumeInput) -> RuntimeResult<RootGuard> {
    heap.root(match input {
        ResumeInput::Send(v) => v.clone(),
        ResumeInput::Throw(h) => Value::Object(*h),
    })
}
pub(crate) fn absent_generator(_: &mut Heap, _: ObjectHandle) -> RuntimeResult<Option<Value>> {
    Err(RuntimeError::Unsupported(
        "resumable generator entered through legacy callback",
    ))
}
pub(crate) fn absent_coroutine(_: &mut Heap, _: ObjectHandle) -> RuntimeResult<Value> {
    Err(RuntimeError::Unsupported(
        "resumable coroutine entered through legacy callback",
    ))
}
