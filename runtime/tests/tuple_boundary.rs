use pyrustc_runtime::*;

fn native_tuple_contract<
    T: Clone + PyDisplay + PyTruth + PyEq + PyCompare + PyKey + PyGraph + PyTransfer,
>(
    value: T,
) {
    assert!(value.truthy().unwrap());
    assert!(value.py_eq(&value.clone()).unwrap());
    assert_eq!(
        value.py_cmp(&value.clone()).unwrap(),
        Some(std::cmp::Ordering::Equal)
    );
    value.graph_check().unwrap();
    value.ensure_transferable().unwrap();
    let dictionary = Dict::from_pairs(vec![(value.clone(), 1_i64)]).unwrap();
    assert_eq!(dictionary.get(&value).unwrap(), 1);
    assert!(value.py_repr().unwrap().starts_with("(1, 2, 3"));
}

#[test]
fn fixed_tuple_arities_nine_through_twelve_have_complete_runtime_contracts() {
    native_tuple_contract((
        1_i64, 2_i64, 3_i64, 4_i64, 5_i64, 6_i64, 7_i64, 8_i64, 9_i64,
    ));
    native_tuple_contract((
        1_i64, 2_i64, 3_i64, 4_i64, 5_i64, 6_i64, 7_i64, 8_i64, 9_i64, 10_i64,
    ));
    native_tuple_contract((
        1_i64, 2_i64, 3_i64, 4_i64, 5_i64, 6_i64, 7_i64, 8_i64, 9_i64, 10_i64, 11_i64,
    ));
    native_tuple_contract((
        1_i64, 2_i64, 3_i64, 4_i64, 5_i64, 6_i64, 7_i64, 8_i64, 9_i64, 10_i64, 11_i64, 12_i64,
    ));
}

#[test]
fn twelfth_tuple_element_participates_in_graph_and_transfer_validation() {
    let values = graph_checked(List::<PyError>::new()).unwrap();
    let tuple = (
        1_i64,
        2_i64,
        3_i64,
        4_i64,
        5_i64,
        6_i64,
        7_i64,
        8_i64,
        9_i64,
        10_i64,
        11_i64,
        values.clone(),
    );
    let error = PyError::with_send_value(ErrorKind::StopIteration, tuple.clone());
    assert_eq!(
        values.append(error).unwrap_err().kind,
        ErrorKind::ValueError
    );
    tuple.ensure_transferable().unwrap();
    #[derive(Clone)]
    struct Local(std::rc::Rc<()>);
    impl PyDisplay for Local {
        fn py_repr(&self) -> PyResult<String> {
            Ok(format!("local{}", std::rc::Rc::strong_count(&self.0)))
        }
    }
    impl PyGraph for Local {
        fn reaches(&self, _: GraphId) -> PyResult<bool> {
            Ok(false)
        }
    }
    let local = PyError::with_local_value(ErrorKind::StopIteration, Local(std::rc::Rc::new(())));
    assert_eq!(values.append(local).unwrap_err().kind, ErrorKind::TypeError);
    assert_eq!(values.len().unwrap(), 0);
}
