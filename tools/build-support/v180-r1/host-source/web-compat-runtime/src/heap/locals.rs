//! Shared lexical cells and live optimized-function local storage.
//! The storage is an internal frame backend; a Python function exposes only
//! its real closure cells and the frame exposes its FrameLocalsProxy.
use super::*;
use num_traits::ToPrimitive;
const FREE_PREFIX: &str = "\0free:";

#[derive(Clone, Copy)]
enum LocalAccess {
    Lexical,
    Frame,
}

enum LocalLookup {
    Slot(Option<Value>),
    Extras(Option<ObjectHandle>),
}

fn binding_position(bindings: &[(String, LocalSlot)], key: &Value, access: LocalAccess) -> Option<usize> {
    let Value::Unicode(name) = key else { return None };
    if matches!(access, LocalAccess::Frame) && name.starts_with(FREE_PREFIX) {
        return None;
    }
    bindings.iter().position(|(key, _)| key == name.as_ref()).or_else(|| {
        match access {
            LocalAccess::Lexical => None,
            LocalAccess::Frame => bindings.iter().position(|(key, _)| key.strip_prefix(FREE_PREFIX) == Some(name.as_ref())),
        }
    })
}

impl State {
    pub(super) fn local_bindings(&self, storage: ObjectHandle) -> RuntimeResult<(&[(String, LocalSlot)], Option<ObjectHandle>)> {
        let index = self.validate_handle(storage)?;
        match self.slots[index].object.as_ref().unwrap() {
            Object::LocalsStorage { bindings, extras } => Ok((bindings, *extras)),
            _ => Err(RuntimeError::TypeError("expected lexical locals storage".into())),
        }
    }

    fn cell_index(&self, cell: ObjectHandle) -> RuntimeResult<usize> {
        let index = self.validate_handle(cell)?;
        if matches!(self.slots[index].object, Some(Object::Cell(_))) {
            Ok(index)
        } else {
            Err(RuntimeError::TypeError("expected closure cell".into()))
        }
    }

    pub(super) fn local_value_ref<'a>(&'a self, slot: &'a LocalSlot) -> RuntimeResult<Option<&'a Value>> {
        let value = match slot {
            LocalSlot::Inline(value) => value,
            LocalSlot::Cell(cell) => {
                let index = self.cell_index(*cell)?;
                let Some(Object::Cell(value)) = self.slots[index].object.as_ref() else { unreachable!() };
                value
            }
        };
        Ok(value.as_ref())
    }

    fn local_value(&self, slot: &LocalSlot) -> RuntimeResult<Option<Value>> {
        let value = self.local_value_ref(slot)?;
        if value.is_some() {
            self.record_request_profile(|profile| profile.lexical_value_copies += 1);
        }
        Ok(value.cloned())
    }

    fn local_slot_mut(&mut self, storage_index: usize, position: usize) -> RuntimeResult<&mut Option<Value>> {
        let Some(Object::LocalsStorage { bindings, .. }) = self.slots[storage_index].object.as_ref() else {
            return Err(RuntimeError::TypeError("expected lexical locals storage".into()));
        };
        let (_, slot) = bindings.get(position).ok_or_else(invalid_local_slot)?;
        if let LocalSlot::Cell(cell) = slot {
            let index = self.cell_index(*cell)?;
            let Some(Object::Cell(value)) = self.slots[index].object.as_mut() else { unreachable!() };
            return Ok(value);
        }
        let Some(Object::LocalsStorage { bindings, .. }) = self.slots[storage_index].object.as_mut() else { unreachable!() };
        let LocalSlot::Inline(value) = &mut bindings[position].1 else { unreachable!() };
        Ok(value)
    }
}

fn invalid_local_slot() -> RuntimeError {
    RuntimeError::RuntimeError("compiled local slot is outside the frame layout".into())
}

impl Heap {
    pub fn source_global_dictionary(&self, globals: ObjectHandle) -> RuntimeResult<ObjectHandle> {
        if let Some(context) = self.current_annotation_context()? {
            return Ok(self.annotation_context_info(context)?.lookup_dict);
        }
        self.module_dict(globals)
    }
    pub fn source_store_global(
        &self,
        globals: ObjectHandle,
        name: &str,
        value: Value,
    ) -> RuntimeResult<()> {
        if let Some(context) = self.current_annotation_context()? {
            return self.annotation_store_global(context, name, value);
        }
        self.set_attr(globals, name, value)
    }
    /// Class LOAD_FROM_DICT_OR_DEREF observes a prepared namespace before the
    /// enclosing function's cell. Stores declared nonlocal still target cells.
    pub fn source_load_class_lexical(
        &self,
        namespace: ObjectHandle,
        storage: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<Value> {
        if let Some(value) = self.class_namespace_load(namespace, name)? {
            return Ok(value);
        }
        self.source_load_lexical(storage, name, false)
    }
    /// SETUP_ANNOTATIONS only creates missing raw storage; it neither invokes
    /// an owner descriptor nor replaces a mapping supplied by user code.
    pub fn setup_source_annotations(&self, dictionary: ObjectHandle) -> RuntimeResult<()> {
        if self
            .dict_get(dictionary, &Value::from("__annotations__"))?
            .is_none()
        {
            let value = self.dict()?;
            self.dict_set(
                dictionary,
                Value::from("__annotations__"),
                Value::Object(value),
            )?;
        }
        Ok(())
    }
    pub fn source_delete_global(&self, globals: ObjectHandle, name: &str) -> RuntimeResult<()> {
        if let Some(context) = self.current_annotation_context()? {
            return self.annotation_delete_global(context, name);
        }
        self.source_delete_name(self.source_global_dictionary(globals)?, name)
    }
    /// Exception-target cleanup deletes only the executing source namespace
    /// and deliberately ignores a binding already removed by the handler.
    pub fn source_clear_global(&self, globals: ObjectHandle, name: &str) -> RuntimeResult<()> {
        self.dict_remove(self.source_global_dictionary(globals)?, &Value::from(name))?;
        Ok(())
    }
    pub fn source_delete_name(&self, dictionary: ObjectHandle, name: &str) -> RuntimeResult<()> {
        if self.dict_remove(dictionary, &Value::from(name))?.is_some() {
            return Ok(());
        }
        Err(self.source_name_error(name, format!("name '{name}' is not defined"), false)?)
    }
    pub fn source_delete_lexical(
        &self,
        storage: ObjectHandle,
        name: &str,
        local: bool,
    ) -> RuntimeResult<()> {
        self.source_load_lexical(storage, name, local)?;
        if local {
            self.locals_remove(storage, &Value::from(name))?;
        } else {
            self.locals_remove_free(storage, name)?;
        }
        Ok(())
    }
    pub fn annotation_state_value(
        &self,
        storage: ObjectHandle,
        free: bool,
    ) -> RuntimeResult<Value> {
        let cell = if free {
            self.locals_free_cell(storage, "__conditional_annotations__")?
        } else {
            self.locals_cell(storage, "__conditional_annotations__")?
        };
        self.cell_get(cell)?.ok_or_else(|| {
            RuntimeError::RuntimeError("annotation conditional state cell is empty".into())
        })
    }
    pub fn annotation_mark(&self, state: Value, id: i64) -> RuntimeResult<()> {
        let state = state.object().ok_or_else(|| {
            RuntimeError::TypeError("annotation conditional state must be a set".into())
        })?;
        self.set_add(state, Value::from(id))
    }
    pub fn annotation_enabled(&self, state: Value, id: i64) -> RuntimeResult<bool> {
        if let Some(value) = self.annotation_symbol_membership(&state)? {
            return Ok(value);
        }
        crate::contains_value(self, &state, &Value::from(id))
    }
    pub fn annotation_class_lookup(
        &self,
        storage: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<Option<Value>> {
        let cell = self.locals_free_cell(storage, "__classdict__")?;
        let namespace = self.cell_get(cell)?;
        if self.current_annotation_context()?.is_some()
            && namespace
                .as_ref()
                .and_then(Value::object)
                .is_some_and(|handle| self.kind(handle) == Ok(ObjectKind::AnnotationSymbol))
        {
            return Ok(None);
        }
        let dictionary = namespace
            .and_then(|value| value.object())
            .filter(|dictionary| self.kind(*dictionary) == Ok(ObjectKind::Dict))
            .ok_or_else(|| {
                RuntimeError::TypeError("annotation class namespace must be a dict".into())
            })?;
        self.dict_get(dictionary, &Value::from(name))
    }
    fn source_name_error(
        &self,
        name: &str,
        message: String,
        unbound: bool,
    ) -> RuntimeResult<RuntimeError> {
        let kind = if unbound {
            BuiltinType::UnboundLocalError
        } else {
            BuiltinType::NameError
        };
        let exception = self.builtin_exception(kind, vec![Value::from(message)], None)?;
        let _root = self.root(Value::Object(exception))?;
        self.set_attr(
            exception,
            "name",
            if unbound {
                Value::None
            } else {
                Value::from(name)
            },
        )?;
        self.raise(exception)
    }
    /// AOT source errors carry the actual identifier as structured metadata.
    /// The raw host ABI keeps its existing RuntimeError variants.
    pub fn source_load_global(&self, globals: ObjectHandle, name: &str) -> RuntimeResult<Value> {
        if let Some(context) = self.current_annotation_context()? {
            return self.annotation_load(context, name);
        }
        match self.load_global(globals, name) {
            Err(RuntimeError::NameError(_)) => {
                Err(self.source_name_error(name, format!("name '{name}' is not defined"), false)?)
            }
            result => result,
        }
    }
    pub fn source_load_global_with_builtins(
        &self,
        globals: ObjectHandle,
        builtins: Value,
        name: &str,
    ) -> RuntimeResult<Value> {
        if let Some(context) = self.current_annotation_context()? {
            return self.annotation_load(context, name);
        }
        match self.load_global_with_builtins(globals, builtins, name) {
            Err(RuntimeError::NameError(_)) => {
                Err(self.source_name_error(name, format!("name '{name}' is not defined"), false)?)
            }
            result => result,
        }
    }
    pub fn source_load_lexical(
        &self,
        storage: ObjectHandle,
        name: &str,
        local: bool,
    ) -> RuntimeResult<Value> {
        let value = if local {
            self.locals_get(storage, &Value::from(name))?
        } else {
            self.locals_get_free(storage, name)?
        };
        if let Some(value) = value {
            return Ok(value);
        }
        let message = if local {
            format!("cannot access local variable '{name}' where it is not associated with a value")
        } else {
            format!(
                "cannot access free variable '{name}' where it is not associated with a value in enclosing scope"
            )
        };
        Err(self.source_name_error(name, message, local)?)
    }

    /// A compiler-issued index points to the same binding exposed by f_locals.
    pub fn source_load_local_slot(&self, storage: ObjectHandle, slot: u32) -> RuntimeResult<Value> {
        let unbound_name = {
            let state = self.state.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
            let (bindings, _) = state.local_bindings(storage)?;
            let (name, slot) = bindings.get(slot as usize).ok_or_else(invalid_local_slot)?;
            if let Some(value) = state.local_value(slot)? {
                drop(state);
                self.pin_local_value(&value)?;
                return Ok(value);
            }
            name.clone()
        };
        let message = format!("cannot access local variable '{unbound_name}' where it is not associated with a value");
        Err(self.source_name_error(&unbound_name, message, true)?)
    }

    pub fn source_store_local_slot(&self, storage: ObjectHandle, slot: u32, value: Value) -> RuntimeResult<()> {
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_value(&value)?;
        let index = state.validate_handle(storage)?;
        *state.local_slot_mut(index, slot as usize)? = Some(value);
        Ok(())
    }

    /// Probe exact integers for a speculative region without boxing or pinning.
    /// The ordinary load reports errors on a miss, including an unbound slot.
    pub fn source_exact_i64_slot(&self, storage: ObjectHandle, slot: u32) -> Option<i64> {
        let state = self.state.try_borrow().ok()?;
        let (bindings, _) = state.local_bindings(storage).ok()?;
        let Value::Int(number) = state.local_value_ref(&bindings.get(slot as usize)?.1).ok()?? else {
            return None;
        };
        let value = number.to_i64()?;
        state.record_request_profile(|profile| profile.native_unboxed_values += 1);
        Some(value)
    }

    /// Only exact bounded integers can be operated on while the frame is borrowed.
    /// An unbound or unsupported operand is handled by the normal source expression.
    pub fn source_try_integer_slots(
        &self,
        storage: ObjectHandle,
        left: u32,
        right: u32,
        operator: crate::BinaryOperator,
    ) -> RuntimeResult<Option<Value>> {
        let state = self.state.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
        let (bindings, _) = state.local_bindings(storage)?;
        let left = &bindings.get(left as usize).ok_or_else(invalid_local_slot)?.1;
        let right = &bindings.get(right as usize).ok_or_else(invalid_local_slot)?.1;
        let Some(left) = state.local_value_ref(left)? else { return Ok(None) };
        let Some(right) = state.local_value_ref(right)? else { return Ok(None) };
        let result = crate::arithmetic::bounded_integer_operation(left, right, operator);
        if result.is_some() {
            state.record_request_profile(|profile| profile.borrowed_integer_operations += 1);
        }
        Ok(result)
    }
    pub fn locals_bind_free_cell(
        &self,
        storage: ObjectHandle,
        name: &str,
        cell: ObjectHandle,
    ) -> RuntimeResult<()> {
        self.locals_bind_cell(storage, &format!("{FREE_PREFIX}{name}"), cell)
    }
    pub fn locals_free_cell(
        &self,
        storage: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<ObjectHandle> {
        let key = format!("{FREE_PREFIX}{name}");
        if self.has_local_binding(storage, &key)? {
            self.locals_cell(storage, &key)
        } else {
            self.locals_cell(storage, name)
        }
    }
    pub fn locals_get_free(
        &self,
        storage: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<Option<Value>> {
        let key = format!("{FREE_PREFIX}{name}");
        if self.has_local_binding(storage, &key)? {
            self.locals_get(storage, &Value::from(key))
        } else {
            self.locals_get(storage, &Value::from(name))
        }
    }
    pub fn locals_set_free(
        &self,
        storage: ObjectHandle,
        name: &str,
        value: Value,
    ) -> RuntimeResult<()> {
        self.locals_set(storage, Value::from(format!("{FREE_PREFIX}{name}")), value)
    }
    pub fn locals_remove_free(
        &self,
        storage: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<Option<Value>> {
        self.locals_remove(storage, &Value::from(format!("{FREE_PREFIX}{name}")))
    }
    pub fn locals_view_get(
        &self,
        storage: ObjectHandle,
        key: &Value,
    ) -> RuntimeResult<Option<Value>> {
        self.read_local(storage, key, LocalAccess::Frame)
    }
    pub fn locals_view_set(
        &self,
        storage: ObjectHandle,
        key: Value,
        value: Value,
    ) -> RuntimeResult<()> {
        self.write_local(storage, key, value, LocalAccess::Frame)
    }
    pub fn locals_view_remove(
        &self,
        storage: ObjectHandle,
        key: &Value,
    ) -> RuntimeResult<Option<Value>> {
        self.remove_local(storage, key, LocalAccess::Frame)
    }
    pub fn locals_view_items(&self, storage: ObjectHandle) -> RuntimeResult<Vec<(Value, Value)>> {
        self.read_local_items(storage, LocalAccess::Frame)
    }
    pub fn cell(&self, value: Option<Value>) -> RuntimeResult<ObjectHandle> {
        if let Some(value) = &value {
            self.validate(value)?;
        }
        self.allocate(Object::Cell(value))
    }
    pub fn cell_get(&self, cell: ObjectHandle) -> RuntimeResult<Option<Value>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(cell)?;
        let value = match state.slots[index].object.as_ref().unwrap() {
            Object::Cell(value) => value.clone(),
            _ => return Err(RuntimeError::TypeError("expected closure cell".into())),
        };
        drop(state);
        if let Some(value) = &value {
            self.pin_values(std::slice::from_ref(value))?;
        }
        Ok(value)
    }
    pub fn cell_set(&self, cell: ObjectHandle, value: Option<Value>) -> RuntimeResult<()> {
        if let Some(value) = &value {
            self.validate(value)?;
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(cell)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::Cell(slot) => {
                *slot = value;
                Ok(())
            }
            _ => Err(RuntimeError::TypeError("expected closure cell".into())),
        }
    }
    pub fn locals_storage(&self, names: Vec<String>) -> RuntimeResult<ObjectHandle> {
        self.locals_storage_layout(names.into_iter().map(|name| (name, true)).collect())
    }

    /// The compiler marks the slots that require shared lexical identity.
    /// Other bindings live directly in the frame, including suspended frames.
    pub fn locals_storage_layout(&self, names: Vec<(String, bool)>) -> RuntimeResult<ObjectHandle> {
        let mut roots = Vec::new();
        let mut bindings = Vec::with_capacity(names.len());
        for (name, captured) in names {
            if bindings.iter().any(|(existing, _)| existing == &name) {
                continue;
            }
            let slot = if captured {
                let cell = self.cell(None)?;
                roots.push(self.root(Value::Object(cell))?);
                LocalSlot::Cell(cell)
            } else {
                LocalSlot::Inline(None)
            };
            bindings.push((name, slot));
        }
        self.allocate(Object::LocalsStorage { bindings, extras: None })
    }

    fn has_local_binding(&self, storage: ObjectHandle, name: &str) -> RuntimeResult<bool> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let (bindings, _) = state.local_bindings(storage)?;
        Ok(bindings.iter().any(|(key, _)| key == name))
    }

    pub fn locals_cell(&self, storage: ObjectHandle, name: &str) -> RuntimeResult<ObjectHandle> {
        let slot = {
            let state = self.state.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
            let (bindings, _) = state.local_bindings(storage)?;
            bindings.iter().find(|(key, _)| key == name).map(|(_, slot)| slot.clone())
                .ok_or_else(|| RuntimeError::NameError(format!("no lexical cell for '{name}'")))?
        };
        let cell = match slot {
            LocalSlot::Cell(cell) => cell,
            LocalSlot::Inline(value) => {
                let _storage = self.root(Value::Object(storage))?;
                let cell = self.cell(value)?;
                self.locals_bind_cell(storage, name, cell)?;
                cell
            }
        };
        self.pin_values(&[Value::Object(cell)])?;
        Ok(cell)
    }
    pub fn locals_bind_cell(
        &self,
        storage: ObjectHandle,
        name: &str,
        cell: ObjectHandle,
    ) -> RuntimeResult<()> {
        if self.kind(cell)? != ObjectKind::Cell {
            return Err(RuntimeError::TypeError("expected closure cell".into()));
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(storage)?;
        match state.slots[index].object.as_mut().unwrap() {
            Object::LocalsStorage { bindings, .. } => {
                if let Some((_, slot)) = bindings.iter_mut().find(|(key, _)| key == name) {
                    *slot = LocalSlot::Cell(cell);
                } else {
                    bindings.push((name.to_owned(), LocalSlot::Cell(cell)));
                }
                Ok(())
            }
            _ => Err(RuntimeError::TypeError(
                "expected lexical locals storage".into(),
            )),
        }
    }
    pub fn locals_get(&self, storage: ObjectHandle, key: &Value) -> RuntimeResult<Option<Value>> {
        self.read_local(storage, key, LocalAccess::Lexical)
    }
    pub fn locals_set(&self, storage: ObjectHandle, key: Value, value: Value) -> RuntimeResult<()> {
        self.write_local(storage, key, value, LocalAccess::Lexical)
    }
    pub fn locals_remove(
        &self,
        storage: ObjectHandle,
        key: &Value,
    ) -> RuntimeResult<Option<Value>> {
        self.remove_local(storage, key, LocalAccess::Lexical)
    }
    pub fn locals_items(&self, storage: ObjectHandle) -> RuntimeResult<Vec<(Value, Value)>> {
        self.read_local_items(storage, LocalAccess::Lexical)
    }

    fn read_local(&self, storage: ObjectHandle, key: &Value, access: LocalAccess) -> RuntimeResult<Option<Value>> {
        let lookup = {
            let state = self.state.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
            state.validate_value(key)?;
            let (bindings, extras) = state.local_bindings(storage)?;
            match binding_position(bindings, key, access) {
                Some(index) => LocalLookup::Slot(state.local_value(&bindings[index].1)?),
                None => LocalLookup::Extras(extras),
            }
        };
        match lookup {
            LocalLookup::Slot(value) => self.pin_local_result(value),
            LocalLookup::Extras(None) if matches!(key, Value::Unicode(_)) => Ok(None),
            LocalLookup::Extras(extras) => self.dict_get(self.local_extras(storage, extras)?, key),
        }
    }

    fn local_extras(&self, storage: ObjectHandle, extras: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
        if let Some(extras) = extras {
            return Ok(extras);
        }
        // Publish before any key operation can invoke Python and reenter the
        // same frame-locals proxy. Looking up an exact string needs no mapping.
        let dictionary = self.dict()?;
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(storage)?;
        let Some(Object::LocalsStorage { extras, .. }) = state.slots[index].object.as_mut() else {
            return Err(RuntimeError::TypeError("expected lexical locals storage".into()));
        };
        Ok(*extras.get_or_insert(dictionary))
    }

    fn replace_local(
        &self, storage: ObjectHandle, key: &Value, access: LocalAccess, value: &mut Option<Value>,
    ) -> RuntimeResult<LocalLookup> {
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        state.validate_value(key)?;
        if let Some(value) = value {
            state.validate_value(value)?;
        }
        let storage_index = state.validate_handle(storage)?;
        let Some(Object::LocalsStorage { bindings, extras }) = state.slots[storage_index].object.as_ref()
        else { return Err(RuntimeError::TypeError("expected lexical locals storage".into())) };
        let Some(position) = binding_position(bindings, key, access) else { return Ok(LocalLookup::Extras(*extras)) };
        let slot = state.local_slot_mut(storage_index, position)?;
        Ok(LocalLookup::Slot(std::mem::replace(slot, value.take())))
    }

    fn write_local(&self, storage: ObjectHandle, key: Value, value: Value, access: LocalAccess) -> RuntimeResult<()> {
        let mut value = Some(value);
        match self.replace_local(storage, &key, access, &mut value)? {
            LocalLookup::Slot(_) => Ok(()),
            LocalLookup::Extras(extras) => self.dict_set(self.local_extras(storage, extras)?, key, value.expect("extras assignment retains its value")),
        }
    }

    fn remove_local(&self, storage: ObjectHandle, key: &Value, access: LocalAccess) -> RuntimeResult<Option<Value>> {
        match self.replace_local(storage, key, access, &mut None)? {
            LocalLookup::Slot(value) => self.pin_local_result(value),
            LocalLookup::Extras(None) if matches!(key, Value::Unicode(_)) => Ok(None),
            LocalLookup::Extras(extras) => self.dict_remove(self.local_extras(storage, extras)?, key),
        }
    }

    fn pin_local_result(&self, value: Option<Value>) -> RuntimeResult<Option<Value>> {
        if let Some(value) = &value {
            self.pin_local_value(value)?;
        }
        Ok(value)
    }

    fn pin_local_value(&self, value: &Value) -> RuntimeResult<()> {
        if let Some(handle) = value.object() {
            self.pin_values(&[Value::Object(handle)])?;
        }
        Ok(())
    }

    fn read_local_items(&self, storage: ObjectHandle, access: LocalAccess) -> RuntimeResult<Vec<(Value, Value)>> {
        let (mut values, extras) = {
            let state = self.state.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
            let (bindings, extras) = state.local_bindings(storage)?;
            let mut values = Vec::new();
            for (name, slot) in bindings {
                let public = match (access, name.strip_prefix(FREE_PREFIX)) {
                    (LocalAccess::Frame, Some(name)) => {
                        if bindings.iter().any(|(key, _)| key == name) {
                            continue;
                        }
                        name
                    }
                    _ => name.as_str(),
                };
                if let Some(value) = state.local_value(slot)? {
                    values.push((Value::from(public), value));
                }
            }
            (values, extras)
        };
        if let Some(extras) = extras {
            values.extend(self.dict_items(extras)?);
        }
        self.pin_values(
            &values
                .iter()
                .flat_map(|(key, value)| [key, value])
                .filter_map(|value| value.object().map(Value::Object))
                .collect::<Vec<_>>(),
        )?;
        Ok(values)
    }
    /// A native closure environment contains globals separately from its tuple
    /// of lexical cells. All edges are ordinary traced heap objects.
    pub fn closure_environment(
        &self,
        globals: ObjectHandle,
        closure: ObjectHandle,
    ) -> RuntimeResult<ObjectHandle> {
        if self.kind(globals)? != ObjectKind::Module {
            return Err(RuntimeError::TypeError("expected module globals".into()));
        }
        for value in self.tuple_items(closure)? {
            if !matches!(value,Value::Object(cell) if self.kind(cell)? == ObjectKind::Cell) {
                return Err(RuntimeError::TypeError(
                    "closure entries must be cells".into(),
                ));
            }
        }
        self.tuple(vec![Value::Object(globals), Value::Object(closure)])
    }
    pub fn closure_parts(
        &self,
        environment: ObjectHandle,
    ) -> RuntimeResult<(ObjectHandle, ObjectHandle)> {
        let values = self.tuple_items(environment)?;
        if values.len() != 2 {
            return Err(RuntimeError::TypeError(
                "invalid native closure environment".into(),
            ));
        }
        let globals = values[0]
            .object()
            .ok_or_else(|| RuntimeError::TypeError("invalid closure globals".into()))?;
        let closure = values[1]
            .object()
            .ok_or_else(|| RuntimeError::TypeError("invalid closure tuple".into()))?;
        if self.kind(globals)? != ObjectKind::Module || self.kind(closure)? != ObjectKind::Tuple {
            return Err(RuntimeError::TypeError(
                "invalid native closure environment".into(),
            ));
        }
        Ok((globals, closure))
    }
}
