//! Actual arbitrary-precision integer subtype storage, separate from Enum.
use crate::*;
use num_bigint::BigInt;
use num_traits::{FromPrimitive, ToPrimitive, Zero};

pub(crate) fn builtin_hex(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    if !arguments.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "hex() takes no keyword arguments".into(),
        ));
    }
    let [value] = arguments.varargs.as_slice() else {
        return Err(RuntimeError::TypeError(format!(
            "hex() takes exactly one argument ({} given)",
            arguments.varargs.len()
        )));
    };
    let Value::Int(integer) = native_operator_index(heap, value)? else {
        unreachable!("index returns an integer")
    };
    Ok(Value::from(format!("{integer:#x}")))
}

#[derive(Clone, Debug)]
pub(crate) struct NativeIntegerInfo {
    pub class: ObjectHandle,
    pub integer: BigInt,
    pub dictionary: Option<ObjectHandle>,
}
impl NativeIntegerInfo {
    pub(crate) fn edges(&self) -> Vec<Value> {
        std::iter::once(Value::Object(self.class))
            .chain(self.dictionary.map(Value::Object))
            .collect()
    }
}
fn name(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    Ok(heap.type_metadata(heap.type_of(value)?)?.name)
}
fn from_float(value: f64) -> RuntimeResult<BigInt> {
    if value.is_nan() {
        return Err(RuntimeError::ValueError(
            "cannot convert float NaN to integer".into(),
        ));
    }
    BigInt::from_f64(value.trunc()).ok_or_else(|| {
        RuntimeError::OverflowError("cannot convert float infinity to integer".into())
    })
}
fn parse_integer(heap: &Heap, value: &Value, base: u32) -> RuntimeResult<BigInt> {
    let octets;
    let value = match value {
        Value::Object(handle) if heap.kind(*handle)? == ObjectKind::ByteArray => {
            octets = Value::from(heap.bytearray_data(*handle, |bytes| bytes.to_vec())?);
            &octets
        }
        _ => value,
    };
    let invalid = || {
        RuntimeError::ValueError(format!(
            "invalid literal for int() with base {base}: {}",
            crate::representation_value(heap, value).unwrap_or_default()
        ))
    };
    let text = match value {
        Value::Unicode(text) => text.as_ref(),
        Value::Bytes(bytes) => std::str::from_utf8(bytes).map_err(|_| invalid())?,
        _ => {
            return Err(RuntimeError::TypeError(
                "int() can't convert non-string with explicit base".into(),
            ))
        }
    };
    if !text.is_ascii() {
        if matches!(value, Value::Bytes(_)) {
            return Err(invalid());
        }
        return Err(RuntimeError::Unsupported(
            "non-ASCII integer text conversion is not implemented",
        ));
    }
    let mut text = text.trim_matches(|c: char| c.is_ascii_whitespace());
    let mut negative = false;
    if let Some(rest) = text.strip_prefix('-') {
        negative = true;
        text = rest;
    } else if let Some(rest) = text.strip_prefix('+') {
        text = rest;
    }
    let mut radix = base;
    let prefix = if text.starts_with("0x") || text.starts_with("0X") {
        16
    } else if text.starts_with("0o") || text.starts_with("0O") {
        8
    } else if text.starts_with("0b") || text.starts_with("0B") {
        2
    } else {
        0
    };
    if prefix != 0 && (radix == 0 || radix == prefix) {
        radix = prefix;
        text = &text[2..];
        if let Some(rest) = text.strip_prefix('_') {
            text = rest;
        }
    }
    if radix == 0 {
        radix = 10;
        if text.starts_with('0') && text.bytes().any(|c| c != b'0' && c != b'_') {
            return Err(invalid());
        }
    }
    if text.is_empty() {
        return Err(invalid());
    }
    let mut number = BigInt::zero();
    let mut previous_digit = false;
    for c in text.chars() {
        if c == '_' {
            if !previous_digit {
                return Err(invalid());
            }
            previous_digit = false;
            continue;
        }
        let digit = c.to_digit(radix).ok_or_else(invalid)?;
        number = number * radix + digit;
        previous_digit = true;
    }
    if !previous_digit {
        return Err(invalid());
    }
    Ok(if negative { -number } else { number })
}
fn convert(heap: &Heap, value: &Value) -> RuntimeResult<BigInt> {
    match value {
        Value::Int(number) => return Ok(number.clone()),
        Value::Bool(value) => return Ok(BigInt::from(u8::from(*value))),
        Value::Float(value) => return from_float(*value),
        Value::Unicode(_) | Value::Bytes(_) => return parse_integer(heap, value, 10),
        Value::Object(handle) if heap.kind(*handle)? == ObjectKind::ByteArray => {
            return parse_integer(heap, value, 10);
        }
        _ => {}
    }
    for slot in ["__int__", "__index__"] {
        if let Some(result) = invoke_special(heap, value, slot, &[])? {
            let result = result.get()?;
            return heap.native_integer(&result)?.ok_or_else(|| {
                RuntimeError::TypeError(format!(
                    "{slot} returned non-int (type {})",
                    name(heap, &result).unwrap_or_default()
                ))
            });
        }
    }
    Err(RuntimeError::TypeError(format!(
        "int() argument must be a string, a bytes-like object or a real number, not '{}'",
        name(heap, value)?
    )))
}
impl Heap {
    pub(crate) fn construct_integer_value(
        &self,
        class: ObjectHandle,
        arguments: &CallArgs,
    ) -> RuntimeResult<RootGuard> {
        let mut roots = vec![self.root(Value::Object(class))?];
        for value in arguments.values() {
            roots.push(self.root(value.clone())?);
        }
        let mut values = Vec::new();
        let mut base = None;
        for argument in &arguments.arguments {
            match argument {
                Argument::Positional(value) => values.push(value.clone()),
                Argument::Keyword(key, value) if key == "base" => base = Some(value.clone()),
                Argument::Keyword(key, _) => {
                    return Err(RuntimeError::TypeError(format!(
                        "int() got an unexpected keyword argument '{key}'"
                    )))
                }
            }
        }
        if values.len() > 2 {
            return Err(RuntimeError::TypeError(format!(
                "int() takes at most 2 arguments ({} given)",
                values.len()
            )));
        }
        if values.len() == 2 {
            if base.is_some() {
                return Err(RuntimeError::TypeError(
                    "argument for int() given by name ('base') and position (2)".into(),
                ));
            }
            base = values.pop();
        }
        let number = if let Some(base) = base {
            let Value::Int(base) = native_operator_index(self, &base)? else {
                unreachable!()
            };
            let base = base
                .to_u32()
                .filter(|n| *n == 0 || (2..=36).contains(n))
                .ok_or_else(|| {
                    RuntimeError::ValueError("int() base must be >= 2 and <= 36, or 0".into())
                })?;
            let value = values
                .first()
                .ok_or_else(|| RuntimeError::TypeError("int() missing string argument".into()))?;
            parse_integer(self, value, base)?
        } else {
            values
                .first()
                .map(|v| convert(self, v))
                .transpose()?
                .unwrap_or_else(BigInt::zero)
        };
        if class == self.builtin_type(BuiltinType::Int)? {
            self.root(Value::Int(number))
        } else {
            self.root(Value::Object(
                self.allocate_integer_subclass(class, number)?,
            ))
        }
    }
    pub(crate) fn initialize_integer_type(&self, class: ObjectHandle) -> RuntimeResult<()> {
        self.initialize_int_enum_numeric_slots(class)?;
        let from_bytes = self.class_method_descriptor(
            class,
            "from_bytes",
            Some("Return the integer represented by the given array of bytes."),
            crate::native_int_bytes::from_bytes,
        )?;
        self.set_attr(class, "from_bytes", Value::Object(from_bytes))?;
        for (name, code) in [
            ("__str__", integer_str as NativeCode),
            ("__abs__", integer_abs),
            ("__floor__", integer_payload),
            ("__ceil__", integer_payload),
            ("__trunc__", integer_payload),
            ("as_integer_ratio", integer_ratio),
            ("bit_length", integer_bit_length),
            ("to_bytes", crate::native_int_bytes::to_bytes),
            ("conjugate", integer_payload),
        ] {
            let method = self.method_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(method))?;
        }
        for (name, code) in [
            ("real", integer_payload as NativeCode),
            ("numerator", integer_payload),
            ("imag", integer_zero),
            ("denominator", integer_one),
        ] {
            let descriptor = self.getset_descriptor(class, name, None, Some(code), None)?;
            self.set_attr(class, name, Value::Object(descriptor))?;
        }
        let function = self.builtin_function(NativeFunction {
            code: integer_new,
            environment: None,
            metadata: FunctionMetadata {
                name: "__new__".into(),
                qualname: "int.__new__".into(),
                module: "builtins".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.set_attr(class, "__new__", Value::Object(function))
    }
    pub(crate) fn integer_subclass_key(&self, handle: ObjectHandle) -> RuntimeResult<Value> {
        let info = self.integer_subclass_info(handle)?;
        let int = self.builtin_type(BuiltinType::Int)?;
        for slot in ["__hash__", "__eq__"] {
            if self.lookup_type_attr(info.class, slot)? != self.get_attr(int, slot)? {
                return Err(RuntimeError::Unsupported(
                    "custom native int-subtype dictionary hashing/equality is not implemented",
                ));
            }
        }
        Ok(Value::Int(info.integer))
    }
}
fn integer_receiver(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: &BoundCall,
) -> RuntimeResult<(Value, BigInt)> {
    if !call.varargs.is_empty() || !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "int method takes no arguments".into(),
        ));
    }
    let value = heap.native_method_receiver(env)?;
    let integer = heap
        .native_integer(&value)?
        .ok_or_else(|| RuntimeError::TypeError("descriptor requires an int object".into()))?;
    Ok((value, integer))
}
fn integer_payload(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::Int(integer_receiver(heap, env, &call)?.1))
}
fn integer_zero(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    integer_receiver(heap, env, &call)?;
    Ok(Value::from(0))
}
fn integer_one(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    integer_receiver(heap, env, &call)?;
    Ok(Value::from(1))
}
fn integer_abs(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    use num_traits::Signed;
    Ok(Value::Int(integer_receiver(heap, env, &call)?.1.abs()))
}
fn integer_ratio(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let integer = integer_receiver(heap, env, &call)?.1;
    Ok(Value::Object(
        heap.tuple(vec![Value::Int(integer), Value::from(1)])?,
    ))
}

fn integer_bit_length(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let integer = integer_receiver(heap, env, &call)?.1;
    Ok(Value::Int(integer.bits().into()))
}

fn integer_str(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let (value, integer) = integer_receiver(heap, env, &call)?;
    if let Some(result) = invoke_special(heap, &value, "__repr__", &[])? {
        let result = result.get()?;
        if matches!(result, Value::Unicode(_)) {
            return Ok(result);
        }
        return Err(RuntimeError::TypeError(format!(
            "__repr__ returned non-string (type {})",
            name(heap, &result)?
        )));
    }
    Ok(Value::from(integer.to_string()))
}
fn integer_new(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let Some(class) = call.varargs.first() else {
        return Err(RuntimeError::TypeError(
            "int.__new__(): not enough arguments".into(),
        ));
    };
    let class = class
        .object()
        .filter(|h| heap.kind(*h) == Ok(ObjectKind::Type))
        .ok_or_else(|| RuntimeError::TypeError("int.__new__(X): X is not a type object".into()))?;
    let integer = heap.builtin_type(BuiltinType::Int)?;
    if !heap.is_subclass(class, integer)? {
        return Err(RuntimeError::TypeError(format!(
            "int.__new__({}): {} is not a subtype of int",
            heap.type_metadata(class)?.name,
            heap.type_metadata(class)?.name
        )));
    }
    if class == heap.builtin_type(BuiltinType::Bool)? {
        return Err(RuntimeError::TypeError(
            "int.__new__(bool) is not safe, use bool.__new__()".into(),
        ));
    }
    let args = CallArgs {
        arguments: call
            .varargs
            .into_iter()
            .skip(1)
            .map(Argument::Positional)
            .chain(call.varkw.into_iter().map(|(k, v)| Argument::Keyword(k, v)))
            .collect(),
    };
    heap.construct_integer_value(class, &args)?.get()
}
