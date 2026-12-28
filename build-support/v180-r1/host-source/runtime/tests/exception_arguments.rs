use pyrustc_runtime::*;
use std::cell::Cell;
use std::rc::Rc;

#[derive(Clone)]
struct Probe(Rc<Cell<usize>>);
impl PyDisplay for Probe {
    fn py_repr(&self) -> PyResult<String> {
        self.0.set(self.0.get() + 1);
        Ok("probe".into())
    }
}
impl PyGraph for Probe {
    fn reaches(&self, _: GraphId) -> PyResult<bool> {
        Ok(false)
    }
}

#[test]
fn arguments_are_lazy_typed_and_share_tuple_identity() {
    let calls = Rc::new(Cell::new(0));
    let error = PyError::with_arguments(
        ErrorKind::ValueError,
        vec![
            ExceptionArgument::send(1_i64),
            ExceptionArgument::local(Probe(calls.clone())),
        ],
    );
    assert_eq!(calls.get(), 0);
    assert_eq!(error.argument_count(), 2);
    assert!(error.argument_is::<i64>(0));
    assert!(error.argument_is::<Probe>(1));
    assert_eq!(error.argument_as::<i64>(0).unwrap(), 1);
    assert_eq!(error.py_str().unwrap(), "(1, probe)");
    assert_eq!(calls.get(), 1);
    assert_eq!(error.py_repr().unwrap(), "ValueError(1, probe)");
    assert_eq!(calls.get(), 2);
    assert!(
        error
            .arguments_tuple(vec![1_i64])
            .is(&error.clone().arguments_tuple(vec![1_i64]))
    );
    assert_eq!(
        error.ensure_transferable().unwrap_err().kind,
        ErrorKind::TypeError
    );
}

#[test]
fn all_arguments_participate_in_cycle_and_transfer_checks() {
    let values = graph_checked(List::<PyError>::new()).unwrap();
    let error = PyError::with_arguments(
        ErrorKind::ValueError,
        vec![
            ExceptionArgument::send(1_i64),
            ExceptionArgument::send(values.clone()),
        ],
    );
    assert_eq!(
        values.append(error).unwrap_err().kind,
        ErrorKind::ValueError
    );
    assert_eq!(values.len().unwrap(), 0);
    let error = PyError::with_arguments(
        ErrorKind::StopIteration,
        vec![
            ExceptionArgument::send(7_i64),
            ExceptionArgument::send("detail".to_owned()),
        ],
    );
    assert_eq!(error.payload_as::<i64>().unwrap(), 7);
    std::thread::spawn(move || {
        error.ensure_transferable().unwrap();
        assert_eq!(error.argument_as::<String>(1).unwrap(), "detail");
    })
    .join()
    .unwrap();
}

#[test]
fn empty_none_internal_messages_and_key_error_format_like_python() {
    let empty = PyError::new(ErrorKind::StopIteration, "");
    assert_eq!(empty.argument_count(), 0);
    empty.payload_as::<()>().unwrap();
    let none = PyError::with_send_value(ErrorKind::StopIteration, ());
    assert_eq!(none.argument_count(), 1);
    assert_eq!(none.py_repr().unwrap(), "StopIteration(None)");
    let internal = PyError::new(ErrorKind::RuntimeError, "message");
    assert_eq!(internal.argument_count(), 1);
    assert_eq!(internal.argument_as::<String>(0).unwrap(), "message");
    assert_eq!(internal.py_repr().unwrap(), "RuntimeError('message')");
    let key = PyError::with_send_value(ErrorKind::KeyError, "missing".to_owned());
    assert_eq!(key.py_str().unwrap(), "'missing'");
}
