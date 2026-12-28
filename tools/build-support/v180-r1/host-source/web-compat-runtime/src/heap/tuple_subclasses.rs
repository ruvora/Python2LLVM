use super::*;

const UNHASHED: i64 = -1;

#[derive(Clone, Debug)]
pub(crate) struct NativeTupleInfo {
    pub(crate) values: Vec<Value>,
    pub(crate) class: Option<ObjectHandle>,
    pub(crate) dictionary: Option<ObjectHandle>,
    cached_hash: i64,
}
impl NativeTupleInfo {
    pub(crate) fn new(
        values: Vec<Value>,
        class: Option<ObjectHandle>,
        dictionary: Option<ObjectHandle>,
    ) -> Self {
        Self { values, class, dictionary, cached_hash: UNHASHED }
    }

}
impl Heap {
    pub(crate) fn cached_tuple_hash(&self, handle: ObjectHandle) -> RuntimeResult<Option<i64>> {
        let state = self.state.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Some(Object::Tuple(info)) = &state.slots[index].object else {
            // Struct-sequence payloads retain their separate native layouts.
            return Ok(None);
        };
        Ok((info.cached_hash != UNHASHED).then_some(info.cached_hash))
    }

    pub(crate) fn store_tuple_hash(&self, handle: ObjectHandle, hash: i64) -> RuntimeResult<()> {
        debug_assert_ne!(hash, UNHASHED);
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        if let Some(Object::Tuple(info)) = &mut state.slots[index].object {
            info.cached_hash = hash;
        }
        Ok(())
    }

    pub fn tuple_native_class(&self, handle: ObjectHandle) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Tuple(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected tuple".into()));
        };
        let class = info.class;
        drop(state);
        self.pin_values(&class.map(Value::Object).into_iter().collect::<Vec<_>>())?;
        Ok(class)
    }
    pub fn tuple_subtype(
        &self,
        class: ObjectHandle,
        values: Vec<Value>,
    ) -> RuntimeResult<ObjectHandle> {
        let tuple = self.builtin_type(BuiltinType::Tuple)?;
        if !self.is_subclass(class, tuple)? {
            return Err(RuntimeError::TypeError(format!(
                "tuple.__new__({}): {} is not a subtype of tuple",
                self.type_metadata(class)?.name,
                self.type_metadata(class)?.name
            )));
        }
        let _roots = values
            .iter()
            .cloned()
            .chain([Value::Object(class)])
            .map(|v| self.root(v))
            .collect::<RuntimeResult<Vec<_>>>()?;
        if class == tuple {
            return self.tuple(values);
        }
        let dictionary = self
            .type_has_instance_dictionary(class)?
            .then(|| self.dict())
            .transpose()?;
        self.allocate(Object::Tuple(NativeTupleInfo::new(values, Some(class), dictionary)))
    }
    pub(crate) fn tuple_dictionary(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Tuple(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected tuple".into()));
        };
        let dictionary = info.dictionary;
        drop(state);
        self.pin_values(
            &dictionary
                .map(Value::Object)
                .into_iter()
                .collect::<Vec<_>>(),
        )?;
        Ok(dictionary)
    }
    pub(crate) fn replace_tuple_dictionary(
        &self,
        handle: ObjectHandle,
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
        state.validate_handle(dictionary)?;
        let index = state.validate_handle(handle)?;
        let Object::Tuple(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected tuple".into()));
        };
        if info.dictionary.is_none() {
            return Err(RuntimeError::AttributeMissing {
                object: handle,
                name: "__dict__".into(),
            });
        }
        info.dictionary = Some(dictionary);
        Ok(())
    }
}
