use pyrustc_web_compat_runtime::*;
use num_traits::ToPrimitive;
use std::time::{SystemTime,UNIX_EPOCH};
fn empty()->BoundCall {Signature::default().bind(&CallArgs::default()).unwrap()}
#[test]
fn clocks_are_actual_process_values_and_functions_hold_the_real_module() {
    let mut heap=Heap::new();
    let module=heap.import_module("time").unwrap();
    let function=heap.get_attribute(module.get().unwrap(),"time_ns").unwrap();
    assert_eq!(heap.get_attribute(function.get().unwrap(),"__self__").unwrap().get().unwrap(),module.get().unwrap());
    let before=SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let actual=native_time_call(&heap,"time_ns",empty()).unwrap();
    let after=SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let Value::Int(actual)=actual else{panic!("time_ns must be an integer")};
    assert!((before..=after).contains(&actual.to_u128().unwrap()));
    let a=native_time_call(&heap,"monotonic_ns",empty()).unwrap();
    let b=native_time_call(&heap,"perf_counter_ns",empty()).unwrap();
    assert_eq!(compare_values(&heap,a,b,Comparison::LessEqual).unwrap(),Value::Bool(true));
    heap.collect().unwrap();
    assert_eq!(heap.import_module("time").unwrap().get().unwrap(),module.get().unwrap());
}
fn collect_and_raise(heap:&mut Heap,environment:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{
    let value=call.get("self").unwrap().object().unwrap();
    heap.collect()?;assert_eq!(heap.kind(value)?,ObjectKind::Instance);
    Err(heap.raise(environment.unwrap())?)
}
#[test]
fn sleep_index_callbacks_keep_receivers_and_exact_exceptions_alive_across_collection(){
    let heap=Heap::new();let class=heap.type_object(TypeMetadata{name:"ClockIndex".into(),module:"test".into(),bases:vec![heap.builtin_type(BuiltinType::Object).unwrap()]}).unwrap();
    let error=heap.builtin_exception(BuiltinType::ValueError,vec![Value::from("clock index")],None).unwrap();
    let method=heap.function(NativeFunction{code:collect_and_raise,environment:Some(error),metadata:FunctionMetadata{signature:Signature{parameters:vec![Parameter::required("self",ParameterKind::PositionalOnly)],..Default::default()},..Default::default()}}).unwrap();
    heap.set_attr(class,"__index__",Value::Object(method)).unwrap();let instance=heap.instance(class).unwrap();
    let call=Signature{varargs:Some("args".into()),..Default::default()}.bind(&CallArgs{arguments:vec![Argument::Positional(Value::Object(instance))]}).unwrap();
    assert!(matches!(native_time_call(&heap,"sleep",call),Err(RuntimeError::Raised(h))if h==error));
    heap.clear_exception(error).unwrap();
}
