//! Exact endpoint removal over the existing immutable Unicode storage.
use crate::*;

pub(super) fn initialize(heap: &Heap, class: ObjectHandle) -> RuntimeResult<()> {
    for (name, callback, doc) in [
        (
            "removeprefix",
            remove_prefix as NativeCode,
            "Remove the given prefix when present, otherwise retain the text.",
        ),
        (
            "removesuffix",
            remove_suffix as NativeCode,
            "Remove the given suffix when present, otherwise retain the text.",
        ),
    ] {
        let descriptor = heap.method_descriptor(class, name, Some(doc), callback)?;
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    Ok(())
}

fn remove_prefix(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    remove(heap, environment, call, "removeprefix", true)
}

fn remove_suffix(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    remove(heap, environment, call, "removesuffix", false)
}

fn remove(
    heap: &Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
    name: &str,
    prefix: bool,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "str.{name}() takes no keyword arguments"
        )));
    }
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "str.{name}() takes exactly one argument ({} given)",
            call.varargs.len()
        )));
    }
    let receiver = heap.native_method_receiver(environment)?;
    let text = heap
        .native_unicode(&receiver)?
        .ok_or_else(|| RuntimeError::TypeError("str descriptor requires Unicode data".into()))?;
    let argument = &call.varargs[0];
    let Some(affix) = heap.native_unicode(argument)? else {
        let actual = if *argument == Value::None {
            "None".into()
        } else {
            heap.type_metadata(heap.type_of(argument)?)?.name
        };
        return Err(RuntimeError::TypeError(format!(
            "{name}() argument must be str, not {actual}"
        )));
    };
    // Matching valid UTF-8 strings also gives a scalar boundary for the
    // resulting slice; Python conversion/equality/length hooks are not used.
    let remainder = if prefix {
        text.strip_prefix(affix.as_ref())
    } else {
        text.strip_suffix(affix.as_ref())
    };
    if let Some(remainder) = remainder
        && remainder.len() != text.len()
    {
        return Ok(Value::from(remainder));
    }
    Ok(if matches!(receiver, Value::Unicode(_)) {
        Value::Unicode(text)
    } else {
        // A subtype result is a fresh exact str, even on an empty/no-op match.
        Value::from(text.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    fn invoke(heap: &mut Heap, receiver: Value, name: &str, affix: Value) -> RuntimeResult<Value> {
        let method = heap.get_attribute(receiver, name)?;
        let mut arguments = CallArgs::default();
        arguments.positional(affix);
        heap.call_value(method.get()?, arguments)?.get()
    }

    #[test]
    fn unicode_endpoint_removal_keeps_exact_noop_identity_and_scalar_boundaries()
    -> RuntimeResult<()> {
        let mut heap = Heap::new();
        let source = Value::from("é한🙂é");
        for name in ["removeprefix", "removesuffix"] {
            let result = invoke(&mut heap, source.clone(), name, Value::from(""))?;
            let (Value::Unicode(source), Value::Unicode(result)) = (&source, result) else {
                panic!("expected exact Unicode values")
            };
            assert!(Rc::ptr_eq(source, &result));
        }
        assert_eq!(
            invoke(&mut heap, source.clone(), "removeprefix", Value::from("é"))?,
            Value::from("한🙂é")
        );
        assert_eq!(
            invoke(&mut heap, source, "removesuffix", Value::from("é"))?,
            Value::from("é한🙂")
        );
        assert_eq!(
            invoke(
                &mut heap,
                Value::from("a\0b"),
                "removeprefix",
                Value::from("a\0")
            )?,
            Value::from("b")
        );
        Ok(())
    }

    #[test]
    fn unicode_endpoint_removal_reads_subtype_payload_and_returns_base_str() -> RuntimeResult<()> {
        let mut heap = Heap::new();
        let base = heap.builtin_type(BuiltinType::Str)?;
        let class = heap.type_object(TypeMetadata {
            name: "Text".into(),
            module: "test".into(),
            bases: vec![base],
        })?;
        let _class = heap.root(Value::Object(class))?;
        let receiver =
            Value::Object(heap.allocate_unicode_subclass(class, Rc::from("typing.List"))?);
        let _receiver = heap.root(receiver.clone())?;
        let result = invoke(&mut heap, receiver.clone(), "removeprefix", Value::from(""))?;
        assert!(matches!(result, Value::Unicode(_)));
        assert_eq!(result, Value::from("typing.List"));
        assert_eq!(
            invoke(&mut heap, receiver, "removeprefix", Value::from("typing."))?,
            Value::from("List")
        );
        assert_eq!(
            invoke(&mut heap, Value::from("abc"), "removesuffix", Value::None).unwrap_err(),
            RuntimeError::TypeError("removesuffix() argument must be str, not None".into())
        );
        Ok(())
    }
}
