use pyrustc_runtime::*;

#[test]
fn checked_integer_operations_cover_boundaries() {
    assert_eq!(int_add(20, 22).unwrap(), 42);
    assert_eq!(
        int_add(i64::MAX, 1).unwrap_err().kind,
        ErrorKind::OverflowError
    );
    assert_eq!(
        int_sub(i64::MIN, 1).unwrap_err().kind,
        ErrorKind::OverflowError
    );
    assert_eq!(
        int_mul(i64::MAX, 2).unwrap_err().kind,
        ErrorKind::OverflowError
    );
    assert_eq!(
        int_neg(i64::MIN).unwrap_err().kind,
        ErrorKind::OverflowError
    );
    assert_eq!(int_pow(2, 62).unwrap(), 1_i64 << 62);
    assert_eq!(int_pow(-2, 63).unwrap(), i64::MIN);
    assert_eq!(int_pow(2, 63).unwrap_err().kind, ErrorKind::OverflowError);
    assert_eq!(int_pow(0, 0).unwrap(), 1);
    assert_eq!(int_lshift(-1, 63).unwrap(), i64::MIN);
    assert_eq!(
        int_lshift(1, 63).unwrap_err().kind,
        ErrorKind::OverflowError
    );
    assert_eq!(int_lshift(0, i64::MAX).unwrap(), 0);
    assert_eq!(int_rshift(-1, i64::MAX).unwrap(), -1);
    assert_eq!(int_rshift(3, -1).unwrap_err().kind, ErrorKind::ValueError);
}

#[test]
fn floor_division_and_modulo_follow_python_signs() {
    for (left, right, quotient, remainder) in [
        (-3, 2, -2, 1),
        (3, -2, -2, -1),
        (-3, -2, 1, -1),
        (3, 2, 1, 1),
        (-4, 2, -2, 0),
    ] {
        assert_eq!(int_floordiv(left, right).unwrap(), quotient);
        assert_eq!(int_mod(left, right).unwrap(), remainder);
        assert_eq!(
            float_floordiv(left as f64, right as f64).unwrap(),
            quotient as f64
        );
        assert_eq!(
            float_mod(left as f64, right as f64).unwrap(),
            remainder as f64
        );
    }
    assert_eq!(int_mod(i64::MIN, -1).unwrap(), 0);
    assert_eq!(
        int_floordiv(i64::MIN, -1).unwrap_err().kind,
        ErrorKind::OverflowError
    );
    assert_eq!(
        int_mod(1, 0).unwrap_err().kind,
        ErrorKind::ZeroDivisionError
    );
    assert_eq!(
        float_div(1.0, -0.0).unwrap_err().kind,
        ErrorKind::ZeroDivisionError
    );
    assert_eq!(float_floordiv(1.0, f64::NEG_INFINITY).unwrap(), -1.0);
    assert!(float_mod(0.0, -1.0).unwrap().is_sign_negative());
}

#[test]
fn shared_lists_preserve_aliases_and_dynamic_iteration() {
    let original = List::from_vec(vec![1_i64, 2]);
    let alias = original.clone();
    assert!(original.is(&alias));
    alias.append(3).unwrap();
    assert_eq!(original.snapshot().unwrap(), vec![1, 2, 3]);
    let copied = original.copy().unwrap();
    assert!(!original.is(&copied));
    copied.set(0, 100).unwrap();
    assert_eq!(original.get(0).unwrap(), 1);
    let mut iterator = original.iter();
    assert_eq!(iterator.next().unwrap().unwrap(), 1);
    original.append(4).unwrap();
    assert_eq!(
        iterator.collect::<PyResult<Vec<_>>>().unwrap(),
        vec![2, 3, 4]
    );
    original.extend(&original).unwrap();
    assert_eq!(original.snapshot().unwrap(), vec![1, 2, 3, 4, 1, 2, 3, 4]);
    assert_eq!(original.pop(None).unwrap(), 4);
    assert_eq!(original.get(-1).unwrap(), 3);
    assert_eq!(
        original.get(i64::MIN).unwrap_err().kind,
        ErrorKind::IndexError
    );
}

#[test]
fn list_slices_handle_negative_steps_and_extreme_bounds() {
    let values = List::from_vec(vec![0_i64, 1, 2, 3, 4]);
    assert_eq!(
        values
            .slice(None, None, Some(-1))
            .unwrap()
            .snapshot()
            .unwrap(),
        vec![4, 3, 2, 1, 0]
    );
    assert_eq!(
        values
            .slice(Some(-4), Some(-1), None)
            .unwrap()
            .snapshot()
            .unwrap(),
        vec![1, 2, 3]
    );
    assert_eq!(
        values
            .slice(None, Some(-1), Some(-1))
            .unwrap()
            .snapshot()
            .unwrap(),
        Vec::<i64>::new()
    );
    assert_eq!(
        values
            .slice(Some(i64::MIN), Some(i64::MAX), Some(2))
            .unwrap()
            .snapshot()
            .unwrap(),
        vec![0, 2, 4]
    );
    assert_eq!(
        values.slice(None, None, Some(0)).unwrap_err().kind,
        ErrorKind::ValueError
    );
}

#[test]
fn unicode_strings_use_character_positions() {
    let value = "한글🙂a";
    assert_eq!(str_len(value).unwrap(), 4);
    assert_eq!(str_get(value, -2).unwrap(), "🙂");
    assert_eq!(str_slice(value, None, None, Some(-1)).unwrap(), "a🙂글한");
    assert_eq!(str_repr("a'\n"), "\"a'\\n\"");
    assert_eq!(str_get("", 0).unwrap_err().kind, ErrorKind::IndexError);
}

#[test]
fn dictionary_order_aliases_and_iteration_mutation() {
    let values = Dict::from_pairs(vec![("a".to_owned(), 1_i64), ("b".to_owned(), 2)]).unwrap();
    let alias = values.clone();
    alias.set("a".to_owned(), 3).unwrap();
    assert_eq!(values.keys().unwrap(), vec!["a", "b"]);
    assert_eq!(values.get(&"a".to_owned()).unwrap(), 3);
    assert_eq!(values.py_repr().unwrap(), "{'a': 3, 'b': 2}");
    let mut iterator = values.iter().unwrap();
    assert_eq!(iterator.next().unwrap().unwrap(), "a");
    values.set("b".to_owned(), 4).unwrap();
    assert_eq!(iterator.next().unwrap().unwrap(), "b");
    let mut iterator = values.iter().unwrap();
    values.set("c".to_owned(), 5).unwrap();
    assert_eq!(
        iterator.next().unwrap().unwrap_err().kind,
        ErrorKind::RuntimeError
    );
    assert!(iterator.next().is_none());
}

#[test]
fn representation_truth_and_container_equality() {
    assert_eq!(true.py_repr().unwrap(), "True");
    assert_eq!(().py_repr().unwrap(), "None");
    assert_eq!(EmptyTuple.py_repr().unwrap(), "()");
    assert_eq!((1_i64,).py_repr().unwrap(), "(1,)");
    assert_eq!(
        ("hello".to_owned(), false).py_repr().unwrap(),
        "('hello', False)"
    );
    assert_eq!(
        List::from_vec(vec![true, false]).py_repr().unwrap(),
        "[True, False]"
    );
    assert!(
        List::from_vec(vec![1_i64])
            .py_eq(&List::from_vec(vec![1]))
            .unwrap()
    );
    assert!(List::new().py_eq(&List::<i64>::new()).unwrap());
    assert!(less(&List::from_vec(vec![1_i64, 2]), &List::from_vec(vec![1, 3])).unwrap());
    assert!(!truthy(&List::<i64>::new()).unwrap());
    assert!(!truthy(&None::<i64>).unwrap());
    assert!(truthy(&f64::NAN).unwrap());
    assert_eq!(1.0_f64.py_repr().unwrap(), "1.0");
    assert_eq!(1e-9_f64.py_repr().unwrap(), "1e-09");
}

#[test]
fn ranges_stop_without_overflowing_at_integer_boundaries() {
    let values = PyRange::new(i64::MAX - 1, i64::MAX, 5).unwrap();
    assert_eq!(
        values.iter().collect::<PyResult<Vec<_>>>().unwrap(),
        vec![i64::MAX - 1]
    );
    assert_eq!(
        PyRange::new(4, -2, -2)
            .unwrap()
            .iter()
            .collect::<PyResult<Vec<_>>>()
            .unwrap(),
        vec![4, 2, 0]
    );
    assert_eq!(
        PyRange::new(0, 1, 0).unwrap_err().kind,
        ErrorKind::ValueError
    );
    assert_eq!(
        PyRange::new(i64::MIN, i64::MAX, 1)
            .unwrap()
            .len()
            .unwrap_err()
            .kind,
        ErrorKind::OverflowError
    );
}

#[test]
fn unit_step_ranges_preserve_boundaries_empty_and_exhaustion() {
    for (start, stop, expected) in [
        (i64::MIN, i64::MIN + 2, vec![i64::MIN, i64::MIN + 1]),
        (-2, 2, vec![-2, -1, 0, 1]),
        (i64::MAX - 2, i64::MAX, vec![i64::MAX - 2, i64::MAX - 1]),
        (i64::MIN, i64::MIN, vec![]),
        (i64::MAX, i64::MAX, vec![]),
        (i64::MAX, i64::MIN, vec![]),
    ] {
        let mut values = PyRange::new(start, stop, 1).unwrap().iter();
        assert_eq!(
            values.by_ref().collect::<PyResult<Vec<_>>>().unwrap(),
            expected,
            "range({start}, {stop}, 1)"
        );
        assert!(values.next().is_none());
        assert!(values.next().is_none());
    }
}

#[test]
fn shared_list_handles_can_cross_threads() {
    let values = List::from_vec(vec![1_i64]);
    let worker_values = values.clone();
    let worker = std::thread::spawn(move || worker_values.append(2));
    worker.join().unwrap().unwrap();
    assert_eq!(values.snapshot().unwrap(), vec![1, 2]);
}
