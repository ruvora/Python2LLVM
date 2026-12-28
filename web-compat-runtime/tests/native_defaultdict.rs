use pyrustc_web_compat_runtime::*;
fn args(values:Vec<Value>)->CallArgs{CallArgs{arguments:values.into_iter().map(Argument::Positional).collect()}}
fn invoke(heap:&Heap,value:Value,name:&str,values:Vec<Value>)->RuntimeResult<RootGuard>{let mut h=heap.clone();let method=h.get_attribute(value,name)?;h.call_value(method.get()?,args(values))}
#[test]
fn canonical_defaultdict_has_real_dict_storage_member_factory_and_alias(){
 let heap=Heap::new();
 heap.native_host_scope(|h|{
  let class=h.builtin_type(BuiltinType::DefaultDict)?;
  let module=h.import_module("_collections")?;
  assert_eq!(h.get_attribute(module.get()?,"defaultdict")?.get()?,Value::Object(class));
  let int=h.builtin_type(BuiltinType::Int)?;
  let value=h.clone().call(class,args(vec![Value::Object(int)]))?;
  let dict=value.get()?.object().unwrap();
  assert_eq!(h.kind(dict)?,ObjectKind::Dict);assert_eq!(h.type_of(&value.get()?)?,class);
  assert_eq!(h.clone().get_attribute(value.get()?,"default_factory")?.get()?,Value::Object(int));
  assert_eq!(invoke(h,value.get()?,"get",vec![Value::from("missing")])?.get()?,Value::None);
  assert!(h.dict_items(dict)?.is_empty());
  assert_eq!(get_item(h,value.get()?,Value::from("key"))?,Value::from(0));
  assert_eq!(h.dict_get(dict,&Value::from("key"))?,Some(Value::from(0)));
  let descriptor=h.get_attr(class,"default_factory")?.unwrap();assert_eq!(h.kind(descriptor.object().unwrap())?,ObjectKind::MemberDescriptor);
  assert_eq!(representation_value(h,&descriptor)?,"<member 'default_factory' of 'collections.defaultdict' objects>");
  assert_eq!(representation_value(h,&value.get()?)?,"defaultdict(<class 'int'>, {'key': 0})");
  h.clone().delete_attribute(value.get()?,"default_factory")?;h.clone().delete_attribute(value.get()?,"default_factory")?;
  assert_eq!(h.clone().get_attribute(value.get()?,"default_factory")?.get()?,Value::None);
  let alias=get_item(h,Value::Object(class),Value::Object(h.tuple(vec![Value::Object(int),Value::Object(int)])?))?;
  assert_eq!(h.kind(alias.object().unwrap())?,ObjectKind::GenericAlias);
  Ok(())
 }).unwrap();
}
fn factory(h:&mut Heap,env:Option<ObjectHandle>,_:BoundCall)->RuntimeResult<Value>{
 let env=env.unwrap();let dictionary=h.get_attr(env,"dict")?.unwrap();
 let payload=h.get_attr(env,"payload")?.unwrap();
 h.set_attr(env,"payload",Value::None)?;
 h.set_attribute(dictionary,"default_factory",Value::None)?;
 h.collect()?;h.validate(&payload)?;Ok(payload)
}
#[test]
fn callback_factory_result_survives_collection_and_member_is_independent(){
 let heap=Heap::new();let (dict,payload,callback)=heap.native_host_scope(|h|{
  let class=h.builtin_type(BuiltinType::DefaultDict)?;
  let env=h.module("defaultdict_callback")?;
  let payload=h.list(vec![Value::from("value")])?;
  h.set_attr(env,"payload",Value::Object(payload))?;
  let callback=h.function(NativeFunction{code:factory,environment:Some(env),metadata:FunctionMetadata{name:"factory".into(),qualname:"factory".into(),..Default::default()}})?;
  let dictionary=h.clone().call(class,args(vec![Value::Object(callback)]))?;
  h.set_attr(env,"dict",dictionary.get()?)?;
  let payload_root=h.root(Value::Object(payload))?;
  let key=Value::Object(h.list(vec![])?);
  // Unsupported keys are rejected before the factory is called by dict lookup.
  assert!(get_item(h,dictionary.get()?,key).is_err());
  let actual=get_item(h,dictionary.get()?,Value::from("default_factory"))?;
  assert_eq!(actual,payload_root.get()?);
  assert_eq!(h.clone().get_attribute(dictionary.get()?,"default_factory")?.get()?,Value::None);
  Ok((h.root(dictionary.get()?)?,payload,callback))
 }).unwrap();
 heap.collect().unwrap();heap.validate(&Value::Object(payload)).unwrap();
 assert!(heap.validate(&Value::Object(callback)).is_err());
 drop(dict);heap.collect().unwrap();assert!(heap.validate(&Value::Object(payload)).is_err());
}
#[test]
fn recursive_repr_reinitialization_failure_and_copy_keep_real_state(){
 let heap=Heap::new();heap.native_host_scope(|h|{
  let class=h.builtin_type(BuiltinType::DefaultDict)?;let int=h.builtin_type(BuiltinType::Int)?;let list=h.builtin_type(BuiltinType::List)?;
  let d=h.clone().call(class,args(vec![]))?;let object=d.get()?.object().unwrap();
  h.dict_set(object,Value::from("x"),d.get()?)?;
  assert_eq!(representation_value(h,&d.get()?)?,"defaultdict(None, {'x': defaultdict(None, {...})})");
  h.dict_remove(object,&Value::from("x"))?;
  h.clone().set_attribute(d.get()?,"default_factory",d.get()?)?;
  assert_eq!(representation_value(h,&d.get()?)?,"defaultdict(defaultdict(..., {...}), {})");
  h.clone().set_attribute(d.get()?,"default_factory",Value::Object(int))?;
  assert!(invoke(h,d.get()?,"__init__",vec![Value::Object(list),Value::None,Value::None]).is_err());
  assert_eq!(h.clone().get_attribute(d.get()?,"default_factory")?.get()?,Value::Object(list));
  assert!(invoke(h,d.get()?,"__init__",vec![Value::from(42)]).is_err());
  assert_eq!(h.clone().get_attribute(d.get()?,"default_factory")?.get()?,Value::Object(list));
  h.dict_set(object,Value::from("a"),Value::from(3))?;
  let copied=invoke(h,d.get()?,"copy",vec![])?;
  assert_ne!(copied.get()?,d.get()?);assert_eq!(h.dict_items(copied.get()?.object().unwrap())?,h.dict_items(object)?);
  assert_eq!(h.clone().get_attribute(copied.get()?,"default_factory")?.get()?,Value::Object(list));
  Ok(())
 }).unwrap();
}
