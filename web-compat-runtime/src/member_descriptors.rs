//! Real data descriptors for independently stored Python slot values.
use crate::*;
#[derive(Clone, Debug)]
pub(crate) struct MemberDescriptorInfo {
    pub owner: ObjectHandle,
    pub name: String,
    pub name_value: Value,
    pub storage: MemberStorage,
    pub qualname: Option<Value>,
}
#[derive(Clone, Copy, Debug)]
pub(crate) enum MemberStorage {
    Slot(usize),
    NullableSlot(usize),
    TypeBase,
    TupleItem(usize, &'static str),
    GroupMessage,
    GroupExceptions,
    ImportError(crate::import_errors::ImportErrorMember),
    GenericAliasOrigin,
    GenericAliasArgs,
    GenericAliasUnpacked,
    ForwardRefSlot,
    WeakReferenceCallback,
}
impl Heap {
    pub(crate) fn member_descriptor_get(
        &self,
        descriptor: ObjectHandle,
        instance: Option<Value>,
    ) -> RuntimeResult<RootGuard> {
        let _descriptor = self.root(Value::Object(descriptor))?;
        let info = self.member_descriptor_info(descriptor)?;
        let Some(value) = instance.filter(|v| *v != Value::None) else {
            return self.root(Value::Object(descriptor));
        };
        let _value = self.root(value.clone())?;
        self.check_member_receiver(&info, &value)?;
        let handle = value.object().unwrap();
        let value=match info.storage {
            MemberStorage::Slot(index)=>self.instance_slot_value(handle,index)?.ok_or_else(||RuntimeError::AttributeMissing{object:handle,name:info.name})?,
            MemberStorage::NullableSlot(index)=>self.instance_slot_value(handle,index)?.unwrap_or(Value::None),
            MemberStorage::TypeBase => self.type_primary_base(handle)?.map_or(Value::None, Value::Object),
            MemberStorage::TupleItem(index, _) => self.tuple_items(handle)?.get(index).cloned()
                .ok_or(RuntimeError::Unsupported("tuple member is outside the native layout"))?,
            MemberStorage::GroupMessage=>self.exception_group_info(handle)?.ok_or_else(||RuntimeError::TypeError("expected BaseExceptionGroup instance".into()))?.message,
            MemberStorage::GroupExceptions=>Value::Object(self.exception_group_children(handle)?),
            MemberStorage::ImportError(member) => self.import_error_member(handle, member)?,
            MemberStorage::GenericAliasOrigin=>self.generic_alias_info(handle)?.origin,
            MemberStorage::GenericAliasArgs=>Value::Object(self.generic_alias_info(handle)?.arguments),
            MemberStorage::GenericAliasUnpacked=>Value::Bool(self.generic_alias_info(handle)?.unpacked),
            MemberStorage::ForwardRefSlot => self.forward_ref_member_value(handle, &info.name)?,
            MemberStorage::WeakReferenceCallback => self.weak_reference_info(handle)?.callback.unwrap_or(Value::None),
        };
        self.root(value)
    }
    pub(crate) fn assign_member_descriptor(
        &self,
        descriptor: ObjectHandle,
        instance: Value,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        let _roots = [
            self.root(Value::Object(descriptor))?,
            self.root(instance.clone())?,
        ];
        let _value = value.as_ref().map(|v| self.root(v.clone())).transpose()?;
        let info = self.member_descriptor_info(descriptor)?;
        self.check_member_receiver(&info, &instance)?;
        let handle = instance.object().unwrap();
        if matches!(info.storage, MemberStorage::ForwardRefSlot) {
            return match value {
                Some(value) => self.set_forward_ref_attribute(handle, &info.name, value),
                None => self.delete_forward_ref_member(handle, &info.name),
            };
        }
        if let MemberStorage::ImportError(member) = info.storage {
            return self.store_import_error_member(handle, member, value.unwrap_or(Value::None));
        }
        let (index,nullable)=match info.storage {MemberStorage::Slot(index)=>(index,false),MemberStorage::NullableSlot(index)=>(index,true),_=>{
            let error=self.builtin_exception(BuiltinType::AttributeError,vec![Value::from("readonly attribute")],None)?;
            return Err(self.raise(error)?);
        }};
        if !nullable && value.is_none() && self.instance_slot_value(handle, index)?.is_none() {
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: info.name,
            });
        }
        self.store_instance_slot_value(handle, index, value)
    }
    fn check_member_receiver(
        &self,
        info: &MemberDescriptorInfo,
        value: &Value,
    ) -> RuntimeResult<()> {
        let actual = self.type_of(value)?;
        if !self.is_subclass(actual, info.owner)? {
            return Err(RuntimeError::TypeError(format!(
                "descriptor '{}' for '{}' objects doesn't apply to a '{}' object",
                info.name,
                self.type_metadata(info.owner)?.name,
                self.type_metadata(actual)?.name
            )));
        }
        Ok(())
    }
    pub(crate) fn member_descriptor_representation(
        &self,
        h: ObjectHandle,
    ) -> RuntimeResult<String> {
        let info = self.member_descriptor_info(h)?;
        Ok(format!(
            "<member '{}' of '{}' objects>",
            info.name,
            if matches!(info.storage,MemberStorage::NullableSlot(_) | MemberStorage::TupleItem(..) | MemberStorage::WeakReferenceCallback) {format!("{}.{}",self.type_metadata(info.owner)?.module,self.type_metadata(info.owner)?.name)} else {self.type_metadata(info.owner)?.name}
        ))
    }
    pub(crate) fn member_descriptor_attribute(
        &mut self,
        h: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let _root = self.root(Value::Object(h))?;
        let info = self.member_descriptor_info(h)?;
        let class = self.builtin_type(BuiltinType::MemberDescriptor)?;
        let value = match name {
            "__name__" => Some(info.name_value),
            "__objclass__" => Some(Value::Object(info.owner)),
            "__class__" => Some(Value::Object(class)),
            "__doc__" => Some(match info.storage {
                MemberStorage::NullableSlot(_) => Value::from("Factory for default value called by __missing__()."),
                MemberStorage::GroupMessage => Value::from("exception group message"),
                MemberStorage::GroupExceptions => Value::from("nested exceptions"),
                MemberStorage::ImportError(member) => Value::from(member.doc()),
                MemberStorage::TupleItem(_, doc) => Value::from(doc),
                MemberStorage::Slot(_) | MemberStorage::GenericAliasOrigin | MemberStorage::GenericAliasArgs
                | MemberStorage::GenericAliasUnpacked | MemberStorage::ForwardRefSlot
                | MemberStorage::TypeBase | MemberStorage::WeakReferenceCallback => Value::None,
            }),
            "__qualname__" => Some(self.member_descriptor_qualname(h)?),
            _ => None,
        };
        if let Some(v) = value {
            return self.root(v);
        }
        if let Some(v) = self.lookup_type_attr(class, name)? {
            return self.descriptor_get(v, Some(Value::Object(h)), class);
        }
        Err(RuntimeError::AttributeMissing {
            object: h,
            name: name.into(),
        })
    }
    pub(crate) fn initialize_member_descriptor_type(
        &self,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        for (name, code) in [
            ("__get__", get as NativeCode),
            ("__set__", set),
            ("__delete__", delete),
            ("__repr__", repr),
        ] {
            let method = self.slot_wrapper_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(method))?;
        }
        Ok(())
    }
    pub(crate) fn mutate_member_descriptor_attribute(
        &self,
        h: ObjectHandle,
        name: &str,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        let _root = self.root(Value::Object(h))?;
        let _value = value.as_ref().map(|v| self.root(v.clone())).transpose()?;
        if name == "__class__" {
            let Some(value) = value else {
                return Err(RuntimeError::TypeError(
                    "can't delete __class__ attribute".into(),
                ));
            };
            if !value
                .object()
                .is_some_and(|h| self.kind(h) == Ok(ObjectKind::Type))
            {
                return Err(RuntimeError::TypeError(format!(
                    "__class__ must be set to a class, not '{}' object",
                    self.type_metadata(self.type_of(&value)?)?.name
                )));
            }
            return Err(RuntimeError::TypeError(
                "__class__ assignment only supported for mutable types or ModuleType subclasses"
                    .into(),
            ));
        }
        let known = self
            .lookup_type_attr(self.builtin_type(BuiltinType::MemberDescriptor)?, name)?
            .is_some();
        let message=match name{"__name__"|"__objclass__"=>"readonly attribute".into(),"__doc__"|"__qualname__"=>format!("attribute '{name}' of 'member_descriptor' objects is not writable"),_ if known=>format!("'member_descriptor' object attribute '{name}' is read-only"),_=>format!("'member_descriptor' object has no attribute '{name}' and no __dict__ for setting new attributes")};
        let error = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(message)],
            None,
        )?;
        Err(self.raise(error)?)
    }
}
fn receiver(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: &BoundCall,
    name: &str,
    n: std::ops::RangeInclusive<usize>,
) -> RuntimeResult<ObjectHandle> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "wrapper {name}() takes no keyword arguments"
        )));
    }
    let value = heap.native_method_receiver(env)?;
    let h = value
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::MemberDescriptor))
        .ok_or_else(|| {
            RuntimeError::TypeError("member_descriptor wrapper requires a member_descriptor".into())
        })?;
    if !n.contains(&call.varargs.len()) {
        let count = call.varargs.len();
        let message = match name {
            "__get__" => format!(
                "__get__ expected at {} {} argument{}, got {count}",
                if count < *n.start() { "least" } else { "most" },
                if count < *n.start() {
                    n.start()
                } else {
                    n.end()
                },
                if count < *n.start() { "" } else { "s" }
            ),
            "__set__" => format!("__set__ expected 2 arguments, got {count}"),
            _ => format!(
                "expected {} argument{}, got {count}",
                n.start(),
                if *n.start() == 1 { "" } else { "s" }
            ),
        };
        return Err(RuntimeError::TypeError(message));
    }
    Ok(h)
}
fn get(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, "__get__", 1..=2)?;
    if call.varargs[0] == Value::None && call.varargs.get(1).is_none_or(|v| *v == Value::None) {
        return Err(RuntimeError::TypeError(
            "__get__(None, None) is invalid".into(),
        ));
    }
    heap.member_descriptor_get(h, Some(call.varargs[0].clone()))?
        .get()
}
fn set(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, "__set__", 2..=2)?;
    heap.assign_member_descriptor(h, call.varargs[0].clone(), Some(call.varargs[1].clone()))?;
    Ok(Value::None)
}
fn delete(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, "__delete__", 1..=1)?;
    heap.assign_member_descriptor(h, call.varargs[0].clone(), None)?;
    Ok(Value::None)
}
fn repr(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let h = receiver(heap, env, &call, "__repr__", 0..=0)?;
    Ok(Value::from(heap.member_descriptor_representation(h)?))
}
