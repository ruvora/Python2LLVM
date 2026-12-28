//! A real first-class slice passed to a Python subscription slot unchanged.
use crate::*;
use num_traits::Signed;

impl Heap {
    pub(crate) fn construct_slice(&self, args: &CallArgs) -> RuntimeResult<RootGuard> {
        if args
            .arguments
            .iter()
            .any(|arg| matches!(arg, Argument::Keyword(..)))
        {
            return Err(RuntimeError::TypeError(
                "slice() takes no keyword arguments".into(),
            ));
        }
        let values: Vec<_> = args.values().cloned().collect();
        let parts = match values.as_slice() {
            [stop] => [Value::None, stop.clone(), Value::None],
            [start, stop] => [start.clone(), stop.clone(), Value::None],
            [start, stop, step] => [start.clone(), stop.clone(), step.clone()],
            [] => {
                return Err(RuntimeError::TypeError(
                    "slice expected at least 1 argument, got 0".into(),
                ));
            }
            _ => {
                return Err(RuntimeError::TypeError(format!(
                    "slice expected at most 3 arguments, got {}",
                    values.len()
                )));
            }
        };
        self.root(Value::Object(self.new_slice(parts)?))
    }

    pub(crate) fn initialize_slice_type(&self, class: ObjectHandle) -> RuntimeResult<()> {
        let descriptor = self.method_descriptor(class, "indices", None, indices)?;
        self.set_attr(class, "indices", Value::Object(descriptor))
    }

    pub(crate) fn readonly_slice_attribute(&self, name: &str, setting: bool) -> RuntimeResult<()> {
        let message = if matches!(name, "start" | "stop" | "step") {
            "readonly attribute".into()
        } else if setting {
            format!(
                "'slice' object has no attribute '{name}' and no __dict__ for setting new attributes"
            )
        } else {
            format!("'slice' object has no attribute '{name}'")
        };
        let exception = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(message)],
            None,
        )?;
        Err(self.raise(exception)?)
    }

    pub(crate) fn slice_attribute(
        &mut self,
        handle: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let parts = self.slice_parts(handle)?;
        let value = match name {
            "start" => parts[0].clone(),
            "stop" => parts[1].clone(),
            "step" => parts[2].clone(),
            "__class__" => Value::Object(self.builtin_type(BuiltinType::Slice)?),
            _ => {
                let class = self.builtin_type(BuiltinType::Slice)?;
                if let Some(method) = self.lookup_type_attr(class, name)? {
                    return self.descriptor_get(method, Some(Value::Object(handle)), class);
                }
                return Err(RuntimeError::AttributeMissing {
                    object: handle,
                    name: name.into(),
                });
            }
        };
        self.root(value)
    }
}

fn indices(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "slice.indices() takes no keyword arguments".into(),
        ));
    }
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "slice.indices() takes exactly one argument ({} given)",
            call.varargs.len()
        )));
    }
    let receiver = heap
        .native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected slice".into()))?;
    let Value::Int(length) = native_operator_index(heap, &call.varargs[0])? else {
        unreachable!()
    };
    if length.is_negative() {
        return Err(RuntimeError::ValueError(
            "length should not be negative".into(),
        ));
    }
    let [start, stop, step] = heap.slice_parts(receiver)?;
    let bounds = crate::slices::Bounds::unpack(heap, Some(start), Some(stop), Some(step))?;
    let (start, stop) = bounds.normalized_for_length(length);
    Ok(Value::Object(heap.tuple(vec![
        Value::Int(start),
        Value::Int(stop),
        Value::Int(bounds.step),
    ])?))
}

pub(crate) fn slice_operand(
    heap: &Heap,
    start: Option<Value>,
    stop: Option<Value>,
    step: Option<Value>,
) -> RuntimeResult<RootGuard> {
    let handle = heap.new_slice([
        start.unwrap_or(Value::None),
        stop.unwrap_or(Value::None),
        step.unwrap_or(Value::None),
    ])?;
    heap.root(Value::Object(handle))
}

pub(crate) fn item_parts(heap: &Heap, value: &Value) -> RuntimeResult<Option<[Value; 3]>> {
    let Some(handle) = value.object() else {
        return Ok(None);
    };
    if heap.kind(handle)? == ObjectKind::Slice {
        heap.slice_parts(handle).map(Some)
    } else {
        Ok(None)
    }
}
