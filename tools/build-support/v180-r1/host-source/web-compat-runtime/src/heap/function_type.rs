use super::*;
impl Heap {
    /// types.coroutine replaces only this function's immutable native code
    /// metadata. Existing generators and functions sharing the old code retain it.
    pub(crate) fn mark_iterable_coroutine_function(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<bool> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Function(function) = state.slots[index].object.as_ref().unwrap() else {
            return Ok(false);
        };
        if function.builtin {
            return Ok(false);
        }
        let Some(code) = function.code else {
            return Ok(false);
        };
        let code_index = state.validate_handle(code)?;
        let Object::Code(code) = state.slots[code_index].object.as_ref().unwrap() else {
            unreachable!()
        };
        if code.metadata.flags & 0x180 != 0 {
            return Ok(true);
        }
        if code.metadata.flags & 0x20 == 0 {
            return Ok(false);
        }
        let mut replacement = code.clone();
        drop(state);
        replacement.metadata.flags |= 0x100;
        let replacement = self.allocate(Object::Code(replacement))?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::Function(function) = state.slots[index].object.as_mut().unwrap() else {
            unreachable!()
        };
        function.code = Some(replacement);
        Ok(true)
    }
    /// A generated factory may have the same registered Rust entry with a new
    /// iterable-coroutine code handle. Unrelated genexpr code must not inherit it.
    pub(crate) fn executing_function_code(
        &self,
        metadata: &NativeCodeMetadata,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        if metadata.flags & 0x20 == 0 {
            return Ok(None);
        }
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        if metadata.native_key.is_empty() {
            return Ok(None);
        }
        let Some(frame) = state.frames.last() else {
            return Ok(None);
        };
        // A suspended generator owns its original code even if the function
        // was decorated later. Its resumed materialized frame wins over callee.
        if let Some(source) = &frame.source {
            let index = state.validate_handle(source.code)?;
            if let Object::Code(code) = state.slots[index].object.as_ref().unwrap() {
                if code.metadata.native_key == metadata.native_key {
                    return Ok(Some(source.code));
                }
            }
        }
        let Some(callee) = frame.callee else {
            return Ok(None);
        };
        let index = state.validate_handle(callee)?;
        let Object::Function(function) = state.slots[index].object.as_ref().unwrap() else {
            return Ok(None);
        };
        let Some(code) = function.code else {
            return Ok(None);
        };
        let code_index = state.validate_handle(code)?;
        let Object::Code(actual) = state.slots[code_index].object.as_ref().unwrap() else {
            unreachable!()
        };
        if actual.metadata.native_key != metadata.native_key {
            return Ok(None);
        }
        Ok(Some(code))
    }
    pub(crate) fn has_source_execution_frame(&self) -> RuntimeResult<bool> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        Ok(state.source_frame_depth != 0)
    }
    pub(crate) fn code_name_values(&self, h: ObjectHandle) -> RuntimeResult<(Value, Value)> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::Code(code) = state.slots[i].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected native code".into()));
        };
        Ok((code.name.clone(), code.qualname.clone()))
    }
    pub(crate) fn code_function_entry(
        &self,
        h: ObjectHandle,
    ) -> RuntimeResult<crate::frames::NativeCodeEntry> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::Code(code) = state.slots[i].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected native code".into()));
        };
        let entry=code.entry.clone().filter(|_|!code.entry_conflict).ok_or(RuntimeError::Unsupported("FunctionType requires registered native AOT code; new bytecode and unregistered code are not executable"))?;
        drop(state);
        if let Some(v) = &entry.doc {
            self.pin_values(std::slice::from_ref(v))?;
        }
        Ok(entry)
    }
    pub(crate) fn register_code_entry(
        &self,
        function: ObjectHandle,
        code: ObjectHandle,
    ) -> RuntimeResult<()> {
        let function = self.function_object(function)?;
        if function.builtin {
            return Ok(());
        }
        let Some(globals) = function.globals else {
            return Ok(());
        };
        let metadata = self.code_info(code)?;
        let compatible = if metadata.freevars.is_empty() {
            function.native.environment == Some(globals)
        } else {
            match (function.native.environment, function.closure) {
                (Some(env), Some(closure)) if self.kind(env)? == ObjectKind::Tuple => {
                    self.tuple_items(env)? == vec![Value::Object(globals), Value::Object(closure)]
                        && self.tuple_len(closure)? == metadata.freevars.len()
                }
                _ => false,
            }
        };
        if !compatible {
            return Ok(());
        }
        let mut signature = function.native.metadata.signature.clone();
        for p in &mut signature.parameters {
            p.default = None;
        }
        let doc = if metadata.flags & 0x4000000 == 0 {
            Some(Value::None)
        } else if matches!(function.doc, Value::Unicode(_)) {
            Some(function.doc.clone())
        } else {
            None
        };
        let entry = crate::frames::NativeCodeEntry {
            code: function.native.code,
            signature,
            doc,
        };
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(code)?;
        let Object::Code(code) = state.slots[i].object.as_mut().unwrap() else {
            unreachable!()
        };
        if code.entry_conflict {
            return Ok(());
        }
        if let Some(previous) = &code.entry {
            let same_signature = previous.signature.varargs == entry.signature.varargs
                && previous.signature.varkw == entry.signature.varkw
                && previous.signature.parameters.len() == entry.signature.parameters.len()
                && previous
                    .signature
                    .parameters
                    .iter()
                    .zip(&entry.signature.parameters)
                    .all(|(a, b)| a.name == b.name && a.kind == b.kind);
            if !std::ptr::fn_addr_eq(previous.code, entry.code) || !same_signature {
                code.entry = None;
                code.entry_conflict = true;
            }
        } else {
            code.entry = Some(entry);
        }
        Ok(())
    }
    pub(crate) fn remember_code_doc(
        &self,
        function: ObjectHandle,
        value: &Value,
    ) -> RuntimeResult<()> {
        if !matches!(value, Value::Unicode(_)) {
            return Ok(());
        }
        let function = self.function_object(function)?;
        let Some(h) = function.code else {
            return Ok(());
        };
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        if let Object::Code(code) = state.slots[i].object.as_mut().unwrap() {
            if code.metadata.flags & 0x4000000 != 0 {
                if let Some(entry) = &mut code.entry {
                    if entry.doc.is_none() {
                        entry.doc = Some(value.clone());
                    }
                }
            }
        }
        Ok(())
    }
    pub(crate) fn function_globals_namespace(
        &self,
        dictionary: ObjectHandle,
    ) -> RuntimeResult<ObjectHandle> {
        if self.kind(dictionary)? != ObjectKind::Dict {
            return Err(RuntimeError::TypeError(
                "function globals must be dict".into(),
            ));
        }
        self.allocate(Object::Module {
            name: "<native function globals>".into(),
            attributes: Vec::new(),
            dictionary: Some(dictionary),
            spec: None,
            initialization: crate::ModuleInitialization::Unmanaged,
            initializing_cell: None,
        })
    }
    pub(crate) fn install_function_constructor_values(
        &self,
        h: ObjectHandle,
        name: Value,
        qualname: Value,
        doc: Value,
        defaults: Option<ObjectHandle>,
        kwdefaults: Option<ObjectHandle>,
    ) -> RuntimeResult<()> {
        for v in [&name, &qualname, &doc] {
            self.validate(v)?;
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::Function(f) = state.slots[i].object.as_mut().unwrap() else {
            unreachable!()
        };
        f.name_value = name;
        f.qualname_value = qualname;
        f.doc = doc;
        f.defaults = defaults;
        f.keyword_defaults = kwdefaults;
        // FunctionType never captures the caller's private annotation context.
        f.annotation_context = None;
        f.exposed_globals = None;
        Ok(())
    }
}
