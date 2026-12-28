use pyrustc_runtime::{
    ErrorKind, GraphId, List, PyError, PyGraph, PyResult, PyTransfer, borrow_list,
};
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn append_batches_restore_storage_on_return_break_and_python_error() {
    let list = List::from_vec(vec![10_i64]);
    {
        let batch = list.append_batch().unwrap();
        let view = borrow_list(&batch);
        for value in 0..5 {
            view.append(value).unwrap();
            if value == 2 {
                break;
            }
        }
    }
    assert_eq!(list.snapshot().unwrap(), vec![10, 0, 1, 2]);
    fn fail(list: &List<i64>) -> PyResult<()> {
        let batch = list.append_batch()?;
        borrow_list(&batch).append(7)?;
        Err(PyError::overflow())
    }
    assert_eq!(fail(&list).unwrap_err().kind, ErrorKind::OverflowError);
    list.append(8).unwrap();
    assert_eq!(list.snapshot().unwrap(), vec![10, 0, 1, 2, 7, 8]);
}

#[test]
fn batch_fallback_preserves_graph_storage_and_write_validation() {
    let inner = List::from_vec(vec![1_i64]);
    let outer = List::from_vec(vec![inner.clone()]);
    outer.graph_check().unwrap();
    {
        let batch = outer.append_batch().unwrap();
        borrow_list(&batch)
            .append(List::from_vec(vec![2_i64]))
            .unwrap();
    }
    assert_eq!(outer.len().unwrap(), 2);
    assert!(outer.get(0).unwrap().is(&inner));

    #[derive(Clone)]
    struct Checked;
    static VALIDATED: AtomicUsize = AtomicUsize::new(0);
    impl PyGraph for Checked {
        const MAY_REACH: bool = false;
        fn reaches(&self, _: GraphId) -> PyResult<bool> {
            Ok(false)
        }
    }
    impl PyTransfer for Checked {
        fn ensure_transferable(&self) -> PyResult<()> {
            VALIDATED.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }
    let list = List::from_vec(vec![Checked]);
    list.ensure_transferable().unwrap();
    let before = VALIDATED.load(Ordering::SeqCst);
    {
        let batch = list.append_batch().unwrap();
        borrow_list(&batch).append(Checked).unwrap();
    }
    assert_eq!(VALIDATED.load(Ordering::SeqCst), before + 1);
    assert_eq!(list.len().unwrap(), 2);
}
