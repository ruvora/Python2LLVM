use pyrustc_runtime::*;

#[test]
fn nonnegative_private_access_keeps_bounds_errors_and_original_negative_access() {
    let values = OwnedList::from_vec(vec![4_i64, 8]);
    assert_eq!(values.get_nonnegative(0).unwrap(), 4);
    values.set_nonnegative(1, 9).unwrap();
    assert_eq!(values.get(-1).unwrap(), 9);
    for index in [2, usize::MAX] {
        let error = values.get_nonnegative(index).unwrap_err();
        assert_eq!(error.kind, ErrorKind::IndexError);
        assert_eq!(error.message().unwrap(), "index out of range");
        assert_eq!(
            values.set_nonnegative(index, 20).unwrap_err().kind,
            ErrorKind::IndexError
        );
    }
    assert_eq!(values.get_nonnegative(1).unwrap(), 9);
    assert_eq!(
        OwnedList::<i64>::from_vec(vec![])
            .get_nonnegative(0)
            .unwrap_err()
            .kind,
        ErrorKind::IndexError
    );
}

#[test]
fn nonnegative_borrowed_access_preserves_private_and_shared_storage() {
    let private = OwnedList::from_vec(vec![2_i64]);
    let private_borrow = borrow_list(&private);
    private_borrow.set_nonnegative(0, 3).unwrap();
    assert_eq!(private.get_nonnegative(0).unwrap(), 3);
    let shared = List::from_vec(vec![5_i64]);
    let shared_borrow = borrow_list(&shared);
    shared_borrow.set_nonnegative(0, 6).unwrap();
    assert_eq!(shared.get(0).unwrap(), 6);
    for value in [&private_borrow, &shared_borrow] {
        assert_eq!(
            value.get_nonnegative(0).unwrap(),
            if value.is(&private_borrow) { 3 } else { 6 }
        );
        assert_eq!(
            value.get_nonnegative(usize::MAX).unwrap_err().kind,
            ErrorKind::IndexError
        );
        assert_eq!(
            value.set_nonnegative(usize::MAX, 7).unwrap_err().kind,
            ErrorKind::IndexError
        );
    }
}
