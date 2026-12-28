use super::*;
use crate::import_errors::{ImportErrorFields, ImportErrorMember};

impl Heap {
    pub(crate) fn import_error_member(
        &self,
        exception: ObjectHandle,
        member: ImportErrorMember,
    ) -> RuntimeResult<Value> {
        let state = self.state.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_handle(exception)?;
        let value = state.import_errors.get(&exception).map(|fields| fields.get(member).clone())
            .unwrap_or(Value::None);
        drop(state);
        self.pin_values(std::slice::from_ref(&value))?;
        Ok(value)
    }

    pub(crate) fn store_import_error_member(
        &self,
        exception: ObjectHandle,
        member: ImportErrorMember,
        value: Value,
    ) -> RuntimeResult<()> {
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_value(&value)?;
        let index = state.validate_handle(exception)?;
        if !matches!(state.slots[index].object, Some(Object::Exception { .. })) {
            return Err(RuntimeError::TypeError("expected ImportError instance".into()));
        }
        state.import_errors.entry(exception).or_default().set(member, value);
        Ok(())
    }

    pub(crate) fn store_import_error_fields(
        &self,
        exception: ObjectHandle,
        fields: ImportErrorFields,
    ) -> RuntimeResult<()> {
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(exception)?;
        if !matches!(state.slots[index].object, Some(Object::Exception { .. })) {
            return Err(RuntimeError::TypeError("expected ImportError instance".into()));
        }
        for value in fields.edges() {
            state.validate_value(value)?;
        }
        state.import_errors.insert(exception, fields);
        Ok(())
    }
}
