use pyrustc_web_compat_runtime::*;
fn invoke(heap:&Heap,name:&str,args:Vec<Value>)->Value {
    let call=Signature{varargs:Some("args".into()),..Default::default()}.bind(&CallArgs{arguments:args.into_iter().map(Argument::Positional).collect()}).unwrap();
    native_time_call(heap,name,call).unwrap()
}
#[test]
fn native_calendar_storage_is_tuple_compatible_and_traces_every_named_field(){
    let mut heap=Heap::new();
    let module=heap.import_module("time").unwrap();
    let class=heap.get_attribute(module.get().unwrap(),"struct_time").unwrap();
    let sequence=heap.tuple((0..9).map(Value::from).collect()).unwrap();
    let zone=heap.list(vec![Value::from("zone")]).unwrap();
    let dictionary=heap.dict().unwrap();heap.dict_set(dictionary,Value::from("tm_zone"),Value::Object(zone)).unwrap();
    let value=heap.call(class.get().unwrap().object().unwrap(),CallArgs{arguments:vec![Argument::Positional(Value::Object(sequence)),Argument::Positional(Value::Object(dictionary))]}).unwrap();
    let handle=value.get().unwrap().object().unwrap();
    assert_eq!(heap.kind(handle).unwrap(),ObjectKind::TimeStruct);
    heap.collect().unwrap();
    assert_eq!(heap.kind(zone).unwrap(),ObjectKind::List);
    assert_eq!(heap.tuple_items(handle).unwrap().len(),9);
    assert_eq!(heap.get_attribute(value.get().unwrap(),"tm_zone").unwrap().get().unwrap(),Value::Object(zone));
    let utc=invoke(&heap,"gmtime",vec![Value::from(0)]);
    let root=heap.root(utc.clone()).unwrap();
    assert_eq!(heap.tuple_items(utc.object().unwrap()).unwrap(),vec![1970,1,1,0,0,0,3,1,0].into_iter().map(Value::from).collect::<Vec<_>>());
    let utc_name = if cfg!(windows) { "UTC" } else { "GMT" };
    assert_eq!(heap.get_attribute(root.get().unwrap(),"tm_zone").unwrap().get().unwrap(),Value::from(utc_name));
}
