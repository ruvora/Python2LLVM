use std::cell::{Cell, RefCell};
use std::ops::{Coroutine as NativeCoroutine, CoroutineState};
use std::pin::Pin;
use std::rc::{Rc, Weak};

use crate::{
    ErrorKind, ExceptionContext, PyDisplay, PyEq, PyError, PyIdentity, PyIterable, PyResult,
    PyTruth,
};

pub enum ResumeArg<S> {
    Next,
    Send(S),
    Throw(PyError),
    Close,
}

pub enum GeneratorStep<Y, R> {
    Yielded(Y),
    Complete(R),
}

type Machine<Y, S, R> =
    Pin<Box<dyn NativeCoroutine<ResumeArg<S>, Yield = PyResult<Y>, Return = PyResult<R>>>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    New,
    Suspended,
    Running,
    Closed,
}

struct Inner<Y, S, R> {
    machine: Option<Machine<Y, S, R>>,
    status: Status,
}

struct State<Y: 'static, S: 'static, R: Clone + PyDisplay + 'static> {
    inner: RefCell<Inner<Y, S, R>>,
    exceptions: ExceptionContext,
    generator_methods: bool,
    encode_return: fn(R) -> PyError,
    graph_trace: RefCell<Option<crate::LocalGraphTrace>>,
    module_epoch: Option<crate::ModuleEpoch>,
}

pub struct Generator<Y: 'static, S: 'static, R: Clone + PyDisplay + 'static> {
    state: Rc<State<Y, S, R>>,
    owner: Rc<()>,
}

impl<Y: 'static, S: 'static, R: Clone + PyDisplay + 'static> Clone for Generator<Y, S, R> {
    fn clone(&self) -> Self {
        Self {
            state: Rc::clone(&self.state),
            owner: Rc::new(()),
        }
    }
}

trait Closeable {
    fn close_erased(&self) -> PyResult<()>;
}

thread_local! {
    static GENERATORS: RefCell<Vec<RegisteredGenerator>> = RefCell::new(Vec::new());
    static GENERATOR_SEQUENCE: Cell<u64> = const {Cell::new(0)};
    static MODULE_OWNER: Cell<u64> = const {Cell::new(0)};
    static NEXT_MODULE_OWNER: Cell<u64> = const {Cell::new(0)};
}

struct RegisteredGenerator {
    owner: u64,
    sequence: u64,
    generator: Weak<dyn Closeable>,
}

pub struct ModuleGeneratorScope {
    owner: u64,
    previous: u64,
}
impl ModuleGeneratorScope {
    pub fn new() -> Self {
        let owner = NEXT_MODULE_OWNER.with(|next| {
            let id = next.get().wrapping_add(1);
            next.set(id);
            id
        });
        let previous = MODULE_OWNER.with(|current| current.replace(owner));
        Self { owner, previous }
    }
    pub fn close_created(&self) -> PyResult<()> {
        let mut failure = None;
        loop {
            let owned = GENERATORS.with(|registry| {
                let mut registry = registry.borrow_mut();
                let mut owned = Vec::new();
                let mut retained = Vec::new();
                for entry in registry.drain(..) {
                    if entry.owner == self.owner {
                        owned.push(entry);
                    } else {
                        retained.push(entry);
                    }
                }
                *registry = retained;
                owned
            });
            if owned.is_empty() {
                break;
            }
            for entry in owned.into_iter().rev() {
                if let Some(generator) = entry.generator.upgrade() {
                    if let Err(error) = generator.close_erased() {
                        if failure.is_none() {
                            failure = Some(error);
                        }
                    }
                }
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}
impl Default for ModuleGeneratorScope {
    fn default() -> Self {
        Self::new()
    }
}
impl Drop for ModuleGeneratorScope {
    fn drop(&mut self) {
        let _ = MODULE_OWNER.try_with(|current| current.set(self.previous));
    }
}

/// Drops before the program's global slots, so suspended generators can run
/// their finally blocks while their weak global views are still available.
pub struct ProgramGuard {
    boundary: u64,
}

impl ProgramGuard {
    pub fn new() -> Self {
        Self {
            boundary: GENERATOR_SEQUENCE.with(|sequence| sequence.get().wrapping_add(1)),
        }
    }
}

impl Default for ProgramGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ProgramGuard {
    fn drop(&mut self) {
        loop {
            let next = GENERATORS
                .try_with(|registry| {
                    let mut registry = registry.borrow_mut();
                    registry
                        .last()
                        .is_some_and(|entry| entry.sequence >= self.boundary)
                        .then(|| registry.pop().unwrap())
                })
                .ok()
                .flatten();
            let Some(next) = next else {
                break;
            };
            if let Some(generator) = next.generator.upgrade() {
                if let Err(error) = generator.close_erased() {
                    report_unraisable(error);
                }
            }
        }
    }
}

fn report_unraisable(error: PyError) {
    use std::io::Write;
    let _ = writeln!(
        std::io::stderr().lock(),
        "Exception ignored while closing generator: {error}"
    );
}

impl<Y: 'static, S: 'static, R: Clone + PyDisplay + 'static> Generator<Y, S, R> {
    pub fn new<C>(machine: C) -> Self
    where
        R: crate::PyGraph,
        C: NativeCoroutine<ResumeArg<S>, Yield = PyResult<Y>, Return = PyResult<R>> + 'static,
    {
        Self::new_with_encoder(machine, stop_iteration_local::<R>)
    }

    pub fn new_with_encoder<C>(machine: C, encode_return: fn(R) -> PyError) -> Self
    where
        C: NativeCoroutine<ResumeArg<S>, Yield = PyResult<Y>, Return = PyResult<R>> + 'static,
    {
        Self::from_machine(machine, true, encode_return)
    }

    fn from_machine<C>(machine: C, generator_methods: bool, encode_return: fn(R) -> PyError) -> Self
    where
        C: NativeCoroutine<ResumeArg<S>, Yield = PyResult<Y>, Return = PyResult<R>> + 'static,
    {
        let state = Rc::new(State {
            inner: RefCell::new(Inner {
                machine: Some(Box::pin(machine)),
                status: Status::New,
            }),
            exceptions: ExceptionContext::new(),
            generator_methods,
            encode_return,
            graph_trace: RefCell::new(None),
            module_epoch: crate::current_module_epoch(),
        });
        let erased: Rc<dyn Closeable> = state.clone();
        let owner = MODULE_OWNER.with(Cell::get);
        let sequence = GENERATOR_SEQUENCE.with(|sequence| {
            let next = sequence.get().wrapping_add(1);
            sequence.set(next);
            next
        });
        GENERATORS.with(|registry| {
            registry.borrow_mut().push(RegisteredGenerator {
                owner,
                sequence,
                generator: Rc::downgrade(&erased),
            })
        });
        Self {
            state,
            owner: Rc::new(()),
        }
    }

    pub fn resume(&self, input: ResumeArg<S>) -> PyResult<GeneratorStep<Y, R>> {
        self.state.resume(input)
    }

    pub fn with_graph_trace(
        self,
        trace: impl Fn(crate::GraphId) -> PyResult<bool> + 'static,
    ) -> Self {
        self.state.graph_trace.replace(Some(Rc::new(trace)));
        self
    }
    pub fn weak_graph_probe(&self) -> crate::LocalGraphTrace {
        let state = Rc::downgrade(&self.state);
        let owner = Rc::downgrade(&self.owner);
        Rc::new(move |target| {
            if owner.strong_count() == 0 {
                return Ok(false);
            }
            match state.upgrade() {
                Some(state) => trace_generator(&state, target),
                None => Ok(false),
            }
        })
    }

    pub fn next(&self) -> PyResult<Y> {
        yielded(self.resume(ResumeArg::Next)?, self.state.encode_return)
    }

    pub fn send_none(&self) -> PyResult<Y> {
        self.require_generator_method("send")?;
        self.next()
    }

    pub fn send(&self, value: S) -> PyResult<Y> {
        self.require_generator_method("send")?;
        yielded(
            self.resume(ResumeArg::Send(value))?,
            self.state.encode_return,
        )
    }

    pub fn throw(&self, error: PyError) -> PyResult<Y> {
        self.require_generator_method("throw")?;
        yielded(
            self.resume(ResumeArg::Throw(error))?,
            self.state.encode_return,
        )
    }

    pub fn close(&self) -> PyResult<()> {
        self.require_generator_method("close")?;
        self.state.close()
    }

    fn require_generator_method(&self, name: &str) -> PyResult<()> {
        if self.state.generator_methods {
            Ok(())
        } else {
            Err(PyError::new(
                ErrorKind::AttributeError,
                format!("iterator object has no attribute '{name}'"),
            ))
        }
    }

    /// PEP 380 forwarding preserves the delegate's typed return value directly.
    pub fn delegate(&self, input: ResumeArg<S>) -> PyResult<GeneratorStep<Y, R>> {
        match self.delegate_optional(input)? {
            GeneratorStep::Yielded(value) => Ok(GeneratorStep::Yielded(value)),
            GeneratorStep::Complete(Some(value)) => Ok(GeneratorStep::Complete(value)),
            GeneratorStep::Complete(None)
                if std::any::TypeId::of::<R>() == std::any::TypeId::of::<()>() =>
            {
                let none: Box<dyn std::any::Any> = Box::new(());
                Ok(GeneratorStep::Complete(
                    *none.downcast::<R>().expect("checked None return type"),
                ))
            }
            GeneratorStep::Complete(None) => Err(PyError::new(ErrorKind::StopIteration, "")),
        }
    }

    pub fn delegate_optional(&self, input: ResumeArg<S>) -> PyResult<GeneratorStep<Y, Option<R>>> {
        match input {
            ResumeArg::Close => {
                self.state.close()?;
                Err(PyError::new(ErrorKind::GeneratorExit, ""))
            }
            ResumeArg::Throw(error) if error.kind == ErrorKind::GeneratorExit => {
                self.state.close()?;
                Err(error)
            }
            input => match self.resume(input) {
                Ok(GeneratorStep::Yielded(value)) => Ok(GeneratorStep::Yielded(value)),
                Ok(GeneratorStep::Complete(value)) => Ok(GeneratorStep::Complete(Some(value))),
                Err(error) if error.kind == ErrorKind::StopIteration => {
                    Ok(GeneratorStep::Complete(None))
                }
                Err(error) => Err(error),
            },
        }
    }

    pub fn next_or(&self, default: Y) -> PyResult<Y> {
        match self.resume(ResumeArg::Next) {
            Ok(GeneratorStep::Yielded(value)) => Ok(value),
            Ok(GeneratorStep::Complete(_)) => Ok(default),
            Err(error) if error.kind == ErrorKind::StopIteration => Ok(default),
            Err(error) => Err(error),
        }
    }

    pub fn next_optional(&self) -> PyResult<Option<Y>> {
        match self.resume(ResumeArg::Next) {
            Ok(GeneratorStep::Yielded(value)) => Ok(Some(value)),
            Ok(GeneratorStep::Complete(_)) => Ok(None),
            Err(error) if error.kind == ErrorKind::StopIteration => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn yielded<Y, R: Clone + PyDisplay + 'static>(
    step: GeneratorStep<Y, R>,
    encode_return: fn(R) -> PyError,
) -> PyResult<Y> {
    match step {
        GeneratorStep::Yielded(value) => Ok(value),
        GeneratorStep::Complete(value) => Err(encode_return(value)),
    }
}

impl<Y: 'static, S: 'static, R: Clone + PyDisplay + 'static> State<Y, S, R> {
    fn resume(&self, input: ResumeArg<S>) -> PyResult<GeneratorStep<Y, R>> {
        let _module = crate::enter_module_epoch(self.module_epoch.clone())?;
        let mut inner = self
            .inner
            .try_borrow_mut()
            .map_err(|_| PyError::new(ErrorKind::ValueError, "generator already executing"))?;
        if inner.status == Status::Running {
            return Err(PyError::new(
                ErrorKind::ValueError,
                "generator already executing",
            ));
        }
        if inner.status == Status::Closed {
            return Err(match input {
                ResumeArg::Throw(error) => error,
                _ => PyError::new(ErrorKind::StopIteration, ""),
            });
        }
        if inner.status == Status::New {
            match input {
                ResumeArg::Send(_) => {
                    return Err(PyError::new(
                        ErrorKind::TypeError,
                        "can't send non-None value to a just-started generator",
                    ));
                }
                ResumeArg::Throw(error) => {
                    inner.status = Status::Closed;
                    let machine = inner.machine.take();
                    drop(inner);
                    drop(self.graph_trace.take());
                    drop(machine);
                    return Err(error);
                }
                ResumeArg::Close => {
                    inner.status = Status::Closed;
                    let machine = inner.machine.take();
                    drop(inner);
                    drop(self.graph_trace.take());
                    drop(machine);
                    return Err(PyError::new(ErrorKind::GeneratorExit, ""));
                }
                ResumeArg::Next => {}
            }
        }
        let mut machine = inner
            .machine
            .take()
            .expect("live generator has a native coroutine");
        inner.status = Status::Running;
        drop(inner);
        let _context = self.exceptions.enter_inheriting();
        let resumed = machine.as_mut().resume(input);
        let mut inner = self.inner.borrow_mut();
        match resumed {
            CoroutineState::Yielded(Ok(value)) => {
                inner.status = Status::Suspended;
                inner.machine = Some(machine);
                Ok(GeneratorStep::Yielded(value))
            }
            CoroutineState::Yielded(Err(error)) | CoroutineState::Complete(Err(error)) => {
                inner.status = Status::Closed;
                drop(inner);
                drop(self.graph_trace.take());
                drop(machine);
                Err(if error.kind == ErrorKind::StopIteration {
                    PyError::runtime("generator raised StopIteration").with_cause(Some(error))
                } else {
                    error
                })
            }
            CoroutineState::Complete(Ok(value)) => {
                inner.status = Status::Closed;
                drop(inner);
                drop(self.graph_trace.take());
                drop(machine);
                Ok(GeneratorStep::Complete(value))
            }
        }
    }

    fn close(&self) -> PyResult<()> {
        if self.inner.borrow().status == Status::Closed {
            return Ok(());
        }
        match self.resume(ResumeArg::Close) {
            Ok(GeneratorStep::Yielded(_)) => {
                Err(PyError::runtime("generator ignored GeneratorExit"))
            }
            Ok(GeneratorStep::Complete(_)) => Ok(()),
            Err(error)
                if matches!(
                    error.kind,
                    ErrorKind::GeneratorExit | ErrorKind::StopIteration
                ) =>
            {
                Ok(())
            }
            Err(error) => Err(error),
        }
    }
}

impl<Y: 'static, S: 'static, R: Clone + PyDisplay + 'static> Closeable for State<Y, S, R> {
    fn close_erased(&self) -> PyResult<()> {
        self.close()
    }
}

impl<Y: 'static, S: 'static, R: Clone + PyDisplay + 'static> Drop for State<Y, S, R> {
    fn drop(&mut self) {
        if let Err(error) = self.close() {
            report_unraisable(error);
        }
    }
}

pub fn resume_value<S>(input: ResumeArg<S>) -> PyResult<Option<S>> {
    match input {
        ResumeArg::Next => Ok(None),
        ResumeArg::Send(value) => Ok(Some(value)),
        ResumeArg::Throw(error) => Err(error),
        ResumeArg::Close => Err(PyError::new(ErrorKind::GeneratorExit, "")),
    }
}

pub fn require_send<S>(value: Option<S>) -> PyResult<S> {
    value.ok_or_else(|| {
        PyError::new(
            ErrorKind::TypeError,
            "generator yield expression requires a non-None send value",
        )
    })
}

pub fn fresh_delegate_exhausted<T>() -> PyResult<T> {
    Err(PyError::runtime(
        "a statically fresh generator unexpectedly had no completion value",
    ))
}

pub fn missing_exception_value<T>() -> PyResult<T> {
    Err(PyError::new(
        ErrorKind::AttributeError,
        "this exception has no value attribute",
    ))
}

pub fn stop_iteration_local<T: Clone + PyDisplay + crate::PyGraph + 'static>(value: T) -> PyError {
    if value.is_none() {
        PyError::new(ErrorKind::StopIteration, "")
    } else {
        PyError::with_local_value(ErrorKind::StopIteration, value)
    }
}

pub fn stop_iteration_send<
    T: Clone + PyDisplay + crate::PyTransfer + crate::PyGraph + Send + Sync + 'static,
>(
    value: T,
) -> PyError {
    if value.is_none() {
        PyError::new(ErrorKind::StopIteration, "")
    } else {
        PyError::with_send_value(ErrorKind::StopIteration, value)
    }
}

pub fn resume_discard<S>(input: ResumeArg<S>) -> PyResult<()> {
    resume_value(input).map(|_| ())
}

pub fn delegate_iter_input<S>(input: ResumeArg<S>) -> PyResult<ResumeArg<()>> {
    match input {
        ResumeArg::Next => Ok(ResumeArg::Next),
        ResumeArg::Send(_) => Err(PyError::new(
            ErrorKind::AttributeError,
            "delegated iterator has no send method",
        )),
        ResumeArg::Throw(error) => Ok(ResumeArg::Throw(error)),
        ResumeArg::Close => Ok(ResumeArg::Close),
    }
}

pub fn resume_without_send<S, T>(input: ResumeArg<S>) -> PyResult<ResumeArg<T>> {
    match input {
        ResumeArg::Next => Ok(ResumeArg::Next),
        ResumeArg::Send(_) => Err(PyError::new(
            ErrorKind::TypeError,
            "non-None send is outside the outer generator's declared send type",
        )),
        ResumeArg::Throw(error) => Ok(ResumeArg::Throw(error)),
        ResumeArg::Close => Ok(ResumeArg::Close),
    }
}

pub struct GeneratorIter<Y: 'static, S: 'static, R: Clone + PyDisplay + 'static> {
    generator: Generator<Y, S, R>,
    done: bool,
}

impl<Y: 'static, S: 'static, R: Clone + PyDisplay + 'static> Iterator for GeneratorIter<Y, S, R> {
    type Item = PyResult<Y>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.generator.resume(ResumeArg::Next) {
            Ok(GeneratorStep::Yielded(value)) => Some(Ok(value)),
            Ok(GeneratorStep::Complete(_)) => {
                self.done = true;
                None
            }
            Err(error) if error.kind == ErrorKind::StopIteration => {
                self.done = true;
                None
            }
            Err(error) => {
                self.done = true;
                Some(Err(error))
            }
        }
    }
}

impl<Y: 'static, S: 'static, R: Clone + PyDisplay + 'static> PyIterable for Generator<Y, S, R> {
    type Item = Y;
    type Iter = GeneratorIter<Y, S, R>;
    fn py_iter(&self) -> PyResult<Self::Iter> {
        Ok(GeneratorIter {
            generator: self.clone(),
            done: false,
        })
    }
}

impl<Y: 'static, S: 'static, R: Clone + PyDisplay + 'static> PyDisplay for Generator<Y, S, R> {
    fn py_repr(&self) -> PyResult<String> {
        Ok(if self.state.generator_methods {
            "<generator object>"
        } else {
            "<iterator object>"
        }
        .into())
    }
}
impl<Y: 'static, S: 'static, R: Clone + PyDisplay + 'static> PyTruth for Generator<Y, S, R> {
    fn truthy(&self) -> PyResult<bool> {
        Ok(true)
    }
}
impl<Y: 'static, S: 'static, R: Clone + PyDisplay + 'static> PyIdentity for Generator<Y, S, R> {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        Ok(Rc::ptr_eq(&self.state, &other.state))
    }
}
impl<Y: 'static, S: 'static, R: Clone + PyDisplay + 'static> PyEq for Generator<Y, S, R> {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        self.py_is(other)
    }
}

impl<Y: 'static, S: 'static, R: Clone + PyDisplay + 'static> crate::PyGraph for Generator<Y, S, R> {
    fn reaches(&self, target: crate::GraphId) -> PyResult<bool> {
        trace_generator(&self.state, target)
    }
}

fn trace_generator<Y: 'static, S: 'static, R: Clone + PyDisplay + 'static>(
    state: &Rc<State<Y, S, R>>,
    target: crate::GraphId,
) -> PyResult<bool> {
    crate::graph::visit(crate::GraphId(Rc::as_ptr(state) as usize), target, || {
        if state.inner.borrow().status == Status::Closed {
            return Ok(false);
        }
        if crate::PyGraph::reaches(&state.exceptions, target)? {
            return Ok(true);
        }
        match state.graph_trace.borrow().as_ref() {
            Some(trace) => trace(target),
            None => Ok(false),
        }
    })
}

struct IteratorMachine<I> {
    iterator: I,
}

struct OwningIterator<I, O> {
    iterator: I,
    owner: O,
}
impl<I: Iterator, O> Iterator for OwningIterator<I, O> {
    type Item = I::Item;
    fn next(&mut self) -> Option<Self::Item> {
        self.iterator.next()
    }
}

struct SharedIterator<I> {
    iterator: Rc<RefCell<I>>,
}
impl<I: Iterator<Item = PyResult<Y>> + Unpin, Y> NativeCoroutine<ResumeArg<()>>
    for SharedIterator<I>
{
    type Yield = PyResult<Y>;
    type Return = PyResult<()>;
    fn resume(
        self: Pin<&mut Self>,
        input: ResumeArg<()>,
    ) -> CoroutineState<Self::Yield, Self::Return> {
        match input {
            ResumeArg::Throw(error) => CoroutineState::Complete(Err(error)),
            ResumeArg::Close => CoroutineState::Complete(Ok(())),
            ResumeArg::Next | ResumeArg::Send(()) => match self.iterator.borrow_mut().next() {
                Some(value) => CoroutineState::Yielded(value),
                None => CoroutineState::Complete(Ok(())),
            },
        }
    }
}

pub fn generator_from_iterator_with_owner<I, Y, O>(iterator: I, owner: O) -> Generator<Y, (), ()>
where
    I: Iterator<Item = PyResult<Y>> + Unpin + 'static,
    Y: 'static,
    O: crate::PyGraph + Unpin + 'static,
{
    let state = Rc::new(RefCell::new(OwningIterator { iterator, owner }));
    let weak = Rc::downgrade(&state);
    Generator::from_machine(
        SharedIterator { iterator: state },
        false,
        stop_iteration_send::<()>,
    )
    .with_graph_trace(move |target| {
        if let Some(state) = weak.upgrade() {
            crate::PyGraph::reaches(&state.borrow().owner, target)
        } else {
            Ok(false)
        }
    })
}
impl<I: Iterator<Item = PyResult<Y>> + Unpin, Y> NativeCoroutine<ResumeArg<()>>
    for IteratorMachine<I>
{
    type Yield = PyResult<Y>;
    type Return = PyResult<()>;
    fn resume(
        self: Pin<&mut Self>,
        input: ResumeArg<()>,
    ) -> CoroutineState<Self::Yield, Self::Return> {
        let this = self.get_mut();
        match input {
            ResumeArg::Throw(error) => CoroutineState::Complete(Err(error)),
            ResumeArg::Close => CoroutineState::Complete(Ok(())),
            ResumeArg::Next | ResumeArg::Send(()) => match this.iterator.next() {
                Some(value) => CoroutineState::Yielded(value),
                None => CoroutineState::Complete(Ok(())),
            },
        }
    }
}

pub fn generator_from_iterator<I, Y>(iterator: I) -> Generator<Y, (), ()>
where
    I: Iterator<Item = PyResult<Y>> + Unpin + 'static,
    Y: 'static,
{
    Generator::from_machine(
        IteratorMachine { iterator },
        false,
        stop_iteration_send::<()>,
    )
}

pub fn generator_from_iterable<I>(iterable: &I) -> PyResult<Generator<I::Item, (), ()>>
where
    I: PyIterable + ?Sized,
    I::Item: 'static,
    I::Iter: Unpin + 'static,
{
    Ok(generator_from_iterator(iterable.py_iter()?))
}
