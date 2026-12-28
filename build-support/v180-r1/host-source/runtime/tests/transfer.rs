use std::rc::Rc;
use std::sync::{Arc, Barrier};

use pyrustc_runtime::*;

#[derive(Clone)]
struct Local(Rc<i64>);
impl PyDisplay for Local {
    fn py_repr(&self) -> PyResult<String> {
        self.0.py_repr()
    }
}
impl PyGraph for Local {
    fn reaches(&self, _: GraphId) -> PyResult<bool> {
        Ok(false)
    }
}
fn local_error() -> PyError {
    PyError::with_local_value(ErrorKind::StopIteration, Local(Rc::new(3)))
}
fn plain_error() -> PyError {
    PyError::new(ErrorKind::ValueError, "sendable")
}

#[test]
fn sharing_lists_guards_all_later_insertion_paths_and_aliases() {
    let values = List::from_vec(vec![plain_error()]);
    let alias = values.clone();
    ensure_transferable(&values).unwrap();
    assert_eq!(
        alias.append(local_error()).unwrap_err().kind,
        ErrorKind::TypeError
    );
    assert!(alias.insert(0, local_error()).is_err());
    assert!(alias.set(0, local_error()).is_err());
    assert!(alias.extend(&List::from_vec(vec![local_error()])).is_err());
    assert_eq!(values.len().unwrap(), 1);
    alias.append(plain_error()).unwrap();
    assert_eq!(values.len().unwrap(), 2);
}

#[test]
fn nested_dictionary_and_global_aliases_keep_their_write_validators() {
    let inner = List::from_vec(vec![plain_error()]);
    let dictionary = Dict::from_pairs(vec![("items".to_owned(), inner.clone())]).unwrap();
    let slot = Global::from_value(dictionary.clone());
    let weak = slot.weak_view();
    slot.share_checked().unwrap();
    assert!(inner.append(local_error()).is_err());
    assert!(
        dictionary
            .set("other".to_owned(), List::from_vec(vec![local_error()]))
            .is_err()
    );
    assert!(
        weak.set(
            Dict::from_pairs(vec![(
                "bad".to_owned(),
                List::from_vec(vec![local_error()])
            )])
            .unwrap()
        )
        .is_err()
    );
    assert_eq!(slot.get().unwrap().len().unwrap(), 1);
    slot.clear().unwrap();
    assert!(
        weak.set(
            Dict::from_pairs(vec![(
                "bad".to_owned(),
                List::from_vec(vec![local_error()])
            )])
            .unwrap()
        )
        .is_err()
    );
}

#[test]
fn failed_sharing_can_be_retried_after_removing_existing_local_values() {
    let values = List::from_vec(vec![local_error()]);
    assert!(ensure_transferable(&values).is_err());
    assert!(ensure_transferable(&values).is_err());
    values.clear().unwrap();
    ensure_transferable(&values).unwrap();
    assert!(values.append(local_error()).is_err());
}

#[test]
fn send_payloads_validate_their_reachable_values_and_preserve_cycles_without_locks() {
    let values = List::<PyError>::new();
    let error = PyError::with_send_value(ErrorKind::StopIteration, values.clone());
    values.append(error.clone()).unwrap();
    ensure_transferable(&error).unwrap();
    assert!(values.append(local_error()).is_err());
    // Break the deliberate cycle so this test also releases its allocations.
    values.clear().unwrap();
    let hidden = PyError::with_send_value(
        ErrorKind::StopIteration,
        List::from_vec(vec![local_error()]),
    );
    assert!(hidden.ensure_transferable().is_err());
}

#[test]
fn native_thread_and_queue_boundaries_reject_local_exception_values() {
    let queue = Queue::<PyError>::new();
    ensure_transferable(&queue).unwrap();
    assert_eq!(
        queue.send(local_error()).unwrap_err().kind,
        ErrorKind::TypeError
    );
    queue.send(plain_error()).unwrap();
    assert_eq!(queue.recv().unwrap().message().unwrap(), "sendable");
    let failed = spawn_thread(|| -> PyResult<i64> { Err(local_error()) }).unwrap();
    assert_eq!(failed.join().unwrap_err().kind, ErrorKind::TypeError);
    let returned = spawn_thread(|| Ok(local_error())).unwrap();
    assert_eq!(returned.join().unwrap_err().kind, ErrorKind::TypeError);
}

#[test]
fn sharing_and_concurrent_insertion_cannot_both_accept_a_local_value() {
    for _ in 0..24 {
        let values = List::<PyError>::new();
        let alias = values.clone();
        let start = Arc::new(Barrier::new(2));
        let worker_start = start.clone();
        let worker = std::thread::spawn(move || {
            let error = local_error();
            worker_start.wait();
            alias.append(error).is_ok()
        });
        start.wait();
        let shared = ensure_transferable(&values).is_ok();
        let inserted = worker.join().unwrap();
        assert!(!(shared && inserted));
        values.clear().unwrap();
    }
}
