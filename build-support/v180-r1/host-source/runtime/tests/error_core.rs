use pyrustc_runtime::*;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn aliases_observe_arguments_metadata_and_independent_stop_values() {
    let error = PyError::with_send_value(ErrorKind::StopIteration, 7_i64);
    let alias = error.clone();
    let original = error.arguments_tuple(vec![7_i64]);
    let replacement = PyTuple::from_vec(vec![9_i64]);
    error
        .set_arguments_tuple(&replacement, vec![ExceptionArgument::send(9_i64)])
        .unwrap();
    assert_eq!(alias.argument_as::<i64>(0).unwrap(), 9);
    assert!(alias.arguments_tuple(vec![9_i64]).is(&replacement));
    assert!(!original.is(&replacement));
    assert_eq!(alias.payload_as::<i64>().unwrap(), 7);
    alias.set_send_value(11_i64).unwrap();
    assert_eq!(error.payload_as::<i64>().unwrap(), 11);
    assert_eq!(error.argument_as::<i64>(0).unwrap(), 9);
    alias
        .initialize_arguments(vec![ExceptionArgument::send(13_i64)])
        .unwrap();
    assert_eq!(error.payload_as::<i64>().unwrap(), 13);
    assert_eq!(error.argument_as::<i64>(0).unwrap(), 13);
    alias.initialize_arguments(vec![]).unwrap();
    assert!(error.payload_is_none());

    let cause = PyError::new(ErrorKind::ValueError, "cause");
    alias.set_cause(Some(cause.clone())).unwrap();
    assert!(error.cause().unwrap().py_is(&cause).unwrap());
    assert!(error.suppress_context());
    let context = PyError::new(ErrorKind::TypeError, "context");
    error.set_context(Some(context.clone())).unwrap();
    assert!(alias.context().unwrap().py_is(&context).unwrap());
    let raised = alias.clone().at("source.py", 8, "helper");
    assert_eq!(error.traceback()[0].line, 8);
    let traceback = Traceback::from_error(&raised);
    assert!(Traceback::from_error(&error).py_is(&traceback).unwrap());
    error.set_traceback(None).unwrap();
    assert!(alias.traceback().is_empty());
    alias.set_traceback(Some(traceback.clone())).unwrap();
    assert!(Traceback::from_error(&error).py_is(&traceback).unwrap());
}

#[test]
fn reraising_replaces_implicit_context_and_breaks_only_the_context_back_edge() {
    let error = PyError::new(ErrorKind::ValueError, "original");
    let first = PyError::new(ErrorKind::RuntimeError, "first");
    let second = PyError::new(ErrorKind::TypeError, "second");
    error.clone().during(first);
    error.clone().during(second.clone());
    assert!(error.context().unwrap().py_is(&second).unwrap());
    let wrapped = PyError::new(ErrorKind::RuntimeError, "wrapped").during(error.clone());
    assert!(wrapped.context().unwrap().py_is(&error).unwrap());
    assert!(error.clone().during(wrapped.clone()).py_is(&error).unwrap());
    assert!(error.context().unwrap().py_is(&wrapped).unwrap());
    assert!(wrapped.context().is_none());
    assert!(error.clone().during(error.clone()).py_is(&error).unwrap());
    assert!(error.context().unwrap().py_is(&wrapped).unwrap());
    assert!(error.to_string().contains("wrapped"));
}

#[test]
fn implicit_context_cycle_repair_rolls_back_when_a_cause_or_payload_still_points_back() {
    let error = PyError::new(ErrorKind::ValueError, "original");
    let wrapped = PyError::with_arguments(
        ErrorKind::RuntimeError,
        vec![ExceptionArgument::send(error.clone())],
    )
    .during(error.clone());
    let rejected = error.clone().during(wrapped.clone());
    assert_eq!(rejected.kind, ErrorKind::ValueError);
    assert!(!rejected.py_is(&error).unwrap());
    assert!(error.context().is_none());
    assert!(wrapped.context().unwrap().py_is(&error).unwrap());
    assert!(
        wrapped
            .argument_as::<PyError>(0)
            .unwrap()
            .py_is(&error)
            .unwrap()
    );
    let cause = PyError::new(ErrorKind::RuntimeError, "cause").with_cause(Some(error.clone()));
    assert_eq!(
        error.clone().during(cause.clone()).kind,
        ErrorKind::ValueError
    );
    assert!(cause.cause().unwrap().py_is(&error).unwrap());
    assert!(error.context().is_none());
}

type Fields = ExceptionFields<(Global<i64>, (Global<Option<PyError>>, ()))>;

#[test]
fn typed_fields_remain_separate_from_args_and_reject_strong_cycles() {
    let error = PyError::with_send_value(ErrorKind::Exception, "input".to_owned())
        .with_custom_class("module.Detail", "Detail", &["module.Detail", "Exception"]);
    let fields = Fields::new((
        Global::graph_from_value(3_i64).unwrap(),
        (Global::graph_from_value(None).unwrap(), ()),
    ));
    error.set_send_data(fields.clone()).unwrap();
    let alias = error.clone();
    assert!(alias.is_class("module.Detail"));
    assert!(!alias.is_class("module.Other"));
    alias
        .data_as::<Fields>()
        .unwrap()
        .fields()
        .0
        .set(5)
        .unwrap();
    assert_eq!(fields.fields().0.get().unwrap(), 5);
    error.set_arguments(vec![]).unwrap();
    assert_eq!(
        alias.data_as::<Fields>().unwrap().fields().0.get().unwrap(),
        5
    );
    assert_eq!(
        fields
            .fields()
            .1
            .0
            .set(Some(alias.clone()))
            .unwrap_err()
            .kind,
        ErrorKind::ValueError
    );
    assert!(fields.fields().1.0.get().unwrap().is_none());
    assert_eq!(
        error
            .set_arguments(vec![ExceptionArgument::send(alias.clone())])
            .unwrap_err()
            .kind,
        ErrorKind::ValueError
    );
    assert_eq!(error.argument_count(), 0);
    assert_eq!(
        error.set_cause(Some(alias)).unwrap_err().kind,
        ErrorKind::ValueError
    );
    assert!(error.cause().is_none());
}

#[derive(Clone)]
struct LocalValue(Rc<()>);
impl PyDisplay for LocalValue {
    fn py_repr(&self) -> PyResult<String> {
        Ok(format!("local{}", Rc::strong_count(&self.0)))
    }
}
impl PyGraph for LocalValue {
    const MAY_REACH: bool = false;
    fn reaches(&self, _: GraphId) -> PyResult<bool> {
        Ok(false)
    }
}

#[test]
fn shared_errors_validate_later_alias_writes_and_nested_fields() {
    let error = PyError::new(ErrorKind::StopIteration, "");
    let nested = Global::graph_from_value(None::<PyError>).unwrap();
    error
        .set_send_data(ExceptionFields::new((nested.clone(), ())))
        .unwrap();
    let alias = error.clone();
    error.ensure_transferable().unwrap();
    assert_eq!(
        alias
            .set_arguments(vec![ExceptionArgument::local(LocalValue(Rc::new(())))])
            .unwrap_err()
            .kind,
        ErrorKind::TypeError
    );
    assert_eq!(
        alias
            .set_local_value(LocalValue(Rc::new(())))
            .unwrap_err()
            .kind,
        ErrorKind::TypeError
    );
    assert_eq!(
        alias
            .set_local_data(LocalValue(Rc::new(())))
            .unwrap_err()
            .kind,
        ErrorKind::TypeError
    );
    let local = PyError::with_local_value(ErrorKind::StopIteration, LocalValue(Rc::new(())));
    assert_eq!(
        alias.set_context(Some(local.clone())).unwrap_err().kind,
        ErrorKind::TypeError
    );
    assert_eq!(
        alias.set_cause(Some(local.clone())).unwrap_err().kind,
        ErrorKind::TypeError
    );
    assert_eq!(
        nested.set(Some(local)).unwrap_err().kind,
        ErrorKind::TypeError
    );
    assert_eq!(error.argument_count(), 0);
    assert!(error.payload_is_none());
    assert!(error.context().is_none());
}

#[derive(Clone)]
struct OnDrop {
    slot: Global<i64>,
    drops: Arc<AtomicUsize>,
}
impl Drop for OnDrop {
    fn drop(&mut self) {
        self.slot.set(42).unwrap();
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}
impl PyDisplay for OnDrop {
    fn py_repr(&self) -> PyResult<String> {
        Ok("probe".into())
    }
}
impl PyGraph for OnDrop {
    fn reaches(&self, target: GraphId) -> PyResult<bool> {
        self.slot.reaches(target)
    }
}

#[test]
fn replaced_payloads_drop_after_both_state_and_graph_unlock() {
    let slot = Global::graph_from_value(0_i64).unwrap();
    let drops = Arc::new(AtomicUsize::new(0));
    let error = PyError::with_arguments(
        ErrorKind::ValueError,
        vec![ExceptionArgument::local(OnDrop {
            slot: slot.clone(),
            drops: drops.clone(),
        })],
    );
    error.set_arguments(vec![]).unwrap();
    assert_eq!(slot.get().unwrap(), 42);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn protocol_callbacks_are_lazy_reentrant_and_preserve_raised_error_identity() {
    let error = PyError::new(ErrorKind::Exception, "base");
    error
        .set_str(Callable::new(|(error,): (PyError,)| {
            error.set_arguments(vec![ExceptionArgument::send("updated".to_owned())])?;
            Ok(error.argument_as::<String>(0)?)
        }))
        .unwrap();
    assert_eq!(error.py_str().unwrap(), "updated");
    assert_eq!(error.py_repr().unwrap(), "Exception('updated')");
    let sentinel = PyError::new(ErrorKind::ValueError, "display error");
    let captured = sentinel.clone();
    error
        .set_repr(Callable::new(move |_: (PyError,)| Err(captured.clone())))
        .unwrap();
    assert!(error.py_repr().unwrap_err().py_is(&sentinel).unwrap());
}

#[test]
fn thread_protocol_adapters_survive_the_origin_and_see_shared_fields() {
    type Data = ExceptionFields<(Global<i64>, ())>;
    let error = std::thread::spawn(|| {
        let error = PyError::new(ErrorKind::Exception, "base");
        error
            .set_send_data(Data::new((Global::graph_from_value(6_i64).unwrap(), ())))
            .unwrap();
        let render = |(error,): (PyError,)| {
            Ok(format!(
                "code={}",
                error.data_as::<Data>()?.fields().0.get()?
            ))
        };
        error.set_str(Callable::new(render)).unwrap();
        error
            .set_thread_str_factory(Callable::new(move |()| Ok(ThreadCallable::new(render))))
            .unwrap();
        error.ensure_transferable().unwrap();
        error
    })
    .join()
    .unwrap();
    assert_eq!(error.py_str().unwrap(), "code=6");
    error.data_as::<Data>().unwrap().fields().0.set(8).unwrap();
    assert_eq!(error.py_str().unwrap(), "code=8");
}

#[test]
fn sharing_and_local_argument_insertion_are_atomic() {
    for _ in 0..20 {
        let error = PyError::new(ErrorKind::Exception, "");
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let worker_error = error.clone();
        let worker_barrier = barrier.clone();
        let worker = std::thread::spawn(move || {
            worker_barrier.wait();
            worker_error.ensure_transferable().is_ok()
        });
        barrier.wait();
        let inserted = error
            .set_arguments(vec![ExceptionArgument::local(LocalValue(Rc::new(())))])
            .is_ok();
        let shared = worker.join().unwrap();
        assert!(!(inserted && shared));
    }
}
