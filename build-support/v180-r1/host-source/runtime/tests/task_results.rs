use std::cell::{Cell, RefCell};
use std::rc::Rc;

use pyrustc_runtime::*;

#[derive(Clone)]
struct BackReference {
    task: Task<PyError>,
    released: Rc<Cell<bool>>,
    on_drop: Global<List<i64>>,
}

impl PyDisplay for BackReference {
    fn py_str(&self) -> PyResult<String> {
        Ok("back reference".into())
    }
    fn py_repr(&self) -> PyResult<String> {
        self.py_str()
    }
}

impl PyGraph for BackReference {
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        self.task.reaches(target)
    }
}

impl Drop for BackReference {
    fn drop(&mut self) {
        // Both operations reenter the state used during result validation.
        // The rejected payload must be dropped after both borrows are released.
        self.on_drop.set(List::from_vec(vec![7])).unwrap();
        assert_eq!(self.task.result().unwrap_err().kind, ErrorKind::ValueError);
        self.released.set(true);
    }
}

#[test]
fn returned_and_raised_self_references_are_replaced_without_leaking_or_locked_drops() {
    for raises in [false, true] {
        let released = Rc::new(Cell::new(false));
        let observed = released.clone();
        let on_drop = Global::graph_from_value(List::from_vec(vec![0_i64])).unwrap();
        let observed_drop = on_drop.clone();
        run(Coroutine::new(async move {
            let slot = Rc::new(RefCell::new(None::<Task<PyError>>));
            let inside = slot.clone();
            let child = spawn(Coroutine::new(async move {
                yield_now().await?;
                let value = BackReference {
                    task: inside.borrow().as_ref().unwrap().clone(),
                    released,
                    on_drop,
                };
                let error = PyError::with_local_value(ErrorKind::Exception, value);
                if raises { Err(error) } else { Ok(error) }
            }))?;
            *slot.borrow_mut() = Some(child.clone());
            let error = child.join().await.unwrap_err();
            assert_eq!(error.kind, ErrorKind::ValueError);
            assert!(child.is_done());
            assert_eq!(child.result().unwrap_err().kind, ErrorKind::ValueError);
            slot.borrow_mut().take();
            Ok(())
        }))
        .unwrap();
        assert!(observed.get());
        assert_eq!(observed_drop.get().unwrap().get(0).unwrap(), 7);
    }
}

#[test]
fn completed_results_trace_and_mark_containers_for_later_cycle_checks() {
    run(Coroutine::new(async {
        let values = List::<Task<PyError>>::new();
        let returned = values.clone();
        let child = spawn(Coroutine::new(async move {
            Ok(PyError::with_local_value(ErrorKind::Exception, returned))
        }))?;
        let result = child.join().await?;
        assert!(result.py_is(&child.result()?)?);
        assert!(child.reaches(GraphId(result.object_identity().unwrap()))?);
        let error = values.append(child).unwrap_err();
        assert_eq!(error.kind, ErrorKind::ValueError);
        assert_eq!(values.len()?, 0);
        Ok(())
    }))
    .unwrap();
}
