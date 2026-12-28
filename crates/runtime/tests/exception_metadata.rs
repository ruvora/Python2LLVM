use pyrustc_runtime::*;

fn arg<T: Clone + PyDisplay + PyGraph + PyTransfer + Send + Sync + 'static>(
    value: T,
) -> ExceptionArgument {
    ExceptionArgument::send(value)
}

#[test]
fn keyword_metadata_is_typed_shared_and_independent_from_arguments() {
    let object = List::from_vec(vec![3_i64]);
    let error = construct_exception(
        ErrorKind::AttributeError,
        vec![arg("missing".to_owned()), arg(4_i64)],
        vec![
            ("name".into(), arg("field".to_owned())),
            ("obj".into(), arg(object.clone())),
        ],
    )
    .unwrap();
    let alias = error.clone();
    assert_eq!(error.argument_count(), 2);
    assert_eq!(error.attribute_as::<String>("name").unwrap(), "field");
    assert!(error.attribute_as::<List<i64>>("obj").unwrap().is(&object));
    alias
        .set_send_attribute("name", "changed".to_owned())
        .unwrap();
    assert_eq!(error.attribute_as::<String>("name").unwrap(), "changed");
    error.set_arguments(vec![]).unwrap();
    assert_eq!(alias.attribute_as::<String>("name").unwrap(), "changed");
    let name = construct_exception(ErrorKind::UnboundLocalError, vec![], vec![]).unwrap();
    assert!(name.attribute_is_none("name"));
    name.attribute_as::<()>("name").unwrap();
    assert_eq!(
        construct_exception(ErrorKind::NameError, vec![], vec![("obj".into(), arg(()))])
            .unwrap_err()
            .kind,
        ErrorKind::TypeError
    );
    assert_eq!(
        construct_exception(
            ErrorKind::ValueError,
            vec![],
            vec![("name".into(), arg(()))]
        )
        .unwrap_err()
        .kind,
        ErrorKind::TypeError
    );
}

#[test]
fn import_message_is_separate_and_only_a_string_overrides_args_display() {
    let error = construct_exception(
        ErrorKind::ImportError,
        vec![arg("initial".to_owned())],
        vec![("name_from".into(), arg("member".to_owned()))],
    )
    .unwrap();
    error
        .set_arguments(vec![arg("replacement".to_owned())])
        .unwrap();
    assert_eq!(error.py_str().unwrap(), "initial");
    assert_eq!(error.py_repr().unwrap(), "ImportError('replacement')");
    assert_eq!(error.attribute_as::<String>("name_from").unwrap(), "member");
    error.set_send_attribute("msg", 12_i64).unwrap();
    assert_eq!(error.py_str().unwrap(), "replacement");
}

#[test]
fn os_errors_select_subclasses_and_keep_filename_metadata_out_of_args() {
    let error = construct_exception(
        ErrorKind::IOError,
        vec![
            arg(2_i64),
            arg("missing".to_owned()),
            arg("source.txt".to_owned()),
        ],
        vec![],
    )
    .unwrap();
    assert_eq!(error.kind, ErrorKind::FileNotFoundError);
    assert!(
        error.matches("OSError") && error.matches("IOError") && error.matches("EnvironmentError")
    );
    assert_eq!(error.argument_count(), 2);
    assert_eq!(
        error.attribute_as::<String>("filename").unwrap(),
        "source.txt"
    );
    assert_eq!(error.py_str().unwrap(), "[Errno 2] missing: 'source.txt'");
    assert_eq!(error.py_repr().unwrap(), "FileNotFoundError(2, 'missing')");
    error
        .set_arguments(vec![arg("new args".to_owned())])
        .unwrap();
    assert_eq!(error.py_str().unwrap(), "[Errno 2] missing: 'source.txt'");
    error
        .set_send_attribute("filename", "new.txt".to_owned())
        .unwrap();
    assert_eq!(error.py_str().unwrap(), "[Errno 2] missing: 'new.txt'");

    let none = construct_exception(
        ErrorKind::IOError,
        vec![arg(2_i64), arg("missing".to_owned()), arg(())],
        vec![],
    )
    .unwrap();
    assert_eq!(none.argument_count(), 3);
    assert!(none.attribute_is_none("filename"));
    let explicit = construct_exception(
        ErrorKind::PermissionError,
        vec![arg(2_i64), arg("detail".to_owned())],
        vec![],
    )
    .unwrap();
    assert_eq!(explicit.kind, ErrorKind::PermissionError);
    let custom = construct_subclass_exception(
        ErrorKind::IOError,
        vec![arg(2_i64), arg("detail".to_owned())],
        vec![],
    )
    .unwrap()
    .with_custom_class(
        "CustomOS",
        "CustomOS",
        &["CustomOS", "OSError", "Exception"],
    );
    assert_eq!(custom.kind, ErrorKind::IOError);
    assert!(!custom.matches("FileNotFoundError"));
    assert_eq!(PyError::new(ErrorKind::IOError, "").type_name(), "OSError");
}

#[test]
fn blocking_io_counts_and_unrecognized_constructor_shapes_follow_the_builtin_rules() {
    let error = construct_exception(
        ErrorKind::IOError,
        vec![arg(11_i64), arg("blocked".to_owned()), arg(7_i64)],
        vec![],
    )
    .unwrap();
    assert_eq!(error.kind, ErrorKind::BlockingIOError);
    assert_eq!(error.argument_count(), 3);
    assert_eq!(error.attribute_as::<i64>("characters_written").unwrap(), 7);
    assert!(error.attribute_is_none("filename"));
    assert_eq!(error.py_str().unwrap(), "[Errno 11] blocked");
    let many =
        construct_exception(ErrorKind::IOError, (0_i64..6).map(arg).collect(), vec![]).unwrap();
    assert_eq!(many.kind, ErrorKind::IOError);
    assert_eq!(many.argument_count(), 6);
    assert!(many.attribute_is_none("errno"));
    assert_eq!(many.py_str().unwrap(), "(0, 1, 2, 3, 4, 5)");
    assert_eq!(
        construct_exception(
            ErrorKind::IOError,
            vec![arg(11_i64), arg("blocked".to_owned()), arg(2.5_f64)],
            vec![]
        )
        .unwrap_err()
        .kind,
        ErrorKind::TypeError
    );
}

#[cfg(windows)]
#[test]
fn windows_error_codes_replace_errno_and_have_display_priority() {
    let error = construct_exception(
        ErrorKind::IOError,
        vec![
            arg(99_i64),
            arg("missing".to_owned()),
            arg("old".to_owned()),
            arg(2_i64),
            arg("new".to_owned()),
        ],
        vec![],
    )
    .unwrap();
    assert_eq!(error.kind, ErrorKind::FileNotFoundError);
    assert_eq!(error.attribute_as::<i64>("errno").unwrap(), 2);
    assert_eq!(error.attribute_as::<i64>("winerror").unwrap(), 2);
    assert_eq!(error.argument_as::<i64>(0).unwrap(), 2);
    assert_eq!(error.argument_count(), 2);
    assert_eq!(
        error.py_str().unwrap(),
        "[WinError 2] missing: 'old' -> 'new'"
    );
    let permission = construct_exception(
        ErrorKind::IOError,
        vec![arg(2_i64), arg("denied".to_owned()), arg(()), arg(5_i64)],
        vec![],
    )
    .unwrap();
    assert_eq!(permission.kind, ErrorKind::PermissionError);
    assert_eq!(permission.py_str().unwrap(), "[WinError 5] denied");
}

#[test]
fn metadata_values_participate_in_cycle_and_later_transfer_checks() {
    let values = graph_checked(List::<PyError>::new()).unwrap();
    let error = construct_exception(
        ErrorKind::AttributeError,
        vec![],
        vec![("obj".into(), arg(values.clone()))],
    )
    .unwrap();
    assert_eq!(
        values.append(error.clone()).unwrap_err().kind,
        ErrorKind::ValueError
    );
    assert_eq!(
        error
            .set_send_attribute("obj", error.clone())
            .unwrap_err()
            .kind,
        ErrorKind::ValueError
    );
    error.ensure_transferable().unwrap();
    #[derive(Clone)]
    struct Local(std::rc::Rc<()>);
    impl PyDisplay for Local {
        fn py_repr(&self) -> PyResult<String> {
            Ok(format!("{}", std::rc::Rc::strong_count(&self.0)))
        }
    }
    impl PyGraph for Local {
        fn reaches(&self, _: GraphId) -> PyResult<bool> {
            Ok(false)
        }
    }
    assert_eq!(
        error
            .set_local_attribute("obj", Local(std::rc::Rc::new(())))
            .unwrap_err()
            .kind,
        ErrorKind::TypeError
    );
    assert!(
        error
            .attribute_as::<List<PyError>>("obj")
            .unwrap()
            .is(&values)
    );
}

#[test]
fn custom_allocators_defer_specific_initializers_and_explicit_base_init_selects_its_layout() {
    let stop = allocate_subclass_exception(ErrorKind::StopIteration, vec![arg(7_i64)], true)
        .unwrap()
        .with_custom_class("Stop", "Stop", &["Stop", "StopIteration", "Exception"]);
    assert_eq!(stop.argument_as::<i64>(0).unwrap(), 7);
    assert!(stop.payload_is_none());
    stop.initialize_builtin(ErrorKind::StopIteration, vec![arg(9_i64)], vec![])
        .unwrap();
    stop.initialize_builtin(ErrorKind::BaseException, vec![arg(11_i64)], vec![])
        .unwrap();
    assert_eq!(stop.argument_as::<i64>(0).unwrap(), 11);
    assert_eq!(stop.payload_as::<i64>().unwrap(), 9);
    let import = allocate_subclass_exception(
        ErrorKind::ImportError,
        vec![arg("original".to_owned())],
        true,
    )
    .unwrap();
    assert!(import.attribute_is_none("msg"));
    import
        .initialize_builtin(
            ErrorKind::ImportError,
            vec![arg("initialized".to_owned())],
            vec![("name".into(), arg("module".to_owned()))],
        )
        .unwrap();
    import
        .initialize_builtin(
            ErrorKind::BaseException,
            vec![arg("args only".to_owned())],
            vec![],
        )
        .unwrap();
    assert_eq!(import.py_str().unwrap(), "initialized");
    assert_eq!(import.attribute_as::<String>("name").unwrap(), "module");
    let os = allocate_subclass_exception(
        ErrorKind::IOError,
        vec![arg(2_i64), arg("missing".to_owned())],
        true,
    )
    .unwrap()
    .with_custom_class(
        "CustomOS",
        "CustomOS",
        &["CustomOS", "OSError", "Exception"],
    );
    assert_eq!(os.argument_count(), 0);
    os.initialize_builtin(
        ErrorKind::IOError,
        vec![
            arg(2_i64),
            arg("missing".to_owned()),
            arg("path".to_owned()),
        ],
        vec![],
    )
    .unwrap();
    assert_eq!(os.kind, ErrorKind::IOError);
    assert_eq!(os.py_str().unwrap(), "[Errno 2] missing: 'path'");
    let native = construct_exception(
        ErrorKind::IOError,
        vec![arg(2_i64), arg("first".to_owned())],
        vec![],
    )
    .unwrap();
    native
        .initialize_builtin(
            ErrorKind::IOError,
            vec![arg(13_i64), arg("ignored".to_owned())],
            vec![],
        )
        .unwrap();
    assert_eq!(native.kind, ErrorKind::FileNotFoundError);
    assert_eq!(native.py_str().unwrap(), "[Errno 2] first");
}

#[test]
fn automatic_attribute_context_preserves_explicit_none_and_the_original_error_alias() {
    let object = List::from_vec(vec![1_i64]);
    let error = PyError::new(ErrorKind::AttributeError, "missing");
    let result = attribute_context_send::<(), _>(Err(error.clone()), &object, "field").unwrap_err();
    assert!(result.py_is(&error).unwrap());
    assert_eq!(error.attribute_as::<String>("name").unwrap(), "field");
    assert!(error.attribute_as::<List<i64>>("obj").unwrap().is(&object));
    let explicit = construct_exception(
        ErrorKind::AttributeError,
        vec![],
        vec![("name".into(), arg(()))],
    )
    .unwrap();
    attribute_context_send::<(), _>(Err(explicit.clone()), &object, "field").unwrap_err();
    assert!(explicit.attribute_is_none("name"));
    assert!(explicit.attribute_is_none("obj"));
    let named = PyError::new_named(ErrorKind::NameError, "missing", "actual");
    assert_eq!(named.attribute_as::<String>("name").unwrap(), "actual");
    assert!(
        PyError::new_named(ErrorKind::UnboundLocalError, "local", "local")
            .attribute_is_none("name")
    );
    let native = PyError::from(std::io::Error::from_raw_os_error(2));
    assert_eq!(native.kind, ErrorKind::FileNotFoundError);
    assert_eq!(native.attribute_as::<i64>("errno").unwrap(), 2);
    assert_eq!(native.argument_count(), 2);
    #[cfg(windows)]
    assert_eq!(native.attribute_as::<i64>("winerror").unwrap(), 2);
}
