//! Native collections.defaultdict over the existing traced dict-subtype table.
//! The factory is an independent nullable member, never a mapping key.
use crate::*;
use crate::member_descriptors::{MemberDescriptorInfo,MemberStorage};
const FACTORY:&str="default_factory";
const DOC:&str="defaultdict(default_factory=None, /, [...]) --> dict with default factory\n\nThe default factory is called without arguments to produce\na new value when a key is not present, in __getitem__ only.\nA defaultdict compares equal to a dict with the same items.\nAll remaining arguments are treated the same as if they were\npassed to the dict constructor, including keyword arguments.\n";
impl Heap {
    pub(crate) fn defaultdict_type_name(&self,class:ObjectHandle)->RuntimeResult<Option<String>> {
        if self.cached_builtin_type(BuiltinType::DefaultDict)?!=Some(class){return Ok(None);}
        let metadata=self.type_metadata(class)?;Ok(Some(format!("{}.{}",metadata.module,metadata.name)))
    }
    pub(crate) fn initialize_defaultdict_type(&self,class:ObjectHandle)->RuntimeResult<()> {
        let namespace=self.dict()?;
        let _namespace=self.root(Value::Object(namespace))?;
        self.dict_set(namespace,Value::from("__slots__"),Value::from(FACTORY))?;
        self.configure_type_slots(class,namespace)?;
        let index=self.type_slot_layout(class)?.entries.iter().position(|(owner,name)|*owner==class&&name==FACTORY)
            .ok_or(RuntimeError::Unsupported("defaultdict native factory layout is absent"))?;
        let descriptor=self.allocate_member_descriptor(MemberDescriptorInfo{owner:class,name:FACTORY.into(),name_value:Value::from(FACTORY),storage:MemberStorage::NullableSlot(index),qualname:None})?;
        self.set_attr(class,FACTORY,Value::Object(descriptor))?;
        self.set_attr(class,"__doc__",Value::from(DOC))?;
        for(name,code)in[("__init__",initialize as NativeCode),("__missing__",missing),("__repr__",repr),("__copy__",copy),("copy",copy),("__reduce__",reduce),("__or__",union),("__ror__",reverse_union)] {
            let method=if matches!(name,"__init__"|"__repr__"|"__or__"|"__ror__") {self.slot_wrapper_descriptor(class,name,None,code)?}else{self.method_descriptor(class,name,None,code)?};
            self.set_attr(class,name,Value::Object(method))?;
        }
        let method=self.class_method_descriptor(class,"__class_getitem__",Some("defaultdicts are generic over two types, signifying (respectively) the types of the dictionary's keys and values"),class_getitem)?;
        self.set_attr(class,"__class_getitem__",Value::Object(method))?;
        // A distinct CP getattro wrapper delegates the same generic object lookup.
        let generic=self.get_attr(self.builtin_type(BuiltinType::Object)?,"__getattribute__")?
            .ok_or(RuntimeError::Unsupported("object.__getattribute__ is absent"))?;
        let _generic=self.root(generic.clone())?;
        let method=self.slot_wrapper_descriptor(class,"__getattribute__",None,getattribute)?;
        self.set_attr(class,"__getattribute__",Value::Object(method))
    }
    pub(crate) fn construct_defaultdict(&mut self,arguments:&CallArgs)->RuntimeResult<RootGuard> {
        let call=Signature{varargs:Some("args".into()),varkw:Some("kwargs".into()),..Default::default()}.bind(arguments)?;
        let class=self.builtin_type(BuiltinType::DefaultDict)?;
        let dictionary=self.dictionary_subtype(class)?;
        let root=self.root(Value::Object(dictionary))?;
        initialize_dictionary(self,dictionary,call)?;
        Ok(root)
    }
}
fn receiver(heap:&Heap,environment:Option<ObjectHandle>)->RuntimeResult<ObjectHandle>{
    let value=heap.native_method_receiver(environment)?;
    value.object().filter(|h|heap.kind(*h)==Ok(ObjectKind::Dict)).ok_or_else(||RuntimeError::TypeError("expected defaultdict receiver".into()))
}
fn factory_slot(heap:&Heap,dictionary:ObjectHandle)->RuntimeResult<usize>{
    let owner=heap.builtin_type(BuiltinType::DefaultDict)?;
    let class=heap.type_of(&Value::Object(dictionary))?;
    heap.type_slot_layout(class)?.entries.iter().position(|(base,name)|*base==owner&&name==FACTORY)
        .ok_or(RuntimeError::Unsupported("defaultdict factory slot is absent"))
}
fn factory(heap:&Heap,dictionary:ObjectHandle)->RuntimeResult<Value>{Ok(heap.instance_slot_value(dictionary,factory_slot(heap,dictionary)?)?.unwrap_or(Value::None))}
fn set_factory(heap:&Heap,dictionary:ObjectHandle,value:Option<Value>)->RuntimeResult<()>{heap.store_instance_slot_value(dictionary,factory_slot(heap,dictionary)?,value)}
fn initialize(heap:&mut Heap,env:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{initialize_dictionary(heap,receiver(heap,env)?,call)?;Ok(Value::None)}
fn initialize_dictionary(heap:&mut Heap,dictionary:ObjectHandle,call:BoundCall)->RuntimeResult<()>{
    let _receiver=heap.root(Value::Object(dictionary))?;
    let default=call.varargs.first().cloned();
    if let Some(value)=default.as_ref().filter(|v|**v!=Value::None) {
        let callable=heap.annotation_callable(value)? || (value.object().is_some()&&heap.lookup_type_attr(heap.type_of(value)?,"__call__")?.is_some());
        if !callable{return Err(RuntimeError::TypeError("first argument must be callable or None".into()));}
    }
    // CP validates the factory, publishes it, then delegates to dict.__init__.
    set_factory(heap,dictionary,default)?;
    let sources=call.varargs.get(1..).unwrap_or(&[]);
    if sources.len()>1{return Err(RuntimeError::TypeError(format!("dict expected at most 1 argument, got {}",sources.len())));}
    if let Some(source)=sources.first(){heap.dictionary_update_into(dictionary,source.clone())?;}
    for(key,value)in call.varkw{heap.dict_set(dictionary,Value::from(key),value)?;}
    Ok(())
}
fn missing(heap:&mut Heap,env:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{
    let dictionary=receiver(heap,env)?;
    let key=single_argument(&call,"__missing__")?.clone();
    let default=factory(heap,dictionary)?;
    let _roots=[heap.root(Value::Object(dictionary))?,heap.root(key.clone())?,heap.root(default.clone())?];
    if default==Value::None{return Err(heap.raise(heap.builtin_exception(BuiltinType::KeyError,vec![key],None)?)?);}
    let result=heap.call_value(default,CallArgs::default())?;
    let value=result.get()?;
    // CP 3.14 uses PyDict_SetDefaultRef: preserve a value inserted by
    // the factory, and bypass a subtype __setitem__ override.
    if let Some(existing)=heap.dict_get(dictionary,&key)? {return Ok(existing);}
    heap.dict_set(dictionary,key,value.clone())?;
    Ok(value)
}
fn single_argument<'a>(call:&'a BoundCall,method:&str)->RuntimeResult<&'a Value>{
    if let [value]=call.varargs.as_slice(){if call.varkw.is_empty(){return Ok(value);}}
    if !call.varkw.is_empty(){return Err(RuntimeError::TypeError(format!("defaultdict.{method}() takes no keyword arguments")));}
    Err(RuntimeError::TypeError(format!("defaultdict.{method}() takes exactly one argument ({} given)",call.varargs.len())))
}
fn no_arguments(call:&BoundCall,method:&str)->RuntimeResult<()>{
    if !call.varkw.is_empty(){return Err(RuntimeError::TypeError(format!("defaultdict.{method}() takes no keyword arguments")));}
    if call.varargs.is_empty(){return Ok(());}
    Err(RuntimeError::TypeError(format!("defaultdict.{method}() takes no arguments ({} given)",call.varargs.len())))
}
fn repr(heap:&mut Heap,env:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{
    no_arguments(&call,"__repr__")?;
    let dictionary=receiver(heap,env)?;
    let name=heap.type_metadata(heap.type_of(&Value::Object(dictionary))?)?.name;
    // Dict repr runs first; a callback may change the factory before it is read.
    let entries=crate::ops::dictionary_representation(heap,dictionary)?;
    let default=factory(heap,dictionary)?;
    let _default=heap.root(default.clone())?;
    let rendered=if let Some(handle)=default.object(){
        match heap.begin_mapping_repr(1,handle)?{Some(_guard)=>representation_value(heap,&default)?,None=>"...".into()}
    }else{representation_value(heap,&default)?};
    Ok(Value::from(format!("{name}({rendered}, {entries})")))
}
fn copy(heap:&mut Heap,env:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{no_arguments(&call,"copy")?;let dictionary=receiver(heap,env)?;new_mapping(heap,dictionary,Value::Object(dictionary))?.get()}
fn new_mapping(heap:&mut Heap,dictionary:ObjectHandle,source:Value)->RuntimeResult<RootGuard>{
    let class=heap.type_of(&Value::Object(dictionary))?;
    let mut args=CallArgs::default();args.positional(factory(heap,dictionary)?);args.positional(source);heap.call_value(Value::Object(class),args)
}
fn union(heap:&mut Heap,env:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{combine(heap,env,call,false)}
fn reverse_union(heap:&mut Heap,env:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{combine(heap,env,call,true)}
fn combine(heap:&mut Heap,env:Option<ObjectHandle>,call:BoundCall,reverse:bool)->RuntimeResult<Value>{
    let dictionary=receiver(heap,env)?;
    let other=single_argument(&call,if reverse{"__ror__"}else{"__or__"})?;
    let Some(other)=other.object().filter(|object|heap.kind(*object)==Ok(ObjectKind::Dict))else{return Ok(Value::NotImplemented);};
    let(first,last)=if reverse{(other,dictionary)}else{(dictionary,other)};
    let selected=if reverse && heap.is_subclass(heap.type_of(&Value::Object(other))?,heap.builtin_type(BuiltinType::DefaultDict)?)? {other}else{dictionary};
    let result=new_mapping(heap,selected,Value::Object(first))?;
    let value=result.get()?;
    let object=value.object().filter(|h|heap.kind(*h)==Ok(ObjectKind::Dict)).ok_or_else(||RuntimeError::TypeError("defaultdict union must construct a dict".into()))?;
    heap.dictionary_update_into(object,Value::Object(last))?;Ok(value)
}
fn reduce(heap:&mut Heap,env:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{
    no_arguments(&call,"__reduce__")?;let dictionary=receiver(heap,env)?;
    let class=heap.type_of(&Value::Object(dictionary))?;let default=factory(heap,dictionary)?;
    let arguments=heap.tuple(if default==Value::None{vec![]}else{vec![default]})?;
    let arguments=heap.root(Value::Object(arguments))?;
    let method=heap.get_attribute(Value::Object(dictionary),"items")?;
    let view=heap.call_value(method.get()?,CallArgs::default())?;
    let iterator=get_iterator(heap,view.get()?)?;
    Ok(Value::Object(heap.tuple(vec![Value::Object(class),arguments.get()?,Value::None,Value::None,iterator.get()?])?))
}
fn class_getitem(heap:&mut Heap,env:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{
    let class=heap.native_method_receiver(env)?;
    Ok(Value::Object(heap.generic_alias(class,single_argument(&call,"__class_getitem__")?.clone(),false)?))
}
fn getattribute(heap:&mut Heap,env:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{
    let receiver=Value::Object(receiver(heap,env)?);
    let name=single_argument(&call,"__getattribute__")?;
    let name=heap.native_unicode(name)?.ok_or_else(||RuntimeError::TypeError("attribute name must be string".into()))?;
    heap.object_getattribute(receiver,&name)?.get()
}
