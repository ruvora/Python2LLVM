//! globals()/locals() inspect the actual calling AOT frame. Optimized locals
//! return fresh snapshots, while module/class namespaces retain dictionary aliasing.
use crate::{
    BoundCall, BuiltinType, Heap, ObjectHandle, RootGuard, RuntimeError, RuntimeResult, Value,
};

fn no_arguments(call: &BoundCall, name: &str) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes no keyword arguments"
        )));
    }
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes no arguments ({} given)",
            call.varargs.len()
        )));
    }
    Ok(())
}
pub fn current_globals(heap: &Heap) -> RuntimeResult<RootGuard> {
    let frame = heap.get_frame(0)?;
    let info = heap.frame_info(frame.get()?.object().expect("actual source frame"))?;
    heap.root(Value::Object(info.globals))
}
pub fn current_locals(heap: &Heap) -> RuntimeResult<RootGuard> {
    let frame = heap.get_frame(0)?;
    let handle = frame.get()?.object().expect("actual source frame");
    let info = heap.frame_info(handle)?;
    if !info.optimized {
        return heap.root(Value::Object(info.locals));
    }
    let proxy = heap.frame_locals(handle)?;
    heap.frame_locals_copy(proxy.get()?.object().expect("optimized frame locals proxy"))
}
pub(crate) fn builtin_globals(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    no_arguments(&call, "globals")?;
    current_globals(heap)?.get()
}
pub(crate) fn builtin_locals(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    no_arguments(&call, "locals")?;
    current_locals(heap)?.get()
}

/// vars() has the same calling-frame behavior as locals().  With an argument,
/// attribute lookup must run the real descriptor/__getattribute__ protocol:
/// CPython returns even a non-dict __dict__ override without copying it.
pub(crate) fn builtin_vars(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "vars() takes no keyword arguments".into(),
        ));
    }
    if call.varargs.len() > 1 {
        return Err(RuntimeError::TypeError(format!(
            "vars expected at most 1 argument, got {}",
            call.varargs.len()
        )));
    }
    let Some(value) = call.varargs.first() else {
        return current_locals(heap)?.get();
    };
    match heap.get_attribute(value.clone(), "__dict__") {
        Ok(dictionary) => dictionary.get(),
        Err(error) if heap.error_matches(&error, BuiltinType::AttributeError)? => {
            if let RuntimeError::Raised(exception) = error {
                heap.clear_exception(exception)?;
            }
            Err(RuntimeError::TypeError(
                "vars() argument must have __dict__ attribute".into(),
            ))
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CallArgs, FunctionMetadata, NativeCodeMetadata, NativeFunction, Signature, TypeMetadata,
    };

    fn vars(heap: &mut Heap, value: Value) -> RuntimeResult<Value> {
        builtin_vars(
            heap,
            None,
            BoundCall {
                varargs: vec![value],
                ..Default::default()
            },
        )
    }

    #[test]
    fn vars_keeps_exception_dictionary_live_and_dict_exception_is_catchable() {
        Heap::new()
            .native_host_scope(|heap| {
                let exception = heap.builtin_exception(
                    BuiltinType::ValueError,
                    vec![Value::from("blank")],
                    None,
                )?;
                let exception_root = heap.root(Value::Object(exception))?;
                let dictionary = vars(heap, exception_root.get()?)?;
                let dictionary_root = heap.root(dictionary.clone())?;
                heap.dict_set(
                    dictionary.object().unwrap(),
                    Value::from("detail"),
                    Value::from(7),
                )?;
                heap.collect()?;
                assert_eq!(vars(heap, exception_root.get()?)?, dictionary_root.get()?);
                assert_eq!(
                    heap.get_attribute(exception_root.get()?, "detail")?.get()?,
                    Value::from(7)
                );
                assert_eq!(
                    heap.exception_info(exception)?.arguments,
                    vec![Value::from("blank")]
                );
                let dict_type = heap.builtin_type(BuiltinType::Dict)?;
                let error = heap
                    .call(
                        dict_type,
                        CallArgs {
                            arguments: vec![crate::Argument::Positional(exception_root.get()?)],
                        },
                    )
                    .err()
                    .unwrap();
                assert!(heap.error_matches(&error, BuiltinType::TypeError)?);
                let prepared = heap.prepare_error(error)?;
                assert!(heap.error_matches(&prepared, BuiltinType::Exception)?);
                if let RuntimeError::Raised(error) = prepared {
                    heap.clear_exception(error)?;
                }
                Ok(())
            })
            .unwrap();
    }

    fn dictionary_override(
        heap: &mut Heap,
        env: Option<ObjectHandle>,
        _: BoundCall,
    ) -> RuntimeResult<Value> {
        let result = heap.get_attr(env.unwrap(), "result")?.unwrap();
        heap.collect()?;
        if let Some(error) = result
            .object()
            .filter(|object| heap.kind(*object) == Ok(crate::ObjectKind::Exception))
        {
            return Err(heap.raise(error)?);
        }
        Ok(result)
    }

    #[test]
    fn vars_runs_the_real_attribute_hook_and_preserves_non_attribute_errors() {
        Heap::new().native_host_scope(|heap| {
            let object = heap.builtin_type(BuiltinType::Object)?;
            let class = heap.type_object(TypeMetadata { name: "Owner".into(), module: "fixture".into(), bases: vec![object] })?;
            let environment = heap.module("vars_fixture")?;
            heap.set_attr(environment, "result", Value::from(42))?;
            let hook = heap.function(NativeFunction {
                code: dictionary_override,
                environment: Some(environment),
                metadata: FunctionMetadata { signature: Signature { varargs: Some("args".into()), ..Default::default() }, ..Default::default() },
            })?;
            heap.set_attr(class, "__getattribute__", Value::Object(hook))?;
            let instance = heap.instance(class)?;
            let instance_root = heap.root(Value::Object(instance))?;
            assert_eq!(vars(heap, instance_root.get()?)?, Value::from(42));
            let missing = heap.builtin_exception(BuiltinType::AttributeError, vec![Value::from("getter")], None)?;
            heap.set_attr(environment, "result", Value::Object(missing))?;
            assert!(matches!(vars(heap, instance_root.get()?), Err(RuntimeError::TypeError(ref text)) if text == "vars() argument must have __dict__ attribute"));
            let failure = heap.builtin_exception(BuiltinType::ValueError, vec![Value::from("getter")], None)?;
            heap.set_attr(environment, "result", Value::Object(failure))?;
            assert!(matches!(vars(heap, instance_root.get()?), Err(RuntimeError::Raised(error)) if error == failure));
            heap.clear_exception(failure)?;
            assert!(matches!(vars(heap, Value::None), Err(RuntimeError::TypeError(_))));
            Ok(())
        }).unwrap();
    }

    fn caller_locals(
        heap: &mut Heap,
        env: Option<ObjectHandle>,
        _: BoundCall,
    ) -> RuntimeResult<Value> {
        let globals = heap.module_dict(env.unwrap())?;
        let locals = heap.dict()?;
        heap.dict_set(locals, Value::from("value"), Value::from(1))?;
        let mut code = NativeCodeMetadata::new("vars_fixture.py", "caller", "caller", 1);
        code.flags = 3;
        code.varnames = vec!["value".into()];
        heap.set_frame_code(code, 1, 0, Value::Object(globals), Value::Object(locals))?;
        let first = builtin_vars(heap, None, BoundCall::default())?;
        let first_root = heap.root(first.clone())?;
        heap.dict_set(locals, Value::from("value"), Value::from(2))?;
        let second = builtin_vars(heap, None, BoundCall::default())?;
        assert_ne!(first_root.get()?, second);
        assert_eq!(
            heap.dict_get(first.object().unwrap(), &Value::from("value"))?,
            Some(Value::from(1))
        );
        assert_eq!(
            heap.dict_get(second.object().unwrap(), &Value::from("value"))?,
            Some(Value::from(2))
        );
        Ok(Value::None)
    }

    #[test]
    fn vars_without_arguments_observes_the_actual_callers_optimized_locals() {
        let mut heap = Heap::new();
        let globals = heap.module("vars_fixture").unwrap();
        let function = heap
            .function(NativeFunction {
                code: caller_locals,
                environment: Some(globals),
                metadata: FunctionMetadata::default(),
            })
            .unwrap();
        heap.call(function, CallArgs::default()).unwrap();
    }
}
