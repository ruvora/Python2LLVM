//! Integer byte conversion following CPython 3.14.8.
use crate::{
    Argument, BindError, BoundCall, BuiltinType, CallArgs, Heap, ObjectHandle, ObjectKind, Parameter,
    ParameterKind, RuntimeError, RuntimeResult, Signature, Value, get_iterator, invoke_special,
    native_operator_call, os_errors::os_index, truthy,
};
use num_bigint::{BigInt, Sign};
use num_traits::ToPrimitive;
use std::borrow::Cow;

// The ordinary CPython bytes allocation includes four pointer-sized words
// (object header, length and cached hash) plus a terminating byte.
const BYTES_OBJECT_OVERHEAD: usize = 4 * std::mem::size_of::<usize>() + 1;

fn bind(call: BoundCall, name: &str, first: Parameter) -> RuntimeResult<BoundCall> {
    let positional = call.varargs.len();
    let total = positional + call.varkw.len();
    if total > 3 {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes at most 3 arguments ({total} given)"
        )));
    }
    if positional > 2 {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes at most 2 positional arguments ({positional} given)"
        )));
    }
    let arguments = CallArgs {
        arguments: call
            .varargs
            .into_iter()
            .map(Argument::Positional)
            .chain(
                call.varkw
                    .into_iter()
                    .map(|(name, value)| Argument::Keyword(name, value)),
            )
            .collect(),
    };
    let ordinary = ParameterKind::PositionalOrKeyword;
    Signature {
        parameters: vec![
            first,
            Parameter::defaulted("byteorder", ordinary, Value::from("big")),
            Parameter::defaulted("signed", ParameterKind::KeywordOnly, Value::Bool(false)),
        ],
        ..Default::default()
    }
    .bind(&arguments)
    .map_err(|error| match error {
        BindError::UnexpectedKeyword(keyword) => RuntimeError::TypeError(format!(
            "{name}() got an unexpected keyword argument '{keyword}'"
        )),
        BindError::MultipleValues(keyword) => {
            let position = if keyword == "byteorder" { 2 } else { 1 };
            RuntimeError::TypeError(format!(
                "argument for {name}() given by name ('{keyword}') and position ({position})"
            ))
        }
        BindError::DuplicateKeyword(keyword) => RuntimeError::TypeError(format!(
            "{name}() got multiple values for keyword argument '{keyword}'"
        )),
        BindError::MissingRequired(missing) if missing.len() == 1 => RuntimeError::TypeError(format!(
            "{name}() missing required argument '{}' (pos 1)", missing[0]
        )),
        other => other.into(),
    })
}

fn conversion_flags(heap: &Heap, call: &BoundCall, method: &str) -> RuntimeResult<(bool, bool)> {
    let byteorder = call.get("byteorder").expect("bound byteorder");
    let Some(order) = heap.native_unicode(byteorder)? else {
        let type_name = if *byteorder == Value::None {
            "None".to_owned()
        } else {
            heap.type_metadata(heap.type_of(byteorder)?)?.name
        };
        return Err(RuntimeError::TypeError(format!(
            "{method}() argument 'byteorder' must be str, not {type_name}"
        )));
    };
    let signed = truthy(heap, call.get("signed").expect("bound signed flag"))?;
    let little_endian = match order.as_ref() {
        "little" => true,
        "big" => false,
        _ => {
            return Err(RuntimeError::ValueError(
                "byteorder must be either 'little' or 'big'".into(),
            ));
        }
    };
    Ok((little_endian, signed))
}

fn integer_too_big() -> RuntimeError {
    RuntimeError::OverflowError("int too big to convert".into())
}

fn encode(
    number: &BigInt,
    length: usize,
    little_endian: bool,
    signed: bool,
) -> RuntimeResult<Vec<u8>> {
    if length > isize::MAX as usize - BYTES_OBJECT_OVERHEAD {
        return Err(RuntimeError::OverflowError("byte string is too large".into()));
    }
    let negative = number.sign() == Sign::Minus;
    if negative && !signed {
        return Err(RuntimeError::OverflowError(
            "can't convert negative int to unsigned".into(),
        ));
    }
    if u128::from(number.bits()) > 8 * length as u128 {
        return Err(integer_too_big());
    }
    if length == 0 {
        return Ok(Vec::new());
    }

    let mut bytes = if signed {
        number.to_signed_bytes_le()
    } else {
        number.magnitude().to_bytes_le()
    };
    if bytes.len() > length {
        return Err(integer_too_big());
    }
    bytes.try_reserve_exact(length - bytes.len()).map_err(|_| {
        RuntimeError::Unsupported("int.to_bytes result exceeds available native memory")
    })?;
    bytes.resize(length, if negative { 0xff } else { 0 });
    if !little_endian {
        bytes.reverse();
    }
    Ok(bytes)
}

pub(crate) fn to_bytes(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let receiver = heap.native_method_receiver(environment)?;
    let number = heap.native_integer(&receiver)?.ok_or_else(|| {
        RuntimeError::TypeError("int.to_bytes requires an int receiver".into())
    })?;
    let call = bind(
        call,
        "to_bytes",
        Parameter::defaulted("length", ParameterKind::PositionalOrKeyword, Value::from(1i64)),
    )?;
    let length = os_index(heap, call.get("length").expect("bound to_bytes length"), false)?;
    let (little_endian, signed) = conversion_flags(heap, &call, "to_bytes")?;
    let length = usize::try_from(length).map_err(|_| {
        RuntimeError::ValueError("length argument must be non-negative".into())
    })?;
    encode(&number, length, little_endian, signed).map(Value::from)
}

fn cannot_convert(heap: &Heap, source: &Value) -> RuntimeResult<RuntimeError> {
    let name = heap.type_metadata(heap.type_of(source)?)?.name;
    Ok(RuntimeError::TypeError(format!("cannot convert '{name}' object to bytes")))
}

fn decode_input<'a>(heap: &Heap, source: &'a Value) -> RuntimeResult<Cow<'a, [u8]>> {
    if let Value::Bytes(bytes) = source {
        return Ok(Cow::Borrowed(bytes));
    }
    let _source = heap.root(source.clone())?;
    if let Some(converted) = invoke_special(heap, source, "__bytes__", &[])? {
        let value = converted.get()?;
        if let Some(bytes) = heap.native_bytes(&value)? {
            return Ok(Cow::Owned(bytes.to_vec()));
        }
        let name = heap.type_metadata(heap.type_of(&value)?)?.name;
        return Err(RuntimeError::TypeError(format!("__bytes__ returned non-bytes (type {name})")));
    }
    if let Some(bytes) = heap.native_bytes(source)? {
        return Ok(Cow::Owned(bytes.to_vec()));
    }
    if let Some(handle) = source.object() {
        match heap.kind(handle)? {
            ObjectKind::ByteArray => {
                return heap.bytearray_data(handle, |bytes| Cow::Owned(bytes.to_vec()));
            }
            ObjectKind::MemoryView => {
                return heap.memory_view(handle)?.bytes(heap).map(Cow::Owned);
            }
            _ => {}
        }
    }
    // CPython's PyObject_Bytes interprets neither a string as octets nor an
    // integer as a byte count. Iterable values can still supply __index__ items.
    if heap.native_unicode(source)?.is_some() {
        return Err(cannot_convert(heap, source)?);
    }
    let iterator = match get_iterator(heap, source.clone()) {
        Ok(iterator) => iterator,
        Err(error) if heap.error_matches(&error, BuiltinType::TypeError)? => {
            if let RuntimeError::Raised(exception) = error {
                heap.clear_exception(exception)?;
            }
            return Err(cannot_convert(heap, source)?);
        }
        Err(error) => return Err(error),
    };
    let Value::Int(hint) = native_operator_call(heap, "length_hint", &[source.clone(), Value::from(64)])?
    else {
        unreachable!("length hint returns integer");
    };
    crate::bytearrays::collect_iterator_octets(
        heap,
        &iterator,
        hint.to_usize().expect("nonnegative native length hint"),
        "bytes must be in range(0, 256)",
    ).map(Cow::Owned)
}

pub(crate) fn from_bytes(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let class = heap.native_method_receiver(environment)?.object()
        .ok_or_else(|| RuntimeError::TypeError("int.from_bytes requires an int class".into()))?;
    let call = bind(call, "from_bytes", Parameter::required("bytes", ParameterKind::PositionalOrKeyword))?;
    let (little_endian, signed) = conversion_flags(heap, &call, "from_bytes")?;
    let bytes = decode_input(heap, call.get("bytes").expect("bound from_bytes input"))?;
    let integer = match (signed, little_endian) {
        (true, true) => BigInt::from_signed_bytes_le(&bytes),
        (true, false) => BigInt::from_signed_bytes_be(&bytes),
        (false, true) => BigInt::from_bytes_le(Sign::Plus, &bytes),
        (false, false) => BigInt::from_bytes_be(Sign::Plus, &bytes),
    };
    let integer = Value::Int(integer);
    if class == heap.builtin_type(BuiltinType::Int)? {
        return Ok(integer);
    }
    let mut arguments = CallArgs::default();
    arguments.positional(integer);
    heap.call(class, arguments)?.get()
}
