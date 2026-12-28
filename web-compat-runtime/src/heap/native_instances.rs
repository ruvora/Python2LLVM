use super::*;

/// Ordinary classes and subclasses may own an arena-traced native resource.
#[derive(Clone, Debug)]
pub(crate) enum NativeInstancePayload {
    Array(Rc<RefCell<Vec<std::ffi::c_int>>>),
    Bytes(Rc<[u8]>),
    Float(f64),
    Io(Rc<RefCell<crate::native_io::IoStream>>),
    IoBuffer(Rc<crate::native_io::buffered::Buffer>),
    IoText(Rc<crate::native_io::text::TextObject>),
    Sqlite(Rc<crate::native_sqlite::SqliteObject>),
    #[cfg(any(windows, target_os = "linux"))]
    FileIo(Rc<crate::native_file_io::FileIo>),
    Pydantic(Rc<crate::pydantic_core::PydanticObject>),
    Complex(crate::native_complex::ComplexValue),
    Tokenizer(Rc<crate::native_tokenize::Tokenizer>),
    RegexIteration(Rc<crate::sre::iteration::RegexIteration>),
    Random(Rc<RefCell<crate::native_random::Mt19937>>),
    Digest(Rc<crate::native_hashlib::HashObject>),
    #[cfg(target_os = "linux")]
    Zlib(Rc<RefCell<crate::native_zlib::StreamObject>>),
    #[cfg(target_os = "linux")]
    Socket(Rc<crate::native_socket::SocketObject>),
}

impl NativeInstancePayload {
    pub(super) fn edges(&self) -> Vec<Value> {
        match self {
            Self::Array(_) => Vec::new(),
            Self::Bytes(_) | Self::Float(_) => Vec::new(),
            Self::Io(_) => vec![],
            Self::IoBuffer(buffer) => buffer.edges(),
            Self::IoText(text) => text.edges(),
            Self::Sqlite(object) => object.edges(),
            #[cfg(any(windows, target_os = "linux"))]
            Self::FileIo(_) => Vec::new(),
            Self::Pydantic(object) => object.edges(),
            Self::Complex(_) => Vec::new(),
            Self::Tokenizer(object) => object.edges(),
            Self::RegexIteration(iteration) => iteration.edges(),
            Self::Random(_) => Vec::new(),
            Self::Digest(_) => Vec::new(),
            #[cfg(target_os = "linux")]
            Self::Zlib(_) => Vec::new(),
            #[cfg(target_os = "linux")]
            Self::Socket(_) => Vec::new(),
        }
    }
}

impl Heap {
    /// Read the physical float without running user conversion methods.
    pub(crate) fn native_float(&self, value: &Value) -> RuntimeResult<Option<f64>> {
        match value {
            Value::Float(number) => Ok(Some(*number)),
            Value::Object(handle) => {
                let state = self.state.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
                let slot = state.validate_handle(*handle)?;
                Ok(match &state.slots[slot].object {
                    Some(Object::Instance { native_payload: Some(NativeInstancePayload::Float(number)), .. }) => Some(*number),
                    _ => None,
                })
            }
            _ => Ok(None),
        }
    }

    pub(crate) fn set_ordinary_instance_class(
        &self,
        instance: ObjectHandle,
        value: Value,
    ) -> RuntimeResult<()> {
        let Some(class) = value.object().filter(|class| self.kind(*class) == Ok(ObjectKind::Type)) else {
            let name = self.type_metadata(self.type_of(&value)?)?.name;
            return Err(RuntimeError::TypeError(format!(
                "__class__ must be set to a class, not '{name}' object"
            )));
        };
        let current = self.instance_class(instance)?;
        let object = self.builtin_type(BuiltinType::Object)?;
        let current_mro = self.type_mro(current)?;
        let new_mro = self.type_mro(class)?;
        let has_native_base = {
            let state = self.state.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
            let is_builtin = |class: ObjectHandle| {
                state.builtin_types.values().chain(state.native_classes.values()).any(|&typ| typ == class)
            };
            if is_builtin(current) || is_builtin(class) {
                return Err(RuntimeError::TypeError(
                    "__class__ assignment only supported for mutable types or ModuleType subclasses".into(),
                ));
            }
            current_mro.iter().chain(&new_mro).any(|&base| base != object && is_builtin(base))
        };
        let before = self.type_slot_layout(current)?;
        let after = self.type_slot_layout(class)?;
        if has_native_base || self.native_instance_payload(instance)?.is_some()
            || before.dictionary != after.dictionary
            || before.weakrefs != after.weakrefs
            || !before.entries.iter().map(|(_, name)| name).eq(after.entries.iter().map(|(_, name)| name))
        {
            return Err(self.class_assignment_layout_error(current, class)?);
        }
        let (before_owner, before_parent) = self.ordinary_assignment_base(current, object)?;
        let (after_owner, after_parent) = self.ordinary_assignment_base(class, object)?;
        if before_owner != after_owner && before_parent != after_parent {
            return Err(self.class_assignment_layout_error(current, class)?);
        }

        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        let slot = state.validate_handle(instance)?;
        state.validate_handle(class)?;
        let Some(Object::Instance { class: actual, native_payload: None, .. }) = &mut state.slots[slot].object else {
            return Err(RuntimeError::TypeError("expected ordinary instance".into()));
        };
        *actual = class;
        Ok(())
    }

    fn class_assignment_layout_error(&self, current: ObjectHandle, class: ObjectHandle) -> RuntimeResult<RuntimeError> {
        Ok(RuntimeError::TypeError(format!(
            "__class__ assignment: '{}' object layout differs from '{}'",
            self.type_metadata(class)?.name, self.type_metadata(current)?.name,
        )))
    }

    // Follow the primary base while the ordinary instance has the same
    // physical fields. Stop at object, which has no heap-instance layout.
    fn ordinary_assignment_base(
        &self,
        mut class: ObjectHandle,
        object: ObjectHandle,
    ) -> RuntimeResult<(ObjectHandle, Option<ObjectHandle>)> {
        loop {
            let layout = self.type_slot_layout(class)?;
            let mut primary: Option<(ObjectHandle, slots::NativeSlotLayout)> = None;
            for base in self.type_metadata(class)?.bases {
                let base_layout = self.type_slot_layout(base)?;
                if primary.as_ref().is_none_or(|(_, current)| {
                    current.entries.len() < base_layout.entries.len()
                }) {
                    primary = Some((base, base_layout));
                }
            }
            let Some((base, base_layout)) = primary else { return Ok((class, None)) };
            if base == object || layout.dictionary != base_layout.dictionary
                || layout.weakrefs != base_layout.weakrefs || layout.entries != base_layout.entries
            {
                return Ok((class, Some(base)));
            }
            class = base;
        }
    }

    pub(crate) fn set_bytes_class(&self, instance: ObjectHandle, class: ObjectHandle) -> RuntimeResult<()> {
        let base = self.builtin_type(BuiltinType::Bytes)?;
        if class == base || self.cached_builtin_kind(class)?.is_some() {
            return Err(RuntimeError::TypeError(
                "__class__ assignment only supported for mutable types or ModuleType subclasses".into(),
            ));
        }
        let current = self.instance_class(instance)?;
        let a = self.type_slot_layout(current)?;
        let b = self.type_slot_layout(class)?;
        if !self.is_subclass(class, base)? || a.dictionary != b.dictionary || a.weakrefs != b.weakrefs || a.entries != b.entries {
            return Err(RuntimeError::TypeError(format!(
                "__class__ assignment: '{}' object layout differs from '{}'",
                self.type_metadata(class)?.name, self.type_metadata(current)?.name
            )));
        }
        let mut state = self.state.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(instance)?;
        let Some(Object::Instance { class: actual, native_payload: Some(NativeInstancePayload::Bytes(_)), .. }) = &mut state.slots[index].object else {
            return Err(RuntimeError::TypeError("expected a native bytes instance".into()));
        };
        *actual = class;
        Ok(())
    }

    pub(crate) fn allocate_instance_payload(
        &self,
        class: ObjectHandle,
        payload: Option<NativeInstancePayload>,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::Instance {
            class,
            attributes: Vec::new(),
            dictionary: None,
            slot_values: vec![None; self.type_slot_layout(class)?.entries.len()],
            native_payload: payload,
        })
    }

    pub(crate) fn native_instance_payload(
        &self,
        instance: ObjectHandle,
    ) -> RuntimeResult<Option<NativeInstancePayload>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(instance)?;
        match &state.slots[index].object {
            Some(Object::Instance { native_payload, .. }) => Ok(native_payload.clone()),
            _ => Err(RuntimeError::TypeError("expected native instance".into())),
        }
    }

    pub(crate) fn set_native_instance_payload(
        &self,
        instance: ObjectHandle,
        payload: NativeInstancePayload,
    ) -> RuntimeResult<()> {
        let edges = payload.edges();
        let replaced = {
            let mut state = self
                .state
                .try_borrow_mut()
                .map_err(|_| RuntimeError::BorrowConflict)?;
            let index = state.validate_handle(instance)?;
            for edge in &edges {
                state.validate_value(edge)?;
            }
            match &mut state.slots[index].object {
                Some(Object::Instance { native_payload, .. }) => native_payload.replace(payload),
                _ => return Err(RuntimeError::TypeError("expected native instance".into())),
            }
        };
        drop(replaced);
        Ok(())
    }
}
