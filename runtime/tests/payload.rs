use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use pyrustc_runtime::*;

#[derive(Clone)]
struct LocalProbe {
    drops: Rc<Cell<usize>>,
}

impl Drop for LocalProbe {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
    }
}

impl PyDisplay for LocalProbe {
    fn py_repr(&self) -> PyResult<String> {
        Ok("probe".to_owned())
    }
}
impl PyGraph for LocalProbe {
    fn reaches(&self, _: GraphId) -> PyResult<bool> {
        Ok(false)
    }
}

#[test]
fn send_values_keep_their_native_type_and_share_exception_identity() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<PyError>();
    let error = PyError::with_send_value(ErrorKind::StopIteration, List::from_vec(vec![3_i64]));
    let alias = error.clone().at("generator.py", 4, "next");
    assert!(error.py_is(&alias).unwrap());
    assert!(error.payload_is::<List<i64>>());
    assert!(!error.payload_is::<i64>());
    assert_eq!(
        error.payload_as::<i64>().unwrap_err().kind,
        ErrorKind::TypeError
    );
    error.ensure_transferable().unwrap();
    std::thread::spawn(move || alias.payload_as::<List<i64>>().unwrap().append(4).unwrap())
        .join()
        .unwrap();
    assert_eq!(
        error.payload_as::<List<i64>>().unwrap().snapshot().unwrap(),
        vec![3, 4]
    );
    assert_eq!(error.py_str().unwrap(), "[3, 4]");
    assert_eq!(error.py_repr().unwrap(), "StopIteration([3, 4])");
}

#[test]
fn implicit_stop_iteration_values_are_none_and_other_errors_have_no_value() {
    let done = PyError::new(ErrorKind::StopIteration, "");
    assert!(done.payload_is::<()>());
    assert!(done.payload_is_none());
    done.payload_as::<()>().unwrap();
    assert_eq!(
        done.payload_as::<i64>().unwrap_err().kind,
        ErrorKind::TypeError
    );
    let error = PyError::new(ErrorKind::ValueError, "ordinary");
    assert!(!error.payload_is::<()>());
    assert!(!error.payload_is_none());
    assert_eq!(
        error.payload_as::<()>().unwrap_err().kind,
        ErrorKind::AttributeError
    );
}

#[test]
fn local_payloads_live_until_the_last_error_alias_and_drop_outside_table_borrows() {
    let drops = Rc::new(Cell::new(0));
    let error = PyError::with_local_value(
        ErrorKind::StopIteration,
        LocalProbe {
            drops: drops.clone(),
        },
    );
    let alias = error.clone();
    assert!(error.payload_is::<LocalProbe>());
    assert_eq!(
        error.ensure_transferable().unwrap_err().kind,
        ErrorKind::TypeError
    );
    drop(error);
    assert_eq!(drops.get(), 0);
    drop(alias);
    assert_eq!(drops.get(), 1);
}

#[test]
fn foreign_final_token_drop_is_reclaimed_on_the_origin_thread() {
    let drops = Rc::new(Cell::new(0));
    let error = PyError::with_local_value(
        ErrorKind::StopIteration,
        LocalProbe {
            drops: drops.clone(),
        },
    );
    std::thread::spawn(move || {
        assert!(!error.payload_is::<LocalProbe>());
        assert_eq!(
            error.payload_as::<LocalProbe>().err().unwrap().kind,
            ErrorKind::TypeError
        );
        drop(error);
    })
    .join()
    .unwrap();
    assert_eq!(drops.get(), 0);
    let _checkpoint = PyError::with_local_value(ErrorKind::StopIteration, ());
    assert_eq!(drops.get(), 1);
}

#[test]
fn thread_exit_releases_local_values_even_when_an_error_token_survives() {
    #[derive(Clone)]
    struct ExitProbe(Rc<()>, Arc<AtomicUsize>);
    impl PyDisplay for ExitProbe {
        fn py_repr(&self) -> PyResult<String> {
            let _ = &self.0;
            Ok("exit probe".to_owned())
        }
    }
    impl PyGraph for ExitProbe {
        fn reaches(&self, _: GraphId) -> PyResult<bool> {
            Ok(false)
        }
    }
    impl Drop for ExitProbe {
        fn drop(&mut self) {
            self.1.fetch_add(1, Ordering::SeqCst);
        }
    }
    let drops = Arc::new(AtomicUsize::new(0));
    let record = drops.clone();
    let error = std::thread::spawn(move || {
        PyError::with_local_value(ErrorKind::StopIteration, ExitProbe(Rc::new(()), record))
    })
    .join()
    .unwrap();
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    assert!(error.ensure_transferable().is_err());
    assert!(error.payload_as::<ExitProbe>().is_err());
    drop(error);
}

#[test]
fn payload_display_is_lazy_and_propagates_the_original_callback_error() {
    #[derive(Clone)]
    struct FailingDisplay {
        calls: Rc<Cell<usize>>,
        failure: PyError,
    }
    impl PyDisplay for FailingDisplay {
        fn py_repr(&self) -> PyResult<String> {
            self.py_str()
        }
        fn py_str(&self) -> PyResult<String> {
            self.calls.set(self.calls.get() + 1);
            Err(self.failure.clone())
        }
    }
    impl PyGraph for FailingDisplay {
        fn reaches(&self, _: GraphId) -> PyResult<bool> {
            Ok(false)
        }
    }
    let calls = Rc::new(Cell::new(0));
    let failure = PyError::new(ErrorKind::ValueError, "display callback");
    let error = PyError::with_local_value(
        ErrorKind::StopIteration,
        FailingDisplay {
            calls: calls.clone(),
            failure: failure.clone(),
        },
    );
    assert_eq!(calls.get(), 0);
    assert!(error.py_str().unwrap_err().py_is(&failure).unwrap());
    assert_eq!(calls.get(), 1);
    assert!(error.py_repr().unwrap_err().py_is(&failure).unwrap());
    assert_eq!(calls.get(), 2);
    assert_eq!(
        error.to_string(),
        "StopIteration: <exception value display failed: ValueError>"
    );
    assert_eq!(calls.get(), 3);
}

#[test]
fn transfer_checks_inspect_exception_causes_and_contexts() {
    let local = PyError::with_local_value(ErrorKind::StopIteration, RcDisplay(Rc::new(4)));
    let cause = PyError::new(ErrorKind::RuntimeError, "outer").with_cause(Some(local.clone()));
    assert_eq!(
        cause.ensure_transferable().unwrap_err().kind,
        ErrorKind::TypeError
    );
    let context = PyError::new(ErrorKind::ValueError, "outer").during(local);
    assert!(context.ensure_transferable().is_err());
}

#[derive(Clone)]
struct RcDisplay(Rc<i64>);
impl PyDisplay for RcDisplay {
    fn py_repr(&self) -> PyResult<String> {
        self.0.py_repr()
    }
}
impl PyGraph for RcDisplay {
    fn reaches(&self, _: GraphId) -> PyResult<bool> {
        Ok(false)
    }
}
