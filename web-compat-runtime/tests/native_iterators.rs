use pyrustc_web_compat_runtime::*;
use num_bigint::BigInt;
use num_traits::ToPrimitive;

fn source_iter(heap:&mut Heap,env:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{
    let state=env.unwrap();let events=heap.get_attr(state,"events")?.unwrap().object().unwrap();heap.list_append(events,Value::from("iter"))?;heap.collect()?;Ok(call.get("self").unwrap().clone())
}
fn source_next(heap:&mut Heap,env:Option<ObjectHandle>,_:BoundCall)->RuntimeResult<Value>{
    let state=env.unwrap();heap.collect()?;
    let Value::Int(index)=heap.get_attr(state,"index")?.unwrap() else{unreachable!()};let index=index.to_usize().unwrap();
    let events=heap.get_attr(state,"events")?.unwrap().object().unwrap();heap.list_append(events,Value::from("next"))?;
    heap.set_attr(state,"index",Value::Int((index+1).into()))?;
    if index==0 {
        if let Some(target)=heap.get_attr(state,"reenter")?{
            let value=next_value(heap,&target)?.get()?;heap.set_attr(state,"nested",value)?;return Ok(Value::from("outer"));
        }
    }
    let items=heap.list_items(heap.get_attr(state,"values")?.unwrap().object().unwrap())?;
    let Some(value)=items.get(index).cloned() else{let e=heap.builtin_exception(BuiltinType::StopIteration,vec![],None)?;return Err(heap.raise(e)?)};
    if let Some(exception)=value.object().filter(|h|heap.kind(*h)==Ok(ObjectKind::Exception)){return Err(heap.raise(exception)?);}
    Ok(value)
}
fn source(heap:&Heap,values:Vec<Value>)->RuntimeResult<(RootGuard,ObjectHandle)>{
    let state=heap.module("iterator_test")?;let _state=heap.root(Value::Object(state))?;
    heap.set_attr(state,"values",Value::Object(heap.list(values)?))?;heap.set_attr(state,"index",Value::from(0i64))?;heap.set_attr(state,"events",Value::Object(heap.list(vec![])?))?;
    let class=heap.type_object(TypeMetadata{name:"Source".into(),module:"iterator_test".into(),bases:vec![]})?;let _class=heap.root(Value::Object(class))?;
    for (name,code) in [("__iter__",source_iter as NativeCode),("__next__",source_next)]{
        let f=heap.function(NativeFunction{code,environment:Some(state),metadata:FunctionMetadata{name:name.into(),qualname:format!("Source.{name}"),module:"iterator_test".into(),signature:Signature{parameters:vec![Parameter::required("self",ParameterKind::PositionalOnly)],..Default::default()},..Default::default()}})?;heap.set_attr(class,name,Value::Object(f))?;
    }
    Ok((heap.root(Value::Object(heap.instance(class)?))?,state))
}
fn pairs(heap:&Heap,value:RootGuard)->Vec<Value>{heap.tuple_items(value.get().unwrap().object().unwrap()).unwrap()}
fn next(heap:&Heap,object:ObjectHandle)->RuntimeResult<RootGuard>{next_value(heap,&Value::Object(object))}
fn identity(_: &mut Heap,_:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{Ok(call.varargs[0].clone())}
fn identity_function(heap:&Heap)->ObjectHandle{heap.function(NativeFunction{code:identity,environment:None,metadata:FunctionMetadata{name:"identity".into(),qualname:"identity".into(),module:"tests".into(),signature:Signature{varargs:Some("args".into()),..Default::default()},..Default::default()}}).unwrap()}

#[test]
fn enumerate_counts_bigints_and_reads_live_index_after_upstream_reentry(){
    let heap=Heap::new();let (source,state)=source(&heap,vec![Value::from("unused"),Value::from("inner")]).unwrap();
    let start=BigInt::from(1u8)<<100usize;
    let object=heap.lazy_iterator(NativeIteratorKind::Enumerate,vec![source.get().unwrap()],None,Value::Int(start.clone()),Value::Bool(false)).unwrap();let _object=heap.root(Value::Object(object)).unwrap();
    heap.set_attr(state,"reenter",Value::Object(object)).unwrap();
    let outer=pairs(&heap,next(&heap,object).unwrap());assert_eq!(outer,vec![Value::Int(&start+1),Value::from("outer")]);
    let nested=heap.get_attr(state,"nested").unwrap().unwrap().object().unwrap();assert_eq!(heap.tuple_items(nested).unwrap(),vec![Value::Int(start),Value::from("inner")]);
}

#[test]
fn all_four_preserve_transient_stopiteration_identity_and_later_resume(){
    for kind in [NativeIteratorKind::Enumerate,NativeIteratorKind::Map,NativeIteratorKind::Zip,NativeIteratorKind::Filter]{
        let heap=Heap::new();let stop=heap.builtin_exception(BuiltinType::StopIteration,vec![Value::from("sentinel")],None).unwrap();let _stop=heap.root(Value::Object(stop)).unwrap();
        let (source,_)=source(&heap,vec![Value::Object(stop),Value::from(5i64)]).unwrap();
        let function=match kind{NativeIteratorKind::Map=>Some(Value::Object(identity_function(&heap))),NativeIteratorKind::Filter=>Some(Value::None),_=>None};
        let object=heap.lazy_iterator(kind,vec![source.get().unwrap()],function,Value::from(0i64),Value::Bool(false)).unwrap();let _object=heap.root(Value::Object(object)).unwrap();
        let error=next(&heap,object).err().unwrap();assert!(matches!(error,RuntimeError::Raised(e) if e==stop));heap.clear_exception(stop).unwrap();
        let resumed=next(&heap,object).unwrap();
        match kind{NativeIteratorKind::Enumerate=>assert_eq!(pairs(&heap,resumed),vec![Value::from(0i64),Value::from(5i64)]),NativeIteratorKind::Zip=>assert_eq!(pairs(&heap,resumed),vec![Value::from(5i64)]),_=>assert_eq!(resumed.get().unwrap(),Value::from(5i64))}
    }
}

#[test]
fn map_defers_callability_until_after_inputs_and_strict_zip_keeps_partial_consumption(){
    let heap=Heap::new();let (source,state)=source(&heap,vec![Value::from(1i64),Value::from(2i64)]).unwrap();
    let object=heap.lazy_iterator(NativeIteratorKind::Map,vec![source.get().unwrap()],Some(Value::None),Value::from(0i64),Value::Bool(false)).unwrap();let _object=heap.root(Value::Object(object)).unwrap();
    let events=heap.get_attr(state,"events").unwrap().unwrap().object().unwrap();assert_eq!(heap.list_items(events).unwrap(),vec![Value::from("iter")]);
    assert!(matches!(next(&heap,object),Err(RuntimeError::TypeError(ref s))if s=="'NoneType' object is not callable"));
    assert_eq!(heap.get_attr(state,"index").unwrap(),Some(Value::from(1i64)));
    let first=heap.list(vec![Value::from(1i64)]).unwrap();let second=heap.list(vec![]).unwrap();
    let zip=heap.lazy_iterator(NativeIteratorKind::Zip,vec![Value::Object(first),Value::Object(second)],None,Value::from(0i64),Value::Bool(true)).unwrap();let _zip=heap.root(Value::Object(zip)).unwrap();
    assert!(matches!(next(&heap,zip),Err(RuntimeError::ValueError(ref s))if s=="zip() argument 2 is shorter than argument 1"));
    assert!(heap.error_matches(&next(&heap,zip).err().unwrap(),BuiltinType::StopIteration).unwrap());
}

#[test]
fn lazy_state_traces_upstream_then_releases_it_without_permanent_roots(){
    let heap=Heap::new();
    let (iterator,weak,source_handle)=heap.native_host_scope(|heap|{
        let (source,_)=source(heap,vec![Value::from(1i64),Value::from(2i64)])?;let h=source.get()?.object().unwrap();let weak=heap.weak_reference(h)?;
        let iterator=heap.lazy_iterator(NativeIteratorKind::Enumerate,vec![source.get()?],None,Value::from(0i64),Value::Bool(false))?;
        Ok((heap.root(Value::Object(iterator))?,weak,h))
    }).unwrap();
    heap.collect().unwrap();assert_eq!(heap.kind(source_handle).unwrap(),ObjectKind::Instance);
    let object=iterator.get().unwrap().object().unwrap();heap.native_host_scope(|heap|{assert_eq!(pairs(heap,next(heap,object)?),vec![Value::from(0i64),Value::from(1i64)]);Ok(())}).unwrap();
    drop(iterator);heap.collect().unwrap();assert!(matches!(heap.kind(source_handle),Err(RuntimeError::StaleHandle(_))));
    assert_eq!(heap.weak_reference_target(weak.get().unwrap().object().unwrap()).unwrap().get().unwrap(),Value::None);
}

#[test]
fn strict_parallel_wrappers_clear_probe_stops_without_permanently_closing(){
    for kind in [NativeIteratorKind::Map,NativeIteratorKind::Zip]{
        let heap=Heap::new();let stopped=heap.builtin_exception(BuiltinType::StopIteration,vec![Value::from("probe")],None).unwrap();let _stop=heap.root(Value::Object(stopped)).unwrap();
        let (a,_)=source(&heap,vec![Value::Object(stopped),Value::from(1i64)]).unwrap();
        let (b,_)=source(&heap,vec![Value::Object(stopped),Value::from(2i64)]).unwrap();
        let function=if kind==NativeIteratorKind::Map{Some(Value::Object(identity_function(&heap)))}else{None};
        let object=heap.lazy_iterator(kind,vec![a.get().unwrap(),b.get().unwrap()],function,Value::from(0i64),Value::Bool(true)).unwrap();let _object=heap.root(Value::Object(object)).unwrap();
        let error=next(&heap,object).err().unwrap();assert!(heap.error_matches(&error,BuiltinType::StopIteration).unwrap());
        let RuntimeError::Raised(exception)=error else{panic!("typed StopIteration required")};
        assert_ne!(exception,stopped);assert!(heap.exception_info(exception).unwrap().arguments.is_empty());heap.clear_exception(exception).unwrap();
        let resumed=next(&heap,object).unwrap();
        if kind==NativeIteratorKind::Zip{assert_eq!(pairs(&heap,resumed),vec![Value::from(1i64),Value::from(2i64)]);}else{assert_eq!(resumed.get().unwrap(),Value::from(1i64));}
    }
}
