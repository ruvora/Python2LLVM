use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use pyrustc_runtime::*;

#[test]
fn nested_exception_guards_restore_the_enclosing_context() {
    assert!(active_exception().is_none());
    let outer_error = PyError::new(ErrorKind::ValueError, "outer");
    let outer = enter_exception(Some(outer_error.clone()));
    assert_eq!(active_exception(), Some(outer_error.clone()));
    {
        let inner_error = PyError::new(ErrorKind::TypeError, "inner");
        let _inner = enter_exception(Some(inner_error.clone()));
        assert_eq!(active_exception(), Some(inner_error));
    }
    assert_eq!(active_exception(), Some(outer_error.clone()));
    {
        let _cleared = enter_exception(None);
        assert!(active_exception().is_none());
    }
    assert_eq!(active_exception(), Some(outer_error));
    drop(outer);
    assert!(active_exception().is_none());
}

#[test]
fn helper_calls_can_rethrow_the_active_exception() {
    fn bare_raise() -> PyResult<()> {
        Err(active_exception()
            .unwrap_or_else(|| PyError::runtime("no active exception to reraise")))
    }

    let error = PyError::new(ErrorKind::KeyError, "missing").at("sample.py", 3, "lookup");
    let handler = enter_exception(Some(error.clone()));
    assert_eq!(bare_raise().unwrap_err(), error);
    drop(handler);
    assert_eq!(bare_raise().unwrap_err().kind, ErrorKind::RuntimeError);
}

#[test]
fn exception_context_is_isolated_between_threads() {
    let error = PyError::new(ErrorKind::ValueError, "main");
    let _main = enter_exception(Some(error.clone()));
    let worker = std::thread::spawn(|| {
        assert!(active_exception().is_none());
        let worker_error = PyError::new(ErrorKind::RuntimeError, "worker");
        let guard = enter_exception(Some(worker_error.clone()));
        assert_eq!(active_exception(), Some(worker_error));
        drop(guard);
        assert!(active_exception().is_none());
    });
    worker.join().unwrap();
    assert_eq!(active_exception(), Some(error));
}

#[test]
fn exception_guards_tolerate_early_drop_of_an_enclosing_scope() {
    let outer = enter_exception(Some(PyError::new(ErrorKind::ValueError, "outer")));
    let inner_error = PyError::new(ErrorKind::TypeError, "inner");
    let inner = enter_exception(Some(inner_error.clone()));
    drop(outer);
    assert_eq!(active_exception(), Some(inner_error));
    drop(inner);
    assert!(active_exception().is_none());
}

#[test]
fn clearing_a_global_releases_its_value_after_unlocking_the_slot() {
    #[derive(Clone)]
    struct Probe {
        release: Arc<dyn Fn() + Send + Sync>,
    }

    impl Drop for Probe {
        fn drop(&mut self) {
            (self.release)();
        }
    }

    let global = Global::<Probe>::new();
    let inside_drop = global.clone();
    let released = Arc::new(AtomicBool::new(false));
    let record_release = Arc::clone(&released);
    global
        .set(Probe {
            release: Arc::new(move || {
                // Reentering the same slot would deadlock if clear held its lock.
                assert!(inside_drop.get().is_err());
                record_release.store(true, Ordering::SeqCst);
            }),
        })
        .unwrap();
    global.clear().unwrap();
    assert!(released.load(Ordering::SeqCst));
    assert!(global.get().is_err());
    global.clear().unwrap();
}

#[test]
fn weak_global_handles_do_not_keep_environments_alive() {
    let global = Global::from_value(42_i64);
    let weak = global.downgrade();
    let weak_copy = weak.clone();
    assert_eq!(weak.upgrade().unwrap().get().unwrap(), 42);
    global.clear().unwrap();
    assert!(weak_copy.upgrade().unwrap().get().is_err());
    drop(global);
    assert_eq!(weak.upgrade().unwrap_err().kind, ErrorKind::RuntimeError);
}

#[test]
fn exception_identity_survives_propagation_and_distinguishes_equal_messages() {
    let original = PyError::new(ErrorKind::ValueError, "same message");
    let propagated = original.clone().at("test.py", 7, "callback");
    assert!(original.py_is(&propagated).unwrap());
    assert!(original.py_eq(&propagated).unwrap());
    let separate = PyError::new(ErrorKind::ValueError, "same message");
    assert!(!original.py_is(&separate).unwrap());
    assert!(!original.py_eq(&separate).unwrap());
    let reraised = propagated.during(original.clone());
    assert!(reraised.context().is_none());
    let chained = separate.during(original.clone());
    assert!(
        chained
            .context()
            .as_ref()
            .unwrap()
            .py_is(&original)
            .unwrap()
    );
}
