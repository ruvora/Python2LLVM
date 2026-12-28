use std::any::Any;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;
use std::rc::Weak;
use std::sync::Arc;
use std::sync::{Mutex, OnceLock, Weak as SyncWeak};

use crate::{ErrorKind, Global, PyDisplay, PyEq, PyError, PyIdentity, PyResult, PyTruth};

pub type LocalGraphTrace = Rc<dyn Fn(crate::GraphId) -> PyResult<bool>>;

#[derive(Clone, Debug)]
pub struct MethodToken(Arc<()>);
impl MethodToken {
    pub(crate) fn new() -> Self {
        Self(Arc::new(()))
    }
    pub fn id(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }
}

struct CallableIdentityToken {
    key: String,
}
fn identity_tokens() -> &'static Mutex<BTreeMap<String, SyncWeak<CallableIdentityToken>>> {
    static TOKENS: OnceLock<Mutex<BTreeMap<String, SyncWeak<CallableIdentityToken>>>> =
        OnceLock::new();
    TOKENS.get_or_init(|| Mutex::new(BTreeMap::new()))
}
impl Drop for CallableIdentityToken {
    fn drop(&mut self) {
        let mut tokens = identity_tokens()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if tokens
            .get(&self.key)
            .is_some_and(|token| std::ptr::eq(token.as_ptr(), self))
        {
            tokens.remove(&self.key);
        }
    }
}
fn identity_token(key: String) -> Arc<CallableIdentityToken> {
    let mut tokens = identity_tokens()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(token) = tokens.get(&key).and_then(SyncWeak::upgrade) {
        return token;
    }
    let token = Arc::new(CallableIdentityToken { key: key.clone() });
    tokens.insert(key, Arc::downgrade(&token));
    token
}

pub struct TracedThreadFactory<A, R> {
    factory: Rc<dyn Fn() -> PyResult<ThreadCallable<A, R>>>,
    trace: LocalGraphTrace,
}
impl<A, R> TracedThreadFactory<A, R> {
    pub fn new<F, G>(factory: F, trace: G) -> Self
    where
        F: Fn() -> PyResult<ThreadCallable<A, R>> + 'static,
        G: Fn(crate::GraphId) -> PyResult<bool> + 'static,
    {
        Self {
            factory: Rc::new(factory),
            trace: Rc::new(trace),
        }
    }
}

#[derive(Clone, Default)]
pub struct CaptureGraph {
    probes: Rc<RefCell<Vec<LocalGraphTrace>>>,
    handles: Rc<RefCell<BTreeMap<i64, LocalGraphTrace>>>,
}

impl CaptureGraph {
    pub fn validate_suspend(&self) -> PyResult<()> {
        let _mutation = crate::graph::mutation_guard()?;
        let root = crate::GraphId(Rc::as_ptr(&self.probes) as usize);
        // Inspect the contents rather than reaches(root): a graph always
        // reaches its own identity, even when it has no live captures.
        for probe in self.probes.borrow().iter() {
            crate::graph::reject_cycle(probe(root)?)?;
        }
        for probe in self.handles.borrow().values() {
            crate::graph::reject_cycle(probe(root)?)?;
        }
        Ok(())
    }
    pub fn new() -> Self {
        Self::default()
    }
    pub fn register<T: Clone + crate::PyGraph + 'static>(&self, cell: &Global<T>) {
        let weak = cell.downgrade();
        self.probes
            .borrow_mut()
            .push(Rc::new(move |target| match weak.upgrade() {
                Ok(cell) => crate::PyGraph::reaches(&cell, target),
                Err(_) => Ok(false),
            }));
    }
    pub fn register_probe(&self, key: i64, probe: LocalGraphTrace) {
        self.handles.borrow_mut().insert(key, probe);
    }
    pub fn unregister_named(&self, key: i64) {
        let previous = self.handles.borrow_mut().remove(&key);
        drop(previous);
    }
    pub fn register_named<T: Clone + crate::PyGraph + 'static>(&self, key: i64, cell: &Global<T>) {
        let weak = cell.downgrade();
        self.register_probe(
            key,
            Rc::new(move |target| match weak.upgrade() {
                Ok(cell) => crate::PyGraph::reaches(&cell, target),
                Err(_) => Ok(false),
            }),
        );
    }
}

impl crate::PyGraph for CaptureGraph {
    fn reaches(&self, target: crate::GraphId) -> PyResult<bool> {
        crate::graph::visit(
            crate::GraphId(Rc::as_ptr(&self.probes) as usize),
            target,
            || {
                for probe in self.probes.borrow().iter() {
                    if probe(target)? {
                        return Ok(true);
                    }
                }
                for probe in self.handles.borrow().values() {
                    if probe(target)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            },
        )
    }
}

#[inline(always)]
pub fn ensure_function_defined(flag: &Global<bool>, name: &str) -> PyResult<()> {
    if flag.definition_is_set()? {
        Ok(())
    } else {
        function_not_defined(name)
    }
}

#[cold]
#[inline(never)]
fn function_not_defined(name: &str) -> PyResult<()> {
    Err(PyError::new_named(
        ErrorKind::NameError,
        format!("function {name:?} is not defined"),
        name,
    ))
}

pub type Cell<T> = Global<T>;

pub fn import_value<T: Clone>(slot: &Global<T>, module: &str, name: &str) -> PyResult<T> {
    import_value_with_path(slot, module, name, None)
}
pub fn import_value_with_path<T: Clone>(
    slot: &Global<T>,
    module: &str,
    name: &str,
    path: Option<&str>,
) -> PyResult<T> {
    slot.lookup()?.ok_or_else(|| {
        PyError::new_import(
            format!("cannot import name {name:?} from partially initialized module {module:?}"),
            module,
            name,
            path,
        )
    })
}

pub fn module_value<T: Clone>(slot: &Global<T>, module: &str, name: &str) -> PyResult<T> {
    slot.lookup()?.ok_or_else(|| {
        PyError::new_named(
            ErrorKind::AttributeError,
            format!("partially initialized module {module:?} has no attribute {name:?}"),
            name,
        )
    })
}
pub fn module_value_with_path<T: Clone>(
    slot: &Global<T>,
    module: &str,
    name: &str,
    _path: Option<&str>,
) -> PyResult<T> {
    module_value(slot, module, name)
}

pub fn ensure_import_defined(slot: &Global<bool>, module: &str, name: &str) -> PyResult<()> {
    ensure_import_defined_with_path(slot, module, name, None)
}
pub fn ensure_import_defined_with_path(
    slot: &Global<bool>,
    module: &str,
    name: &str,
    path: Option<&str>,
) -> PyResult<()> {
    if slot.lookup()?.unwrap_or(false) {
        Ok(())
    } else {
        Err(PyError::new_import(
            format!("cannot import name {name:?} from partially initialized module {module:?}"),
            module,
            name,
            path,
        ))
    }
}

pub fn read_cell<T: Clone>(cell: &Cell<T>, name: &str, free: bool) -> PyResult<T> {
    cell.get().map_err(|error| {
        if error.kind == ErrorKind::RuntimeError
            && error.message_is("global value was accessed before initialization")
        {
            let kind = if free {
                ErrorKind::NameError
            } else {
                ErrorKind::UnboundLocalError
            };
            let message = format!(
                "{} variable '{name}' is not initialized",
                if free { "free" } else { "local" }
            );
            if free {
                PyError::new_named(kind, message, name)
            } else {
                PyError::new(kind, message)
            }
        } else {
            error
        }
    })
}

pub fn at_source<T>(result: PyResult<T>, filename: &str, line: i64, function: &str) -> PyResult<T> {
    result.map_err(|error| error.at(filename, line as usize, function))
}

pub fn check_transfer_result<T: crate::PyTransfer>(result: PyResult<T>) -> PyResult<T> {
    match result {
        Ok(value) => {
            crate::ensure_transferable(&value)?;
            Ok(value)
        }
        Err(error) => {
            crate::ensure_transferable(&error)?;
            Err(error)
        }
    }
}

#[derive(Clone, Default)]
pub struct ClosureFrame {
    inner: Rc<ClosureFrameInner>,
}

#[derive(Default)]
struct ClosureFrameInner {
    values: RefCell<Vec<Box<dyn crate::graph::ErasedGraph>>>,
    functions: RefCell<BTreeMap<String, (Vec<Box<dyn Any>>, Vec<LocalGraphTrace>)>>,
}

#[derive(Clone)]
pub struct WeakClosureFrame {
    inner: Weak<ClosureFrameInner>,
}

impl ClosureFrame {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn keep<T: crate::PyGraph + 'static>(&self, value: T) {
        self.inner.values.borrow_mut().push(Box::new(value));
    }
    pub fn keep_checked<T: crate::PyGraph + 'static>(&self, value: T) -> PyResult<()> {
        let _mutation = crate::graph::mutation_guard()?;
        crate::graph::reject_cycle(
            value.reaches(crate::GraphId(Rc::as_ptr(&self.inner) as usize))?,
        )?;
        self.keep(value);
        Ok(())
    }
    pub fn downgrade(&self) -> WeakClosureFrame {
        WeakClosureFrame {
            inner: Rc::downgrade(&self.inner),
        }
    }
    fn is(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }
    fn keep_function(&self, name: &str, values: Vec<Box<dyn Any>>, trace: Vec<LocalGraphTrace>) {
        let previous = self
            .inner
            .functions
            .borrow_mut()
            .insert(name.to_owned(), (values, trace));
        drop(previous);
    }
}

impl crate::PyGraph for ClosureFrame {
    fn reaches(&self, target: crate::GraphId) -> PyResult<bool> {
        crate::graph::visit(
            crate::GraphId(Rc::as_ptr(&self.inner) as usize),
            target,
            || {
                for value in self.inner.values.borrow().iter() {
                    if value.erased_reaches(target)? {
                        return Ok(true);
                    }
                }
                for (_, traces) in self.inner.functions.borrow().values() {
                    for trace in traces {
                        if trace(target)? {
                            return Ok(true);
                        }
                    }
                }
                Ok(false)
            },
        )
    }
}

impl WeakClosureFrame {
    pub fn upgrade(&self) -> PyResult<ClosureFrame> {
        self.inner
            .upgrade()
            .map(|inner| ClosureFrame { inner })
            .ok_or_else(|| {
                PyError::runtime("the captured closure environment is no longer available")
            })
    }
}

enum FrameOwner {
    Strong(ClosureFrame),
    Weak(WeakClosureFrame),
}
impl Clone for FrameOwner {
    fn clone(&self) -> Self {
        match self {
            Self::Strong(frame) => Self::Strong(frame.clone()),
            Self::Weak(frame) => frame
                .upgrade()
                .map(Self::Strong)
                .unwrap_or_else(|_| Self::Weak(frame.clone())),
        }
    }
}

pub struct Callable<Arguments, Return> {
    function: Rc<dyn Fn(Arguments) -> PyResult<Return>>,
    weak_function: Option<Weak<dyn Fn(Arguments) -> PyResult<Return>>>,
    thread_factory: Option<Rc<dyn Fn() -> PyResult<ThreadCallable<Arguments, Return>>>>,
    weak_factory: Option<Weak<dyn Fn() -> PyResult<ThreadCallable<Arguments, Return>>>>,
    owner: Option<FrameOwner>,
    graph_trace: Option<LocalGraphTrace>,
    weak_graph_trace: Option<Weak<dyn Fn(crate::GraphId) -> PyResult<bool>>>,
    factory_graph_trace: Option<LocalGraphTrace>,
    weak_factory_graph_trace: Option<Weak<dyn Fn(crate::GraphId) -> PyResult<bool>>>,
    identity_token: Option<Arc<CallableIdentityToken>>,
    equality_token: Option<Arc<CallableIdentityToken>>,
    member_token: Option<MethodToken>,
    bound_member: Option<usize>,
    module_epoch: Option<crate::ModuleEpoch>,
}

impl<Arguments, Return> Clone for Callable<Arguments, Return> {
    fn clone(&self) -> Self {
        Self {
            function: self
                .weak_function
                .as_ref()
                .and_then(Weak::upgrade)
                .unwrap_or_else(|| Rc::clone(&self.function)),
            weak_function: self
                .weak_function
                .as_ref()
                .filter(|weak| weak.strong_count() == 0)
                .cloned(),
            thread_factory: self
                .thread_factory
                .clone()
                .or_else(|| self.weak_factory.as_ref().and_then(Weak::upgrade)),
            weak_factory: self
                .weak_factory
                .as_ref()
                .filter(|weak| weak.strong_count() == 0)
                .cloned(),
            owner: self.owner.clone(),
            graph_trace: self
                .graph_trace
                .clone()
                .or_else(|| self.weak_graph_trace.as_ref().and_then(Weak::upgrade)),
            weak_graph_trace: self
                .weak_graph_trace
                .as_ref()
                .filter(|weak| weak.strong_count() == 0)
                .cloned(),
            factory_graph_trace: self.factory_graph_trace.clone().or_else(|| {
                self.weak_factory_graph_trace
                    .as_ref()
                    .and_then(Weak::upgrade)
            }),
            weak_factory_graph_trace: self
                .weak_factory_graph_trace
                .as_ref()
                .filter(|weak| weak.strong_count() == 0)
                .cloned(),
            identity_token: self.identity_token.clone(),
            equality_token: self.equality_token.clone(),
            member_token: self.member_token.clone(),
            bound_member: self.bound_member,
            module_epoch: self.module_epoch.clone(),
        }
    }
}

impl<Arguments, Return> fmt::Debug for Callable<Arguments, Return> {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.debug_struct("Callable").finish_non_exhaustive()
    }
}

impl<Arguments, Return> Callable<Arguments, Return> {
    pub fn new<F>(function: F) -> Self
    where
        F: Fn(Arguments) -> PyResult<Return> + 'static,
    {
        Self {
            function: Rc::new(function),
            weak_function: None,
            thread_factory: None,
            weak_factory: None,
            owner: None,
            graph_trace: None,
            weak_graph_trace: None,
            factory_graph_trace: None,
            weak_factory_graph_trace: None,
            identity_token: None,
            equality_token: None,
            member_token: None,
            bound_member: None,
            module_epoch: crate::current_module_epoch(),
        }
    }

    pub fn with_thread<F, T>(function: F, thread_function: T) -> Self
    where
        F: Fn(Arguments) -> PyResult<Return> + 'static,
        T: Fn(Arguments) -> PyResult<Return> + Send + Sync + 'static,
        Arguments: 'static,
        Return: 'static,
    {
        let thread_function = ThreadCallable::new(thread_function);
        Self {
            function: Rc::new(function),
            weak_function: None,
            thread_factory: Some(Rc::new(move || Ok(thread_function.clone()))),
            weak_factory: None,
            owner: None,
            graph_trace: None,
            weak_graph_trace: None,
            factory_graph_trace: None,
            weak_factory_graph_trace: None,
            identity_token: None,
            equality_token: None,
            member_token: None,
            bound_member: None,
            module_epoch: crate::current_module_epoch(),
        }
    }

    pub fn with_thread_factory<F, T>(function: F, thread_factory: T) -> Self
    where
        F: Fn(Arguments) -> PyResult<Return> + 'static,
        T: Fn() -> PyResult<ThreadCallable<Arguments, Return>> + 'static,
    {
        Self {
            function: Rc::new(function),
            weak_function: None,
            thread_factory: Some(Rc::new(thread_factory)),
            weak_factory: None,
            owner: None,
            graph_trace: None,
            weak_graph_trace: None,
            factory_graph_trace: None,
            weak_factory_graph_trace: None,
            identity_token: None,
            equality_token: None,
            member_token: None,
            bound_member: None,
            module_epoch: crate::current_module_epoch(),
        }
    }

    pub fn thread_callable(&self) -> PyResult<ThreadCallable<Arguments, Return>> {
        if let Some(epoch) = &self.module_epoch {
            epoch.ensure_current()?;
        }
        let factory = self
            .thread_factory
            .clone()
            .or_else(|| self.weak_factory.as_ref().and_then(Weak::upgrade))
            .ok_or_else(|| {
                PyError::new(
                    ErrorKind::TypeError,
                    "function captures values that cannot cross a native thread boundary",
                )
            })?;
        Ok(factory()?.with_module_epoch(self.module_epoch.clone()))
    }

    pub fn with_traced_thread_factory<F>(
        function: F,
        factory: TracedThreadFactory<Arguments, Return>,
    ) -> Self
    where
        F: Fn(Arguments) -> PyResult<Return> + 'static,
    {
        let mut callable = Self::new(function);
        callable.thread_factory = Some(factory.factory);
        callable.factory_graph_trace = Some(factory.trace);
        callable
    }

    pub fn thread_callable_at(
        &self,
        filename: &str,
        line: i64,
    ) -> PyResult<ThreadCallable<Arguments, Return>> {
        self.thread_callable()
            .map_err(|error| error.at(filename, line as usize, "spawn"))
    }

    pub fn call(&self, arguments: Arguments) -> PyResult<Return> {
        let _module = crate::enter_module_epoch(self.module_epoch.clone())?;
        if let Some(weak) = &self.weak_function {
            let function = weak
                .upgrade()
                .ok_or_else(|| PyError::runtime("the captured function is no longer available"))?;
            function(arguments)
        } else {
            (self.function)(arguments)
        }
    }

    pub fn with_graph_trace(
        mut self,
        trace: impl Fn(crate::GraphId) -> PyResult<bool> + 'static,
    ) -> Self {
        self.graph_trace = Some(Rc::new(trace));
        self.weak_graph_trace = None;
        self
    }
    pub fn with_thread_factory_value(
        mut self,
        factory: impl Fn() -> PyResult<ThreadCallable<Arguments, Return>> + 'static,
    ) -> Self {
        self.thread_factory = Some(Rc::new(factory));
        self.weak_factory = None;
        self
    }
    pub fn with_module_epoch(mut self, epoch: Option<crate::ModuleEpoch>) -> Self {
        self.module_epoch = epoch;
        self
    }

    pub fn is(&self, other: &Self) -> bool {
        self.logical_identity() == other.logical_identity()
    }
    fn logical_identity(&self) -> usize {
        if self.bound_member.is_none() {
            if let Some(token) = &self.member_token {
                return token.id();
            }
        }
        self.identity_token.as_ref().map_or_else(
            || self.identity() as usize,
            |token| Arc::as_ptr(token) as usize,
        )
    }
    fn logical_equality(&self) -> usize {
        self.equality_token.as_ref().map_or_else(
            || self.logical_identity(),
            |token| Arc::as_ptr(token) as usize,
        )
    }
    pub fn with_equality_key(mut self, receiver: usize, symbol: &str) -> Self {
        self.member_token = None;
        self.bound_member = None;
        self.equality_token = Some(identity_token(format!("bound:{receiver:x}:{symbol}")));
        self
    }
    pub fn with_identity_symbol(mut self, symbol: &str) -> Self {
        self.member_token = None;
        self.bound_member = None;
        let token = identity_token(format!("symbol:{symbol}"));
        self.identity_token = Some(token.clone());
        self.equality_token = Some(token);
        self
    }
    pub fn with_identity_token(mut self, token: MethodToken) -> Self {
        self.member_token = Some(token);
        self.bound_member = None;
        self.identity_token = None;
        self.equality_token = None;
        self
    }
    pub fn with_equality_token(mut self, receiver: usize, token: MethodToken) -> Self {
        self.equality_token = Some(identity_token(format!(
            "bound-token:{receiver:x}:{}",
            token.id()
        )));
        self.member_token = Some(token);
        self.bound_member = Some(receiver);
        self.identity_token = None;
        self
    }

    fn identity(&self) -> *const () {
        self.weak_function.as_ref().map_or_else(
            || Rc::as_ptr(&self.function) as *const (),
            |weak| weak.as_ptr() as *const (),
        )
    }

    pub fn weak_view(&self) -> Self
    where
        Arguments: 'static,
        Return: 'static,
    {
        Self {
            function: Rc::new(|_| {
                Err(PyError::runtime(
                    "the captured function is no longer available",
                ))
            }),
            weak_function: Some(
                self.weak_function
                    .clone()
                    .unwrap_or_else(|| Rc::downgrade(&self.function)),
            ),
            thread_factory: None,
            weak_factory: self
                .weak_factory
                .clone()
                .or_else(|| self.thread_factory.as_ref().map(Rc::downgrade)),
            owner: self.owner.as_ref().map(|owner| match owner {
                FrameOwner::Strong(frame) => FrameOwner::Weak(frame.downgrade()),
                FrameOwner::Weak(frame) => FrameOwner::Weak(frame.clone()),
            }),
            graph_trace: None,
            weak_graph_trace: self
                .weak_graph_trace
                .clone()
                .or_else(|| self.graph_trace.as_ref().map(Rc::downgrade)),
            factory_graph_trace: None,
            weak_factory_graph_trace: self
                .weak_factory_graph_trace
                .clone()
                .or_else(|| self.factory_graph_trace.as_ref().map(Rc::downgrade)),
            identity_token: self.identity_token.clone(),
            equality_token: self.equality_token.clone(),
            member_token: self.member_token.clone(),
            bound_member: self.bound_member,
            module_epoch: self.module_epoch.clone(),
        }
    }

    pub fn in_frame(&self, frame: &ClosureFrame, name: &str) -> Self
    where
        Arguments: 'static,
        Return: 'static,
    {
        let mut owned = self.clone();
        let mut anchors: Vec<Box<dyn Any>> = vec![Box::new(owned.function.clone())];
        if let Some(factory) = &owned.thread_factory {
            anchors.push(Box::new(factory.clone()));
        }
        frame.keep_function(
            name,
            anchors,
            owned
                .graph_trace
                .iter()
                .chain(owned.factory_graph_trace.iter())
                .cloned()
                .collect(),
        );
        owned.owner = Some(FrameOwner::Strong(frame.clone()));
        owned
    }

    pub fn in_frame_checked(&self, frame: &ClosureFrame, name: &str) -> PyResult<Self>
    where
        Arguments: 'static,
        Return: 'static,
    {
        let mut owned = self.clone();
        let traces = owned
            .graph_trace
            .iter()
            .chain(owned.factory_graph_trace.iter())
            .cloned()
            .collect::<Vec<_>>();
        let mut anchors: Vec<Box<dyn Any>> = vec![Box::new(owned.function.clone())];
        if let Some(factory) = &owned.thread_factory {
            anchors.push(Box::new(factory.clone()));
        }
        let guard = crate::graph::mutation_guard()?;
        for trace in &traces {
            crate::graph::reject_cycle(trace(crate::GraphId(Rc::as_ptr(&frame.inner) as usize))?)?;
        }
        let previous = frame
            .inner
            .functions
            .borrow_mut()
            .insert(name.to_owned(), (anchors, traces));
        drop(guard);
        drop(previous);
        owned.owner = Some(FrameOwner::Strong(frame.clone()));
        Ok(owned)
    }

    pub fn weak_for_frame(&self, frame: &ClosureFrame) -> Self
    where
        Arguments: 'static,
        Return: 'static,
    {
        let same = match &self.owner {
            Some(FrameOwner::Strong(owner)) => owner.is(frame),
            Some(FrameOwner::Weak(owner)) => owner.upgrade().is_ok_and(|owner| owner.is(frame)),
            None => false,
        };
        if same { self.weak_view() } else { self.clone() }
    }
}

impl<A, R> crate::PyGraph for Callable<A, R> {
    fn reaches(&self, target: crate::GraphId) -> PyResult<bool> {
        if self.weak_function.is_some() {
            return Ok(false);
        }
        crate::graph::visit(crate::GraphId(self.identity() as usize), target, || {
            if let Some(FrameOwner::Strong(frame)) = &self.owner {
                if crate::PyGraph::reaches(frame, target)? {
                    return Ok(true);
                }
            }
            if let Some(trace) = &self.graph_trace {
                if trace(target)? {
                    return Ok(true);
                }
            }
            if let Some(trace) = &self.factory_graph_trace {
                return trace(target);
            }
            Ok(false)
        })
    }
}

pub struct ThreadCallable<Arguments, Return> {
    function: Arc<dyn Fn(Arguments) -> PyResult<Return> + Send + Sync>,
    graph_trace: Option<Arc<dyn Fn(crate::GraphId) -> PyResult<bool> + Send + Sync>>,
    module_epoch: Option<crate::ModuleEpoch>,
}

impl<Arguments, Return> Clone for ThreadCallable<Arguments, Return> {
    fn clone(&self) -> Self {
        Self {
            function: Arc::clone(&self.function),
            graph_trace: self.graph_trace.clone(),
            module_epoch: self.module_epoch.clone(),
        }
    }
}

impl<Arguments, Return> ThreadCallable<Arguments, Return> {
    pub(crate) fn invoke_local(&self, arguments: Arguments) -> PyResult<Return> {
        let _module = crate::enter_module_epoch(self.module_epoch.clone())?;
        (self.function)(arguments)
    }
    pub fn new<F>(function: F) -> Self
    where
        F: Fn(Arguments) -> PyResult<Return> + Send + Sync + 'static,
    {
        Self {
            function: Arc::new(function),
            graph_trace: None,
            module_epoch: crate::current_module_epoch(),
        }
    }

    pub fn call(&self, arguments: Arguments) -> PyResult<Return>
    where
        Arguments: crate::PyTransfer,
        Return: crate::PyTransfer,
    {
        let _module = crate::enter_module_epoch(self.module_epoch.clone())?;
        crate::ensure_transferable(&arguments)?;
        check_transfer_result((self.function)(arguments))
    }

    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.function, &other.function)
    }
    pub fn with_graph_trace(
        mut self,
        trace: impl Fn(crate::GraphId) -> PyResult<bool> + Send + Sync + 'static,
    ) -> Self {
        self.graph_trace = Some(Arc::new(trace));
        self
    }
    pub fn with_module_epoch(mut self, epoch: Option<crate::ModuleEpoch>) -> Self {
        self.module_epoch = epoch;
        self
    }
}

impl<A, R> crate::PyGraph for ThreadCallable<A, R> {
    fn reaches(&self, target: crate::GraphId) -> PyResult<bool> {
        crate::graph::visit(
            crate::GraphId(Arc::as_ptr(&self.function) as *const () as usize),
            target,
            || match &self.graph_trace {
                Some(trace) => trace(target),
                None => Ok(false),
            },
        )
    }
}

impl<Arguments, Return> PyTruth for Callable<Arguments, Return> {
    fn truthy(&self) -> PyResult<bool> {
        Ok(true)
    }
}

impl<Arguments, Return> PyDisplay for Callable<Arguments, Return> {
    fn py_repr(&self) -> PyResult<String> {
        Ok("<function>".to_owned())
    }
}

impl<Arguments, Return> PyEq for Callable<Arguments, Return> {
    fn py_eq(&self, other: &Self) -> PyResult<bool> {
        Ok(self.logical_equality() == other.logical_equality())
    }
    fn equality_identity(&self) -> Option<usize> {
        Some(self.logical_equality())
    }
}

impl<Arguments, Return> PyIdentity for Callable<Arguments, Return> {
    fn py_is(&self, other: &Self) -> PyResult<bool> {
        Ok(self.is(other))
    }
    fn object_identity(&self) -> Option<usize> {
        Some(self.logical_identity())
    }
}

pub fn read_function<Arguments, Return>(
    slot: &Global<Callable<Arguments, Return>>,
    name: &str,
) -> PyResult<Callable<Arguments, Return>> {
    slot.get().map_err(|error| {
        if error.message_is("global value was accessed before initialization") {
            PyError::new_named(
                ErrorKind::NameError,
                format!("function {name:?} is not defined"),
                name,
            )
        } else {
            error
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloned_functions_share_mutable_capture_and_identity() {
        let value = Cell::from_value(0_i64);
        let captured = value.clone();
        let function = Callable::new(move |(increment,): (i64,)| {
            let next = captured.get()? + increment;
            captured.set(next)?;
            Ok(next)
        });
        let alias = function.clone();
        assert!(function.is(&alias));
        assert_eq!(function.call((2,)).unwrap(), 2);
        assert_eq!(alias.call((3,)).unwrap(), 5);
        assert_eq!(value.get().unwrap(), 5);
    }

    #[test]
    fn returned_function_keeps_its_capture_alive() {
        fn make() -> Callable<(), i64> {
            let captured = Cell::from_value(7_i64);
            Callable::new(move |()| captured.get())
        }
        assert_eq!(make().call(()).unwrap(), 7);
    }

    #[test]
    fn local_functions_can_capture_local_async_state() {
        let value = Rc::new(std::cell::Cell::new(3_i64));
        let captured = Rc::clone(&value);
        let function = Callable::new(move |()| Ok(captured.get()));
        value.set(4);
        assert_eq!(function.call(()).unwrap(), 4);
    }

    #[test]
    fn thread_functions_require_and_preserve_thread_safe_captures() {
        let value = Arc::new(std::sync::Mutex::new(2_i64));
        let captured = Arc::clone(&value);
        let function = ThreadCallable::new(move |(amount,): (i64,)| {
            let mut value = captured.lock().unwrap();
            *value += amount;
            Ok(*value)
        });
        let alias = function.clone();
        assert!(function.is(&alias));
        let result = std::thread::spawn(move || alias.call((3,))).join().unwrap();
        assert_eq!(result.unwrap(), 5);
        assert_eq!(*value.lock().unwrap(), 5);
    }
}
