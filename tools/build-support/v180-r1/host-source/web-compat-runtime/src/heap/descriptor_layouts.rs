use super::*;
#[derive(Clone, Debug)]
pub(super) struct MethodDecorator {
    pub slot_values:Vec<Option<Value>>,
    pub class: ObjectHandle,
    pub wrapped: Value,
    pub dictionary: ObjectHandle,
}
impl MethodDecorator {
    pub(super) fn edges(&self) -> Vec<Value> {
        vec![
            Value::Object(self.class),
            self.wrapped.clone(),
            Value::Object(self.dictionary),
        ].into_iter().chain(self.slot_values.iter().flatten().cloned()).collect()
    }
}
#[derive(Clone, Debug)]
pub(super) struct PropertyObject {
    pub slot_values:Vec<Option<Value>>,
    pub class: ObjectHandle,
    pub info: crate::PropertyInfo,
    pub dictionary: Option<ObjectHandle>,
}
impl PropertyObject {
    pub(super) fn edges(&self) -> Vec<Value> {
        [
            self.info.fget.clone(),
            self.info.fset.clone(),
            self.info.fdel.clone(),
            self.info.doc.clone(),
            Value::Object(self.class),
        ]
        .into_iter()
        .chain(self.info.name.iter().cloned())
        .chain(self.dictionary.map(Value::Object))
        .chain(self.slot_values.iter().flatten().cloned())
        .collect()
    }
}
impl Heap {
    pub(crate) fn allocate_method_decorator(
        &self,
        class: ObjectHandle,
        wrapped: Value,
    ) -> RuntimeResult<ObjectHandle> {
        self.validate(&wrapped)?;
        let dictionary = self.dict()?;
        let info = MethodDecorator {
            slot_values:vec![None;self.type_slot_layout(class)?.entries.len()],
            class,
            wrapped,
            dictionary,
        };
        if self.is_subclass(class, self.builtin_type(BuiltinType::ClassMethod)?)? {
            self.allocate(Object::ClassMethod(info))
        } else if self.is_subclass(class, self.builtin_type(BuiltinType::StaticMethod)?)? {
            self.allocate(Object::StaticMethod(info))
        } else {
            Err(RuntimeError::TypeError(
                "not a method decorator subtype".into(),
            ))
        }
    }
    pub(crate) fn decorator_value(&self, h: ObjectHandle) -> RuntimeResult<Value> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let value = match state.slots[i].object.as_ref().unwrap() {
            Object::ClassMethod(info) | Object::StaticMethod(info) => info.wrapped.clone(),
            _ => return Err(RuntimeError::TypeError("expected method decorator".into())),
        };
        drop(state);
        self.pin_values(std::slice::from_ref(&value))?;
        Ok(value)
    }
    pub(crate) fn store_decorator_value(&self, h: ObjectHandle, value: Value) -> RuntimeResult<()> {
        self.validate(&value)?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        match state.slots[i].object.as_mut().unwrap() {
            Object::ClassMethod(info) | Object::StaticMethod(info) => info.wrapped = value,
            _ => return Err(RuntimeError::TypeError("expected method decorator".into())),
        };
        Ok(())
    }
    pub(crate) fn descriptor_layout_class(&self, h: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let class = match state.slots[i].object.as_ref().unwrap() {
            Object::ClassMethod(info) | Object::StaticMethod(info) => info.class,
            Object::Property(info) => info.class,
            _ => Err(RuntimeError::TypeError(
                "expected native descriptor layout".into(),
            ))?,
        };
        drop(state);
        self.pin_values(&[Value::Object(class)])?;
        Ok(class)
    }
    pub(crate) fn descriptor_layout_dictionary(
        &self,
        h: ObjectHandle,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let dictionary = match state.slots[i].object.as_ref().unwrap() {
            Object::ClassMethod(info) | Object::StaticMethod(info) => Some(info.dictionary),
            Object::Property(info) => info.dictionary,
            _ => Err(RuntimeError::TypeError(
                "expected native descriptor layout".into(),
            ))?,
        };
        drop(state);
        if let Some(h) = dictionary {
            self.pin_values(&[Value::Object(h)])?;
        }
        Ok(dictionary)
    }
    pub(crate) fn replace_descriptor_dictionary(
        &self,
        h: ObjectHandle,
        dictionary: ObjectHandle,
    ) -> RuntimeResult<()> {
        if self.kind(dictionary)? != ObjectKind::Dict {
            return Err(RuntimeError::TypeError(
                "__dict__ must be set to a dictionary".into(),
            ));
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        match state.slots[i].object.as_mut().unwrap() {
            Object::ClassMethod(info) | Object::StaticMethod(info) => info.dictionary = dictionary,
            Object::Property(info) if info.dictionary.is_some() => {
                info.dictionary = Some(dictionary)
            }
            _ => {
                return Err(RuntimeError::TypeError(
                    "native descriptor has no instance dictionary".into(),
                ))
            }
        };
        Ok(())
    }
    pub(crate) fn allocate_property_of(
        &self,
        class: ObjectHandle,
        info: crate::PropertyInfo,
        dictionary: Option<ObjectHandle>,
    ) -> RuntimeResult<ObjectHandle> {
        for value in [
            info.fget.clone(),
            info.fset.clone(),
            info.fdel.clone(),
            info.doc.clone(),
        ] {
            self.validate(&value)?;
        }
        self.allocate(Object::Property(PropertyObject {
            slot_values:vec![None;self.type_slot_layout(class)?.entries.len()],
            class,
            info,
            dictionary,
        }))
    }
    pub(crate) fn store_property_info(
        &self,
        h: ObjectHandle,
        info: crate::PropertyInfo,
    ) -> RuntimeResult<()> {
        for value in [
            info.fget.clone(),
            info.fset.clone(),
            info.fdel.clone(),
            info.doc.clone(),
        ] {
            self.validate(&value)?;
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::Property(property) = state.slots[i].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected property".into()));
        };
        property.info = info;
        Ok(())
    }
}
