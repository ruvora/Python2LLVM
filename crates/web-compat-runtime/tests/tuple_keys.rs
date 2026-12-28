use pyrustc_web_compat_runtime::*;

#[test]
fn nested_tuple_keys_compare_structurally_and_keep_the_first_original_key() {
    let heap = Heap::new();
    let a = heap.tuple(vec![Value::Bool(true),Value::from("name")]).unwrap();
    let b = heap.tuple(vec![Value::Float(1.0),Value::from("name")]).unwrap();
    let first = heap.tuple(vec![Value::Object(a),Value::from(3i64)]).unwrap();
    let equal = heap.tuple(vec![Value::Object(b),Value::Float(3.0)]).unwrap();
    let dict = heap.dict().unwrap();
    let _dict = heap.root(Value::Object(dict)).unwrap();
    heap.dict_set(dict,Value::Object(first),Value::from("first")).unwrap();
    heap.dict_set(dict,Value::Object(equal),Value::from("updated")).unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.dict_items(dict).unwrap(),vec![(Value::Object(first),Value::from("updated"))]);
    assert_eq!(heap.dict_get(dict,&Value::Object(first)).unwrap(),Some(Value::from("updated")));
    // Equal candidate `equal` was not installed and need not be kept alive.
    assert!(matches!(heap.validate(&Value::Object(equal)),Err(RuntimeError::StaleHandle(_))));
    let candidate = heap.tuple(vec![Value::Object(a),Value::from(3i64)]).unwrap();
    assert_eq!(heap.dict_remove(dict,&Value::Object(candidate)).unwrap(),Some(Value::from("updated")));
}

#[test]
fn sets_accept_nested_tuple_elements_and_report_the_outer_key_type() {
    let heap = Heap::new();
    let a = heap.tuple(vec![Value::from(1i64),Value::from("x")]).unwrap();
    let b = heap.tuple(vec![Value::Bool(true),Value::from("x")]).unwrap();
    let set = heap.set_from_values(vec![Value::Object(a),Value::Object(b)]).unwrap();
    let _set = heap.root(Value::Object(set)).unwrap();
    assert_eq!(heap.set_items(set).unwrap(),vec![Value::Object(a)]);
    assert!(heap.set_contains(set,&Value::Object(b)).unwrap());
    let list = heap.list(vec![]).unwrap();
    let nested = heap.tuple(vec![Value::Object(list)]).unwrap();
    let outer = heap.tuple(vec![Value::Object(nested)]).unwrap();
    let error = heap.set_add(set,Value::Object(outer)).unwrap_err();
    assert!(matches!(error,RuntimeError::TypeError(ref s) if s=="cannot use 'tuple' as a set element (unhashable type: 'list')"));
    let dict = heap.dict().unwrap();
    let error = heap.dict_set(dict,Value::Object(outer),Value::None).unwrap_err();
    assert!(matches!(error,RuntimeError::TypeError(ref s) if s=="cannot use 'tuple' as a dict key (unhashable type: 'list')"));
}

#[test]
fn tuples_with_weak_references_never_trace_the_referent_and_keep_dead_key_identity() {
    let heap = Heap::new();
    let target = heap.module("target").unwrap();
    let reference = heap.weak_reference(target).unwrap();
    let reference_value = reference.get().unwrap();
    let inner = heap.tuple(vec![reference_value.clone()]).unwrap();
    let outer = heap.tuple(vec![Value::Object(inner)]).unwrap();
    let dict = heap.dict().unwrap();
    let _dict = heap.root(Value::Object(dict)).unwrap();
    heap.dict_set(dict,Value::Object(outer),Value::from(7i64)).unwrap();
    heap.collect().unwrap();
    assert!(matches!(heap.validate(&Value::Object(target)),Err(RuntimeError::StaleHandle(_))));
    assert_eq!(heap.weak_reference_target(reference_value.object().unwrap()).unwrap().get().unwrap(),Value::None);
    let equal_inner = heap.tuple(vec![reference_value]).unwrap();
    let equal_outer = heap.tuple(vec![Value::Object(equal_inner)]).unwrap();
    assert_eq!(heap.dict_get(dict,&Value::Object(equal_outer)).unwrap(),Some(Value::from(7i64)));
}
