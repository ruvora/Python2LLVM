//! Native immutable time.struct_time storage, with nine sequence fields and
//! two named fields retained separately, as in Python's struct sequence.
use super::*;
use crate::{Argument, BindError};
pub(crate) const TIME_FIELDS:[&str;11]=["tm_year","tm_mon","tm_mday","tm_hour","tm_min","tm_sec","tm_wday","tm_yday","tm_isdst","tm_zone","tm_gmtoff"];
pub(crate) const TIME_LABELS:[&str;9]=["tm_year=","tm_mon=","tm_mday=","tm_hour=","tm_min=","tm_sec=","tm_wday=","tm_yday=","tm_isdst="];
impl Heap {
    pub(crate) fn allocate_time_struct(&self,values:Vec<Value>,zone:Value,offset:Value)->RuntimeResult<ObjectHandle>{
        if values.len()!=9{return Err(RuntimeError::TypeError("native struct_time requires nine sequence fields".into()));}
        let mut attributes=TIME_FIELDS[..9].iter().zip(&values).map(|(name,v)|((*name).into(),v.clone())).collect::<Vec<_>>();
        attributes.push(("tm_zone".into(),zone));attributes.push(("tm_gmtoff".into(),offset));
        let info=crate::NativeStatResult{values,attributes};for v in info.edges(){self.validate(&v)?;}
        self.allocate(Object::TimeStruct(info))
    }
    pub(crate) fn time_struct_info(&self,h:ObjectHandle)->RuntimeResult<crate::NativeStatResult>{
        let state=self.state.try_borrow().map_err(|_|RuntimeError::BorrowConflict)?;let index=state.validate_handle(h)?;
        let Object::TimeStruct(info)=state.slots[index].object.as_ref().unwrap()else{return Err(RuntimeError::TypeError("expected time.struct_time".into()))};let info=info.clone();drop(state);self.pin_values(&info.edges())?;Ok(info)
    }
    pub(crate) fn time_struct_representation(&self,h:ObjectHandle)->RuntimeResult<String>{
        let values=self.time_struct_info(h)?.values;
        let parts=TIME_LABELS.iter().zip(values).map(|(label,value)|Ok(format!("{label}{}",crate::representation_value(self,&value)?))).collect::<RuntimeResult<Vec<_>>>()?;
        Ok(format!("time.struct_time({})",parts.join(", ")))
    }
    pub(crate) fn initialize_time_struct_type(&self,class:ObjectHandle)->RuntimeResult<()>{
        for (name,n)in[("n_fields",11i64),("n_sequence_fields",9),("n_unnamed_fields",0)]{self.set_attr(class,name,Value::from(n))?;}
        let names=self.tuple(TIME_FIELDS[..9].iter().map(|name|Value::from(*name)).collect())?;let _names=self.root(Value::Object(names))?;self.set_attr(class,"__match_args__",Value::Object(names))
    }
    pub(crate) fn time_struct_attribute(&mut self,h:ObjectHandle,name:&str)->RuntimeResult<RootGuard>{
        if name=="__class__"{return self.root(Value::Object(self.builtin_type(BuiltinType::TimeStruct)?));}
        if let Some((_,v))=self.time_struct_info(h)?.attributes.iter().find(|(key,_)|key==name){return self.root(v.clone());}
        let class=self.builtin_type(BuiltinType::TimeStruct)?;
        if let Some(v)=self.lookup_type_attr(class,name)?{return self.descriptor_get(v,Some(Value::Object(h)),class);}
        if ["__reduce__","__replace__"].contains(&name){return Err(RuntimeError::Unsupported("native struct_time reduction/replacement descriptors are not implemented"));}
        Err(RuntimeError::AttributeMissing{object:h,name:name.into()})
    }
    pub(crate) fn readonly_time_struct(&self,h:ObjectHandle,name:&str)->RuntimeResult<()>{
        self.time_struct_info(h)?;let msg=if TIME_FIELDS.contains(&name){"readonly attribute".into()}else{format!("'time.struct_time' object has no attribute '{name}'")};
        let error=self.builtin_exception(BuiltinType::AttributeError,vec![Value::from(msg)],None)?;Err(self.raise(error)?)
    }
    pub(crate) fn construct_time_struct(&self,args:&crate::CallArgs)->RuntimeResult<RootGuard>{
        let call=crate::Signature{parameters:vec![crate::Parameter::required("sequence",crate::ParameterKind::PositionalOrKeyword),crate::Parameter::defaulted("dict",crate::ParameterKind::PositionalOrKeyword,Value::None)],..Default::default()}.bind(args).map_err(|error|RuntimeError::TypeError(match error {
            BindError::MissingRequired(_)=>"structseq() missing required argument 'sequence' (pos 1)".into(),
            BindError::TooManyPositional{supplied,..}=>format!("structseq() takes at most 2 arguments ({supplied} given)"),
            BindError::UnexpectedKeyword(name)=>format!("structseq() got an unexpected keyword argument '{name}'"),
            BindError::MultipleValues(name)=>format!("argument for structseq() given by name ('{name}') and position ({})",if name=="sequence"{1}else{2}),
            other=>format!("{other:?}"),
        }))?;
        let sequence=call.get("sequence").unwrap().clone();let _sequence=self.root(sequence.clone())?;
        let dictionary=call.get("dict").unwrap().clone();let _dict=self.root(dictionary.clone())?;
        let dictionary_given=args.arguments.iter().filter(|arg|matches!(arg,Argument::Positional(_))).count()>1||args.arguments.iter().any(|arg|matches!(arg,Argument::Keyword(name,_)if name=="dict"));
        if dictionary_given && !dictionary.object().is_some_and(|h|self.kind(h)==Ok(ObjectKind::Dict)){
            return Err(RuntimeError::TypeError("time.struct_time() takes a dict as second arg, if any".into()));
        }
        let tuple=self.tuple_construct(self.builtin_type(BuiltinType::Tuple)?,Some(sequence))?;
        let _tuple=self.root(tuple.clone())?;
        let fields=self.tuple_items(tuple.object().expect("tuple constructor returns tuple"))?;
        if fields.len()<9{return Err(RuntimeError::TypeError(format!("time.struct_time() takes an at least 9-sequence ({}-sequence given)",fields.len())));}
        if fields.len()>11{return Err(RuntimeError::TypeError(format!("time.struct_time() takes an at most 11-sequence ({}-sequence given)",fields.len())));}
        if let Some(dict)=dictionary.object(){
            for (key,_) in self.dict_items(dict)? {
                if !matches!(key,Value::Unicode(ref text) if TIME_FIELDS[fields.len()..].contains(&text.as_ref())){
                    return Err(RuntimeError::TypeError("time.struct_time() got duplicate or unexpected field name(s)".into()));
                }
            }
        }
        let extra=|i:usize|->RuntimeResult<Value>{if let Some(v)=fields.get(i){return Ok(v.clone())}if let Some(h)=dictionary.object(){return Ok(self.dict_get(h,&Value::from(TIME_FIELDS[i]))?.unwrap_or(Value::None));}Ok(Value::None)};
        let zone=extra(9)?;let offset=extra(10)?;let h=self.allocate_time_struct(fields[..9].to_vec(),zone,offset)?;self.root(Value::Object(h))
    }
}
