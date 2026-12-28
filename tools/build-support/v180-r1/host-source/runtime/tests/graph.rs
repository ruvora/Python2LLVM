use std::cell::Cell as LocalCell;
use std::rc::Rc;
use std::sync::{Arc, Barrier};

use pyrustc_runtime::*;

struct Node {
    next: Cell<Option<Object<Node>>>,
}
fn node() -> Object<Node> {
    let node = Object::new(
        "Node",
        Node {
            next: Cell::graph_new(),
        },
    );
    node.set_graph(|data, target| data.next.reaches(target))
        .unwrap();
    node.set_transfer(|data| data.next.ensure_transferable())
        .unwrap();
    node
}

#[test]
fn object_fields_reject_self_cycles_and_indirect_cycles_without_changing_values() {
    let first = node();
    let second = node();
    assert_eq!(
        first.data().next.set(Some(first.clone())).unwrap_err().kind,
        ErrorKind::ValueError
    );
    assert!(first.data().next.lookup().unwrap().is_none());
    first.data().next.set(Some(second.clone())).unwrap();
    assert_eq!(
        second
            .data()
            .next
            .set(Some(first.clone()))
            .unwrap_err()
            .kind,
        ErrorKind::ValueError
    );
    assert!(second.data().next.lookup().unwrap().is_none());
    first.data().next.clear().unwrap();
}

#[test]
fn exception_values_cannot_close_list_or_dictionary_cycles() {
    let list = graph_checked(List::<PyError>::new()).unwrap();
    let error = PyError::with_send_value(ErrorKind::StopIteration, list.clone());
    assert_eq!(list.append(error).unwrap_err().kind, ErrorKind::ValueError);
    assert_eq!(list.len().unwrap(), 0);
    let dictionary = graph_checked(Dict::<String, PyError>::new()).unwrap();
    let error = PyError::with_send_value(ErrorKind::StopIteration, dictionary.clone());
    assert_eq!(
        dictionary.set("cycle".to_owned(), error).unwrap_err().kind,
        ErrorKind::ValueError
    );
    assert_eq!(dictionary.len().unwrap(), 0);
}

#[test]
fn pure_tracing_does_not_clone_stored_values() {
    struct Probe(Rc<LocalCell<usize>>);
    impl Clone for Probe {
        fn clone(&self) -> Self {
            self.0.set(self.0.get() + 1);
            Self(self.0.clone())
        }
    }
    impl PyGraph for Probe {
        fn reaches(&self, _: GraphId) -> PyResult<bool> {
            Ok(false)
        }
    }
    let clones = Rc::new(LocalCell::new(0));
    let global = Global::from_value(Probe(clones.clone()));
    global.graph_check().unwrap();
    assert!(!global.reaches(GraphId(usize::MAX)).unwrap());
    let list = List::from_vec(vec![Probe(clones.clone())]);
    list.graph_check().unwrap();
    assert!(!list.reaches(GraphId(usize::MAX)).unwrap());
    let dictionary = Dict::from_pairs(vec![("key".to_owned(), Probe(clones.clone()))]).unwrap();
    dictionary.graph_check().unwrap();
    assert!(!dictionary.reaches(GraphId(usize::MAX)).unwrap());
    assert_eq!(clones.get(), 0);
}

#[test]
fn removed_values_run_native_cleanup_after_releasing_the_graph_guard() {
    #[derive(Clone)]
    struct Cleanup(Global<i64>);
    impl PyGraph for Cleanup {
        fn reaches(&self, target: GraphId) -> PyResult<bool> {
            self.0.reaches(target)
        }
    }
    impl Drop for Cleanup {
        fn drop(&mut self) {
            self.0.set(7).unwrap();
        }
    }
    let record = Global::graph_from_value(0_i64).unwrap();
    let global = Global::graph_from_value(Cleanup(record.clone())).unwrap();
    global.clear().unwrap();
    assert_eq!(record.get().unwrap(), 7);
    record.set(0).unwrap();
    let list = graph_checked(List::from_vec(vec![Cleanup(record.clone())])).unwrap();
    list.clear().unwrap();
    assert_eq!(record.get().unwrap(), 7);
    record.set(0).unwrap();
    let dictionary =
        graph_checked(Dict::from_pairs(vec![("key".to_owned(), Cleanup(record.clone()))]).unwrap())
            .unwrap();
    dictionary.delete(&"key".to_owned()).unwrap();
    assert_eq!(record.get().unwrap(), 7);
}

#[test]
fn concurrent_opposing_edges_cannot_both_pass_the_cycle_check() {
    for _ in 0..20 {
        let first = node();
        let second = node();
        first.ensure_transferable().unwrap();
        second.ensure_transferable().unwrap();
        let start = Arc::new(Barrier::new(2));
        let a = first.clone();
        let b = second.clone();
        let worker_start = start.clone();
        let worker = std::thread::spawn(move || {
            worker_start.wait();
            a.data().next.set(Some(b)).is_ok()
        });
        start.wait();
        let opposite = second.data().next.set(Some(first.clone())).is_ok();
        let initial = worker.join().unwrap();
        assert_ne!(initial, opposite);
        first.data().next.clear().unwrap();
        second.data().next.clear().unwrap();
    }
}

#[test]
fn queue_and_thread_result_edges_reject_self_reference_cycles() {
    let queue = Queue::<PyError>::new();
    let error = PyError::with_send_value(ErrorKind::StopIteration, queue.clone());
    assert_eq!(queue.send(error).unwrap_err().kind, ErrorKind::ValueError);
    let holder = List::<Thread<PyError>>::new();
    let ready = Queue::<()>::new();
    let proceed = Queue::<()>::new();
    let source = holder.clone();
    let worker_ready = ready.clone();
    let worker_proceed = proceed.clone();
    let worker = spawn_thread(move || {
        worker_ready.send(())?;
        worker_proceed.recv()?;
        Ok(PyError::with_send_value(
            ErrorKind::StopIteration,
            source.get(0)?,
        ))
    })
    .unwrap();
    ready.recv().unwrap();
    holder.append(worker.clone()).unwrap();
    proceed.send(()).unwrap();
    assert_eq!(worker.join().unwrap_err().kind, ErrorKind::ValueError);
    holder.clear().unwrap();
}
