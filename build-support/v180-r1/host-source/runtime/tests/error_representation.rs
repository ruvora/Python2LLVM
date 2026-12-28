use std::mem::size_of;

use pyrustc_runtime::*;

#[test]
fn error_return_carriers_stay_small_while_metadata_is_shared_by_identity() {
    println!(
        "PyError={} PyResult<i64>={}",
        size_of::<PyError>(),
        size_of::<PyResult<i64>>()
    );
    assert!(size_of::<PyError>() <= 3 * size_of::<usize>());
    assert!(size_of::<PyResult<i64>>() <= 4 * size_of::<usize>());
    let original = PyError::with_send_value(ErrorKind::Exception, 7_i64).with_custom_class(
        "module.Detail",
        "Detail",
        &["module.Detail", "Exception"],
    );
    let alias = original.clone();
    alias
        .set_arguments(vec![ExceptionArgument::send(9_i64)])
        .unwrap();
    assert!(alias.py_is(&original).unwrap());
    assert_eq!(original.argument_as::<i64>(0).unwrap(), 9);
    assert!(alias.matches("module.Detail"));
    assert_eq!(alias.type_name(), "Detail");
    assert!(
        ExceptionType::from_error(&alias)
            .py_is(&ExceptionType::from_error(&original))
            .unwrap()
    );
}

#[test]
fn rebinding_a_descriptor_epoch_is_copy_on_write_for_errors_and_type_values() {
    let original = PyError::new(ErrorKind::Exception, "value").with_custom_class(
        "module.Detail",
        "Detail",
        &["module.Detail", "Exception"],
    );
    let changed = original
        .clone()
        .with_custom_epoch(Some(ModuleEpoch::unbound("old", false)));
    assert_eq!(
        changed.ensure_current().unwrap_err().kind,
        ErrorKind::NameError
    );
    original.ensure_current().unwrap();
    assert!(changed.py_is(&original).unwrap());
    let token = ExceptionType::from_error(&original);
    let changed_token = token
        .clone()
        .with_module_epoch(Some(ModuleEpoch::unbound("old", true)));
    assert_eq!(
        changed_token.ensure_current().unwrap_err().kind,
        ErrorKind::UnboundLocalError
    );
    token.ensure_current().unwrap();
    assert_eq!(token.checked_name().unwrap(), "Detail");
    assert!(token.is_subclass("Exception"));
}
