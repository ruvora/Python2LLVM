use super::*;
#[derive(Clone, Debug)]
pub(crate) struct NativeListInfo {
    pub(crate) values: Vec<Value>,
    pub(crate) class: Option<ObjectHandle>,
    pub(crate) dictionary: Option<ObjectHandle>,
    pub(crate) slot_values: Vec<Option<Value>>,
    pub(crate) sort_mutated: Option<bool>,
}
impl Heap {
    pub fn list_native_class(&self, h: ObjectHandle) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::List(info) = state.slots[i].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected list".into()));
        };
        let class = info.class;
        drop(state);
        self.pin_values(&class.map(Value::Object).into_iter().collect::<Vec<_>>())?;
        Ok(class)
    }
    pub fn list_subtype(
        &self,
        class: ObjectHandle,
        values: Vec<Value>,
    ) -> RuntimeResult<ObjectHandle> {
        let base = self.builtin_type(BuiltinType::List)?;
        if !self.is_subclass(class, base)? {
            return Err(RuntimeError::TypeError(format!(
                "list.__new__({0}): {0} is not a subtype of list",
                self.type_metadata(class)?.name
            )));
        }
        let _roots = values
            .iter()
            .cloned()
            .chain([Value::Object(class)])
            .map(|v| self.root(v))
            .collect::<RuntimeResult<Vec<_>>>()?;
        if class == base {
            return self.list(values);
        }
        let layout = self.type_slot_layout(class)?;
        let dictionary = layout.dictionary.then(|| self.dict()).transpose()?;
        self.allocate(Object::List(NativeListInfo {
            values,
            class: Some(class),
            dictionary,
            slot_values: vec![None; layout.entries.len()],
            sort_mutated: None,
        }))
    }
    pub(crate) fn list_dictionary(&self, h: ObjectHandle) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::List(info) = state.slots[i].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected list".into()));
        };
        let dict = info.dictionary;
        drop(state);
        self.pin_values(&dict.map(Value::Object).into_iter().collect::<Vec<_>>())?;
        Ok(dict)
    }
    pub(crate) fn replace_list_dictionary(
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
        state.validate_handle(dictionary)?;
        let i = state.validate_handle(h)?;
        let Object::List(info) = state.slots[i].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected list".into()));
        };
        if info.dictionary.is_none() {
            return Err(RuntimeError::AttributeMissing {
                object: h,
                name: "__dict__".into(),
            });
        }
        info.dictionary = Some(dictionary);
        Ok(())
    }
}
