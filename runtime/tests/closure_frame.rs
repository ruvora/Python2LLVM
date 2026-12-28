use std::cell::Cell;
use std::rc::Rc;

use pyrustc_runtime::{Callable, ClosureFrame, Global};

struct Released(Rc<Cell<bool>>);
impl pyrustc_runtime::PyGraph for Released {
    fn reaches(&self, _: pyrustc_runtime::GraphId) -> pyrustc_runtime::PyResult<bool> {
        Ok(false)
    }
}
impl Drop for Released {
    fn drop(&mut self) {
        self.0.set(true);
    }
}

#[test]
fn mutually_recursive_returned_functions_keep_the_frame_alive_without_a_cycle() {
    let released = Rc::new(Cell::new(false));
    let returned = {
        let frame = ClosureFrame::new();
        frame.keep(Released(released.clone()));
        let even: Global<Callable<(i64,), bool>> = Global::new();
        let odd: Global<Callable<(i64,), bool>> = Global::new();
        frame.keep(even.clone());
        frame.keep(odd.clone());
        let environment = frame.downgrade();
        let next = odd.weak_view();
        let function = Callable::new(move |(value,)| {
            let _frame = environment.upgrade()?;
            if value == 0 {
                Ok(true)
            } else {
                next.get()?.call((value - 1,))
            }
        })
        .in_frame(&frame, "even");
        even.set(function.weak_view()).unwrap();
        let environment = frame.downgrade();
        let next = even.weak_view();
        let function = Callable::new(move |(value,)| {
            let _frame = environment.upgrade()?;
            if value == 0 {
                Ok(false)
            } else {
                next.get()?.call((value - 1,))
            }
        })
        .in_frame(&frame, "odd");
        odd.set(function.weak_view()).unwrap();
        even.get().unwrap()
    };
    assert!(!released.get());
    assert!(returned.call((10,)).unwrap());
    assert!(!returned.call((9,)).unwrap());
    drop(returned);
    assert!(released.get());
}

#[test]
fn redefining_a_name_preserves_existing_aliases_and_releases_unreferenced_cores() {
    let released = Rc::new(Cell::new(false));
    let frame = ClosureFrame::new();
    let captured = Released(released.clone());
    let first = Callable::new(move |()| {
        let _ = &captured;
        Ok(1_i64)
    })
    .in_frame(&frame, "function");
    let alias = first.clone();
    let second = Callable::new(|()| Ok(2_i64)).in_frame(&frame, "function");
    drop(first);
    assert!(!released.get());
    assert_eq!(alias.call(()).unwrap(), 1);
    assert_eq!(second.call(()).unwrap(), 2);
    drop(alias);
    assert!(released.get());
}
