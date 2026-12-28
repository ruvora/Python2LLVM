use pyrustc_web_compat_runtime::*;
const CATEGORIES: &[BuiltinType] = &[
    BuiltinType::Warning,
    BuiltinType::UserWarning,
    BuiltinType::DeprecationWarning,
    BuiltinType::PendingDeprecationWarning,
    BuiltinType::SyntaxWarning,
    BuiltinType::RuntimeWarning,
    BuiltinType::FutureWarning,
    BuiltinType::ImportWarning,
    BuiltinType::UnicodeWarning,
    BuiltinType::BytesWarning,
    BuiltinType::ResourceWarning,
    BuiltinType::EncodingWarning,
];
#[test]
fn warning_categories_are_real_canonical_exception_classes_with_shared_builtin_identities() {
    let heap = Heap::new();
    let dictionary = heap.builtins().unwrap();
    let warning = heap.builtin_type(BuiltinType::Warning).unwrap();
    let exception = heap.builtin_type(BuiltinType::Exception).unwrap();
    for kind in CATEGORIES {
        let class = heap.builtin_type(*kind).unwrap();
        assert_eq!(
            heap.dict_get(dictionary, &Value::from(kind.name()))
                .unwrap(),
            Some(Value::Object(class))
        );
        assert_eq!(
            heap.type_metadata(class).unwrap().bases,
            vec![if *kind == BuiltinType::Warning {
                exception
            } else {
                warning
            }]
        );
        assert!(heap.is_subclass(class, warning).unwrap());
        assert!(heap.is_subclass(class, exception).unwrap());
        let value = heap
            .clone()
            .call(
                class,
                CallArgs {
                    arguments: vec![
                        Argument::Positional(Value::from("message")),
                        Argument::Positional(Value::from(17)),
                    ],
                },
            )
            .unwrap();
        let h = value.get().unwrap().object().unwrap();
        assert_eq!(heap.kind(h).unwrap(), ObjectKind::Exception);
        assert_eq!(heap.type_of(&value.get().unwrap()).unwrap(), class);
        assert_eq!(
            heap.exception_info(h).unwrap().arguments,
            vec![Value::from("message"), Value::from(17)]
        );
        assert!(heap.exception_matches(h, warning).unwrap());
        assert_eq!(
            string_value(&heap, &value.get().unwrap()).unwrap(),
            "('message', 17)"
        );
        assert_eq!(
            representation_value(&heap, &value.get().unwrap()).unwrap(),
            format!("{}('message', 17)", kind.name())
        );
    }
}
#[test]
fn warning_payloads_raise_with_identity_and_do_not_keep_unreachable_argument_cycles() {
    let heap = Heap::new();
    let warning = heap
        .builtin_exception(BuiltinType::RuntimeWarning, vec![], None)
        .unwrap();
    let root = heap.root(Value::Object(warning)).unwrap();
    let values = heap.list(vec![Value::Object(warning)]).unwrap();
    heap.set_exception_arguments(warning, vec![Value::Object(values)])
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.exception_info(warning).unwrap().arguments,
        vec![Value::Object(values)]
    );
    let raised = heap.raise(warning).unwrap();
    assert!(matches!(raised,RuntimeError::Raised(h)if h==warning));
    assert!(heap.error_matches(&raised, BuiltinType::Warning).unwrap());
    heap.clear_exception(warning).unwrap();
    drop(root);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(warning),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        heap.kind(values),
        Err(RuntimeError::StaleHandle(_))
    ));
}
