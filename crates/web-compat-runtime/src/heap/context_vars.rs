use super::*;
use crate::context_vars::{ContextMappingReference, NativeContextMapping};

pub(super) struct ContextStackEntry {
    pub id: u64,
    pub context: ObjectHandle,
}
pub(crate) struct ContextOperation {
    heap: Heap,
}
impl Drop for ContextOperation {
    fn drop(&mut self) {
        if let Ok(mut state) = self.heap.state.try_borrow_mut() {
            state.context_operation_depth -= 1;
        }
    }
}
struct ContextScope {
    heap: Heap,
    id: u64,
}
impl Drop for ContextScope {
    fn drop(&mut self) {
        if let Ok(mut state) = self.heap.state.try_borrow_mut() {
            state.context_stack.retain(|entry| entry.id != self.id);
        }
    }
}
impl Heap {
    pub(crate) fn begin_context_operation(&self) -> RuntimeResult<ContextOperation> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        if state.context_operation_depth >= 32 {
            return Err(RuntimeError::Unsupported(
                "context repr/equality reached the native recursion safety limit; Python recursion-limit semantics are not implemented",
            ));
        }
        state.context_operation_depth += 1;
        Ok(ContextOperation { heap: self.clone() })
    }
    pub fn context_var(&self, name: &str, default: Option<Value>) -> RuntimeResult<ObjectHandle> {
        if let Some(value) = &default {
            self.validate(value)?;
        }
        self.allocate(Object::ContextVar(crate::NativeContextVarInfo {
            name: name.into(),
            default,
        }))
    }
    pub fn context_var_info(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<crate::NativeContextVarInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::ContextVar(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected a ContextVar".into()));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(&info.default.iter().cloned().collect::<Vec<_>>())?;
        Ok(info)
    }
    pub(crate) fn context_info(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<crate::NativeContextInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_ref().unwrap() {
            Object::Context(info) => Ok(info.clone()),
            _ => Err(RuntimeError::TypeError("expected a Context".into())),
        }
    }
    pub fn context_token_info(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<crate::NativeContextTokenInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::ContextToken(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected a Token".into()));
        };
        let info = info.clone();
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
    pub(crate) fn context_iterator_info(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<crate::NativeContextIteratorInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        match state.slots[index].object.as_ref().unwrap() {
            Object::ContextIterator(info) => Ok(info.clone()),
            _ => Err(RuntimeError::TypeError(
                "expected a context iterator".into(),
            )),
        }
    }
    pub fn context_new(&self) -> RuntimeResult<ObjectHandle> {
        let mapping = self.allocate(Object::ContextMapping(NativeContextMapping {
            values: HashMap::new(),
        }))?;
        let _mapping = self.root(Value::Object(mapping))?;
        self.allocate(Object::Context(crate::NativeContextInfo {
            mapping: Rc::new(ContextMappingReference { handle: mapping }),
        }))
    }
    pub fn context_copy(&self, context: ObjectHandle) -> RuntimeResult<RootGuard> {
        let _context = self.root(Value::Object(context))?;
        let info = self.context_info(context)?;
        let copied = self.allocate(Object::Context(info))?;
        self.root(Value::Object(copied))
    }
    /// The implicit current context is a real entered context and a GC root.
    /// It is lazy so heaps that do not use context variables allocate none.
    pub fn current_context(&self) -> RuntimeResult<ObjectHandle> {
        {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            state.owner()?;
            if let Some(entry) = state.context_stack.last() {
                return Ok(entry.context);
            }
        }
        let context = self.context_new()?;
        let _root = self.root(Value::Object(context))?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        if let Some(entry) = state.context_stack.last() {
            return Ok(entry.context);
        }
        state
            .context_stack
            .push(ContextStackEntry { id: 0, context });
        Ok(context)
    }
    pub fn copy_context(&self) -> RuntimeResult<RootGuard> {
        self.context_copy(self.current_context()?)
    }
    /// The context is entered only for a synchronous heap action. Returning a
    /// coroutine/future does not carry the context into its later execution.
    pub fn context_scope<T>(
        &self,
        context: ObjectHandle,
        action: impl FnOnce(&mut Heap) -> RuntimeResult<T>,
    ) -> RuntimeResult<T> {
        self.current_context()?;
        self.context_info(context)?;
        let id = {
            let mut state = self
                .state
                .try_borrow_mut()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            if state
                .context_stack
                .iter()
                .any(|entry| entry.context == context)
            {
                return Err(RuntimeError::RuntimeError(format!(
                    "cannot enter context: <_contextvars.Context object at {}> is already entered",
                    crate::context_vars::context_identity(context)
                )));
            }
            if state.context_stack.len() >= 128 {
                return Err(RuntimeError::Unsupported(
                    "context entry reached the native nesting safety limit; Python recursion-limit semantics are not implemented",
                ));
            }
            let id = state.next_context_entry;
            state.next_context_entry = id.checked_add(1).ok_or(RuntimeError::Unsupported(
                "native context entry identity exhausted",
            ))?;
            state.context_stack.push(ContextStackEntry { id, context });
            id
        };
        let _scope = ContextScope {
            heap: self.clone(),
            id,
        };
        action(&mut self.clone())
    }
    pub(crate) fn context_map_get(
        &self,
        mapping: ObjectHandle,
        variable: ObjectHandle,
    ) -> RuntimeResult<Option<Value>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(mapping)?;
        let Object::ContextMapping(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected internal context mapping".into(),
            ));
        };
        let value = info.values.get(&variable).cloned();
        drop(state);
        self.pin_values(&value.iter().cloned().collect::<Vec<_>>())?;
        Ok(value)
    }
    pub(crate) fn context_map_entries(
        &self,
        mapping: ObjectHandle,
    ) -> RuntimeResult<Vec<(ObjectHandle, Value)>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(mapping)?;
        let Object::ContextMapping(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected internal context mapping".into(),
            ));
        };
        Ok(info
            .values
            .iter()
            .map(|(key, value)| (*key, value.clone()))
            .collect())
    }
    pub(crate) fn context_map_len(&self, mapping: ObjectHandle) -> RuntimeResult<usize> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(mapping)?;
        let Object::ContextMapping(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected internal context mapping".into(),
            ));
        };
        Ok(info.values.len())
    }
    /// Context copies and iterator/equality snapshots share this owner. Mutate
    /// in place only when it is unique; the first shared write copies the map.
    pub(crate) fn context_map_store(
        &self,
        context: ObjectHandle,
        variable: ObjectHandle,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        self.context_var_info(variable)?;
        if let Some(value) = &value {
            self.validate(value)?;
        }
        let _roots = [
            self.root(Value::Object(context))?,
            self.root(Value::Object(variable))?,
        ];
        let _value = value.as_ref().map(|v| self.root(v.clone())).transpose()?;
        let (mapping, shared) = {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            let index = state.validate_handle(context)?;
            let Object::Context(info) = state.slots[index].object.as_ref().unwrap() else {
                return Err(RuntimeError::TypeError("expected a Context".into()));
            };
            (info.mapping.handle, Rc::strong_count(&info.mapping) > 1)
        };
        let target = if shared {
            let mut values = self
                .context_map_entries(mapping)?
                .into_iter()
                .collect::<HashMap<_, _>>();
            match value.clone() {
                Some(value) => {
                    values.insert(variable, value);
                }
                None => {
                    values.remove(&variable);
                }
            }
            let copied = self.allocate(Object::ContextMapping(NativeContextMapping { values }))?;
            let _copied = self.root(Value::Object(copied))?;
            let mut state = self
                .state
                .try_borrow_mut()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            let index = state.validate_handle(context)?;
            let Object::Context(info) = state.slots[index].object.as_mut().unwrap() else {
                unreachable!()
            };
            info.mapping = Rc::new(ContextMappingReference { handle: copied });
            None
        } else {
            Some(mapping)
        };
        if let Some(mapping) = target {
            let mut state = self
                .state
                .try_borrow_mut()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            let index = state.validate_handle(mapping)?;
            let Object::ContextMapping(info) = state.slots[index].object.as_mut().unwrap() else {
                unreachable!()
            };
            match value {
                Some(value) => {
                    info.values.insert(variable, value);
                }
                None => {
                    info.values.remove(&variable);
                }
            }
        }
        Ok(())
    }
    pub(crate) fn allocate_context_token(
        &self,
        info: crate::NativeContextTokenInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::ContextToken(info))
    }
    pub(crate) fn context_mark_token_used(&self, token: ObjectHandle) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(token)?;
        let Object::ContextToken(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected a Token".into()));
        };
        info.used = true;
        Ok(())
    }
    pub fn context_missing(&self) -> RuntimeResult<ObjectHandle> {
        {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            state.owner()?;
            if let Some(missing) = state.context_missing {
                return Ok(missing);
            }
        }
        let missing = self.allocate(Object::ContextMissing)?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.context_missing = Some(missing);
        Ok(missing)
    }
    pub(crate) fn allocate_context_iterator(
        &self,
        info: crate::NativeContextIteratorInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::ContextIterator(info))
    }
    pub(crate) fn context_iterator_advance(&self, iterator: ObjectHandle) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(iterator)?;
        let Object::ContextIterator(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected a context iterator".into(),
            ));
        };
        info.index = info.index.saturating_add(1);
        Ok(())
    }
}
