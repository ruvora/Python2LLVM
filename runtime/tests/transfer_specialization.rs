use pyrustc_runtime::{
    Dict, ErrorKind, Global, GraphId, List, PyError, PyGraph, PyResult, PyTransfer,
    ensure_transferable, graph_checked,
};

#[derive(Clone)]
struct Checked(i64);
impl PyGraph for Checked {
    const MAY_REACH: bool = false;
    fn reaches(&self, _: GraphId) -> PyResult<bool> {
        Ok(false)
    }
}
impl PyTransfer for Checked {
    fn ensure_transferable(&self) -> PyResult<()> {
        if self.0 >= 0 {
            Ok(())
        } else {
            Err(PyError::new(
                ErrorKind::TypeError,
                "negative native value is thread-local",
            ))
        }
    }
}

#[test]
fn scalar_specialization_preserves_shared_mutation_and_nested_values() {
    let values = graph_checked(List::from_vec(vec![1_i64])).unwrap();
    let dictionary =
        graph_checked(Dict::from_pairs(vec![("items".to_owned(), values.clone())]).unwrap())
            .unwrap();
    ensure_transferable(&dictionary).unwrap();
    let worker_values = values.clone();
    std::thread::spawn(move || {
        worker_values.append(2).unwrap();
    })
    .join()
    .unwrap();
    assert_eq!(
        dictionary.get(&"items".to_owned()).unwrap().get(1).unwrap(),
        2
    );
}

#[test]
fn dynamic_native_values_still_validate_every_later_write() {
    let values = graph_checked(List::from_vec(vec![Checked(1)])).unwrap();
    ensure_transferable(&values).unwrap();
    assert!(values.append(Checked(-1)).is_err());
    assert_eq!(values.len().unwrap(), 1);
    let dictionary =
        graph_checked(Dict::from_pairs(vec![("value".to_owned(), Checked(2))]).unwrap()).unwrap();
    ensure_transferable(&dictionary).unwrap();
    assert!(dictionary.set("value".to_owned(), Checked(-2)).is_err());
    assert_eq!(dictionary.get(&"value".to_owned()).unwrap().0, 2);
    let global = Global::graph_from_value(Checked(3)).unwrap();
    global.share_checked().unwrap();
    assert!(global.set(Checked(-3)).is_err());
    assert_eq!(global.get().unwrap().0, 3);
}

#[test]
fn a_scalar_union_alternative_does_not_disable_checks_for_other_alternatives() {
    use pyrustc_runtime::Union2;
    let values = graph_checked(List::<Union2<i64, Checked>>::from_vec(vec![Union2::A(1)])).unwrap();
    ensure_transferable(&values).unwrap();
    assert!(values.append(Union2::B(Checked(-1))).is_err());
    values.append(Union2::B(Checked(2))).unwrap();
    assert_eq!(values.len().unwrap(), 2);
}
