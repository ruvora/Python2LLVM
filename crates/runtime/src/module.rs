use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, ThreadId};

use crate::{
    ErrorKind, Global, GraphId, ModuleGeneratorScope, PyError, PyGraph, PyResult, PyTransfer,
};

#[derive(Clone)]
pub struct ModuleState {
    inner: Arc<Inner>,
}
struct Inner {
    state: Mutex<State>,
    changed: Condvar,
    origin: ThreadId,
}
struct State {
    phase: Phase,
    generation: u64,
}
#[derive(Clone, Copy)]
enum Phase {
    Uninitialized,
    Initializing(ThreadId),
    Initialized,
    Failed,
}
fn import_error(message: &str) -> PyError {
    PyError::new(ErrorKind::ImportError, message)
}
fn waits() -> &'static Mutex<HashMap<ThreadId, ThreadId>> {
    static WAITS: OnceLock<Mutex<HashMap<ThreadId, ThreadId>>> = OnceLock::new();
    WAITS.get_or_init(|| Mutex::new(HashMap::new()))
}
struct Waiting(ThreadId);
impl Drop for Waiting {
    fn drop(&mut self) {
        if let Ok(mut waits) = waits().lock() {
            waits.remove(&self.0);
        }
    }
}

#[derive(Clone)]
pub struct ModuleEpoch {
    state: Option<ModuleState>,
    generation: u64,
    unbound: Option<(String, bool)>,
    dependencies: Vec<ModuleEpoch>,
}
impl std::fmt::Debug for ModuleEpoch {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output
            .debug_struct("ModuleEpoch")
            .field("identity", &self.identity())
            .finish()
    }
}
impl PartialEq for ModuleEpoch {
    fn eq(&self, other: &Self) -> bool {
        self.identity() == other.identity() && self.unbound == other.unbound
    }
}
impl Eq for ModuleEpoch {}
impl ModuleEpoch {
    pub fn identity(&self) -> (usize, u64) {
        (
            self.state
                .as_ref()
                .map(|state| Arc::as_ptr(&state.inner) as usize)
                .unwrap_or(0),
            self.generation,
        )
    }
    pub fn permanent() -> Self {
        Self {
            state: None,
            generation: 0,
            unbound: None,
            dependencies: Vec::new(),
        }
    }
    pub fn unbound(name: &str, local: bool) -> Self {
        Self {
            state: None,
            generation: 0,
            unbound: Some((name.to_owned(), local)),
            dependencies: Vec::new(),
        }
    }
    pub fn with_dependencies(mut self, dependencies: Vec<ModuleEpoch>) -> Self {
        self.dependencies = dependencies;
        self
    }
    pub fn ensure_current(&self) -> PyResult<()> {
        for dependency in &self.dependencies {
            dependency.ensure_current()?;
        }
        let Some(module) = &self.state else {
            let Some((name, local)) = self.unbound.as_ref() else {
                return Ok(());
            };
            return Err(PyError::new_named(
                if *local {
                    ErrorKind::UnboundLocalError
                } else {
                    ErrorKind::NameError
                },
                format!("import name '{name}' is not bound"),
                name,
            ));
        };
        let state = module
            .inner
            .state
            .lock()
            .map_err(|_| PyError::runtime("module state is poisoned"))?;
        if state.generation == self.generation
            && matches!(state.phase, Phase::Initializing(_) | Phase::Initialized)
        {
            Ok(())
        } else {
            Err(import_error(
                "export belongs to a failed or replaced module initialization",
            ))
        }
    }
}
impl PyTransfer for ModuleEpoch {
    fn ensure_transferable(&self) -> PyResult<()> {
        Ok(())
    }
}
impl PyGraph for ModuleEpoch {
    fn reaches(&self, _: GraphId) -> PyResult<bool> {
        Ok(false)
    }
}
thread_local! {static CURRENT_MODULE:RefCell<Option<ModuleEpoch>>=const{RefCell::new(None)};}
pub fn current_module_epoch() -> Option<ModuleEpoch> {
    CURRENT_MODULE.with(|current| current.borrow().clone())
}
pub struct ModuleEpochGuard(Option<ModuleEpoch>);
impl Drop for ModuleEpochGuard {
    fn drop(&mut self) {
        CURRENT_MODULE.with(|current| *current.borrow_mut() = self.0.take());
    }
}

pub fn enter_module_epoch(epoch: Option<ModuleEpoch>) -> PyResult<ModuleEpochGuard> {
    if let Some(epoch) = &epoch {
        epoch.ensure_current()?;
    }
    let previous = CURRENT_MODULE.with(|current| current.replace(epoch));
    Ok(ModuleEpochGuard(previous))
}

impl ModuleState {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                state: Mutex::new(State {
                    phase: Phase::Uninitialized,
                    generation: 0,
                }),
                changed: Condvar::new(),
                origin: thread::current().id(),
            }),
        }
    }
    pub fn epoch(&self) -> PyResult<ModuleEpoch> {
        let state = self
            .inner
            .state
            .lock()
            .map_err(|_| PyError::runtime("module state is poisoned"))?;
        Ok(ModuleEpoch {
            state: Some(self.clone()),
            generation: state.generation,
            unbound: None,
            dependencies: Vec::new(),
        })
    }
    fn enter(&self, thread_affine: bool) -> PyResult<bool> {
        let current = thread::current().id();
        let mut state = self
            .inner
            .state
            .lock()
            .map_err(|_| PyError::runtime("module state is poisoned"))?;
        loop {
            match state.phase {
                Phase::Initialized => return Ok(false),
                Phase::Initializing(owner) if owner == current => return Ok(false),
                Phase::Initializing(owner) => {
                    {
                        let mut waits = waits()
                            .lock()
                            .map_err(|_| PyError::runtime("module wait graph is poisoned"))?;
                        let mut cursor = owner;
                        let mut seen = HashSet::new();
                        while seen.insert(cursor) {
                            if cursor == current {
                                return Err(import_error(
                                    "cross-thread circular module initialization",
                                ));
                            }
                            let Some(next) = waits.get(&cursor) else {
                                break;
                            };
                            cursor = *next;
                        }
                        waits.insert(current, owner);
                    }
                    let waiting = Waiting(current);
                    state = self
                        .inner
                        .changed
                        .wait(state)
                        .map_err(|_| PyError::runtime("module state is poisoned"))?;
                    drop(waiting);
                }
                Phase::Uninitialized | Phase::Failed => {
                    if thread_affine && self.inner.origin != current {
                        return Err(import_error(
                            "module initialization uses thread-local values and must run on its origin thread",
                        ));
                    }
                    state.generation = state
                        .generation
                        .checked_add(1)
                        .ok_or_else(|| PyError::runtime("module generation exhausted"))?;
                    state.phase = Phase::Initializing(current);
                    return Ok(true);
                }
            }
        }
    }
    fn finish(&self, success: bool) {
        if let Ok(mut state) = self.inner.state.lock() {
            state.phase = if success {
                Phase::Initialized
            } else {
                Phase::Failed
            };
            self.inner.changed.notify_all();
        }
    }
}
impl Default for ModuleState {
    fn default() -> Self {
        Self::new()
    }
}
impl PyTransfer for ModuleState {
    fn ensure_transferable(&self) -> PyResult<()> {
        Ok(())
    }
}
impl PyGraph for ModuleState {
    fn reaches(&self, _: GraphId) -> PyResult<bool> {
        Ok(false)
    }
}
static CREATE_MODULE_STATE: Mutex<()> = Mutex::new(());
pub fn module_state(slot: &Global<ModuleState>) -> PyResult<ModuleState> {
    let _creation = CREATE_MODULE_STATE
        .lock()
        .map_err(|_| PyError::runtime("module registry is poisoned"))?;
    if let Some(state) = slot.lookup()? {
        return Ok(state);
    }
    let state = ModuleState::new();
    slot.set(state.clone())?;
    Ok(state)
}
pub fn initialize_module(
    state: &ModuleState,
    initialize: impl FnOnce() -> PyResult<()>,
    reset: impl FnOnce() -> PyResult<()>,
) -> PyResult<()> {
    initialize_module_checked(state, false, initialize, reset)
}
pub fn initialize_module_checked(
    state: &ModuleState,
    thread_affine: bool,
    initialize: impl FnOnce() -> PyResult<()>,
    reset: impl FnOnce() -> PyResult<()>,
) -> PyResult<()> {
    if !state.enter(thread_affine)? {
        return Ok(());
    }
    struct Finish<'a> {
        state: &'a ModuleState,
        success: bool,
    }
    impl Drop for Finish<'_> {
        fn drop(&mut self) {
            self.state.finish(self.success);
        }
    }
    let mut finish = Finish {
        state,
        success: false,
    };
    let epoch = state.epoch()?;
    let previous = CURRENT_MODULE.with(|current| current.replace(Some(epoch)));
    let _current = ModuleEpochGuard(previous);
    let generators = ModuleGeneratorScope::new();
    match initialize() {
        Ok(()) => {
            finish.success = true;
            Ok(())
        }
        Err(error) => {
            let _cleanup = generators.close_created();
            {
                let mut state = state
                    .inner
                    .state
                    .lock()
                    .map_err(|_| PyError::runtime("module state is poisoned"))?;
                state.generation = state.generation.saturating_add(1);
            }
            reset()?;
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_generations_are_invalidated_and_retry_is_once() {
        let state = ModuleState::new();
        let mut old = None;
        assert!(
            initialize_module(
                &state,
                || {
                    old = Some(state.epoch()?);
                    Err(PyError::runtime("first"))
                },
                || Ok(())
            )
            .is_err()
        );
        assert!(old.unwrap().ensure_current().is_err());
        initialize_module(&state, || Ok(()), || Ok(())).unwrap();
        let epoch = state.epoch().unwrap();
        epoch.ensure_current().unwrap();
        initialize_module(
            &state,
            || panic!("initialized module must not run twice"),
            || Ok(()),
        )
        .unwrap();
    }
    #[test]
    fn affine_initialization_is_origin_only_but_ready_state_is_shared() {
        let state = ModuleState::new();
        let worker = state.clone();
        let failed =
            thread::spawn(move || initialize_module_checked(&worker, true, || Ok(()), || Ok(())))
                .join()
                .unwrap();
        assert_eq!(failed.unwrap_err().kind, ErrorKind::ImportError);
        initialize_module_checked(&state, true, || Ok(()), || Ok(())).unwrap();
        let worker = state.clone();
        thread::spawn(move || {
            initialize_module_checked(&worker, true, || panic!("ready"), || Ok(()))
        })
        .join()
        .unwrap()
        .unwrap();
    }
    #[test]
    fn concurrent_initialization_wait_cycles_return_import_error() {
        let first = ModuleState::new();
        let second = ModuleState::new();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let a = first.clone();
        let b = second.clone();
        let gate = barrier.clone();
        let left = thread::spawn(move || {
            initialize_module(
                &a,
                || {
                    gate.wait();
                    initialize_module(&b, || Ok(()), || Ok(()))
                },
                || Ok(()),
            )
        });
        let right = thread::spawn(move || {
            initialize_module(
                &second,
                || {
                    barrier.wait();
                    initialize_module(&first, || Ok(()), || Ok(()))
                },
                || Ok(()),
            )
        });
        let results = [left.join().unwrap(), right.join().unwrap()];
        assert_eq!(results.iter().filter(|result| result.is_err()).count(), 1);
        assert!(
            results
                .into_iter()
                .find_map(Result::err)
                .is_some_and(|error| error.kind == ErrorKind::ImportError)
        );
    }
}
