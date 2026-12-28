use super::*;
use crate::NativeTypeParameter;
pub(crate) struct TypeParameterEvaluation {
    state: Weak<RefCell<State>>,
    owner: ObjectHandle,
    bit: u8,
}
impl Drop for TypeParameterEvaluation {
    fn drop(&mut self) {
        if let Some(state) = self.state.upgrade() {
            let mut state = state.borrow_mut();
            if let Ok(i) = state.validate_handle(self.owner) {
                if let Some(Object::TypeParameter(p)) = state.slots[i].object.as_mut() {
                    p.evaluating &= !self.bit;
                }
            }
        }
    }
}
impl Heap {
    pub(crate) fn type_parameter_import_globals(&self) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        Ok(state
            .frames
            .iter()
            .rev()
            .find_map(|frame| frame.source.as_ref().map(|source| source.globals)))
    }
    pub(crate) fn set_native_frame_callee(&self, h: ObjectHandle) -> RuntimeResult<()> {
        if self.kind(h)? != ObjectKind::Function {
            return Err(RuntimeError::TypeError(
                "native frame callee must be a function".into(),
            ));
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let frame = state
            .frames
            .last_mut()
            .ok_or(RuntimeError::Unsupported("native call frame is missing"))?;
        frame.callee = Some(h);
        frame.values.push(Value::Object(h));
        state.record_frame_pins(1);
        Ok(())
    }
    pub(crate) fn generator_frame_callee(
        &self,
        code: ObjectHandle,
    ) -> RuntimeResult<Option<ObjectHandle>> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        let Some(h) = state.frames.last().and_then(|frame| frame.callee) else {
            return Ok(None);
        };
        let i = state.validate_handle(h)?;
        Ok(match state.slots[i].object.as_ref().unwrap() {
            Object::Function(function) if function.code == Some(code) => Some(h),
            _ => None,
        })
    }
    pub(crate) fn type_parameter_caller_module(&self) -> RuntimeResult<Value> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        let Some(frame) = state
            .frames
            .iter()
            .rev()
            .find(|frame| frame.source.is_some())
        else {
            return Ok(Value::None);
        };
        let value = if let Some(h) = frame.callee {
            let i = state.validate_handle(h)?;
            match state.slots[i].object.as_ref().unwrap() {
                Object::Function(function) => function.module.clone(),
                _ => frame.module_snapshot.clone(),
            }
        } else {
            frame.module_snapshot.clone()
        };
        drop(state);
        self.pin_values(std::slice::from_ref(&value))?;
        Ok(value)
    }
    pub(crate) fn allocate_type_parameter(
        &self,
        info: NativeTypeParameter,
    ) -> RuntimeResult<ObjectHandle> {
        for value in info.edges() {
            self.validate(&value)?;
        }
        self.allocate(Object::TypeParameter(info))
    }
    pub fn type_parameter_info(&self, h: ObjectHandle) -> RuntimeResult<NativeTypeParameter> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let info = match state.slots[i].object.as_ref().unwrap() {
            Object::TypeParameter(info) => info.clone(),
            _ => {
                return Err(RuntimeError::TypeError(
                    "expected native type parameter".into(),
                ));
            }
        };
        drop(state);
        self.pin_values(&info.edges())?;
        Ok(info)
    }
    pub(crate) fn begin_type_parameter_evaluation(
        &self,
        h: ObjectHandle,
        field: &str,
    ) -> RuntimeResult<TypeParameterEvaluation> {
        let bit = match field {
            "bound" => 1,
            "constraints" => 2,
            _ => 4,
        };
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::TypeParameter(p) = state.slots[i].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected native type parameter".into(),
            ));
        };
        if p.evaluating & bit != 0 {
            return Err(RuntimeError::Unsupported(
                "recursive type parameter evaluation requires RecursionError support",
            ));
        }
        p.evaluating |= bit;
        Ok(TypeParameterEvaluation {
            state: Rc::downgrade(&self.state),
            owner: h,
            bit,
        })
    }
    pub(crate) fn cache_type_parameter_value(
        &self,
        h: ObjectHandle,
        field: &str,
        value: Value,
    ) -> RuntimeResult<()> {
        self.validate(&value)?;
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::TypeParameter(p) = state.slots[i].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected native type parameter".into(),
            ));
        };
        match field {
            "bound" => p.bound = Some(value),
            "constraints" => p.constraints = Some(value),
            _ => p.default = Some(value),
        }
        Ok(())
    }
    pub(crate) fn store_type_parameter_attribute(
        &self,
        h: ObjectHandle,
        name: &str,
        value: Option<Value>,
    ) -> RuntimeResult<()> {
        if let Some(v) = &value {
            self.validate(v)?;
        }
        let mut state = self
            .state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let Object::TypeParameter(p) = state.slots[i].object.as_mut().unwrap() else {
            return Err(RuntimeError::TypeError(
                "expected native type parameter".into(),
            ));
        };
        if let Some(index) = p.attributes.iter().position(|(k, _)| k == name) {
            if let Some(v) = value {
                p.attributes[index].1 = v;
            } else {
                p.attributes.remove(index);
            }
            return Ok(());
        }
        if let Some(v) = value {
            p.attributes.push((name.into(), v));
            return Ok(());
        }
        Err(RuntimeError::AttributeMissing {
            object: h,
            name: name.into(),
        })
    }
    pub fn no_default(&self) -> RuntimeResult<ObjectHandle> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        state.owner()?;
        if let Some(h) = state.no_default {
            return Ok(h);
        }
        drop(state);
        let h = self.allocate(Object::NoDefault)?;
        self.state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?
            .no_default = Some(h);
        Ok(h)
    }
    pub(crate) fn const_evaluator(&self, value: Value) -> RuntimeResult<ObjectHandle> {
        self.validate(&value)?;
        self.allocate(Object::ConstEvaluator(value))
    }
    pub(crate) fn const_evaluator_value(&self, h: ObjectHandle) -> RuntimeResult<Value> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let value = match state.slots[i].object.as_ref().unwrap() {
            Object::ConstEvaluator(value) => value.clone(),
            _ => return Err(RuntimeError::TypeError("expected constevaluator".into())),
        };
        drop(state);
        self.pin_values(std::slice::from_ref(&value))?;
        Ok(value)
    }
    pub(crate) fn param_spec_projection(
        &self,
        origin: Value,
        kwargs: bool,
    ) -> RuntimeResult<ObjectHandle> {
        self.validate(&origin)?;
        self.allocate(Object::ParamSpecProjection(
            crate::NativeParamSpecProjection { origin, kwargs },
        ))
    }
    pub fn param_spec_projection_info(
        &self,
        h: ObjectHandle,
    ) -> RuntimeResult<crate::NativeParamSpecProjection> {
        let state = self
            .state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let i = state.validate_handle(h)?;
        let info = match state.slots[i].object.as_ref().unwrap() {
            Object::ParamSpecProjection(info) => info.clone(),
            _ => {
                return Err(RuntimeError::TypeError(
                    "expected ParamSpecArgs/ParamSpecKwargs".into(),
                ));
            }
        };
        drop(state);
        self.pin_values(std::slice::from_ref(&info.origin))?;
        Ok(info)
    }
}
