use pyrustc_web_compat_runtime::*;
use NativeLiteral as L;

#[test]
fn static_data_materializes_fresh_mutable_values_with_original_scalar_bits() {
    static DATA:L=L::Tuple(&[L::List(&[L::Integer("1267650600228229401496703205376"),L::FloatBits(0x8000000000000000),L::Text("é🙂"),L::Bytes(&[0,255])]),L::List(&[])]);
    let heap=Heap::new();
    let a=heap.literal_value(&DATA).unwrap();let _a=heap.root(a.clone()).unwrap();
    let b=heap.literal_value(&DATA).unwrap();let _b=heap.root(b.clone()).unwrap();
    assert_ne!(a,b);
    let aa=heap.tuple_items(a.object().unwrap()).unwrap();
    let bb=heap.tuple_items(b.object().unwrap()).unwrap();
    assert_ne!(aa[0],bb[0]);
    let values=heap.list_items(aa[0].object().unwrap()).unwrap();
    assert_eq!(values[0],Value::Int("1267650600228229401496703205376".parse().unwrap()));
    assert!(matches!(values[1],Value::Float(v) if v.to_bits()==0x8000000000000000));
    heap.list_append(aa[1].object().unwrap(),Value::from(7i64)).unwrap();
    heap.collect().unwrap();
    assert!(heap.list_items(bb[1].object().unwrap()).unwrap().is_empty());
    assert_eq!(heap.list_items(aa[1].object().unwrap()).unwrap(),vec![Value::from(7i64)]);
}

#[test]
fn dictionary_and_set_data_keep_numeric_key_rules_and_reject_unhashable_values() {
    let heap=Heap::new();
    let data=L::Dictionary(&[(L::Bool(true),L::Text("first")),(L::Integer("1"),L::Text("last"))]);
    let dict=heap.literal_value(&data).unwrap();let _dict=heap.root(dict.clone()).unwrap();
    assert_eq!(heap.dict_items(dict.object().unwrap()).unwrap(),vec![(Value::Bool(true),Value::from("last"))]);
    let set=heap.literal_value(&L::Set(&[L::Tuple(&[L::Integer("1")]),L::Tuple(&[L::Bool(true)])])).unwrap();
    assert_eq!(heap.set_len(set.object().unwrap()).unwrap(),1);
    assert!(heap.literal_value(&L::Dictionary(&[(L::List(&[]),L::None)])).is_err());
    assert!(matches!(heap.literal_value(&L::Integer("invalid")),Err(RuntimeError::ValueError(_))));
}
