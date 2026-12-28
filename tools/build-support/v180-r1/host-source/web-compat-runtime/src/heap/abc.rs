//! ABC weaksets own real reference objects, never their referents. No RefCell
//! borrow is held across Python callbacks or reference allocation.
use super::*;
#[derive(Clone, Debug)]
pub(crate) struct AbcData {
    pub registry: ObjectHandle,
    pub positive: ObjectHandle,
    pub negative: ObjectHandle,
    pub version: u64,
}
impl AbcData {
    pub fn edges(&self) -> Vec<Value> {
        vec![
            Value::Object(self.registry),
            Value::Object(self.positive),
            Value::Object(self.negative),
        ]
    }
}
#[derive(Clone, Copy)]
pub(crate) enum AbcSet {
    Registry,
    Positive,
    Negative,
}
pub(crate) struct AbcCheckGuard {
    heap: Heap,
}
impl Drop for AbcCheckGuard {
    fn drop(&mut self) {
        if let Ok(mut state) = self.heap.state.try_borrow_mut() {
            state.abc_depth -= 1;
        }
    }
}
impl Heap {
    pub fn abc_cache_token(&self) -> RuntimeResult<u64> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        Ok(state.abc_cache_token)
    }
    pub(crate) fn abc_increment_token(&self) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        state.abc_cache_token =
            state
                .abc_cache_token
                .checked_add(1)
                .ok_or(RuntimeError::Unsupported(
                    "native ABC cache token exhausted",
                ))?;
        Ok(())
    }
    pub(crate) fn abc_begin_check(&self) -> RuntimeResult<AbcCheckGuard> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        if state.abc_depth >= 64 {
            return Err(RuntimeError::Unsupported(
                "ABC check reached the native recursion safety limit; Python recursion-limit semantics are not implemented",
            ));
        }
        state.abc_depth += 1;
        Ok(AbcCheckGuard { heap: self.clone() })
    }
    pub(crate) fn allocate_abc_data(&self) -> RuntimeResult<ObjectHandle> {
        let version = self.abc_cache_token()?;
        let registry = self.set_from_values(vec![])?;
        let _registry_root = self.root(Value::Object(registry))?;
        let positive = self.set_from_values(vec![])?;
        let _positive_root = self.root(Value::Object(positive))?;
        let negative = self.set_from_values(vec![])?;
        let _negative_root = self.root(Value::Object(negative))?;
        self.allocate(Object::AbcData(AbcData {
            registry,
            positive,
            negative,
            version,
        }))
    }
    pub(crate) fn abc_snapshot(&self, data: ObjectHandle) -> RuntimeResult<AbcData> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(data)?;
        let Object::AbcData(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError(
                "_abc_impl is set to a wrong type".into(),
            ));
        };
        Ok(info.clone())
    }
    pub(crate) fn abc_clear_set(
        &self,
        data: ObjectHandle,
        which: AbcSet,
        version: Option<u64>,
    ) -> RuntimeResult<()> {
        let info = self.abc_snapshot(data)?;
        self.set_clear(match which {
            AbcSet::Registry => info.registry,
            AbcSet::Positive => info.positive,
            AbcSet::Negative => info.negative,
        })?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(data)?;
        let Object::AbcData(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError(
                "_abc_impl is set to a wrong type".into(),
            ));
        };
        if let Some(version) = version {
            info.version = version;
        }
        Ok(())
    }
    pub fn type_direct_subclasses(&self, class: ObjectHandle) -> RuntimeResult<Vec<ObjectHandle>> {
        if self.kind(class)? != ObjectKind::Type {
            return Err(RuntimeError::TypeError("expected type".into()));
        }
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let result = state
            .class_creation_order
            .iter()
            .filter_map(|handle| {
                let index = state.validate_handle(*handle).ok()?;
                match state.slots[index].object.as_ref() {
                    Some(Object::Type { metadata, .. }) if metadata.bases.contains(&class) => {
                        Some(*handle)
                    }
                    _ => None,
                }
            })
            .collect::<Vec<_>>();
        drop(state);
        self.pin_values(&result.iter().map(|h| Value::Object(*h)).collect::<Vec<_>>())?;
        Ok(result)
    }
    pub(crate) fn type_abstract_flag(&self, class: ObjectHandle) -> RuntimeResult<bool> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(class)?;
        match state.slots[index].object.as_ref().unwrap() {
            Object::Type { is_abstract, .. } => Ok(*is_abstract),
            _ => Err(RuntimeError::TypeError("expected type".into())),
        }
    }
    pub(crate) fn set_type_abstract_flag(
        &self,
        class: ObjectHandle,
        value: bool,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(class)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Type { is_abstract, .. } => {
                *is_abstract = value;
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected type".into())),
        }
    }
}
