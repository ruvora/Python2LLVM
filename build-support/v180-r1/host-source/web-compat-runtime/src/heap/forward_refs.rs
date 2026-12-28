use super::*;
impl Heap {
    pub(crate) fn forward_ref_member_value(
        &self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<Value> {
        let info = self.forward_ref_info(handle)?;
        let value = match name {
            "__forward_module__" => Some(info.module),
            "__forward_is_argument__" => Some(info.is_argument),
            "__forward_is_class__" => Some(info.is_class),
            "__owner__" => Some(info.owner),
            "__arg__" => Some(Value::from(info.argument)),
            "__globals__" => Some(info.globals.map(Value::Object).unwrap_or(Value::None)),
            "__extra_names__" => Some(info.extra_names.map(Value::Object).unwrap_or(Value::None)),
            "__cell__" => Some(info.cell.map(Value::Object).unwrap_or(Value::None)),
            "__code__" => info.code,
            "__ast_node__" => info.ast_node,
            "__resolved_str_cache__" => info.resolved_cache,
            "__stringifier_dict__" => info.stringifier_dict,
            _ => None,
        };
        value.ok_or_else(|| RuntimeError::AttributeMissing { object: handle, name: name.into() })
    }

    pub(crate) fn convert_annotation_symbol(
        &self,
        handle: ObjectHandle,
        info: crate::NativeForwardRefInfo,
    ) -> RuntimeResult<()> {
        for value in info.edges() {
            self.validate(&value)?;
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        if !matches!(
            state.slots[index].object.as_ref().unwrap(),
            Object::AnnotationSymbol(_)
        ) {
            return Err(RuntimeError::TypeError(
                "expected live annotation symbol".into(),
            ));
        }
        state.slots[index].object = Some(Object::ForwardRef(Box::new(info)));
        Ok(())
    }
    pub(crate) fn set_forward_ref_attribute(
        &self,
        handle: ObjectHandle,
        name: &str,
        value: Value,
    ) -> RuntimeResult<()> {
        self.validate(&value)?;
        if matches!(name, "__globals__" | "__extra_names__")
            && !matches!(value, Value::None)
            && !value
                .object()
                .is_some_and(|h| self.kind(h) == Ok(ObjectKind::Dict))
        {
            return Err(RuntimeError::Unsupported(
                "ForwardRef namespace slots currently require actual dict or None",
            ));
        }
        if name == "__cell__"
            && !matches!(value, Value::None)
            && !value
                .object()
                .is_some_and(|h| matches!(self.kind(h), Ok(ObjectKind::Cell | ObjectKind::Dict)))
        {
            return Err(RuntimeError::Unsupported(
                "ForwardRef cell slot currently requires actual cell, dict or None",
            ));
        }
        if name == "__arg__" && !matches!(value, Value::Unicode(_)) {
            return Err(RuntimeError::Unsupported(
                "non-string ForwardRef argument slot mutation is not implemented",
            ));
        }
        if name == "__resolved_str_cache__" && !matches!(value, Value::Unicode(_) | Value::None) {
            return Err(RuntimeError::Unsupported(
                "ForwardRef resolved string cache currently requires str or None",
            ));
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::ForwardRef(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected ForwardRef".into()));
        };
        match name {
            "__forward_module__" => info.module = value,
            "__forward_is_argument__" => info.is_argument = value,
            "__forward_is_class__" => info.is_class = value,
            "__owner__" => info.owner = value,
            "__globals__" => info.globals = value.object(),
            "__extra_names__" => info.extra_names = value.object(),
            "__cell__" => info.cell = value.object(),
            "__code__" => info.code = Some(value),
            "__ast_node__" => info.ast_node = Some(value),
            "__resolved_str_cache__" => info.resolved_cache = Some(value),
            "__stringifier_dict__" => info.stringifier_dict = Some(value),
            "__arg__" => {
                let Value::Unicode(value) = value else {
                    unreachable!()
                };
                info.argument = value.to_string();
                info.name_only = crate::forward_refs::is_name(&info.argument);
                info.symbolic_expression = None;
            }
            "__forward_arg__" | "__resolved_str__" | "__forward_code__" => {
                drop(state);
                let exception = self.builtin_exception(
                    BuiltinType::AttributeError,
                    vec![Value::from(format!(
                        "property '{name}' of 'ForwardRef' object has no setter"
                    ))],
                    None,
                )?;
                return Err(self.raise(exception)?);
            }
            "__weakref__" => {
                drop(state);
                let exception = self.builtin_exception(
                    BuiltinType::AttributeError,
                    vec![Value::from("attribute '__weakref__' of 'ForwardRef' objects is not writable")],
                    None,
                )?;
                return Err(self.raise(exception)?);
            }
            "__class__" => {
                return Err(RuntimeError::Unsupported(
                    "ForwardRef class mutation is not implemented",
                ));
            }
            _ => {
                return Err(RuntimeError::AttributeMissing {
                    object: handle,
                    name: name.into(),
                });
            }
        };
        Ok(())
    }

    pub(crate) fn delete_forward_ref_member(
        &self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<()> {
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::ForwardRef(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected ForwardRef".into()));
        };
        let slot = match name {
            "__code__" => &mut info.code,
            "__ast_node__" => &mut info.ast_node,
            "__resolved_str_cache__" => &mut info.resolved_cache,
            "__stringifier_dict__" => &mut info.stringifier_dict,
            _ => {
                return Err(RuntimeError::Unsupported(
                    "deleting this ForwardRef slot is not implemented",
                ));
            }
        };
        if slot.take().is_none() {
            return Err(RuntimeError::AttributeMissing { object: handle, name: name.into() });
        }
        Ok(())
    }
    pub(crate) fn allocate_forward_ref(
        &self,
        info: crate::NativeForwardRefInfo,
    ) -> RuntimeResult<ObjectHandle> {
        self.allocate(Object::ForwardRef(Box::new(info)))
    }
    pub fn forward_ref_info(
        &self,
        handle: ObjectHandle,
    ) -> RuntimeResult<crate::NativeForwardRefInfo> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::ForwardRef(info) = state.slots[index].object.as_ref().unwrap() else {
            return Err(RuntimeError::TypeError("expected actual ForwardRef".into()));
        };
        let info = info.as_ref().clone();
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
    pub(crate) fn store_forward_ref_resolved(
        &self,
        handle: ObjectHandle,
        resolved: Value,
    ) -> RuntimeResult<()> {
        self.validate(&resolved)?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::ForwardRef(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected ForwardRef".into()));
        };
        info.resolved_cache = Some(resolved);
        Ok(())
    }
    pub fn configure_forward_ref_origin(
        &self,
        handle: ObjectHandle,
        globals: Option<ObjectHandle>,
        cell: Option<ObjectHandle>,
        extra_names: Option<ObjectHandle>,
    ) -> RuntimeResult<()> {
        for handle in [globals, cell, extra_names].into_iter().flatten() {
            self.validate(&Value::Object(handle))?;
        }
        if let Some(globals) = globals {
            if self.kind(globals)? != ObjectKind::Dict {
                return Err(RuntimeError::TypeError(
                    "ForwardRef globals must be dict".into(),
                ));
            }
        }
        if let Some(cell) = cell {
            if !matches!(self.kind(cell)?, ObjectKind::Cell | ObjectKind::Dict) {
                return Err(RuntimeError::TypeError(
                    "ForwardRef cell must be cell or dictionary".into(),
                ));
            }
        }
        if let Some(extra) = extra_names {
            if self.kind(extra)? != ObjectKind::Dict {
                return Err(RuntimeError::TypeError(
                    "ForwardRef extra names must be dict".into(),
                ));
            }
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let index = state.validate_handle(handle)?;
        let Object::ForwardRef(info) = state.slots[index].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError("expected ForwardRef".into()));
        };
        info.globals = globals;
        info.cell = cell;
        info.extra_names = extra_names;
        Ok(())
    }
}
