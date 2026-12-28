//! Owner-thread cooperative tasks for native ASGI applications.
use crate::session::Session;
use pyrustc_web_compat_runtime::*;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    future::pending,
    rc::{Rc, Weak},
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{sync::Notify, task::AbortHandle};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static CLOCK_START: OnceLock<Instant> = OnceLock::new();
const CANCELLATION_SCOPE: &str = "_pyrustc_cancel_scope";

thread_local! {
    static ACTIVE_TASKS: RefCell<Vec<Rc<Task>>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn current_time() -> f64 {
    CLOCK_START
        .get_or_init(Instant::now)
        .elapsed()
        .as_secs_f64()
}

pub(crate) fn current_task() -> RuntimeResult<Rc<Task>> {
    ACTIVE_TASKS.with(|tasks| {
        tasks
            .borrow()
            .last()
            .cloned()
            .ok_or_else(|| RuntimeError::RuntimeError("no native ASGI task is active".into()))
    })
}

struct ActiveTask;
impl Drop for ActiveTask {
    fn drop(&mut self) {
        ACTIVE_TASKS.with(|tasks| tasks.borrow_mut().pop());
    }
}

#[derive(Default)]
struct Scheduler {
    children: RefCell<HashMap<u64, AbortHandle>>,
    unstarted_waits: RefCell<HashMap<ObjectHandle, Wait>>,
    wait_allocations: Cell<usize>,
    changed: Notify,
}
impl Scheduler {
    fn abort_children(&self) {
        for child in self.children.borrow().values() {
            child.abort();
        }
    }

    async fn drain(&self) {
        while !self.children.borrow().is_empty() {
            self.changed.notified().await;
        }
    }

    fn register_wait(&self, heap: &Heap, coroutine: ObjectHandle, wait: Wait) {
        let mut unstarted = self.unstarted_waits.borrow_mut();
        let allocations = self.wait_allocations.get().wrapping_add(1);
        self.wait_allocations.set(allocations);
        if allocations % 128 == 0 {
            unstarted.retain(|handle, _| {
                !matches!(heap.kind(*handle), Err(RuntimeError::StaleHandle(_)))
            });
        }
        unstarted.insert(coroutine, wait);
    }
}

struct RootRun(Rc<Scheduler>);
impl Drop for RootRun {
    fn drop(&mut self) {
        self.0.abort_children();
        self.0.unstarted_waits.borrow_mut().clear();
    }
}

pub(crate) struct Task {
    id: u64,
    parent_id: Option<u64>,
    name: String,
    session: Rc<Session>,
    scheduler: Rc<Scheduler>,
    context: ObjectHandle,
    _context: RootGuard,
    coroutine: RefCell<Option<RootGuard>>,
    scopes: RefCell<Vec<Rc<CancelScope>>>,
    waits: RefCell<HashMap<ObjectHandle, Wait>>,
    changed: Notify,
}

impl Task {
    fn new(
        session: Rc<Session>,
        scheduler: Rc<Scheduler>,
        context: RootGuard,
        parent_id: Option<u64>,
        name: String,
        scopes: Vec<Rc<CancelScope>>,
    ) -> RuntimeResult<Rc<Self>> {
        let context_handle = session
            .heap
            .native_host_scope(|_| Ok(context.get()?.object().expect("native context")))?;
        let task = Rc::new(Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            parent_id,
            name,
            session,
            scheduler,
            context: context_handle,
            _context: context,
            coroutine: RefCell::new(None),
            scopes: RefCell::new(scopes),
            waits: RefCell::new(HashMap::new()),
            changed: Notify::new(),
        });
        for scope in task.scopes.borrow().iter() {
            scope.add_task(&task);
        }
        Ok(task)
    }

    pub(crate) fn id(&self) -> u64 {
        self.id
    }
    pub(crate) fn parent_id(&self) -> Option<u64> {
        self.parent_id
    }
    pub(crate) fn name(&self) -> &str {
        &self.name
    }
    pub(crate) fn coroutine(&self) -> RuntimeResult<Value> {
        self.coroutine
            .borrow()
            .as_ref()
            .map_or(Ok(Value::None), RootGuard::get)
    }
    pub(crate) fn has_pending_cancellation(&self) -> bool {
        self.cancellation(None).0.is_some()
    }

    fn step<T>(
        self: &Rc<Self>,
        action: impl FnOnce(&mut Heap) -> RuntimeResult<T>,
    ) -> RuntimeResult<T> {
        ACTIVE_TASKS.with(|tasks| tasks.borrow_mut().push(self.clone()));
        let _active = ActiveTask;
        self.session.heap_step_in(self.context, action)
    }

    fn cancellation(&self, exclude: Option<u64>) -> (Option<Rc<CancelScope>>, f64) {
        let now = current_time();
        let mut next_deadline = f64::INFINITY;
        for scope in self.scopes.borrow().iter().rev() {
            if scope.deadline.get() <= now {
                scope.cancel();
            }
            if Some(scope.id) != exclude {
                if scope.cancel_called() {
                    return (Some(scope.clone()), next_deadline);
                }
                next_deadline = next_deadline.min(scope.deadline.get());
            }
            if scope.shield() {
                break;
            }
        }
        (None, next_deadline)
    }

    async fn wait_for_cancellation(&self, exclude: Option<u64>) -> Rc<CancelScope> {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let (scope, deadline) = self.cancellation(exclude);
            if let Some(scope) = scope {
                return scope;
            }
            tokio::select! {
                _ = &mut changed => {},
                _ = sleep_for(deadline - current_time()) => {},
            }
        }
    }

    fn remove_from_scopes(&self) {
        for scope in self.scopes.borrow().iter() {
            scope.remove_task(self.id);
        }
    }
}

async fn sleep_for(seconds: f64) {
    if seconds <= 0.0 {
        tokio::task::yield_now().await;
    } else if let Some(deadline) = Duration::try_from_secs_f64(seconds)
        .ok()
        .and_then(|duration| tokio::time::Instant::now().checked_add(duration))
    {
        tokio::time::sleep_until(deadline).await;
    } else {
        pending::<()>().await;
    }
}

pub(crate) struct CancelScope {
    id: u64,
    cancel_class: ObjectHandle,
    deadline: Cell<f64>,
    shield: Cell<bool>,
    cancelled: Cell<bool>,
    caught: Cell<bool>,
    owner: Cell<Option<u64>>,
    entered: Cell<bool>,
    tasks: RefCell<Vec<Weak<Task>>>,
}

impl CancelScope {
    pub(crate) fn new(cancel_class: ObjectHandle, deadline: f64, shield: bool) -> Rc<Self> {
        Rc::new(Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            cancel_class,
            deadline: Cell::new(deadline),
            shield: Cell::new(shield),
            cancelled: Cell::new(false),
            caught: Cell::new(false),
            owner: Cell::new(None),
            entered: Cell::new(false),
            tasks: RefCell::new(Vec::new()),
        })
    }

    fn add_task(&self, task: &Rc<Task>) {
        self.tasks.borrow_mut().push(Rc::downgrade(task));
    }
    fn remove_task(&self, id: u64) {
        self.tasks
            .borrow_mut()
            .retain(|task| task.upgrade().is_some_and(|task| task.id != id));
    }
    fn notify_tasks(&self) {
        self.tasks.borrow_mut().retain(|task| {
            if let Some(task) = task.upgrade() {
                task.changed.notify_waiters();
                true
            } else {
                false
            }
        });
    }

    pub(crate) fn enter(self: &Rc<Self>) -> RuntimeResult<()> {
        let task = current_task()?;
        if self.entered.replace(true) {
            return Err(RuntimeError::RuntimeError(
                "cancel scope may only be used once".into(),
            ));
        }
        self.owner.set(Some(task.id));
        self.add_task(&task);
        task.scopes.borrow_mut().push(self.clone());
        if self.deadline() <= current_time() {
            self.cancel();
        }
        Ok(())
    }

    fn ensure_owner(&self, task: &Task) -> RuntimeResult<()> {
        if self.owner.get() != Some(task.id) {
            return Err(RuntimeError::RuntimeError(
                "cancel scope is not active in this task".into(),
            ));
        }
        if task
            .scopes
            .borrow()
            .last()
            .is_none_or(|scope| scope.id != self.id)
        {
            return Err(RuntimeError::RuntimeError(
                "cancel scopes must exit in LIFO order".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn exit(&self, heap: &Heap, exception: Option<ObjectHandle>) -> RuntimeResult<bool> {
        let task = current_task()?;
        self.ensure_owner(&task)?;
        let can_suppress = self.cancel_called() && task.cancellation(Some(self.id)).0.is_none();
        task.scopes.borrow_mut().pop();
        self.owner.set(None);
        self.remove_task(task.id);
        let Some(exception) = exception.filter(|_| can_suppress) else {
            return Ok(false);
        };
        if heap.is_exception_group(exception)? {
            let predicate = heap.function(NativeFunction {
                code: cancellation_predicate,
                environment: Some(self.cancel_class),
                metadata: FunctionMetadata {
                    name: "_is_native_cancellation".into(),
                    signature: Signature {
                        parameters: vec![Parameter::required(
                            "exception",
                            ParameterKind::PositionalOnly,
                        )],
                        ..Signature::default()
                    },
                    ..FunctionMetadata::default()
                },
            })?;
            let (caught, remaining) =
                heap.exception_group_split(exception, Value::Object(predicate))?;
            if caught.is_none() {
                return Ok(false);
            }
            self.caught.set(true);
            if let Some(remaining) = remaining {
                return Err(
                    heap.raise_preserved(remaining.get()?.object().expect("exception subgroup"))?
                );
            }
            return Ok(true);
        }
        let suppressed = is_native_cancellation(heap, exception, self.cancel_class)?;
        self.caught.set(suppressed);
        Ok(suppressed)
    }

    pub(crate) fn cancel(&self) {
        if !self.cancelled.replace(true) {
            self.notify_tasks();
        }
    }
    pub(crate) fn cancel_called(&self) -> bool {
        self.cancelled.get()
    }
    pub(crate) fn cancelled_caught(&self) -> bool {
        self.caught.get()
    }
    pub(crate) fn deadline(&self) -> f64 {
        self.deadline.get()
    }
    pub(crate) fn set_deadline(&self, deadline: f64) {
        self.deadline.set(deadline);
        self.notify_tasks();
    }
    pub(crate) fn shield(&self) -> bool {
        self.shield.get()
    }
    pub(crate) fn set_shield(&self, shield: bool) {
        self.shield.set(shield);
        self.notify_tasks();
    }

    fn exception(&self, heap: &Heap) -> RuntimeResult<ObjectHandle> {
        let exception = heap.exception_of(self.cancel_class, vec![], None)?;
        heap.set_attr(exception, CANCELLATION_SCOPE, Value::Int(self.id.into()))?;
        Ok(exception)
    }
}

fn is_native_cancellation(
    heap: &Heap,
    exception: ObjectHandle,
    class: ObjectHandle,
) -> RuntimeResult<bool> {
    Ok(heap.exception_matches(exception, class)?
        && matches!(
            heap.get_attr(exception, CANCELLATION_SCOPE)?,
            Some(Value::Int(_))
        ))
}

fn cancellation_predicate(
    heap: &mut Heap,
    class: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    let class = class.expect("native cancellation class");
    let exception = arguments
        .get("exception")
        .and_then(Value::object)
        .expect("exception group member");
    Ok(Value::Bool(is_native_cancellation(heap, exception, class)?))
}

pub(crate) struct TaskGroup {
    scope: Rc<CancelScope>,
    accepting: Cell<bool>,
    exiting: Cell<bool>,
    scheduler: RefCell<Weak<Scheduler>>,
    scopes: RefCell<Vec<Rc<CancelScope>>>,
    children: Cell<usize>,
    changed: Notify,
    failures: RefCell<Vec<RootGuard>>,
    internal_failure: RefCell<Option<RuntimeError>>,
}

impl TaskGroup {
    pub(crate) fn new(cancel_class: ObjectHandle) -> Rc<Self> {
        Rc::new(Self {
            scope: CancelScope::new(cancel_class, f64::INFINITY, false),
            accepting: Cell::new(false),
            exiting: Cell::new(false),
            scheduler: RefCell::new(Weak::new()),
            scopes: RefCell::new(Vec::new()),
            children: Cell::new(0),
            changed: Notify::new(),
            failures: RefCell::new(Vec::new()),
            internal_failure: RefCell::new(None),
        })
    }

    pub(crate) fn scope(&self) -> Rc<CancelScope> {
        self.scope.clone()
    }

    pub(crate) fn enter(&self) -> RuntimeResult<()> {
        let owner = current_task()?;
        self.scope.enter()?;
        self.scopes.replace(owner.scopes.borrow().clone());
        self.scheduler.replace(Rc::downgrade(&owner.scheduler));
        self.accepting.set(true);
        Ok(())
    }

    pub(crate) fn start_soon(
        self: &Rc<Self>,
        heap: &mut Heap,
        callable: Value,
        arguments: CallArgs,
        name: Option<String>,
    ) -> RuntimeResult<()> {
        let parent = current_task()?;
        if !self.accepting.get() {
            return Err(RuntimeError::RuntimeError(
                "this task group is not active".into(),
            ));
        }
        if self
            .scheduler
            .borrow()
            .upgrade()
            .is_none_or(|owner| !Rc::ptr_eq(&owner, &parent.scheduler))
        {
            return Err(RuntimeError::RuntimeError(
                "task group belongs to a different ASGI run".into(),
            ));
        }
        let coroutine = heap.call_value(callable, arguments)?;
        let Some(handle) = coroutine.get()?.object() else {
            return Err(RuntimeError::TypeError(
                "task function did not return a coroutine".into(),
            ));
        };
        if heap.kind(handle)? != ObjectKind::Coroutine {
            return Err(RuntimeError::TypeError(
                "task function did not return a coroutine".into(),
            ));
        }
        let name = match name {
            Some(name) => name,
            None => coroutine_name(heap, handle)?,
        };
        let task = Task::new(
            parent.session.clone(),
            parent.scheduler.clone(),
            heap.copy_context()?,
            self.scope.owner.get(),
            name,
            self.scopes.borrow().clone(),
        )?;
        task.coroutine.replace(Some(coroutine));
        self.children.set(self.children.get() + 1);
        let registration = ChildRun {
            task: task.clone(),
            group: self.clone(),
        };
        let child_id = task.id;
        let child = tokio::task::spawn_local(async move {
            let outcome = drive(task.clone()).await;
            registration.group.child_complete(&task, outcome);
            drop(registration);
        });
        parent
            .scheduler
            .children
            .borrow_mut()
            .insert(child_id, child.abort_handle());
        Ok(())
    }

    fn child_complete(&self, task: &Rc<Task>, outcome: RuntimeResult<()>) {
        let Err(error) = outcome else { return };
        let error = task.step(|heap| match heap.prepare_error(error)? {
            RuntimeError::Raised(exception) => {
                let result = if heap.exception_matches(exception, self.scope.cancel_class)? {
                    None
                } else {
                    Some(heap.root(Value::Object(exception))?)
                };
                heap.clear_exception(exception)?;
                Ok(result)
            }
            other => Err(other),
        });
        match error {
            Ok(Some(error)) => self.failures.borrow_mut().push(error),
            Ok(None) if task.has_pending_cancellation() => return,
            Ok(None) => {}
            Err(error) => {
                let mut failures = self.internal_failure.borrow_mut();
                failures.get_or_insert(error);
            }
        }
        self.scope.cancel();
    }

    pub(crate) fn exit_awaitable(
        self: &Rc<Self>,
        heap: &Heap,
        exception: Option<ObjectHandle>,
    ) -> RuntimeResult<Value> {
        let incoming = exception
            .map(|exception| heap.root(Value::Object(exception)).map(Rc::new))
            .transpose()?;
        new_wait(
            heap,
            Wait::GroupExit {
                group: self.clone(),
                incoming,
            },
        )
    }

    fn begin_exit(
        &self,
        heap: &Heap,
        task: &Task,
        incoming: Option<&RootGuard>,
    ) -> RuntimeResult<()> {
        self.scope.ensure_owner(task)?;
        if self.exiting.replace(true) {
            return Err(RuntimeError::RuntimeError(
                "this task group is already exiting".into(),
            ));
        }
        if let Some(incoming) = incoming {
            self.scope.cancel();
            let exception = incoming.get()?.object().expect("incoming exception");
            if !heap.exception_matches(exception, self.scope.cancel_class)? {
                self.failures
                    .borrow_mut()
                    .push(heap.root(Value::Object(exception))?);
            }
        }
        Ok(())
    }

    async fn wait_children(&self, task: &Task) {
        if self.children.get() == 0 {
            tokio::task::yield_now().await;
        }
        let mut outer_cancelled = false;
        loop {
            if self.children.get() == 0 {
                return;
            }
            tokio::select! {
                _ = self.changed.notified() => {},
                _ = task.wait_for_cancellation(Some(self.scope.id)), if !outer_cancelled => {
                    outer_cancelled = true;
                    self.scope.cancel();
                }
            }
        }
    }

    fn finish_exit(&self, heap: &Heap, incoming: Option<Rc<RootGuard>>) -> RuntimeResult<Value> {
        self.accepting.set(false);
        let incoming_exception = incoming
            .as_ref()
            .map(|root| root.get())
            .transpose()?
            .and_then(|value| value.object());
        self.scopes.borrow_mut().clear();
        let failures = self.failures.take();
        if let Some(error) = self.internal_failure.take() {
            self.scope.exit(heap, None)?;
            return Err(error);
        }
        let group_error = if failures.is_empty() {
            None
        } else {
            let values = failures
                .iter()
                .map(RootGuard::get)
                .collect::<RuntimeResult<Vec<_>>>()?;
            let list = heap.list(values)?;
            let group = heap.builtin_exception(
                BuiltinType::BaseExceptionGroup,
                vec![
                    Value::from("unhandled errors in a TaskGroup"),
                    Value::Object(list),
                ],
                None,
            )?;
            heap.set_exception_links(group, None, None, true)?;
            Some(group)
        };
        let suppressed = self.scope.exit(heap, group_error.or(incoming_exception))?;
        if let Some(group) = group_error.filter(|_| !suppressed) {
            return Err(heap.raise(group)?);
        }
        if (incoming_exception.is_none() || suppressed)
            && let Some(scope) = current_task()?.cancellation(None).0
        {
            return Err(heap.raise(scope.exception(heap)?)?);
        }
        Ok(Value::Bool(suppressed))
    }
}

fn coroutine_name(heap: &Heap, coroutine: ObjectHandle) -> RuntimeResult<String> {
    let info = heap.coroutine_info(coroutine)?;
    let Some(globals) = info.globals else {
        return Ok(info.qualname);
    };
    let dictionary = match heap.kind(globals)? {
        ObjectKind::Module => heap.module_dict(globals)?,
        ObjectKind::Dict => globals,
        _ => return Ok(info.qualname),
    };
    if let Some(value) = heap.dict_get(dictionary, &Value::from("__name__"))?
        && let Some(module) = heap.native_unicode(&value)?
        && !module.is_empty()
    {
        return Ok(format!("{module}.{}", info.qualname));
    }
    Ok(info.qualname)
}

struct ChildRun {
    task: Rc<Task>,
    group: Rc<TaskGroup>,
}
impl Drop for ChildRun {
    fn drop(&mut self) {
        self.task.remove_from_scopes();
        self.task.scopes.borrow_mut().clear();
        self.group.children.set(self.group.children.get() - 1);
        self.group.changed.notify_one();
        self.task
            .scheduler
            .children
            .borrow_mut()
            .remove(&self.task.id);
        self.task.scheduler.changed.notify_one();
    }
}

pub(crate) struct Event {
    set: Cell<bool>,
    changed: Notify,
}
impl Event {
    pub(crate) fn new() -> Rc<Self> {
        Rc::new(Self {
            set: Cell::new(false),
            changed: Notify::new(),
        })
    }
    pub(crate) fn set(&self) {
        if !self.set.replace(true) {
            self.changed.notify_waiters();
        }
    }
    pub(crate) fn is_set(&self) -> bool {
        self.set.get()
    }
    pub(crate) fn wait(self: &Rc<Self>, heap: &Heap) -> RuntimeResult<Value> {
        new_wait(heap, Wait::Event(self.clone()))
    }
    async fn ready(&self) {
        // Like AnyIO's event, a wait on an already-set event checkpoints too.
        if self.is_set() {
            tokio::task::yield_now().await;
            return;
        }
        let changed = self.changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        if !self.is_set() {
            changed.await;
        }
    }
}

#[derive(Clone)]
enum Wait {
    Checkpoint {
        shield: bool,
    },
    IfCancelled,
    Sleep(f64),
    Event(Rc<Event>),
    GroupExit {
        group: Rc<TaskGroup>,
        incoming: Option<Rc<RootGuard>>,
    },
}

impl Wait {
    fn cancellable(&self) -> bool {
        !matches!(
            self,
            Self::Checkpoint { shield: true } | Self::GroupExit { .. }
        )
    }

    async fn ready(&self, task: &Rc<Task>) -> RuntimeResult<RootGuard> {
        match self {
            Self::Checkpoint { .. } => tokio::task::yield_now().await,
            Self::Sleep(seconds) => sleep_for(*seconds).await,
            Self::Event(event) => event.ready().await,
            Self::GroupExit { group, .. } => group.wait_children(task).await,
            Self::IfCancelled => unreachable!("cancellation check does not yield"),
        }
        task.step(|heap| heap.root(Value::None))
    }
}

fn new_wait(heap: &Heap, wait: Wait) -> RuntimeResult<Value> {
    let task = current_task()?;
    let locals = heap.locals_storage(vec![])?;
    let mut metadata =
        NativeCodeMetadata::new("<native:anyio>", "wait", "anyio._backends._pyrustc.wait", 1);
    metadata.flags = 131;
    metadata.native_key = "anyio._backends._pyrustc::wait".into();
    let coroutine =
        heap.coroutine_new_resumable(wait_resume, metadata, task.session.module, locals, 0, 0)?;
    task.scheduler.register_wait(heap, coroutine, wait);
    Ok(Value::Object(coroutine))
}

pub(crate) fn checkpoint(heap: &Heap, shield: bool) -> RuntimeResult<Value> {
    new_wait(heap, Wait::Checkpoint { shield })
}
pub(crate) fn checkpoint_if_cancelled(heap: &Heap) -> RuntimeResult<Value> {
    new_wait(heap, Wait::IfCancelled)
}
pub(crate) fn sleep(heap: &Heap, seconds: f64) -> RuntimeResult<Value> {
    if seconds.is_nan() {
        return Err(RuntimeError::ValueError("Invalid delay: NaN".into()));
    }
    new_wait(heap, Wait::Sleep(seconds))
}

fn wait_resume(
    heap: &mut Heap,
    owner: ObjectHandle,
    input: ResumeInput,
) -> RuntimeResult<ResumeOutcome> {
    let task = current_task()?;
    let pc = heap.resumable_pc(owner)?;
    if pc != 0 {
        let wait = task.waits.borrow_mut().remove(&owner);
        let value = resume_input_value(heap, input)?;
        return match wait {
            Some(Wait::GroupExit { group, incoming }) => {
                Ok(ResumeOutcome::Return(group.finish_exit(heap, incoming)?))
            }
            Some(_) => Ok(ResumeOutcome::Return(value)),
            None => Err(RuntimeError::RuntimeError(
                "native wait does not belong to this task".into(),
            )),
        };
    }
    let wait = task.scheduler.unstarted_waits.borrow_mut().remove(&owner);
    resume_input_value(heap, input)?;
    let wait = wait.ok_or_else(|| {
        RuntimeError::RuntimeError("native wait does not belong to this ASGI run".into())
    })?;
    match &wait {
        Wait::IfCancelled => {
            if let Some(scope) = task.cancellation(None).0 {
                return Err(heap.raise(scope.exception(heap)?)?);
            }
            return Ok(ResumeOutcome::Return(Value::None));
        }
        Wait::GroupExit { group, incoming } => {
            group.begin_exit(heap, &task, incoming.as_deref())?;
        }
        _ => {}
    }
    heap.resumable_set_pc(owner, 1)?;
    task.waits.borrow_mut().insert(owner, wait);
    Ok(ResumeOutcome::AwaitYield(Value::Object(owner)))
}

struct Driver {
    task: Rc<Task>,
    _iterator: RootGuard,
    handle: ObjectHandle,
    finished: bool,
}

impl Drop for Driver {
    fn drop(&mut self) {
        if !self.finished {
            let cleanup = self.task.step(|heap| {
                match heap.get_attribute(Value::Object(self.handle), "close") {
                    Ok(close) => {
                        heap.call_value(close.get()?, CallArgs::default())?;
                        Ok(())
                    }
                    Err(error) if heap.error_matches(&error, BuiltinType::AttributeError)? => {
                        if let RuntimeError::Raised(exception) = error {
                            heap.clear_exception(exception)?;
                        }
                        Ok(())
                    }
                    Err(error) => Err(error),
                }
            });
            if let Err(RuntimeError::Raised(exception)) = cleanup {
                let _ = self.task.session.heap.clear_exception(exception);
            }
        }
        self.task.waits.borrow_mut().clear();
        self.task.coroutine.borrow_mut().take();
    }
}

struct TransportWait<'a> {
    session: &'a Session,
    token: ObjectHandle,
}
impl Drop for TransportWait<'_> {
    fn drop(&mut self) {
        // resolve() removes the operation when first polled. If cancellation
        // won before then, its token still needs to be retired.
        self.session.discard_pending(self.token);
    }
}

enum Ready {
    Value(RuntimeResult<RootGuard>),
    Cancel(Rc<CancelScope>),
}

async fn await_token(task: &Rc<Task>, token: ObjectHandle) -> Ready {
    let wait = task.waits.borrow().get(&token).cloned();
    if let Some(wait) = wait {
        if !wait.cancellable() {
            return Ready::Value(wait.ready(task).await);
        }
        tokio::select! {
            biased;
            scope = task.wait_for_cancellation(None) => Ready::Cancel(scope),
            result = wait.ready(task) => Ready::Value(result),
        }
    } else {
        let _transport = TransportWait {
            session: &task.session,
            token,
        };
        tokio::select! {
            biased;
            scope = task.wait_for_cancellation(None) => Ready::Cancel(scope),
            result = task.session.resolve(token, task.context) => Ready::Value(result),
        }
    }
}

async fn drive(task: Rc<Task>) -> RuntimeResult<()> {
    let (iterator, handle) = task.step(|heap| {
        let iterator = get_await_iterator(heap, task.coroutine()?)?;
        let handle = iterator
            .get()?
            .object()
            .ok_or_else(|| crate::protocol_error("ASGI task did not return an await iterator"))?;
        Ok((iterator, handle))
    })?;
    let mut driver = Driver {
        task: task.clone(),
        _iterator: iterator,
        handle,
        finished: false,
    };
    let mut input = ResumeInput::Send(Value::None);
    let mut input_root: Option<RootGuard> = None;
    loop {
        let (step, _output_root) = task.step(|heap| {
            let step = resume_await_step(heap, &Value::Object(driver.handle), input)?;
            let value = match &step {
                AwaitStep::Yield(value) | AwaitStep::Return(value) => value.clone(),
            };
            Ok((step, heap.root(value)?))
        })?;
        input_root.take();
        let AwaitStep::Yield(value) = step else {
            driver.finished = true;
            return Ok(());
        };
        let token = value.object().ok_or(RuntimeError::Unsupported(
            "ASGI task yielded an external scheduling value; expected a native await token",
        ))?;
        match await_token(&task, token).await {
            Ready::Value(Ok(value)) => {
                input = task
                    .session
                    .heap
                    .native_host_scope(|_| Ok(ResumeInput::Send(value.get()?)))?;
                input_root = Some(value);
            }
            Ready::Value(Err(error)) => match task.step(|heap| heap.prepare_error(error))? {
                RuntimeError::Raised(exception) => {
                    input_root = Some(task.step(|heap| heap.root(Value::Object(exception)))?);
                    input = ResumeInput::Throw(exception);
                }
                other => return Err(other),
            },
            Ready::Cancel(scope) => {
                let (exception, root) = task.step(|heap| {
                    let exception = scope.exception(heap)?;
                    Ok((exception, heap.root(Value::Object(exception))?))
                })?;
                input_root = Some(root);
                input = ResumeInput::Throw(exception);
            }
        }
        tokio::task::yield_now().await;
    }
}

pub(crate) async fn run_asgi(session: Rc<Session>, app: Value) -> RuntimeResult<()> {
    let scheduler = Rc::new(Scheduler::default());
    let _run = RootRun(scheduler.clone());
    let context = session.heap_step(|heap| heap.root(Value::Object(session.context)))?;
    let task = Task::new(
        session,
        scheduler.clone(),
        context,
        None,
        "ASGI application".into(),
        vec![],
    )?;
    let arguments = CallArgs {
        arguments: vec![
            Argument::Positional(Value::Object(task.session.scope)),
            Argument::Positional(Value::Object(task.session.receive)),
            Argument::Positional(Value::Object(task.session.send)),
        ],
    };
    let coroutine = task.step(|heap| {
        crate::anyio_backend::activate(heap)?;
        heap.call_value(app, arguments)
    })?;
    task.coroutine.replace(Some(coroutine));
    let result = drive(task.clone()).await;
    scheduler.abort_children();
    scheduler.drain().await;
    task.remove_from_scopes();
    result
}
