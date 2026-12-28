use super::*;

/// Per-type physical capabilities, independent of mutable class attributes.
/// Named storage is indexed independently from dictionary attributes.
#[derive(Clone, Debug)]
pub(crate) struct NativeSlotLayout {
    pub dictionary: bool,
    pub weakrefs: bool,
    pub entries: Vec<(ObjectHandle, String)>,
    pub solid_base: Option<ObjectHandle>,
}
impl Default for NativeSlotLayout {
    fn default() -> Self {
        Self {
            dictionary: true,
            weakrefs: true,
            entries: Vec::new(),
            solid_base: None,
        }
    }
}
impl Heap {
    pub(crate) fn initialize_builtin_exception_layout(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        let Some(base) = self.cached_builtin_type(BuiltinType::BaseException)? else {
            return Ok(());
        };
        if !self.is_subclass(class, base)? {
            return Ok(());
        }
        let mut layout = self.type_slot_layout(class)?;
        layout.dictionary = true;
        layout.weakrefs = kind == BuiltinType::ExceptionGroup;
        if kind == BuiltinType::BaseException {
            layout.solid_base = Some(class);
        }
        self.store_type_slot_layout(class, layout)
    }

    pub(crate) fn merge_slot_solid_base(
        &self,
        layout: &mut NativeSlotLayout,
        candidate: Option<ObjectHandle>,
    ) -> RuntimeResult<()> {
        if let Some(candidate) = candidate {
            match layout.solid_base {
                None => layout.solid_base = Some(candidate),
                Some(current) if self.is_subclass(candidate, current)? => {
                    layout.solid_base = Some(candidate)
                }
                Some(current) if self.is_subclass(current, candidate)? => {}
                _ => {
                    return Err(RuntimeError::TypeError(
                        "multiple bases have instance lay-out conflict".into(),
                    ))
                }
            }
        }
        Ok(())
    }

    pub(crate) fn instance_weakref_attribute(&self, target: ObjectHandle) -> RuntimeResult<Value> {
        Ok(self.weak_references_for(&Value::Object(target))?.into_iter().next().unwrap_or(Value::None))
    }

    pub(crate) fn allocate_member_descriptor(
        &self,
        info: crate::member_descriptors::MemberDescriptorInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::MemberDescriptor(info))
    }
    pub(crate) fn member_descriptor_info(
        &self,
        h: ObjectHandle,
    ) -> RuntimeResult<crate::member_descriptors::MemberDescriptorInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::MemberDescriptor(info) = state.slots[i].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected member descriptor".into()));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(&[Value::Object(info.owner)])?;
        Ok(info)
    }
    pub(crate) fn member_descriptor_qualname(&self, h: ObjectHandle) -> RuntimeResult<Value> {
        let info = self.member_descriptor_info(h)?;
        if let Some(name) = info.qualname {
            return Ok(name);
        }
        let name = Value::from(format!("{}.{}", self.type_qualname(info.owner)?, info.name));
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::MemberDescriptor(info) = state.slots[i].object.as_mut().unwrap() else {
            unreachable!()
        };
        Ok(info.qualname.get_or_insert(name).clone())
    }
    pub(crate) fn instance_slot_value(
        &self,
        h: ObjectHandle,
        index: usize,
    ) -> RuntimeResult<Option<Value>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let slot_values: &[Option<Value>] = match state.slots[i].object.as_ref().unwrap() {
            Object::Instance { slot_values, .. } => slot_values,
            Object::Exception { slot_values, .. } => slot_values,
            Object::Dict(info) => &info.slot_values,
            Object::List(info) => &info.slot_values,
            Object::Set(info) | Object::FrozenSet(info) => &info.subtype.as_ref()
                .ok_or(RuntimeError::Unsupported("exact set values have no instance slots"))?.slots,
            Object::GenericAlias(info) => &info.slot_values,
            Object::UnicodeSubclass(info) => &info.slot_values,
            Object::WeakReference(info) => &info.slot_values,
            Object::Property(info) => &info.slot_values,
            Object::ClassMethod(info) | Object::StaticMethod(info) => &info.slot_values,
            _ => {
                return Err(RuntimeError::Unsupported(
                    "slot values for this native layout are not implemented",
                ))
            }
        };
        let value = slot_values
            .get(index)
            .ok_or(RuntimeError::Unsupported(
                "slot index does not belong to the native instance layout",
            ))?
            .clone();
        drop(state);
        self.pin_values(&value.clone().into_iter().collect::<Vec<_>>())?;
        Ok(value)
    }
    pub(crate) fn store_instance_slot_value(
        &self,
        h: ObjectHandle,
        index: usize,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        if let Some(value) = &value {
            self.validate(value)?;
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let slot_values: &mut [Option<Value>] = match state.slots[i].object.as_mut().unwrap() {
            Object::Instance { slot_values, .. } => slot_values,
            Object::Exception { slot_values, .. } => slot_values,
            Object::Dict(info) => &mut info.slot_values,
            Object::List(info) => &mut info.slot_values,
            Object::Set(info) | Object::FrozenSet(info) => &mut info.subtype.as_mut()
                .ok_or(RuntimeError::Unsupported("exact set values have no instance slots"))?.slots,
            Object::GenericAlias(info) => &mut info.slot_values,
            Object::UnicodeSubclass(info) => &mut info.slot_values,
            Object::WeakReference(info) => &mut info.slot_values,
            Object::Property(info) => &mut info.slot_values,
            Object::ClassMethod(info) | Object::StaticMethod(info) => &mut info.slot_values,
            _ => {
                return Err(RuntimeError::Unsupported(
                    "slot values for this native layout are not implemented",
                ))
            }
        };
        *slot_values.get_mut(index).ok_or(RuntimeError::Unsupported(
            "slot index does not belong to the native instance layout",
        ))? = value;
        Ok(())
    }
    pub(crate) fn replace_slot_dictionary(
        &self,
        h: ObjectHandle,
        dictionary: ObjectHandle,
    ) -> RuntimeResult<()> {
        if self.kind(h)?==ObjectKind::GenericAlias{return self.replace_generic_alias_dictionary(h,dictionary);}
        if !self.type_has_instance_dictionary(self.type_of(&Value::Object(h))?)? {
            return Err(RuntimeError::AttributeMissing {
                object: h,
                name: "__dict__".into(),
            });
        }
        if self.kind(dictionary)? != ObjectKind::Dict {
            return Err(RuntimeError::TypeError(
                "__dict__ must be set to a dictionary".into(),
            ));
        }
        match self.kind(h)? {
            ObjectKind::WeakReference => return self.replace_weak_reference_dictionary(h, dictionary),
            ObjectKind::Instance | ObjectKind::Exception | ObjectKind::IntSubclass | ObjectKind::UnicodeSubclass => {
                return self.replace_instance_dictionary(h, dictionary)
            }
            ObjectKind::Tuple => return self.replace_tuple_dictionary(h,dictionary),
            ObjectKind::List => return self.replace_list_dictionary(h,dictionary),
            ObjectKind::Set | ObjectKind::FrozenSet => return self.replace_set_instance_dictionary(h, dictionary),
            ObjectKind::Property | ObjectKind::ClassMethod | ObjectKind::StaticMethod => {
                return self.replace_descriptor_dictionary(h, dictionary)
            }
            _ => {}
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        match state.slots[i].object.as_mut().unwrap() {
            Object::Dict(info) => {
                info.attribute_dictionary = Some(dictionary);
                Ok(())
            }
            _ => Err(RuntimeError::Unsupported(
                "dictionary replacement for this native layout is not implemented",
            )),
        }
    }
    pub(crate) fn type_slot_layout(&self, class: ObjectHandle) -> RuntimeResult<NativeSlotLayout> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(class)?;
        let Object::Type { slot_layout, .. } = state.slots[i].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected type".into()));
        };
        let layout = slot_layout.clone();
        drop(state);
        self.pin_values(
            &layout
                .entries
                .iter()
                .map(|(owner, _)| Value::Object(*owner))
                .chain(layout.solid_base.map(Value::Object))
                .collect::<Vec<_>>(),
        )?;
        Ok(layout)
    }
    pub(crate) fn store_type_slot_layout(
        &self,
        class: ObjectHandle,
        layout: NativeSlotLayout,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(class)?;
        let Object::Type { slot_layout, .. } = state.slots[i].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected type".into()));
        };
        *slot_layout = layout;
        Ok(())
    }
    pub(crate) fn type_has_instance_dictionary(&self, class: ObjectHandle) -> RuntimeResult<bool> {
        Ok(self.type_slot_layout(class)?.dictionary)
    }
    pub(crate) fn type_has_weakrefs(&self, class: ObjectHandle) -> RuntimeResult<bool> {
        Ok(self.type_slot_layout(class)?.weakrefs)
    }
}
