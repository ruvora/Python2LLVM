use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::rc::{Rc, Weak};
use std::sync::{Arc, Condvar, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::{ErrorKind, ExceptionContext, PyDisplay, PyEq, PyError, PyIdentity, PyResult, PyTruth};

type NativeFuture<T> = Pin<Box<dyn Future<Output = PyResult<T>>>>;

thread_local! { static COMPLETION_ORDER: Cell<u64> = const { Cell::new(0) }; }

struct CoroutineState<T> {
    future: Option<NativeFuture<T>>,
    owner: Option<Weak<()>>,
    completed: bool,
    graph_trace: Option<crate::LocalGraphTrace>,
    module_epoch: Option<crate::ModuleEpoch>,
}

pub struct Coroutine<T> {
    state: Rc<RefCell<CoroutineState<T>>>,
    owner: Rc<()>,
}

impl<T> Clone for Coroutine<T> {
    fn clone(&self) -> Self {
        Self {
            state: Rc::clone(&self.state),
            owner: Rc::new(()),
        }
    }
}

impl<T> Coroutine<T> {
    pub fn awaitable_identity(&self) -> usize {
        Rc::as_ptr(&self.state) as usize
    }
    pub fn new(future: impl Future<Output = PyResult<T>> + 'static) -> Self {
        Self {
            state: Rc::new(RefCell::new(CoroutineState {
                future: Some(Box::pin(future)),
                owner: None,
                completed: false,
                graph_trace: None,
                module_epoch: crate::current_module_epoch(),
            })),
            owner: Rc::new(()),
        }
    }

    pub fn is_done(&self) -> bool {
        self.state.borrow().completed
    }

    pub fn with_graph_trace(
        self,
        trace: impl Fn(crate::GraphId) -> PyResult<bool> + 'static,
    ) -> Self {
        self.state.borrow_mut().graph_trace = Some(Rc::new(trace));
        self
    }

    pub fn weak_graph_probe(&self) -> crate::LocalGraphTrace
    where
        T: 'static,
    {
        let weak = Rc::downgrade(&self.state);
        let owner = Rc::downgrade(&self.owner);
        Rc::new(move |target| {
            if owner.strong_count() == 0 {
                Ok(false)
            } else {
                match weak.upgrade() {
                    Some(state) => trace_coroutine(&state, target),
                    None => Ok(false),
                }
            }
        })
    }
}

fn trace_coroutine<T>(
    state: &Rc<RefCell<CoroutineState<T>>>,
    target: crate::GraphId,
) -> PyResult<bool> {
    crate::graph::visit(crate::GraphId(Rc::as_ptr(state) as usize), target, || {
        let state = state.borrow();
        if state.completed {
            return Ok(false);
        }
        match &state.graph_trace {
            Some(trace) => trace(target),
            None => Ok(false),
        }
    })
}

impl<T> crate::PyGraph for Coroutine<T> {
    fn reaches(&self, target: crate::GraphId) -> PyResult<bool> {
        trace_coroutine(&self.state, target)
    }
}

impl<T> Future for Coroutine<T> {
    type Output = PyResult<T>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let future = {
            let mut state = this.state.borrow_mut();
            if state.completed {
                return Poll::Ready(Err(PyError::runtime(
                    "cannot reuse an already awaited coroutine",
                )));
            }
            if let Some(owner) = state.owner.as_ref().and_then(Weak::upgrade) {
                if !Rc::ptr_eq(&owner, &this.owner) {
                    return Poll::Ready(Err(PyError::runtime(
                        "coroutine is already being awaited",
                    )));
                }
            } else {
                state.owner = Some(Rc::downgrade(&this.owner));
                if let Err(error) = cancellation_point() {
                    state.completed = true;
                    let abandoned = state.future.take();
                    drop(state);
                    drop(abandoned);
                    return Poll::Ready(Err(error));
                }
            }
            state.future.take()
        };
        let Some(mut future) = future else {
            return Poll::Ready(Err(PyError::runtime("coroutine was resumed recursively")));
        };
        let epoch = this.state.borrow().module_epoch.clone();
        let _module = match crate::enter_module_epoch(epoch) {
            Ok(guard) => guard,
            Err(error) => {
                let mut state = this.state.borrow_mut();
                state.completed = true;
                let trace = state.graph_trace.take();
                drop(state);
                drop(trace);
                drop(future);
                return Poll::Ready(Err(error));
            }
        };
        let result = future.as_mut().poll(context);
        let mut state = this.state.borrow_mut();
        if result.is_ready() {
            state.completed = true;
            let trace = state.graph_trace.take();
            drop(state);
            drop(trace);
        } else {
            state.future = Some(future);
        }
        result
    }
}

#[derive(Clone, Default)]
struct CancellationToken {
    state: Arc<Mutex<CancellationState>>,
}

#[derive(Default)]
struct CancellationState {
    pending: bool,
    requested: bool,
    waiters: Vec<Waker>,
}

impl CancellationToken {
    fn request(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.pending = true;
        state.requested = true;
        let waiters = std::mem::take(&mut state.waiters);
        drop(state);
        for waiter in waiters {
            waiter.wake();
        }
    }

    fn take_request(&self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        std::mem::take(&mut state.pending)
    }

    fn register(&self, waiter: &Waker) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if !state.waiters.iter().any(|known| known.will_wake(waiter)) {
            state.waiters.push(waiter.clone());
        }
    }

    fn was_requested(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .requested
    }
}

#[derive(Clone)]
struct TaskContext {
    token: CancellationToken,
    task_id: usize,
}

thread_local! {
    static CURRENT_EXECUTOR: RefCell<Option<Rc<Executor>>> = const { RefCell::new(None) };
    static CURRENT_TASK: RefCell<Option<TaskContext>> = const { RefCell::new(None) };
}

struct TaskContextGuard {
    previous: Option<TaskContext>,
}

impl TaskContextGuard {
    fn enter(context: TaskContext) -> Self {
        let previous = CURRENT_TASK.with(|current| current.replace(Some(context)));
        Self { previous }
    }
}

impl Drop for TaskContextGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        let _ = CURRENT_TASK.try_with(|current| current.replace(previous));
    }
}

pub fn cancellation_point() -> PyResult<()> {
    let requested = CURRENT_TASK.with(|current| {
        current
            .borrow()
            .as_ref()
            .is_some_and(|task| task.token.take_request())
    });
    if requested {
        return Err(PyError::new(
            ErrorKind::CancelledError,
            "task was cancelled",
        ));
    }
    Ok(())
}

fn register_cancellation(waker: &Waker) {
    CURRENT_TASK.with(|current| {
        if let Some(task) = &*current.borrow() {
            task.token.register(waker);
        }
    });
}

pub struct Cancellable<F> {
    future: Pin<Box<F>>,
    completed: bool,
}

pub fn cancellable<F>(future: F) -> Cancellable<F> {
    Cancellable {
        future: Box::pin(future),
        completed: false,
    }
}

impl<F, T> Future for Cancellable<F>
where
    F: Future<Output = PyResult<T>>,
{
    type Output = PyResult<T>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if this.completed {
            return Poll::Ready(Err(PyError::runtime("completed await was polled again")));
        }
        register_cancellation(context.waker());
        let result = this.future.as_mut().poll(context);
        if let Err(error) = cancellation_point() {
            this.completed = true;
            return Poll::Ready(Err(error));
        }
        this.completed = result.is_ready();
        result
    }
}

#[derive(Default)]
struct ReadyQueue {
    ready: Mutex<VecDeque<usize>>,
    available: Condvar,
}

impl ReadyQueue {
    fn schedule(&self, id: usize) {
        let mut ready = self.ready.lock().unwrap_or_else(|error| error.into_inner());
        if !ready.contains(&id) {
            ready.push_back(id);
        }
        drop(ready);
        self.available.notify_one();
    }

    fn next(&self) -> usize {
        let mut ready = self.ready.lock().unwrap_or_else(|error| error.into_inner());
        loop {
            if let Some(id) = ready.pop_front() {
                return id;
            }
            ready = self
                .available
                .wait(ready)
                .unwrap_or_else(|error| error.into_inner());
        }
    }
}

struct TaskWake {
    id: usize,
    queue: Arc<ReadyQueue>,
}

impl Wake for TaskWake {
    fn wake(self: Arc<Self>) {
        self.queue.schedule(self.id);
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.queue.schedule(self.id);
    }
}

trait Runnable {
    fn poll(&self) -> bool;
    fn cancel(&self);
}

struct NativeTask<T> {
    id: usize,
    queue: Arc<ReadyQueue>,
    future: RefCell<Option<NativeFuture<T>>>,
    result: RefCell<Option<PyResult<T>>>,
    completion_order: Cell<Option<u64>>,
    join_waiters: RefCell<Vec<Waker>>,
    cancellation: CancellationToken,
    exceptions: ExceptionContext,
    gather: bool,
    graph_trace: RefCell<Vec<crate::LocalGraphTrace>>,
}

impl<T: Clone + crate::PyGraph + 'static> Runnable for NativeTask<T> {
    fn poll(&self) -> bool {
        let Some(mut future) = self.future.borrow_mut().take() else {
            return true;
        };
        let waker = Waker::from(Arc::new(TaskWake {
            id: self.id,
            queue: Arc::clone(&self.queue),
        }));
        let mut context = Context::from_waker(&waker);
        let _task = TaskContextGuard::enter(TaskContext {
            token: self.cancellation.clone(),
            task_id: self.id,
        });
        let _exceptions = self.exceptions.enter();
        match future.as_mut().poll(&mut context) {
            Poll::Ready(result) => {
                let mut result = result;
                let mut discarded = Vec::new();
                let marked = match &result {
                    Ok(value) => value.graph_check(),
                    Err(error) => crate::PyGraph::graph_check(error),
                };
                if let Err(error) = marked {
                    discarded.push(std::mem::replace(&mut result, Err(error)));
                }
                let mutation = crate::graph::mutation_guard();
                let graph = match mutation {
                    Ok(guard) => Some(guard),
                    Err(error) => {
                        discarded.push(std::mem::replace(&mut result, Err(error)));
                        None
                    }
                };
                if graph.is_some() {
                    let target = crate::GraphId(self as *const Self as usize);
                    let reaches = match &result {
                        Ok(value) => value.reaches(target),
                        Err(error) => crate::PyGraph::reaches(error, target),
                    };
                    let rejection = match reaches {
                        Ok(false) => None,
                        Ok(true) => Some(PyError::new(
                            ErrorKind::ValueError,
                            "creating a strong reference cycle is not supported",
                        )),
                        Err(error) => Some(match crate::PyGraph::reaches(&error, target) {
                            Ok(false) => error,
                            Ok(true) => PyError::new(
                                ErrorKind::ValueError,
                                "creating a strong reference cycle is not supported",
                            ),
                            Err(_) => PyError::runtime("task result graph validation failed"),
                        }),
                    };
                    if let Some(error) = rejection {
                        discarded.push(std::mem::replace(&mut result, Err(error)));
                    }
                }
                self.completion_order
                    .set(Some(COMPLETION_ORDER.with(|order| {
                        let next = order.get().wrapping_add(1);
                        order.set(next);
                        next
                    })));
                let previous = self.result.replace(Some(result));
                let traces = self.graph_trace.take();
                drop(graph);
                drop(previous);
                drop(discarded);
                drop(traces);
                drop(future);
                let waiters = self.join_waiters.take();
                for waiter in waiters {
                    waiter.wake();
                }
                true
            }
            Poll::Pending => {
                self.future.replace(Some(future));
                false
            }
        }
    }

    fn cancel(&self) {
        if self.result.borrow().is_none() {
            self.cancellation.request();
            self.queue.schedule(self.id);
        }
    }
}

pub struct Task<T> {
    inner: Rc<NativeTask<T>>,
    owner: Rc<()>,
}

impl<T> Clone for Task<T> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
            owner: Rc::new(()),
        }
    }
}

impl<T: Clone + crate::PyGraph + 'static> Task<T> {
    pub fn weak_graph_probe(&self) -> crate::LocalGraphTrace
    where
        T: crate::PyGraph,
    {
        let state = Rc::downgrade(&self.inner);
        let owner = Rc::downgrade(&self.owner);
        Rc::new(move |target| {
            if owner.strong_count() == 0 {
                return Ok(false);
            }
            match state.upgrade() {
                Some(inner) => trace_task(&inner, target),
                None => Ok(false),
            }
        })
    }
    pub fn with_graph_trace(
        self,
        trace: impl Fn(crate::GraphId) -> PyResult<bool> + 'static,
    ) -> Self {
        if !self.is_done() {
            self.inner.graph_trace.borrow_mut().push(Rc::new(trace));
        }
        self
    }
    pub fn awaitable_identity(&self) -> usize {
        Rc::as_ptr(&self.inner) as usize
    }
    pub(crate) fn completion_order(&self) -> Option<u64> {
        self.inner.completion_order.get()
    }
    pub fn cancel(&self) -> bool {
        if self.is_done() {
            return false;
        }
        self.inner.cancel();
        true
    }

    pub fn is_done(&self) -> bool {
        self.inner.result.borrow().is_some()
    }

    pub fn is_cancelled(&self) -> bool {
        if self.inner.gather && !self.inner.cancellation.was_requested() {
            return false;
        }
        self.inner.result.borrow().as_ref().is_some_and(
            |result| matches!(result, Err(error) if error.kind == ErrorKind::CancelledError),
        )
    }

    pub fn result(&self) -> PyResult<T> {
        self.inner
            .result
            .borrow()
            .clone()
            .unwrap_or_else(|| Err(PyError::runtime("task has not completed")))
    }

    pub fn join(&self) -> Self {
        self.clone()
    }
}

impl<T: Clone + crate::PyGraph + 'static> Future for Task<T> {
    type Output = PyResult<T>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        if let Some(result) = self.inner.result.borrow().clone() {
            return Poll::Ready(result);
        }
        let same_task = CURRENT_TASK.with(|current| {
            current
                .borrow()
                .as_ref()
                .is_some_and(|task| task.task_id == self.inner.id)
        });
        if same_task {
            return Poll::Ready(Err(PyError::runtime("a task cannot await itself")));
        }
        if cancellation_point().is_err() {
            self.cancel();
        }
        let mut waiters = self.inner.join_waiters.borrow_mut();
        if !waiters.iter().any(|known| known.will_wake(context.waker())) {
            waiters.push(context.waker().clone());
        }
        Poll::Pending
    }
}

impl<T: crate::PyGraph> crate::PyGraph for Task<T> {
    fn reaches(&self, target: crate::GraphId) -> PyResult<bool> {
        trace_task(&self.inner, target)
    }
}
fn trace_task<T: crate::PyGraph>(
    state: &Rc<NativeTask<T>>,
    target: crate::GraphId,
) -> PyResult<bool> {
    crate::graph::visit(crate::GraphId(Rc::as_ptr(state) as usize), target, || {
        if let Some(result) = state.result.borrow().as_ref() {
            return match result {
                Ok(value) => value.reaches(target),
                Err(error) => crate::PyGraph::reaches(error, target),
            };
        }
        if crate::PyGraph::reaches(&state.exceptions, target)? {
            return Ok(true);
        }
        for trace in state.graph_trace.borrow().iter() {
            if trace(target)? {
                return Ok(true);
            }
        }
        Ok(false)
    })
}

struct Executor {
    tasks: RefCell<Vec<Option<Rc<dyn Runnable>>>>,
    queue: Arc<ReadyQueue>,
    shutting_down: Cell<bool>,
}

impl Executor {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            tasks: RefCell::new(Vec::new()),
            queue: Arc::new(ReadyQueue::default()),
            shutting_down: Cell::new(false),
        })
    }

    fn spawn<T: Clone + crate::PyGraph + 'static>(
        &self,
        coroutine: Coroutine<T>,
        gather: bool,
    ) -> Task<T> {
        let graph_trace = coroutine.weak_graph_probe();
        let id = self.tasks.borrow().len();
        let task = Rc::new(NativeTask {
            id,
            queue: Arc::clone(&self.queue),
            future: RefCell::new(Some(Box::pin(cancellable(coroutine)))),
            result: RefCell::new(None),
            completion_order: Cell::new(None),
            join_waiters: RefCell::new(Vec::new()),
            cancellation: CancellationToken::default(),
            exceptions: ExceptionContext::new(),
            gather,
            graph_trace: RefCell::new(vec![graph_trace]),
        });
        self.tasks.borrow_mut().push(Some(task.clone()));
        if self.shutting_down.get() {
            task.cancel();
        }
        self.queue.schedule(id);
        Task {
            inner: task,
            owner: Rc::new(()),
        }
    }

    fn step(&self) {
        let id = self.queue.next();
        let task = self.tasks.borrow().get(id).and_then(Clone::clone);
        if let Some(task) = task {
            if task.poll() {
                self.tasks.borrow_mut()[id] = None;
            }
        }
    }

    fn shutdown(&self) {
        self.shutting_down.set(true);
        let pending = self
            .tasks
            .borrow()
            .iter()
            .flatten()
            .cloned()
            .collect::<Vec<_>>();
        for task in pending {
            task.cancel();
        }
        while self.tasks.borrow().iter().any(Option::is_some) {
            self.step();
        }
    }
}

struct ExecutorGuard;

impl Drop for ExecutorGuard {
    fn drop(&mut self) {
        let _ = CURRENT_EXECUTOR.try_with(|current| current.replace(None));
    }
}

pub fn spawn<T: Clone + crate::PyGraph + 'static>(coroutine: Coroutine<T>) -> PyResult<Task<T>> {
    CURRENT_EXECUTOR.with(|current| {
        let executor = current
            .borrow()
            .clone()
            .ok_or_else(|| PyError::runtime("spawning a task requires an active async executor"))?;
        Ok(executor.spawn(coroutine, false))
    })
}

pub(crate) fn spawn_gather<T: Clone + crate::PyGraph + 'static>(
    coroutine: Coroutine<T>,
) -> PyResult<Task<T>> {
    CURRENT_EXECUTOR.with(|current| {
        let executor = current
            .borrow()
            .clone()
            .ok_or_else(|| PyError::runtime("gather requires an active async executor"))?;
        Ok(executor.spawn(coroutine, true))
    })
}

pub fn run<T: Clone + crate::PyGraph + 'static>(coroutine: Coroutine<T>) -> PyResult<T> {
    if CURRENT_EXECUTOR.with(|current| current.borrow().is_some()) {
        return Err(PyError::runtime(
            "an async executor is already running on this thread",
        ));
    }
    let executor = Executor::new();
    CURRENT_EXECUTOR.with(|current| current.replace(Some(Rc::clone(&executor))));
    let _scope = ExecutorGuard;
    let root = executor.spawn(coroutine, false);
    while !root.is_done() {
        executor.step();
    }
    let result = root.result();
    executor.shutdown();
    result
}

struct TimerState {
    cancelled: bool,
    waker: Option<Waker>,
}

struct Sleep {
    duration: Duration,
    deadline: Option<Instant>,
    timer: Arc<(Mutex<TimerState>, Condvar)>,
    worker: Option<JoinHandle<()>>,
    yielded_zero: bool,
}

impl Sleep {
    fn new(duration: Duration) -> Self {
        Self {
            duration,
            deadline: None,
            timer: Arc::new((
                Mutex::new(TimerState {
                    cancelled: false,
                    waker: None,
                }),
                Condvar::new(),
            )),
            worker: None,
            yielded_zero: false,
        }
    }

    fn start_worker(&mut self, deadline: Instant) {
        let timer = Arc::clone(&self.timer);
        self.worker = Some(std::thread::spawn(move || {
            let (state, changed) = &*timer;
            let mut state = state.lock().unwrap_or_else(|error| error.into_inner());
            loop {
                if state.cancelled {
                    return;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    let waker = state.waker.take();
                    drop(state);
                    if let Some(waker) = waker {
                        waker.wake();
                    }
                    return;
                }
                state = changed
                    .wait_timeout(state, remaining)
                    .unwrap_or_else(|error| error.into_inner())
                    .0;
            }
        }));
    }
}

impl Future for Sleep {
    type Output = PyResult<()>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        register_cancellation(context.waker());
        if let Err(error) = cancellation_point() {
            return Poll::Ready(Err(error));
        }
        if this.duration.is_zero() && !this.yielded_zero {
            this.yielded_zero = true;
            context.waker().wake_by_ref();
            return Poll::Pending;
        }
        let deadline = match this.deadline {
            Some(deadline) => deadline,
            None => {
                let Some(deadline) = Instant::now().checked_add(this.duration) else {
                    return Poll::Ready(Err(PyError::overflow()));
                };
                this.deadline = Some(deadline);
                deadline
            }
        };
        if Instant::now() >= deadline {
            return Poll::Ready(Ok(()));
        }
        this.timer
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .waker = Some(context.waker().clone());
        if this.worker.is_none() {
            this.start_worker(deadline);
        }
        Poll::Pending
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        let (state, changed) = &*self.timer;
        state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .cancelled = true;
        changed.notify_one();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub fn sleep(seconds: f64) -> Coroutine<()> {
    Coroutine::new(async move {
        if seconds.is_nan() {
            return Err(PyError::new(
                ErrorKind::ValueError,
                "sleep duration cannot be NaN",
            ));
        }
        let duration = Duration::try_from_secs_f64(seconds.max(0.0))
            .map_err(|_| PyError::new(ErrorKind::OverflowError, "sleep duration is too large"))?;
        Sleep::new(duration).await
    })
}

pub fn yield_now() -> Coroutine<()> {
    sleep(0.0)
}

impl<T> PyDisplay for Coroutine<T> {
    fn py_repr(&self) -> PyResult<String> {
        Ok(if self.is_done() {
            "<coroutine completed>"
        } else {
            "<coroutine pending>"
        }
        .to_owned())
    }
}

impl<T> PyTruth for Coroutine<T> {
    fn truthy(&self) -> PyResult<bool> {
        Ok(true)
    }
}

impl<T> PyIdentity for Coroutine<T> {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        Ok(Rc::ptr_eq(&self.state, &other.state))
    }
}

impl<T> PyEq for Coroutine<T> {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        self.py_is(other)
    }
}

impl<T: Clone + crate::PyGraph + 'static> PyDisplay for Task<T> {
    fn py_repr(&self) -> PyResult<String> {
        let state = if self.is_cancelled() {
            "cancelled"
        } else if self.is_done() {
            "completed"
        } else {
            "pending"
        };
        Ok(format!("<Task {state}>"))
    }
}

impl<T> PyTruth for Task<T> {
    fn truthy(&self) -> PyResult<bool> {
        Ok(true)
    }
}

impl<T> PyIdentity for Task<T> {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        Ok(Rc::ptr_eq(&self.inner, &other.inner))
    }
}

impl<T> PyEq for Task<T> {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        self.py_is(other)
    }
}
