//! Finite native `_operator` functions over the ordinary value protocols.
//! Missing accelerator factories are absent from star imports, so the original
//! `operator.py` definitions remain usable. No Python evaluator is involved.
use crate::*;
use num_traits::{Signed, ToPrimitive};

const BINARY: &[(&str, BinaryOperator)] = &[
    ("add", BinaryOperator::Add),
    ("sub", BinaryOperator::Subtract),
    ("mul", BinaryOperator::Multiply),
    ("truediv", BinaryOperator::TrueDivide),
    ("floordiv", BinaryOperator::FloorDivide),
    ("mod", BinaryOperator::Modulo),
    ("pow", BinaryOperator::Power),
    ("lshift", BinaryOperator::LeftShift),
    ("rshift", BinaryOperator::RightShift),
    ("and_", BinaryOperator::BitAnd),
    ("or_", BinaryOperator::BitOr),
    ("xor", BinaryOperator::BitXor),
    ("matmul", BinaryOperator::MatrixMultiply),
];
const UNARY: &[&str] = &[
    "index",
    "abs",
    "neg",
    "pos",
    "inv",
    "invert",
    "truth",
    "not_",
    "is_none",
    "is_not_none",
];
const OTHER: &[&str] = &[
    "eq",
    "ne",
    "lt",
    "le",
    "gt",
    "ge",
    "is_",
    "is_not",
    "getitem",
    "setitem",
    "delitem",
    "contains",
    "countOf",
    "indexOf",
    "length_hint",
    "call",
    #[cfg(any(windows, target_os = "linux"))]
    "_compare_digest",
];
fn type_name(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    Ok(heap.type_metadata(heap.type_of(value)?)?.name)
}

#[cfg(any(windows, target_os = "linux"))]
fn digest_bytes_equal(left: &[u8], right: &[u8]) -> bool {
    let equal_length = left.len() == right.len();
    let left = if equal_length { left } else { right };
    // Traverse both slices for the full right-hand length even if the input
    // lengths differ. Volatile loads retain every read on a content mismatch.
    let mut difference = u8::from(!equal_length);
    for (a, b) in left.iter().zip(right) {
        // Each reference points to an initialized byte of a live slice.
        let (a, b) = unsafe { (std::ptr::read_volatile(a), std::ptr::read_volatile(b)) };
        difference |= a ^ b;
    }
    difference == 0
}

#[cfg(any(windows, target_os = "linux"))]
fn compare_digest(heap: &Heap, left: &Value, right: &Value) -> RuntimeResult<Value> {
    if let (Some(left), Some(right)) = (heap.native_unicode(left)?, heap.native_unicode(right)?) {
        if !(left.is_ascii() && right.is_ascii()) {
            return Err(RuntimeError::TypeError(
                "comparing strings with non-ASCII characters is not supported".into(),
            ));
        }
        return Ok(Value::Bool(digest_bytes_equal(left.as_bytes(), right.as_bytes())));
    }

    let has_buffer = |value: &Value| -> RuntimeResult<bool> {
        match value {
            Value::Bytes(_) => Ok(true),
            Value::Object(handle) => {
                Ok(matches!(heap.kind(*handle)?, ObjectKind::ByteArray | ObjectKind::MemoryView))
            }
            _ => Ok(false),
        }
    };
    if !has_buffer(left)? && !has_buffer(right)? {
        return Err(RuntimeError::TypeError(format!(
            "unsupported operand types(s) or combination of types: '{}' and '{}'",
            type_name(heap, left)?,
            type_name(heap, right)?,
        )));
    }
    use crate::platform::fds::readable_bytes;
    let left = readable_bytes(heap, left)?;
    let right = readable_bytes(heap, right)?;
    Ok(Value::Bool(digest_bytes_equal(&left, &right)))
}

/// PyNumber_Index's unbounded integer result, distinct from ssize conversion.
pub fn native_operator_index(heap: &Heap, value: &Value) -> RuntimeResult<Value> {
    let _root = heap.root(value.clone())?;
    if let Some(integer) = heap.native_integer(value)? {
        return Ok(Value::Int(integer));
    }
    if let Some(result) = invoke_special(heap, value, "__index__", &[])? {
        let value = result.get()?;
        if let Some(integer) = heap.native_integer(&value)? {
            return Ok(Value::Int(integer));
        }
        return Err(RuntimeError::TypeError(format!(
            "__index__ returned non-int (type {})",
            type_name(heap, &value)?
        )));
    }
    Err(RuntimeError::TypeError(format!(
        "'{}' object cannot be interpreted as an integer",
        type_name(heap, value)?
    )))
}
fn ignore_type_error(heap: &Heap, error: RuntimeError) -> RuntimeResult<()> {
    if !heap.error_matches(&error, BuiltinType::TypeError)? {
        return Err(error);
    }
    if let RuntimeError::Raised(handle) = error {
        heap.clear_exception(handle)?;
    }
    Ok(())
}
fn length_hint(heap: &Heap, value: &Value, default: &Value) -> RuntimeResult<Value> {
    let Value::Int(default) = native_operator_index(heap, default)? else {
        unreachable!()
    };
    let default = default.to_isize().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into())
    })?;
    match length(heap, value) {
        Ok(n) => return Ok(Value::Int(n.into())),
        Err(error) => ignore_type_error(heap, error)?,
    }
    let result = match invoke_special(heap, value, "__length_hint__", &[]) {
        Ok(Some(result)) => result,
        Ok(None) => return Ok(Value::Int(default.into())),
        Err(error) => {
            ignore_type_error(heap, error)?;
            return Ok(Value::Int(default.into()));
        }
    };
    let result = result.get()?;
    if matches!(result, Value::NotImplemented) {
        return Ok(Value::Int(default.into()));
    }
    let Some(integer) = heap.native_integer(&result)? else {
        return Err(RuntimeError::TypeError(format!(
            "__length_hint__ must be an integer, not {}",
            type_name(heap, &result)?
        )));
    };
    let size = integer.to_isize().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into())
    })?;
    if size < 0 {
        return Err(RuntimeError::ValueError(
            "__length_hint__() should return >= 0".into(),
        ));
    }
    Ok(Value::Int(integer))
}
fn sequence_search(
    heap: &Heap,
    sequence: &Value,
    target: &Value,
    first: bool,
) -> RuntimeResult<Value> {
    let iterator = heap.native_host_scope(|heap| get_iterator(heap, sequence.clone()))?;
    let mut count = num_bigint::BigInt::from(0);
    let mut offset = num_bigint::BigInt::from(0);
    loop {
        let item = heap.native_host_scope(|heap| iterator_next(heap, &iterator.get()?))?;
        let Some(item) = item else {
            break;
        };
        let equal = heap.native_host_scope(|heap| {
            let value = item.get()?;
            // Scalars do not carry boxed float identity in this native ABI.
            if matches!(&value, Value::Float(v) if v.is_nan())
                && matches!(target, Value::Float(v) if v.is_nan())
            {
                return Err(RuntimeError::Unsupported(
                    "NaN identity during operator sequence search requires boxed float objects",
                ));
            }
            if value.object().is_some() && value.object() == target.object() {
                return Ok(true);
            }
            truthy(
                heap,
                &compare_values(heap, value, target.clone(), Comparison::Equal)?,
            )
        })?;
        if equal {
            if first {
                return Ok(Value::Int(offset));
            }
            count += 1;
        }
        offset += 1;
    }
    if first {
        Err(RuntimeError::ValueError(
            "sequence.index(x): x not in sequence".into(),
        ))
    } else {
        Ok(Value::Int(count))
    }
}
/// Execute an implemented intrinsic; the native builtin wrapper performs arity
/// checks first. Arguments are rooted through callbacks and collection.
pub fn native_operator_call(heap: &Heap, name: &str, values: &[Value]) -> RuntimeResult<Value> {
    let unary = UNARY.contains(&name);
    let binary = BINARY
        .iter()
        .any(|(n, _)| *n == name || format!("i{}", n.trim_end_matches('_')) == name);
    let valid = if unary {
        values.len() == 1
    } else if name == "length_hint" {
        (1..=2).contains(&values.len())
    } else if name == "setitem" {
        values.len() == 3
    } else if binary || OTHER.contains(&name) && name != "call" {
        values.len() == 2
    } else {
        return Err(RuntimeError::Unsupported(
            "this native operator function is not implemented",
        ));
    };
    if !valid {
        return Err(RuntimeError::TypeError(
            "invalid native operator argument count".into(),
        ));
    }
    let _roots = values
        .iter()
        .map(|v| heap.root(v.clone()))
        .collect::<RuntimeResult<Vec<_>>>()?;
    if let Some((_, operation)) = BINARY.iter().find(|(n, _)| *n == name) {
        return binary_operation(heap, values[0].clone(), values[1].clone(), *operation);
    }
    if let Some((_, operation)) = BINARY
        .iter()
        .find(|(n, _)| format!("i{}", n.trim_end_matches('_')) == name)
    {
        return inplace_operation(heap, values[0].clone(), values[1].clone(), *operation);
    }
    let a = &values[0];
    match name {
        #[cfg(any(windows, target_os = "linux"))]
        "_compare_digest" => compare_digest(heap, a, &values[1]),
        "index" => native_operator_index(heap, a),
        "truth" => truthy(heap, a).map(Value::Bool),
        "not_" => truthy(heap, a).map(|v| Value::Bool(!v)),
        "is_none" => Ok(Value::Bool(matches!(a, Value::None))),
        "is_not_none" => Ok(Value::Bool(!matches!(a, Value::None))),
        "neg" => negate(heap, a.clone()),
        "pos" => positive(heap, a.clone()),
        "inv" | "invert" => invert(heap, a.clone()),
        "abs" => {
            if let Some(result) = invoke_special(heap, a, "__abs__", &[])? {
                return result.get();
            }
            if let Some(n) = heap.native_integer(a)? {
                return Ok(Value::Int(n.abs()));
            }
            if let Value::Float(f) = a {
                return Ok(Value::Float(f.abs()));
            }
            Err(RuntimeError::TypeError(format!(
                "bad operand type for abs(): '{}'",
                type_name(heap, a)?
            )))
        }
        "eq" | "ne" | "lt" | "le" | "gt" | "ge" | "is_" | "is_not" => compare_values(
            heap,
            a.clone(),
            values[1].clone(),
            match name {
                "eq" => Comparison::Equal,
                "ne" => Comparison::NotEqual,
                "lt" => Comparison::Less,
                "le" => Comparison::LessEqual,
                "gt" => Comparison::Greater,
                "ge" => Comparison::GreaterEqual,
                "is_" => Comparison::Is,
                _ => Comparison::IsNot,
            },
        ),
        "getitem" => get_item(heap, a.clone(), values[1].clone()),
        "setitem" => {
            set_item(heap, a.clone(), values[1].clone(), values[2].clone())?;
            Ok(Value::None)
        }
        "delitem" => {
            delete_item(heap, a.clone(), values[1].clone())?;
            Ok(Value::None)
        }
        "contains" => contains_value(heap, a, &values[1]).map(Value::Bool),
        "countOf" => sequence_search(heap, a, &values[1], false),
        "indexOf" => sequence_search(heap, a, &values[1], true),
        "length_hint" => length_hint(heap, a, values.get(1).unwrap_or(&Value::Int(0.into()))),
        _ => Err(RuntimeError::Unsupported(
            "this native operator function is not implemented",
        )),
    }
}
pub(crate) fn builtin_abs(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "abs() takes no keyword arguments".into(),
        ));
    }
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "abs() takes exactly one argument ({} given)",
            call.varargs.len()
        )));
    }
    native_operator_call(heap, "abs", &call.varargs)
}
fn dispatch(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let env =
        env.ok_or_else(|| RuntimeError::RuntimeError("missing native operator identity".into()))?;
    let Value::Unicode(name) = &heap.tuple_items(env)?[0] else {
        return Err(RuntimeError::RuntimeError(
            "invalid native operator identity".into(),
        ));
    };
    if name.as_ref() == "call" {
        let Some(first) = call.varargs.first() else {
            return Err(RuntimeError::TypeError(
                "call expected at least 1 argument, got 0".into(),
            ));
        };
        let callable = first.object().ok_or_else(|| {
            RuntimeError::TypeError(format!("'{}' object is not callable", first.kind()))
        })?;
        return heap
            .call(
                callable,
                CallArgs {
                    arguments: call
                        .varargs
                        .iter()
                        .skip(1)
                        .cloned()
                        .map(Argument::Positional)
                        .chain(call.varkw.into_iter().map(|(k, v)| Argument::Keyword(k, v)))
                        .collect(),
                },
            )?
            .get();
    }
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "_operator.{name}() takes no keyword arguments"
        )));
    }
    let min = if UNARY.contains(&name.as_ref()) || name.as_ref() == "length_hint" {
        1
    } else if name.as_ref() == "setitem" {
        3
    } else {
        2
    };
    let max = if name.as_ref() == "length_hint" {
        2
    } else {
        min
    };
    let n = call.varargs.len();
    if n < min || n > max {
        let message = if min == max && min == 1 {
            format!("_operator.{name}() takes exactly one argument ({n} given)")
        } else if min == max {
            format!("{name} expected {min} arguments, got {n}")
        } else {
            format!(
                "{name} expected at {} {max_min} argument{}, got {n}",
                if n < min { "least" } else { "most" },
                if (if n < min { min } else { max }) == 1 {
                    ""
                } else {
                    "s"
                },
                max_min = if n < min { min } else { max }
            )
        };
        return Err(RuntimeError::TypeError(message));
    }
    native_operator_call(heap, name, &call.varargs)
}
fn missing(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let Value::Unicode(name) = call.get("name").expect("bound name") else {
        return Err(RuntimeError::TypeError("attribute name must be str".into()));
    };
    match name.as_ref() {
        "attrgetter" | "itemgetter" | "methodcaller" => {
            return Err(RuntimeError::Unsupported(
                "native operator getter/caller factories are not implemented; original operator.py definitions remain available",
            ));
        }
        "concat" | "iconcat" => {
            return Err(RuntimeError::Unsupported(
                "native operator sequence concatenation entrypoints are not implemented; original operator.py definitions remain available",
            ));
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        "_compare_digest" => {
            return Err(RuntimeError::Unsupported(
                "native constant-time compare_digest is not implemented",
            ));
        }
        _ => {}
    }
    let error = heap.builtin_exception(
        BuiltinType::AttributeError,
        vec![Value::from(format!(
            "module '_operator' has no attribute '{name}'"
        ))],
        None,
    )?;
    Err(heap.raise(error)?)
}
pub fn initialize_operator(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module =
        env.ok_or_else(|| RuntimeError::RuntimeError("missing _operator module".into()))?;
    let names = BINARY
        .iter()
        .map(|(n, _)| n.to_string())
        .chain(
            BINARY
                .iter()
                .map(|(n, _)| format!("i{}", n.trim_end_matches('_'))),
        )
        .chain(UNARY.iter().chain(OTHER).map(|n| n.to_string()));
    for name in names {
        let identity = heap.tuple(vec![Value::from(name.clone())])?;
        let function = heap.builtin_function(NativeFunction {
            code: dispatch,
            environment: Some(identity),
            metadata: FunctionMetadata {
                name: name.clone(),
                qualname: name.clone(),
                module: "_operator".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        heap.bind_builtin_receiver(function, Value::Object(module))?;
        heap.set_attr(module, &name, Value::Object(function))?;
    }
    let function = heap.builtin_function(NativeFunction {
        code: missing,
        environment: None,
        metadata: FunctionMetadata {
            name: "__getattr__".into(),
            qualname: "__getattr__".into(),
            module: "_operator".into(),
            signature: Signature {
                parameters: vec![Parameter::required("name", ParameterKind::PositionalOnly)],
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    heap.set_attr(module, "__getattr__", Value::Object(function))?;
    heap.set_attr(
        module,
        "__doc__",
        Value::from(
            "Native operator functions using Python's numeric, comparison and container protocols.",
        ),
    )?;
    Ok(Value::None)
}
pub(crate) fn operator_definition() -> crate::modules::RegisteredModule {
    crate::modules::RegisteredModule::Native {
        spec: ModuleSpec {
            name: "_operator".into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize_operator,
        provenance: ModuleProvenance::default(),
    }
}
