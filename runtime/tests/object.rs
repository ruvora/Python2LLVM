use pyrustc_runtime::*;

struct Data {
    value: Cell<i64>,
}

#[test]
fn object_aliases_share_cells_and_callback_locks_end_before_user_code() {
    let value = Object::new(
        "Counter",
        Data {
            value: Cell::from_value(3),
        },
    );
    let alias = value.clone();
    assert!(value.is(&alias));
    alias.data().value.set(4).unwrap();
    assert_eq!(value.data().value.get().unwrap(), 4);
    value
        .set_repr(Callable::new(|(object,): (Object<Data>,)| {
            Ok(format!("Counter({})", object.data().value.get()?))
        }))
        .unwrap();
    value
        .set_str(Callable::new(|(object,): (Object<Data>,)| {
            // Invoking repr reenters the callback registry after its lock is released.
            Ok(format!("value={}", object.py_repr()?))
        }))
        .unwrap();
    value
        .set_truth(Callable::new(|(object,): (Object<Data>,)| {
            Ok(object.data().value.get()? != 0)
        }))
        .unwrap();
    assert_eq!(value.py_repr().unwrap(), "Counter(4)");
    assert_eq!(alias.py_str().unwrap(), "value=Counter(4)");
    assert!(value.truthy().unwrap());
    value.data().value.set(0).unwrap();
    assert!(!alias.truthy().unwrap());
}

#[test]
fn class_defaults_are_shared_until_an_instance_shadows_them() {
    let base = Global::from_value(10_i64);
    let derived = Global::<i64>::new();
    let own = Global::<i64>::new();
    assert_eq!(
        read_object_field(&own, &[&derived, &base], "Derived", "value").unwrap(),
        10
    );
    derived.set(20).unwrap();
    assert_eq!(
        read_object_field(&own, &[&derived, &base], "Derived", "value").unwrap(),
        20
    );
    assert_eq!(base.get().unwrap(), 10);
    own.set(30).unwrap();
    derived.set(40).unwrap();
    assert_eq!(
        read_object_field(&own, &[&derived, &base], "Derived", "value").unwrap(),
        30
    );
    own.clear().unwrap();
    assert_eq!(
        read_object_field(&own, &[&derived, &base], "Derived", "value").unwrap(),
        40
    );
    assert_eq!(
        read_object_field(&Global::<i64>::new(), &[], "Bare", "missing")
            .unwrap_err()
            .kind,
        ErrorKind::AttributeError
    );
}

#[test]
fn object_equality_callbacks_can_compare_fields_and_class_tokens_use_identity() {
    let first = Object::new(
        "Counter",
        Data {
            value: Cell::from_value(5),
        },
    );
    let second = Object::new(
        "Counter",
        Data {
            value: Cell::from_value(5),
        },
    );
    assert!(!first.py_eq(&second).unwrap());
    first
        .set_eq(Callable::new(
            |(left, right): (Object<Data>, Object<Data>)| {
                Ok(left.data().value.get()? == right.data().value.get()?)
            },
        ))
        .unwrap();
    assert!(first.py_eq(&second).unwrap());
    second.data().value.set(7).unwrap();
    assert!(!first.py_eq(&second).unwrap());
    let token = ClassToken::new("Counter");
    assert!(token.py_is(&token.clone()).unwrap());
    assert!(!token.py_is(&ClassToken::new("Counter")).unwrap());
    assert_eq!(token.py_repr().unwrap(), "<class 'Counter'>");
}

#[test]
fn erased_object_comparison_is_safe_reentrant_and_preserves_callback_errors() {
    struct Other;
    let first = Object::new(
        "Counter",
        Data {
            value: Cell::from_value(7),
        },
    );
    let other = Object::new("Other", Other);
    let failure = PyError::new(ErrorKind::ValueError, "comparison");
    let expected = failure.clone();
    first
        .set_erased_eq(Callable::new(
            move |(receiver, right): (Object<Data>, ObjectValue)| {
                assert_eq!(receiver.data().value.get()?, 7);
                assert!(right.is_type::<Other>());
                assert!(!right.is_type::<Data>());
                assert!(right.as_object::<Data>().is_err());
                assert_eq!(
                    right.as_object::<Other>()?.py_repr()?[..6].to_owned(),
                    "<Other"
                );
                Err(failure.clone())
            },
        ))
        .unwrap();
    type Value = Union2<Object<Data>, Union2<i64, Object<Other>>>;
    let left = Value::A(first);
    let right = Value::B(Union2::B(other));
    let error = left.py_eq(&right).unwrap_err();
    assert!(error.py_is(&expected).unwrap());
}

#[test]
fn overlapping_union_paths_preserve_the_same_object_identity() {
    let object = Object::new(
        "Counter",
        Data {
            value: Cell::from_value(1),
        },
    );
    type Value = Union2<Object<Data>, Union2<bool, Object<Data>>>;
    let first = Value::A(object.clone());
    let second = Value::B(Union2::B(object));
    assert!(first.py_is(&second).unwrap());
    assert!(first.py_eq(&second).unwrap());
    assert!(!first.py_is(&Value::B(Union2::A(true))).unwrap());
}

#[test]
fn thread_protocol_adapters_share_fields_and_survive_the_origin_thread() {
    let object = std::thread::spawn(|| {
        let object = Object::new(
            "Counter",
            Data {
                value: Cell::from_value(3),
            },
        );
        object
            .set_transfer(|data| data.value.ensure_transferable())
            .unwrap();
        object
            .set_str(Callable::new(|(value,): (Object<Data>,)| {
                value.data().value.get()?.py_str()
            }))
            .unwrap();
        object
            .set_thread_str_factory(Callable::new(|()| {
                Ok(ThreadCallable::new(|(value,): (Object<Data>,)| {
                    value.data().value.get()?.py_str()
                }))
            }))
            .unwrap();
        object.ensure_transferable().unwrap();
        object
    })
    .join()
    .unwrap();
    object.data().value.set(8).unwrap();
    assert_eq!(object.py_str().unwrap(), "8");
    let alias = object.clone();
    let returned = std::thread::spawn(move || {
        assert_eq!(alias.py_str().unwrap(), "8");
        alias.data().value.set(9).unwrap();
        alias
    })
    .join()
    .unwrap();
    assert!(object.is(&returned));
    assert_eq!(object.data().value.get().unwrap(), 9);
}

#[test]
fn callbacks_without_thread_adapters_keep_working_locally_and_reject_transfer() {
    let object = Object::new(
        "Counter",
        Data {
            value: Cell::from_value(2),
        },
    );
    object
        .set_transfer(|data| data.value.ensure_transferable())
        .unwrap();
    let local = std::rc::Rc::new("local".to_owned());
    object
        .set_str(Callable::new(move |(_value,): (Object<Data>,)| {
            Ok((*local).clone())
        }))
        .unwrap();
    assert_eq!(object.py_str().unwrap(), "local");
    assert_eq!(
        object.ensure_transferable().unwrap_err().kind,
        ErrorKind::TypeError
    );
    assert_eq!(object.py_str().unwrap(), "local");
}

#[test]
fn class_member_identity_tokens_are_shared_within_a_generation() {
    let first = ClassToken::new("Example");
    let inherited = first.clone();
    let next_generation = ClassToken::new("Example");
    let token = first.member_token("method").unwrap();
    assert_eq!(token.id(), inherited.member_token("method").unwrap().id());
    assert_ne!(
        token.id(),
        next_generation.member_token("method").unwrap().id()
    );
    let left = Callable::new(|()| Ok(1_i64)).with_identity_token(token.clone());
    let right = Callable::new(|()| Ok(1_i64)).with_identity_token(token.clone());
    assert!(left.py_is(&right).unwrap());
    let bound = Callable::new(|()| Ok(1_i64)).with_equality_token(3, token.clone());
    let alias = Callable::new(|()| Ok(1_i64)).with_equality_token(3, token);
    assert!(bound.py_eq(&alias).unwrap());
    assert!(!bound.py_is(&alias).unwrap());
}

#[test]
fn class_tokens_and_instances_reject_failed_module_generations_after_retry() {
    let state = ModuleState::new();
    let escaped = std::cell::RefCell::new(None);
    let failure = initialize_module(
        &state,
        || {
            let token = ClassToken::new("Example").with_module_epoch(Some(state.epoch()?));
            let object = Object::new_with_class(
                token.clone(),
                Data {
                    value: Cell::graph_from_value(3)?,
                },
            );
            *escaped.borrow_mut() = Some((token, object));
            Err(PyError::new(ErrorKind::ValueError, "initialize"))
        },
        || Ok(()),
    );
    assert_eq!(failure.unwrap_err().kind, ErrorKind::ValueError);
    let (old, object) = escaped.into_inner().unwrap();
    assert_eq!(old.checked_name().unwrap_err().kind, ErrorKind::ImportError);
    assert_eq!(object.py_repr().unwrap_err().kind, ErrorKind::ImportError);
    assert_eq!(
        object.clone().checked().err().unwrap().kind,
        ErrorKind::ImportError
    );
    initialize_module(
        &state,
        || {
            let current = ClassToken::new("Example").with_module_epoch(Some(state.epoch()?));
            assert_eq!(current.checked_name()?, "Example");
            assert!(old.ensure_current().is_err());
            assert!(object.ensure_current().is_err());
            Ok(())
        },
        || Ok(()),
    )
    .unwrap();
}
