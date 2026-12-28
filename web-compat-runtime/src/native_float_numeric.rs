//! Numeric slots for exact and subclassed native binary64 values.
use crate::*;
use num_bigint::BigInt;
use num_traits::{FromPrimitive, ToPrimitive};

macro_rules! binary_methods {
    ($(($name:literal, $forward:ident, $reverse:literal, $reflected:ident, $op:ident)),+ $(,)?) => {
        $(
            fn $forward(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
                arithmetic(heap, env, &call, $name, BinaryOperator::$op, false)
            }
            fn $reflected(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
                arithmetic(heap, env, &call, $reverse, BinaryOperator::$op, true)
            }
        )+
        const ARITHMETIC: &[(&str, NativeCode)] = &[$(($name, $forward), ($reverse, $reflected)),+];
        pub(crate) fn binary_slot(name: &str) -> bool {
            matches!(name, $($name | $reverse |)+ "__eq__" | "__ne__" | "__lt__" | "__le__" | "__gt__" | "__ge__")
        }
    };
}

binary_methods!(
    ("__add__", add, "__radd__", reflected_add, Add),
    (
        "__sub__",
        subtract,
        "__rsub__",
        reflected_subtract,
        Subtract
    ),
    (
        "__mul__",
        multiply,
        "__rmul__",
        reflected_multiply,
        Multiply
    ),
    (
        "__truediv__",
        divide,
        "__rtruediv__",
        reflected_divide,
        TrueDivide
    ),
    (
        "__floordiv__",
        floor_divide,
        "__rfloordiv__",
        reflected_floor_divide,
        FloorDivide
    ),
    ("__mod__", modulo, "__rmod__", reflected_modulo, Modulo),
    ("__pow__", power, "__rpow__", reflected_power, Power),
);

macro_rules! comparison_methods {
    ($(($name:literal, $function:ident, $op:ident)),+ $(,)?) => {
        $(
            fn $function(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
                compare(heap, env, &call, $name, Comparison::$op)
            }
        )+
        const COMPARISONS: &[(&str, NativeCode)] = &[$(($name, $function)),+];
    };
}

comparison_methods!(
    ("__eq__", equal, Equal),
    ("__ne__", not_equal, NotEqual),
    ("__lt__", less, Less),
    ("__le__", less_equal, LessEqual),
    ("__gt__", greater, Greater),
    ("__ge__", greater_equal, GreaterEqual),
);

pub(crate) fn install(heap: &Heap, class: ObjectHandle) -> RuntimeResult<()> {
    let methods: &[(&str, NativeCode)] = &[
        ("__bool__", boolean),
        ("__neg__", negative),
        ("__pos__", positive),
        ("__abs__", absolute),
        ("__int__", integer),
        ("__trunc__", integer),
        ("__round__", round),
        ("__format__", format),
    ];
    for &(name, code) in ARITHMETIC.iter().chain(COMPARISONS).chain(methods) {
        let method = heap.slot_wrapper_descriptor(class, name, None, code)?;
        heap.set_attr(class, name, Value::Object(method))?;
    }
    Ok(())
}

fn payload(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<f64> {
    heap.native_float(&heap.native_method_receiver(env)?)?
        .ok_or_else(|| RuntimeError::TypeError("expected float".into()))
}

fn require_count(call: &BoundCall, name: &str, expected: usize) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes no keyword arguments"
        )));
    }
    if call.varargs.len() != expected {
        return Err(RuntimeError::TypeError(format!(
            "expected {expected} arguments, got {}",
            call.varargs.len()
        )));
    }
    Ok(())
}

fn operand(heap: &Heap, value: &Value) -> RuntimeResult<Option<f64>> {
    if let Some(value) = heap.native_float(value)? {
        return Ok(Some(value));
    }
    heap.native_integer(value)?
        .map(|value| {
            value
                .to_f64()
                .filter(|value| value.is_finite())
                .ok_or_else(|| {
                    RuntimeError::OverflowError("int too large to convert to float".into())
                })
        })
        .transpose()
}

fn arithmetic(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: &BoundCall,
    name: &str,
    operator: BinaryOperator,
    reverse: bool,
) -> RuntimeResult<Value> {
    match call.varargs.as_slice() {
        [_, modulo] if matches!(operator, BinaryOperator::Power) && call.varkw.is_empty() => {
            if *modulo != Value::None {
                return Err(RuntimeError::TypeError(
                    "pow() 3rd argument not allowed unless all arguments are integers".into(),
                ));
            }
        }
        _ => require_count(call, name, 1)?,
    }
    let left = Value::Float(payload(heap, env)?);
    let Some(right) = operand(heap, &call.varargs[0])?.map(Value::Float) else {
        return Ok(Value::NotImplemented);
    };
    let (left, right) = if reverse {
        (right, left)
    } else {
        (left, right)
    };
    binary_operation(heap, left, right, operator)
}

fn compare(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: &BoundCall,
    name: &str,
    op: Comparison,
) -> RuntimeResult<Value> {
    require_count(call, name, 1)?;
    let left = payload(heap, env)?;
    let right = &call.varargs[0];
    let ordering = if let Some(right) = heap.native_float(right)? {
        left.partial_cmp(&right)
    } else if let Some(right) = heap.native_integer(right)? {
        crate::access::int_float_order(&right, left).map(std::cmp::Ordering::reverse)
    } else {
        return Ok(Value::NotImplemented);
    };
    Ok(Value::Bool(op.ordering(ordering)))
}

fn boolean(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    require_count(&call, "__bool__", 0)?;
    Ok(Value::Bool(payload(heap, env)? != 0.0))
}

fn negative(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    require_count(&call, "__neg__", 0)?;
    Ok(Value::Float(-payload(heap, env)?))
}

fn positive(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    require_count(&call, "__pos__", 0)?;
    payload(heap, env).map(Value::Float)
}

fn absolute(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    require_count(&call, "__abs__", 0)?;
    Ok(Value::Float(payload(heap, env)?.abs()))
}

fn integer(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    require_count(&call, "__int__", 0)?;
    let value = payload(heap, env)?;
    if value.is_nan() {
        return Err(RuntimeError::ValueError(
            "cannot convert float NaN to integer".into(),
        ));
    }
    BigInt::from_f64(value.trunc())
        .map(Value::Int)
        .ok_or_else(|| {
            RuntimeError::OverflowError("cannot convert float infinity to integer".into())
        })
}

fn round(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let digits = match (call.varargs.as_slice(), call.varkw.as_slice()) {
        ([], []) => None,
        ([digits], []) => Some(digits.clone()),
        ([], [(name, digits)]) if name == "ndigits" => Some(digits.clone()),
        _ => {
            return Err(RuntimeError::TypeError(
                "__round__() expected at most one ndigits argument".into(),
            ));
        }
    };
    native_round(heap, Value::Float(payload(heap, env)?), digits)
}

fn format(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    require_count(&call, "__format__", 1)?;
    let spec = heap
        .native_unicode(&call.varargs[0])?
        .ok_or_else(|| RuntimeError::TypeError("format specifier must be a string".into()))?;
    let number = Value::Float(payload(heap, env)?);
    crate::formatting::format_value(heap, &number, &spec).map(Value::from)
}

pub(crate) fn canonical_key(heap: &Heap, value: &Value) -> RuntimeResult<Option<Value>> {
    let Some(number) = heap.native_float(value)? else {
        return Ok(None);
    };
    let class = heap.type_of(value)?;
    let base = heap.builtin_type(BuiltinType::Float)?;
    let hash = heap.lookup_type_attr(class, "__hash__")?;
    if hash == Some(Value::None) {
        return Err(RuntimeError::TypeError(format!(
            "unhashable type: '{}'",
            heap.type_metadata(class)?.name
        )));
    }
    if hash != heap.lookup_type_attr(base, "__hash__")?
        || heap.lookup_type_attr(class, "__eq__")? != heap.lookup_type_attr(base, "__eq__")?
    {
        return Err(RuntimeError::Unsupported(
            "float subclass keys with custom hash or equality",
        ));
    }
    Ok(Some(if number.is_nan() {
        value.clone()
    } else {
        Value::Float(number)
    }))
}
