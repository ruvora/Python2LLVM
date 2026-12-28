use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard};

use crate::{
    ClassToken, EmptyTuple, ErrorKind, ExceptionType, MethodToken, PyError, PyRange, PyResult,
    Traceback, Union2,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GraphId(pub usize);

pub trait PyGraph {
    const MAY_REACH: bool = true;
    fn reaches(&self, target: GraphId) -> PyResult<bool>;
    fn graph_check(&self) -> PyResult<()> {
        Ok(())
    }
}

pub trait ErasedGraph {
    fn erased_reaches(&self, target: GraphId) -> PyResult<bool>;
    fn erased_graph_check(&self) -> PyResult<()>;
}
impl<T: PyGraph> ErasedGraph for T {
    fn erased_reaches(&self, target: GraphId) -> PyResult<bool> {
        self.reaches(target)
    }
    fn erased_graph_check(&self) -> PyResult<()> {
        self.graph_check()
    }
}

pub fn graph_checked<T: PyGraph>(value: T) -> PyResult<T> {
    value.graph_check()?;
    Ok(value)
}
impl<T: PyGraph, E: PyGraph> PyGraph for Result<T, E> {
    const MAY_REACH: bool = T::MAY_REACH || E::MAY_REACH;
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        match self {
            Ok(value) => value.reaches(target),
            Err(error) => error.reaches(target),
        }
    }
    fn graph_check(&self) -> PyResult<()> {
        match self {
            Ok(value) => value.graph_check(),
            Err(error) => error.graph_check(),
        }
    }
}

thread_local! {
    static ACTIVE: RefCell<HashSet<GraphId>> = RefCell::new(HashSet::new());
    static MUTATING: Cell<bool> = const { Cell::new(false) };
}
static MUTATIONS: Mutex<()> = Mutex::new(());

pub(crate) struct MutationGuard {
    _lock: MutexGuard<'static, ()>,
}
impl Drop for MutationGuard {
    fn drop(&mut self) {
        MUTATING.with(|active| active.set(false));
    }
}
pub(crate) fn mutation_guard() -> PyResult<MutationGuard> {
    if MUTATING.with(Cell::get) {
        return Err(PyError::runtime(
            "a graph tracer attempted to mutate the object graph",
        ));
    }
    let lock = MUTATIONS
        .lock()
        .map_err(|_| PyError::runtime("object graph validation was poisoned"))?;
    MUTATING.with(|active| active.set(true));
    Ok(MutationGuard { _lock: lock })
}

pub(crate) fn checked_mutation(
    validate: impl Fn() -> PyResult<bool>,
    marked: impl Fn() -> PyResult<bool>,
) -> PyResult<MutationGuard> {
    loop {
        let validated = validate()?;
        let guard = mutation_guard()?;
        if validated || !marked()? {
            return Ok(guard);
        }
        drop(guard);
    }
}

pub(crate) fn visit(
    identity: GraphId,
    target: GraphId,
    trace: impl FnOnce() -> PyResult<bool>,
) -> PyResult<bool> {
    if identity == target {
        return Ok(true);
    }
    let _serialized = if MUTATING.with(Cell::get) {
        None
    } else {
        Some(mutation_guard()?)
    };
    if !ACTIVE.with(|active| active.borrow_mut().insert(identity)) {
        return Ok(false);
    }
    struct Guard(GraphId);
    impl Drop for Guard {
        fn drop(&mut self) {
            ACTIVE.with(|active| {
                active.borrow_mut().remove(&self.0);
            });
        }
    }
    let _guard = Guard(identity);
    trace()
}

pub(crate) fn reject_cycle(found: bool) -> PyResult<()> {
    if found {
        Err(PyError::new(
            ErrorKind::ValueError,
            "creating a strong reference cycle is not supported",
        ))
    } else {
        Ok(())
    }
}

macro_rules! plain {
    ($($ty:ty),* $(,)?)=>{$(impl PyGraph for $ty {const MAY_REACH:bool=false;fn reaches(&self,_:GraphId)->PyResult<bool>{Ok(false)}})*};
}
plain!(
    i64,
    f64,
    bool,
    (),
    String,
    str,
    EmptyTuple,
    PyRange,
    ClassToken,
    ExceptionType,
    Traceback,
    MethodToken
);

impl<T: PyGraph + ?Sized> PyGraph for &T {
    const MAY_REACH: bool = T::MAY_REACH;
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        (**self).reaches(target)
    }
    fn graph_check(&self) -> PyResult<()> {
        (**self).graph_check()
    }
}
impl<A: PyGraph, B: PyGraph> PyGraph for Union2<A, B> {
    const MAY_REACH: bool = A::MAY_REACH || B::MAY_REACH;
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        match self {
            Self::A(value) => value.reaches(target),
            Self::B(value) => value.reaches(target),
        }
    }
    fn graph_check(&self) -> PyResult<()> {
        match self {
            Self::A(value) => value.graph_check(),
            Self::B(value) => value.graph_check(),
        }
    }
}
impl<T: PyGraph> PyGraph for Option<T> {
    const MAY_REACH: bool = T::MAY_REACH;
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        match self {
            Some(value) => value.reaches(target),
            None => Ok(false),
        }
    }
    fn graph_check(&self) -> PyResult<()> {
        if let Some(value) = self {
            value.graph_check()?;
        }
        Ok(())
    }
}
impl<T: PyGraph> PyGraph for Vec<T> {
    const MAY_REACH: bool = T::MAY_REACH;
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        for value in self {
            if value.reaches(target)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn graph_check(&self) -> PyResult<()> {
        for value in self {
            value.graph_check()?;
        }
        Ok(())
    }
}
impl<T: PyGraph, const N: usize> PyGraph for [T; N] {
    const MAY_REACH: bool = T::MAY_REACH;
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        for value in self {
            if value.reaches(target)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn graph_check(&self) -> PyResult<()> {
        for value in self {
            value.graph_check()?;
        }
        Ok(())
    }
}
macro_rules! tuple {
    ($($ty:ident:$index:tt),+)=>{impl<$($ty:PyGraph),+> PyGraph for ($($ty,)+) {
        const MAY_REACH:bool=false $(|| $ty::MAY_REACH)+;
        fn reaches(&self,target:GraphId)->PyResult<bool>{$(if self.$index.reaches(target)?{return Ok(true)})+Ok(false)}
        fn graph_check(&self)->PyResult<()>{$(self.$index.graph_check()?;)+Ok(())}
    }};
}
tuple!(A:0);
tuple!(A:0,B:1);
tuple!(A:0,B:1,C:2);
tuple!(A:0,B:1,C:2,D:3);
tuple!(A:0,B:1,C:2,D:3,E:4);
tuple!(A:0,B:1,C:2,D:3,E:4,F:5);
tuple!(A:0,B:1,C:2,D:3,E:4,F:5,G:6);
tuple!(A:0,B:1,C:2,D:3,E:4,F:5,G:6,H:7);
tuple!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7, I:8);
tuple!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7, I:8, J:9);
tuple!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7, I:8, J:9, K:10);
tuple!(A:0, B:1, C:2, D:3, E:4, F:5, G:6, H:7, I:8, J:9, K:10, L:11);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Dict, Global, List, Queue, Set};
    #[test]
    fn scalar_storage_writes_do_not_acquire_the_global_cycle_mutex() {
        let list = graph_checked(List::from_vec(vec![1_i64])).unwrap();
        let dictionary =
            graph_checked(Dict::from_pairs(vec![("a".to_owned(), 1_i64)]).unwrap()).unwrap();
        let set = graph_checked(Set::from_vec(vec![1_i64]).unwrap()).unwrap();
        let global = Global::graph_from_value(1_i64).unwrap();
        let queue = Queue::<i64>::new();
        let guard = mutation_guard().unwrap();
        let (completed, wait) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            list.append(2).unwrap();
            list.set(0, 3).unwrap();
            list.insert(0, 4).unwrap();
            list.extend(&List::from_vec(vec![5])).unwrap();
            list.repeat_in_place(2).unwrap();
            list.reverse().unwrap();
            list.pop(None).unwrap();
            list.clear().unwrap();
            dictionary.set("b".to_owned(), 2).unwrap();
            dictionary.delete(&"a".to_owned()).unwrap();
            dictionary.pop(&"b".to_owned()).unwrap();
            dictionary.clear().unwrap();
            set.add(2).unwrap();
            set.remove(&1).unwrap();
            set.discard(&2).unwrap();
            set.clear().unwrap();
            global.set(2).unwrap();
            global.clear().unwrap();
            queue.send(3).unwrap();
            assert_eq!(queue.recv().unwrap(), 3);
            completed.send(()).unwrap();
        });
        let result = wait.recv_timeout(std::time::Duration::from_secs(1));
        drop(guard);
        worker.join().unwrap();
        assert!(
            result.is_ok(),
            "scalar storage unexpectedly waited for the global cycle mutex"
        );
    }
}
