//! Actual str.__new__ NativeCode argument binding.
//!
//! `call` is the result of a generic varargs/varkw Signature binding: its
//! keyword names are unique, and varargs still starts with the explicit cls.
//! The caller performs Python string conversion only AFTER this binder returns.
//! No Python slot or callback is invoked here.
use crate::{
    BoundCall, BuiltinType, Heap, ObjectHandle, ObjectKind, RuntimeError, RuntimeResult, Value,
};
use std::rc::Rc;

pub(super) struct UnicodeArguments {
    pub object: Option<Value>,
    pub decoding: Option<(Rc<str>, Rc<str>)>,
}

pub(super) fn parse_new(
    heap: &Heap,
    call: &BoundCall,
) -> RuntimeResult<(ObjectHandle, UnicodeArguments)> {
    let Some(first) = call.varargs.first() else {
        return Err(RuntimeError::TypeError(
            "str.__new__(): not enough arguments".into(),
        ));
    };
    let class = match first.object() {
        Some(class) if heap.kind(class)? == ObjectKind::Type => class,
        _ => {
            return Err(RuntimeError::TypeError(format!(
                "str.__new__(X): X is not a type object ({})",
                heap.type_metadata(heap.type_of(first)?)?.name
            )));
        }
    };
    let string_type = heap.builtin_type(BuiltinType::Str)?;
    if !heap.is_subclass(class, string_type)? {
        let name = heap.type_metadata(class)?.name;
        return Err(RuntimeError::TypeError(format!(
            "str.__new__({name}): {name} is not a subtype of str"
        )));
    }

    Ok((class, parse(heap, &call.varargs[1..], &call.varkw)?))
}

pub(super) fn parse(
    heap: &Heap,
    positional: &[Value],
    keywords: &[(String, Value)],
) -> RuntimeResult<UnicodeArguments> {
    let supplied = positional.len() + keywords.len();
    if supplied > 3 {
        return Err(RuntimeError::TypeError(format!(
            "str() takes at most 3 arguments ({supplied} given)"
        )));
    }
    let names = ["object", "encoding", "errors"];
    let mut values: [Option<Value>; 3] =
        std::array::from_fn(|index| positional.get(index).cloned());
    // Clinic's keyword unpacking binds known names before it rejects unknown
    // names. Positional/name collisions therefore beat an unknown keyword.
    for (index, name) in names.iter().enumerate() {
        if let Some((_, value)) = keywords.iter().find(|(key, _)| key.as_str() == *name) {
            if positional.get(index).is_some() {
                return Err(RuntimeError::TypeError(format!(
                    "argument for str() given by name ('{name}') and position ({})",
                    index + 1
                )));
            }
            values[index] = Some(value.clone());
        }
    }
    if let Some((name, _)) = keywords
        .iter()
        .find(|(key, _)| !names.contains(&key.as_str()))
    {
        return Err(RuntimeError::TypeError(format!(
            "str() got an unexpected keyword argument '{name}'"
        )));
    }

    // Encoding/errors validation also runs when object was omitted. Native
    // Unicode payload extraction ignores overridden __str__/__len__ slots.
    let codec_name = |index: usize, default: &'static str| -> RuntimeResult<Rc<str>> {
        if let Some(value) = &values[index] {
            let Some(text) = heap.native_unicode(value)? else {
                let actual = if matches!(value, Value::None) {
                    "None".into()
                } else {
                    heap.type_metadata(heap.type_of(value)?)?.name
                };
                return Err(RuntimeError::TypeError(format!(
                    "str() argument '{}' must be str, not {actual}",
                    names[index]
                )));
            };
            if text.contains('\0') {
                return Err(RuntimeError::ValueError("embedded null character".into()));
            }
            Ok(text)
        } else {
            Ok(Rc::from(default))
        }
    };
    let decoding = if values[1].is_some() || values[2].is_some() {
        Some((codec_name(1, "utf-8")?, codec_name(2, "strict")?))
    } else {
        None
    };
    Ok(UnicodeArguments {
        object: values[0].take(),
        decoding,
    })
}
