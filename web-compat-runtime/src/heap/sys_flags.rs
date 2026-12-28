//! Real immutable native process flags. These describe pyrustc's execution
//! policy, independently of the build-time CPython process or Rust -O setting.
use super::*;

const NAMES: [&str; 21] = [
    "debug", "inspect", "interactive", "optimize", "dont_write_bytecode",
    "no_user_site", "no_site", "ignore_environment", "verbose", "bytes_warning",
    "quiet", "hash_randomization", "isolated", "dev_mode", "utf8_mode",
    "warn_default_encoding", "safe_path", "int_max_str_digits", "gil",
    "thread_inherit_context", "context_aware_warnings",
];
const SEQUENCE_FIELDS: usize = 18;

impl Heap {
    pub(crate) fn native_sys_flags(&self) -> RuntimeResult<ObjectHandle> {
        // No Python bytecode/site initialization/environment flag parser or
        // randomized hash table runs in this native runtime. Strings are UTF-8
        // scalar values and integer conversion currently has no digit limit.
        // Rust optimization does not remove Python assertions/docstrings.
        let mut values = vec![Value::from(0i64); NAMES.len()];
        for index in [4, 5, 6, 7, 14] { values[index] = Value::from(1i64); }
        values[13] = Value::Bool(false);
        values[16] = Value::Bool(true);
        let info = crate::NativeStatResult {
            values: values[..SEQUENCE_FIELDS].to_vec(),
            attributes: NAMES.iter().zip(values).map(|(name,value)|((*name).into(),value)).collect(),
        };
        self.allocate(Object::SysFlags(info))
    }
    fn sys_flags_info(&self, h: ObjectHandle) -> RuntimeResult<crate::NativeStatResult> {
        let state = self.state.try_borrow().map_err(|_|RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(h)?;
        let Object::SysFlags(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected sys.flags".into()));
        };
        Ok(info.clone())
    }
    pub(crate) fn initialize_sys_flags_type(&self, class: ObjectHandle) -> RuntimeResult<()> {
        for (name,value) in [("n_fields",21i64),("n_sequence_fields",18),("n_unnamed_fields",0)] {
            self.set_attr(class,name,Value::from(value))?;
        }
        let names = self.tuple(NAMES[..SEQUENCE_FIELDS].iter().map(|name|Value::from(*name)).collect())?;
        let _names = self.root(Value::Object(names))?;
        self.set_attr(class,"__match_args__",Value::Object(names))?;
        self.set_attr(class,"__doc__",Value::from("Immutable native process configuration; values describe pyrustc rather than the build-time Python interpreter."))
    }
    pub(crate) fn sys_flags_attribute(&self,h:ObjectHandle,name:&str)->RuntimeResult<RootGuard> {
        if name=="__class__" {return self.root(Value::Object(self.builtin_type(BuiltinType::SysFlags)?));}
        let info=self.sys_flags_info(h)?;
        if let Some((_,value))=info.attributes.iter().find(|(key,_)|key==name) {return self.root(value.clone());}
        let class=self.builtin_type(BuiltinType::SysFlags)?;
        if let Some(value)=self.lookup_type_attr(class,name)? {return self.root(value);}
        if ["__reduce__","__replace__"].contains(&name) {
            return Err(RuntimeError::Unsupported("native sys.flags reduction/replacement descriptors are not implemented"));
        }
        Err(RuntimeError::AttributeMissing{object:h,name:name.into()})
    }
    pub(crate) fn readonly_sys_flags_attribute(&self,h:ObjectHandle,name:&str)->RuntimeResult<()> {
        self.sys_flags_info(h)?;
        let message=if NAMES.contains(&name){"readonly attribute".into()}else{format!("'sys.flags' object has no attribute '{name}'")};
        let error=self.builtin_exception(BuiltinType::AttributeError,vec![Value::from(message)],None)?;
        Err(self.raise(error)?)
    }
    pub(crate) fn sys_flags_representation(&self,h:ObjectHandle)->RuntimeResult<String> {
        let info=self.sys_flags_info(h)?;
        let mut parts=Vec::with_capacity(SEQUENCE_FIELDS);
        for (name,value) in info.attributes.iter().take(SEQUENCE_FIELDS) {
            parts.push(format!("{name}={}",crate::representation_value(self,value)?));
        }
        Ok(format!("sys.flags({})",parts.join(", ")))
    }
}
