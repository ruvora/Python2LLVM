use pyrustc_runtime::{ErrorKind, List, PyError, PyResult};

#[test]
fn a_locked_read_phase_releases_on_break_error_and_exhaustion() {
    let values = List::from_vec(vec![1_i64, 2, 3]);
    for value in values.locked_iter().unwrap() {
        assert_eq!(value.unwrap(), 1);
        break;
    }
    values.append(4).unwrap();
    fn fail(values: &List<i64>) -> PyResult<()> {
        for value in values.locked_iter()? {
            let _ = value?;
            return Err(PyError::overflow());
        }
        Ok(())
    }
    assert_eq!(fail(&values).unwrap_err().kind, ErrorKind::OverflowError);
    values.append(5).unwrap();
    assert_eq!(
        values
            .locked_iter()
            .unwrap()
            .collect::<PyResult<Vec<_>>>()
            .unwrap(),
        vec![1, 2, 3, 4, 5]
    );
    values.append(6).unwrap();
    assert_eq!(values.len().unwrap(), 6);
}
