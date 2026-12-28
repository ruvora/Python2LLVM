use pyrustc_web_compat_runtime::*;

#[test]
fn flags_are_immutable_tuple_values_describing_the_native_runtime() {
    let mut heap=Heap::new();
    let sys=heap.ensure_sys_module().unwrap();
    let module=sys.get().unwrap().object().unwrap();
    let flags=heap.get_attr(module,"flags").unwrap().unwrap();
    let object=flags.object().unwrap();
    assert_eq!(heap.kind(object).unwrap(),ObjectKind::SysFlags);
    let class=heap.type_of(&flags).unwrap();
    assert_eq!(heap.type_metadata(class).unwrap().name,"flags");
    assert_eq!(heap.type_metadata(class).unwrap().module,"sys");
    assert_eq!(heap.type_metadata(class).unwrap().bases,vec![heap.builtin_type(BuiltinType::Tuple).unwrap()]);
    assert_eq!(length(&heap,&flags).unwrap(),18);
    for name in ["dont_write_bytecode","no_user_site","no_site","ignore_environment","utf8_mode"] {
        assert_eq!(heap.get_attribute(flags.clone(),name).unwrap().get().unwrap(),Value::from(1i64));
    }
    for name in ["optimize","hash_randomization","int_max_str_digits","gil","thread_inherit_context","context_aware_warnings"] {
        assert_eq!(heap.get_attribute(flags.clone(),name).unwrap().get().unwrap(),Value::from(0i64));
    }
    assert_eq!(heap.get_attribute(flags.clone(),"safe_path").unwrap().get().unwrap(),Value::Bool(true));
    let tuple=heap.tuple(heap.tuple_items(object).unwrap()).unwrap();
    assert_eq!(compare_values(&heap,flags.clone(),Value::Object(tuple),Comparison::Equal).unwrap(),Value::Bool(true));
    let dictionary=heap.dict().unwrap();
    heap.dict_set(dictionary,flags.clone(),Value::from("native")).unwrap();
    assert_eq!(heap.dict_get(dictionary,&Value::Object(tuple)).unwrap(),Some(Value::from("native")));
    let error=heap.set_attribute(flags.clone(),"debug",Value::from(1i64)).err().unwrap();
    assert!(heap.error_matches(&error,BuiltinType::AttributeError).unwrap());
    if let RuntimeError::Raised(exception)=error {heap.clear_exception(exception).unwrap();}
    assert!(heap.instance(class).is_err());
    assert!(heap.call(class,CallArgs::default()).is_err());
    let text=representation_value(&heap,&flags).unwrap();
    assert!(text.starts_with("sys.flags(debug=0,"));
    assert!(text.ends_with("int_max_str_digits=0)"));
    heap.collect().unwrap();
    assert_eq!(heap.get_attr(module,"flags").unwrap(),Some(flags));
    assert!(heap.list_items(heap.get_attr(module,"warnoptions").unwrap().unwrap().object().unwrap()).unwrap().is_empty());
}
