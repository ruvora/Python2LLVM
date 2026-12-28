use std::cell::RefCell;
use std::collections::HashSet;

use crate::{
    ClassToken, EmptyTuple, ExceptionType, Global, MethodToken, PyError, PyRange, PyResult,
    Traceback, Union2,
};

/// Validate a value and mark its reachable mutable storage for later writes.
/// Implementations must release all storage locks before recursing into values.
pub trait PyTransfer {
    /// Every value of this static type remains transferable after future writes.
    /// Mutable storage may omit per-write validation only under this contract.
    const ALWAYS_TRANSFERABLE: bool = false;
    fn ensure_transferable(&self) -> PyResult<()>;
}

pub fn ensure_transferable<T: PyTransfer + ?Sized>(value: &T) -> PyResult<()> {
    if T::ALWAYS_TRANSFERABLE {
        Ok(())
    } else {
        value.ensure_transferable()
    }
}

thread_local! {
    static ACTIVE: RefCell<HashSet<usize>> = RefCell::new(HashSet::new());
}

pub(crate) fn visit(identity: usize, check: impl FnOnce() -> PyResult<()>) -> PyResult<()> {
    let entered = ACTIVE.with(|active| active.borrow_mut().insert(identity));
    if !entered {
        return Ok(());
    }
    struct Guard(usize);
    impl Drop for Guard {
        fn drop(&mut self) {
            ACTIVE.with(|active| {
                active.borrow_mut().remove(&self.0);
            });
        }
    }
    let _guard = Guard(identity);
    check()
}

macro_rules! plain {
    ($always:expr; $($ty:ty),* $(,)?) => {$(impl PyTransfer for $ty {
        const ALWAYS_TRANSFERABLE: bool = $always;
        fn ensure_transferable(&self) -> PyResult<()> { Ok(()) }
    })*};
}
plain!(
    true;
    i64,
    f64,
    bool,
    (),
    String,
    str,
    EmptyTuple,
    PyRange
);
plain!(
    false;
    ExceptionType,
    Traceback,
    MethodToken
);

impl PyTransfer for ClassToken {
    fn ensure_transferable(&self) -> PyResult<()> {
        self.ensure_current()
    }
}

impl PyTransfer for PyError {
    fn ensure_transferable(&self) -> PyResult<()> {
        PyError::ensure_transferable(self)
    }
}

impl<T: Clone + PyTransfer> PyTransfer for Global<T> {
    fn ensure_transferable(&self) -> PyResult<()> {
        self.share_checked().map(|_| ())
    }
}

impl<A: PyTransfer, B: PyTransfer> PyTransfer for Union2<A, B> {
    const ALWAYS_TRANSFERABLE: bool = A::ALWAYS_TRANSFERABLE && B::ALWAYS_TRANSFERABLE;
    fn ensure_transferable(&self) -> PyResult<()> {
        match self {
            Self::A(value) => value.ensure_transferable(),
            Self::B(value) => value.ensure_transferable(),
        }
    }
}

impl<T: PyTransfer> PyTransfer for Option<T> {
    const ALWAYS_TRANSFERABLE: bool = T::ALWAYS_TRANSFERABLE;
    fn ensure_transferable(&self) -> PyResult<()> {
        if let Some(value) = self {
            value.ensure_transferable()?;
        }
        Ok(())
    }
}

impl<T: PyTransfer> PyTransfer for Vec<T> {
    const ALWAYS_TRANSFERABLE: bool = T::ALWAYS_TRANSFERABLE;
    fn ensure_transferable(&self) -> PyResult<()> {
        for value in self {
            value.ensure_transferable()?;
        }
        Ok(())
    }
}

impl<T: PyTransfer, const N: usize> PyTransfer for [T; N] {
    const ALWAYS_TRANSFERABLE: bool = T::ALWAYS_TRANSFERABLE;
    fn ensure_transferable(&self) -> PyResult<()> {
        for value in self {
            value.ensure_transferable()?;
        }
        Ok(())
    }
}

macro_rules! tuple {
    ($($ty:ident:$index:tt),+) => {
        impl<$($ty: PyTransfer),+> PyTransfer for ($($ty,)+) {
            const ALWAYS_TRANSFERABLE: bool = true $(&& $ty::ALWAYS_TRANSFERABLE)+;
            fn ensure_transferable(&self) -> PyResult<()> {
                $(self.$index.ensure_transferable()?;)+
                Ok(())
            }
        }
    };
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
