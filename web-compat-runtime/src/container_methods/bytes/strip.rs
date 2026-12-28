//! Endpoint trimming over immutable octets, independent of text whitespace.
use crate::*;

#[derive(Clone, Copy)]
enum Side {
    Both,
    Left,
    Right,
}

pub(super) fn both(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    apply(heap, env, call, "strip", Side::Both)
}

pub(super) fn left(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    apply(heap, env, call, "lstrip", Side::Left)
}

pub(super) fn right(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    apply(heap, env, call, "rstrip", Side::Right)
}

fn apply(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    name: &str,
    side: Side,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "bytes.{name}() takes no keyword arguments"
        )));
    }
    if call.varargs.len() > 1 {
        return Err(RuntimeError::TypeError(format!(
            "{name} expected at most 1 argument, got {}",
            call.varargs.len()
        )));
    }
    let (receiver, bytes) = super::subclasses::receiver(heap, env)?;
    let mut members = [false; 256];
    match call.varargs.first() {
        None | Some(Value::None) => {
            for byte in b" \t\n\r\x0b\x0c" {
                members[usize::from(*byte)] = true;
            }
        }
        Some(characters) => {
            // This checked conversion reads actual byte storage. It does not
            // coerce an iterable, call __bytes__, or treat an int as a length.
            let characters = crate::bytearrays::buffer_bytes(heap, characters)?;
            for byte in characters.iter() {
                members[usize::from(*byte)] = true;
            }
        }
    }
    let mut start = 0;
    let mut end = bytes.len();
    if !matches!(side, Side::Right) {
        while start < end && members[usize::from(bytes[start])] {
            start += 1;
        }
    }
    if !matches!(side, Side::Left) {
        while start < end && members[usize::from(bytes[end - 1])] {
            end -= 1;
        }
    }
    Ok(if start == 0 && end == bytes.len() {
        // Exact bytes preserve no-op identity. Subtypes return base bytes.
        super::subclasses::exact_result(&receiver, bytes)
    } else {
        Value::Bytes(bytes[start..end].into())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    fn invoke(
        heap: &mut Heap,
        receiver: Value,
        name: &str,
        arguments: &[Value],
    ) -> RuntimeResult<Value> {
        let method = heap.get_attribute(receiver, name)?;
        let mut call = CallArgs::default();
        for argument in arguments {
            call.positional(argument.clone());
        }
        heap.call_value(method.get()?, call)?.get()
    }

    #[test]
    fn bytes_strip_family_uses_ascii_membership_and_checked_native_buffers() -> RuntimeResult<()> {
        let mut heap = Heap::new();
        for (name, expected) in [
            ("strip", b"a".as_slice()),
            ("lstrip", b"a \0".as_slice()),
            ("rstrip", b"\0 a".as_slice()),
        ] {
            let source = Value::from(b"\0 a \0".to_vec());
            let characters = heap.bytearray(b"\0 ".to_vec())?;
            let _characters = heap.root(Value::Object(characters))?;
            assert_eq!(
                invoke(&mut heap, source, name, &[Value::Object(characters)])?,
                Value::from(expected.to_vec())
            );
            let source = Value::from(b"\x1c\x85\xa0".to_vec());
            let result = invoke(&mut heap, source.clone(), name, &[])?;
            let (Value::Bytes(source), Value::Bytes(result)) = (source, result) else {
                panic!("expected bytes payloads")
            };
            assert!(Rc::ptr_eq(&source, &result));
        }
        assert_eq!(
            invoke(
                &mut heap,
                Value::from(b" \t\n\r\x0b\x0ca \t\n\r\x0b\x0c".to_vec()),
                "strip",
                &[Value::None],
            )?,
            Value::from(b"a".to_vec())
        );
        assert_eq!(
            invoke(
                &mut heap,
                Value::from(b"\0\0next-member".to_vec()),
                "lstrip",
                &[Value::from(b"\0".to_vec())],
            )?,
            Value::from(b"next-member".to_vec())
        );
        Ok(())
    }

    #[test]
    fn bytes_strip_noop_preserves_exact_identity_and_normal_argument_errors() -> RuntimeResult<()> {
        let mut heap = Heap::new();
        for name in ["strip", "lstrip", "rstrip"] {
            let source = Value::from(b"abc".to_vec());
            let result = invoke(
                &mut heap,
                source.clone(),
                name,
                &[Value::from(Vec::<u8>::new())],
            )?;
            let (Value::Bytes(source), Value::Bytes(result)) = (source, result) else {
                panic!("expected bytes payloads")
            };
            assert!(Rc::ptr_eq(&source, &result));
            assert_eq!(
                invoke(
                    &mut heap,
                    Value::from(b"".to_vec()),
                    name,
                    &[Value::from(0)]
                )
                .unwrap_err(),
                RuntimeError::TypeError("a bytes-like object is required, not 'int'".into()),
            );
        }
        Ok(())
    }
}
