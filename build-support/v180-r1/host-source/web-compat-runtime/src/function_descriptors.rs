//! The actual function descriptor slot. Binding preserves the original function.
use crate::*;

impl Heap {
    pub(crate) fn initialize_function_descriptor_type(
        &self,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        let descriptor = self.slot_wrapper_descriptor(
            class,
            "__get__",
            Some("Return an attribute of instance, which is of type owner."),
            function_get,
        )?;
        self.set_attr(class, "__get__", Value::Object(descriptor))
    }

    pub(crate) fn function_get_descriptor_attribute(
        &self,
        function: ObjectHandle,
    ) -> RuntimeResult<Value> {
        let class = self.builtin_type(BuiltinType::Function)?;
        let descriptor = self
            .get_attr(class, "__get__")?
            .and_then(|value| value.object())
            .ok_or(RuntimeError::Unsupported(
                "canonical function.__get__ descriptor is missing",
            ))?;
        self.bind_method_descriptor(descriptor, Value::Object(function))?
            .get()
    }
}

fn function_get(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "wrapper __get__() takes no keyword arguments".into(),
        ));
    }
    let count = call.varargs.len();
    if count == 0 {
        return Err(RuntimeError::TypeError(
            "__get__ expected at least 1 argument, got 0".into(),
        ));
    }
    if count > 2 {
        return Err(RuntimeError::TypeError(format!(
            "__get__ expected at most 2 arguments, got {count}"
        )));
    }
    let function = heap.native_method_receiver(environment)?;
    let function = function.object().ok_or_else(|| {
        RuntimeError::TypeError("function.__get__ receiver is not a function".into())
    })?;
    let instance = &call.varargs[0];
    if matches!(instance, Value::None) {
        if call
            .varargs
            .get(1)
            .is_none_or(|owner| matches!(owner, Value::None))
        {
            return Err(RuntimeError::TypeError(
                "__get__(None, None) is invalid".into(),
            ));
        }
        return Ok(Value::Object(function));
    }
    Ok(Value::Object(
        heap.bound_method(function, instance.clone())?,
    ))
}
