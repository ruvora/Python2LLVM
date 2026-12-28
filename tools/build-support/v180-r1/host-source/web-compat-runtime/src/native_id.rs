//! Stable identities for the runtime's arena objects and shared scalar storage.
use crate::{BoundCall, Heap, ObjectHandle, RuntimeError, RuntimeResult, Value};
use num_bigint::BigInt;
use num_traits::ToPrimitive;
use std::rc::Rc;

// Match the canonical small-integer range recognized by `is` in access.rs.
const FIRST_SMALL_INT: i16 = -5;
const LAST_SMALL_INT: i16 = 256;
const SMALL_INT_COUNT: usize = (LAST_SMALL_INT - FIRST_SMALL_INT + 1) as usize;

struct SingletonAnchors {
    none: u8,
    not_implemented: u8,
    booleans: [u8; 2],
    small_integers: [u8; SMALL_INT_COUNT],
}

static SINGLETONS: SingletonAnchors = SingletonAnchors {
    none: 0,
    not_implemented: 0,
    booleans: [0; 2],
    small_integers: [0; SMALL_INT_COUNT],
};

fn shared_value_id(address: *const u8, kind: u8) -> Value {
    // Keep Rc data pointers separate from arena and singleton addresses.
    // For an empty slice, the data pointer is allowed to be one-past-end.
    let kind = BigInt::from(kind) << usize::BITS;
    Value::Int(kind | BigInt::from(address as usize))
}

pub(super) fn builtin_id(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError("id() takes no keyword arguments".into()));
    }
    let [value] = call.varargs.as_slice() else {
        return Err(RuntimeError::TypeError(format!(
            "id() takes exactly one argument ({} given)",
            call.varargs.len()
        )));
    };
    native_id_value(heap, value)
}

pub(crate) fn native_id_value(heap: &Heap, value: &Value) -> RuntimeResult<Value> {
    heap.validate(value)?;
    let address = match value {
        Value::Object(object) => heap.object_address(*object)?,
        Value::None => &SINGLETONS.none as *const u8 as usize,
        Value::NotImplemented => &SINGLETONS.not_implemented as *const u8 as usize,
        Value::Bool(value) => &SINGLETONS.booleans[usize::from(*value)] as *const u8 as usize,
        Value::Unicode(text) => return Ok(shared_value_id(Rc::as_ptr(text) as *const u8, 1)),
        Value::Bytes(bytes) => return Ok(shared_value_id(Rc::as_ptr(bytes) as *const u8, 2)),
        Value::Int(number) => {
            let number = number.to_i16().filter(|value| (FIRST_SMALL_INT..=LAST_SMALL_INT).contains(value));
            let Some(number) = number else {
                return Err(RuntimeError::Unsupported("id() requires a boxed identity for non-canonical integers"));
            };
            &SINGLETONS.small_integers[(number - FIRST_SMALL_INT) as usize] as *const u8 as usize
        }
        Value::Float(_) => {
            return Err(RuntimeError::Unsupported("id() requires a boxed identity for floats"));
        }
    };
    Ok(Value::Int(address.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CallArgs;

    fn id(heap: &mut Heap, value: Value) -> RuntimeResult<Value> {
        let builtin = heap.lookup_builtin("id")?.expect("registered builtin id");
        let mut call = CallArgs::default();
        call.positional(value);
        heap.call_value(builtin.get()?, call)?.get()
    }

    #[test]
    fn ids_follow_live_allocations_and_singletons() -> RuntimeResult<()> {
        let mut heap = Heap::new();
        let first = Value::Object(heap.list(Vec::new())?);
        let _first = heap.root(first.clone())?;
        let second = Value::Object(heap.list(Vec::new())?);
        let _second = heap.root(second.clone())?;
        let first_id = id(&mut heap, first.clone())?;
        assert_ne!(first_id, id(&mut heap, second)?);
        heap.collect()?;
        assert_eq!(first_id, id(&mut heap, first)?);

        for (first, second) in [
            (Value::from("same"), Value::from("same")),
            (Value::from(Vec::new()), Value::from(Vec::new())),
        ] {
            assert_eq!(first, second);
            assert_eq!(id(&mut heap, first.clone())?, id(&mut heap, first.clone())?);
            assert_ne!(id(&mut heap, first.clone())?, id(&mut heap, second.clone())?);
        }

        let none_id = id(&mut heap, Value::None)?;
        assert_ne!(none_id, id(&mut heap, Value::NotImplemented)?);
        assert_ne!(id(&mut heap, Value::Bool(true))?, id(&mut heap, Value::from(1))?);
        assert_eq!(id(&mut heap, Value::from(256))?, id(&mut heap, Value::from(256))?);
        assert!(matches!(id(&mut heap, Value::from(257)), Err(RuntimeError::Unsupported(_))));
        assert!(matches!(id(&mut heap, Value::Float(1.0)), Err(RuntimeError::Unsupported(_))));
        Ok(())
    }
}
