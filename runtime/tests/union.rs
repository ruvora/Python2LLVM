use pyrustc_runtime::*;

#[test]
fn union_retains_variants_and_rejects_incorrect_extraction() {
    let text: Union2<i64, String> = Union2::B("hello".to_owned());
    assert!(text.is_b());
    assert!(!text.is_a());
    assert_eq!(text.as_b().unwrap(), "hello");
    assert_eq!(text.as_a().unwrap_err().kind, ErrorKind::TypeError);
    assert_eq!(text.py_str().unwrap(), "hello");
    assert_eq!(text.py_repr().unwrap(), "'hello'");
    assert!(text.truthy().unwrap());

    let optional: Union2<i64, ()> = Union2::B(());
    assert!(!optional.truthy().unwrap());
    assert_eq!(optional.py_str().unwrap(), "None");

    let nested: Union2<i64, Union2<String, ()>> = Union2::B(Union2::A("x".to_owned()));
    assert_eq!(nested.as_b().unwrap().as_a().unwrap(), "x");
}

#[test]
fn numeric_union_equality_preserves_integer_precision() {
    let int: Union2<i64, f64> = Union2::A(1);
    let float = Union2::B(1.0);
    assert!(int.py_eq(&float).unwrap());
    assert!(float.py_eq(&int).unwrap());
    assert!(
        !Union2::<i64, f64>::A(9007199254740993)
            .py_eq(&Union2::B(9007199254740992.0))
            .unwrap()
    );
    assert!(
        greater(
            &Union2::<i64, f64>::A(9007199254740993),
            &Union2::B(9007199254740992.0)
        )
        .unwrap()
    );
    assert!(
        !Union2::<i64, f64>::A(i64::MAX)
            .py_eq(&Union2::B(9223372036854775808.0))
            .unwrap()
    );
    assert!(
        less(
            &Union2::<i64, f64>::A(i64::MAX),
            &Union2::B(9223372036854775808.0)
        )
        .unwrap()
    );
    assert!(Union2::<bool, i64>::A(true).py_eq(&Union2::B(1)).unwrap());
    assert!(
        !Union2::<i64, f64>::A(0)
            .py_eq(&Union2::B(f64::NAN))
            .unwrap()
    );
    assert!(!less(&Union2::<i64, f64>::A(0), &Union2::B(f64::NAN)).unwrap());
    assert_eq!(
        less(&Union2::<i64, String>::A(1), &Union2::B("1".to_owned()))
            .unwrap_err()
            .kind,
        ErrorKind::TypeError
    );
}

#[test]
fn union_clone_preserves_managed_identity_and_thread_traits() {
    let original: Union2<List<i64>, ()> = Union2::A(List::from_vec(vec![1]));
    let alias = original.clone();
    assert!(original.py_is(&alias).unwrap());
    alias.as_a().unwrap().append(2).unwrap();
    assert_eq!(original.as_a().unwrap().snapshot().unwrap(), vec![1, 2]);
    assert!(!original.py_is(&Union2::B(())).unwrap());
    assert!(
        Union2::<List<i64>, ()>::B(())
            .py_is(&Union2::B(()))
            .unwrap()
    );
    let worker = std::thread::spawn(move || alias.as_a()?.append(3));
    worker.join().unwrap().unwrap();
    assert_eq!(original.as_a().unwrap().snapshot().unwrap(), vec![1, 2, 3]);
}

#[test]
fn integer_power_selects_integer_or_float_result() {
    assert_eq!(int_pow_union(2, 10).unwrap().as_a().unwrap(), 1024);
    assert_eq!(int_pow_union(2, -2).unwrap().as_b().unwrap(), 0.25);
    assert_eq!(int_pow_union(-2, -3).unwrap().as_b().unwrap(), -0.125);
    assert_eq!(
        int_pow_union(-1, -9223372036854775807)
            .unwrap()
            .as_b()
            .unwrap(),
        -1.0
    );
    assert!(
        int_pow_union(-2, -9223372036854775807)
            .unwrap()
            .as_b()
            .unwrap()
            .is_sign_negative()
    );
    assert_eq!(
        int_pow_union(0, -1).unwrap_err().kind,
        ErrorKind::ZeroDivisionError
    );
    assert_eq!(
        int_pow_union(2, 63).unwrap_err().kind,
        ErrorKind::OverflowError
    );
}

#[test]
fn conversion_checks_boundaries_and_numeric_separators() {
    assert_eq!(int_from_str(" +1_024 ").unwrap(), 1024);
    assert_eq!(int_from_str("-9223372036854775808").unwrap(), i64::MIN);
    assert_eq!(
        int_from_str("9223372036854775808").unwrap_err().kind,
        ErrorKind::OverflowError
    );
    assert_eq!(
        int_from_str("1__0").unwrap_err().kind,
        ErrorKind::ValueError
    );
    assert_eq!(int_from_str("_10").unwrap_err().kind, ErrorKind::ValueError);
    assert_eq!(float_from_str(" 1_234.5_6 ").unwrap(), 1234.56);
    assert_eq!(
        float_from_str("1_e2").unwrap_err().kind,
        ErrorKind::ValueError
    );
    assert_eq!(int_from_float(-3.9).unwrap(), -3);
    assert_eq!(
        int_from_float(f64::NAN).unwrap_err().kind,
        ErrorKind::ValueError
    );
    assert_eq!(
        int_from_float(9223372036854775808.0).unwrap_err().kind,
        ErrorKind::OverflowError
    );
    assert_eq!(int_from_float(i64::MIN as f64).unwrap(), i64::MIN);
    assert_eq!(str_concat("한", "글").unwrap(), "한글");
    assert_eq!(str_repeat("🙂", 2).unwrap(), "🙂🙂");
    assert_eq!(
        List::from_vec(vec![1_i64, 2])
            .repeat(2)
            .unwrap()
            .snapshot()
            .unwrap(),
        vec![1, 2, 1, 2]
    );
}

#[test]
fn global_slots_check_initialization_and_share_storage() {
    let global = Global::<i64>::new();
    assert_eq!(global.get().unwrap_err().kind, ErrorKind::RuntimeError);
    global.set(1).unwrap();
    let alias = global.clone();
    alias.set(2).unwrap();
    assert_eq!(global.get().unwrap(), 2);
    let worker = std::thread::spawn(move || alias.set(3));
    worker.join().unwrap().unwrap();
    assert_eq!(global.get().unwrap(), 3);
}

#[test]
fn dictionary_and_set_equality_compare_values_outside_storage_locks() {
    let left = Dict::from_pairs(vec![("a".to_owned(), 1_i64), ("b".to_owned(), 2)]).unwrap();
    let right = Dict::from_pairs(vec![("b".to_owned(), 2_i64), ("a".to_owned(), 1)]).unwrap();
    assert!(equal(&left, &right).unwrap());
    right.set("a".to_owned(), 3).unwrap();
    assert!(!equal(&left, &right).unwrap());
    let first = Set::from_vec(vec![1_i64, 2, 2]).unwrap();
    let same = Set::from_vec(vec![2_i64, 1]).unwrap();
    let other = Set::from_vec(vec![2_i64, 3]).unwrap();
    assert!(equal(&first, &same).unwrap());
    assert!(!equal(&first, &other).unwrap());
    assert!(
        equal(
            &first.union(&other).unwrap(),
            &Set::from_vec(vec![1, 2, 3]).unwrap()
        )
        .unwrap()
    );
    assert!(
        equal(
            &first.intersection(&other).unwrap(),
            &Set::from_vec(vec![2]).unwrap()
        )
        .unwrap()
    );
    assert!(
        equal(
            &first.symmetric_difference(&other).unwrap(),
            &Set::from_vec(vec![1, 3]).unwrap()
        )
        .unwrap()
    );
    assert!(first.is_subset(&first.union(&other).unwrap()).unwrap());
    let mut iterator = first.iter().unwrap();
    first.add(3).unwrap();
    assert_eq!(
        iterator.next().unwrap().unwrap_err().kind,
        ErrorKind::RuntimeError
    );
}

#[test]
fn native_float_and_union_keys_share_numeric_hashes() {
    let dictionary =
        Dict::from_pairs(vec![(1.5_f64, "one".to_owned()), (-0.0, "zero".to_owned())]).unwrap();
    assert_eq!(dictionary.get(&1.5).unwrap(), "one");
    assert_eq!(dictionary.get(&0.0).unwrap(), "zero");
    assert_eq!(dictionary.lookup(&3.0).unwrap(), None);
    assert_eq!(
        dictionary.set(f64::NAN, "bad".to_owned()).unwrap_err().kind,
        ErrorKind::ValueError
    );

    let numbers: Dict<Union2<i64, f64>, String> = Dict::new();
    numbers.set(Union2::A(1), "first".to_owned()).unwrap();
    assert_eq!(numbers.get(&Union2::B(1.0)).unwrap(), "first");
    numbers.set(Union2::B(1.0), "replaced".to_owned()).unwrap();
    assert_eq!(numbers.len().unwrap(), 1);
    assert_eq!(numbers.get(&Union2::A(1)).unwrap(), "replaced");
    numbers
        .set(Union2::A(9007199254740993), "large".to_owned())
        .unwrap();
    assert_eq!(
        numbers.lookup(&Union2::B(9007199254740992.0)).unwrap(),
        None
    );
    let set = Set::from_vec(vec![Union2::<bool, i64>::A(true), Union2::B(1)]).unwrap();
    assert_eq!(set.len().unwrap(), 1);
}

#[test]
fn repetition_preserves_aliases_and_error_values_print_like_python() {
    let values = List::from_vec(vec![1_i64, 2]);
    let alias = values.clone();
    values.repeat_in_place(2).unwrap();
    assert_eq!(alias.snapshot().unwrap(), vec![1, 2, 1, 2]);
    values.repeat_in_place(-1).unwrap();
    assert!(alias.is_empty().unwrap());
    let error = PyError::new(ErrorKind::ValueError, "bad input");
    assert_eq!(error.py_str().unwrap(), "bad input");
    assert_eq!(error.py_repr().unwrap(), "ValueError('bad input')");
    assert!(error.truthy().unwrap());
}
