use crate::{Heap, ObjectKind, RuntimeError, RuntimeResult, Value, invoke_special};
use num_bigint::{BigInt, Sign};
use num_traits::{One, Signed, ToPrimitive, Zero};

#[derive(Clone, Copy, Debug)]
pub enum BinaryOperator {
    Add,
    Subtract,
    Multiply,
    TrueDivide,
    FloorDivide,
    Modulo,
    Power,
    LeftShift,
    RightShift,
    BitOr,
    BitXor,
    BitAnd,
    MatrixMultiply,
}
impl BinaryOperator {
    fn set_method(self) -> Option<&'static str> {
        match self {
            Self::BitOr => Some("union"),
            Self::BitAnd => Some("intersection"),
            Self::BitXor => Some("symmetric_difference"),
            Self::Subtract => Some("difference"),
            _ => None,
        }
    }
    fn slots(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Add => ("__add__", "__radd__", "+"),
            Self::Subtract => ("__sub__", "__rsub__", "-"),
            Self::Multiply => ("__mul__", "__rmul__", "*"),
            Self::TrueDivide => ("__truediv__", "__rtruediv__", "/"),
            Self::FloorDivide => ("__floordiv__", "__rfloordiv__", "//"),
            Self::Modulo => ("__mod__", "__rmod__", "%"),
            Self::Power => ("__pow__", "__rpow__", "**"),
            Self::LeftShift => ("__lshift__", "__rlshift__", "<<"),
            Self::RightShift => ("__rshift__", "__rrshift__", ">>"),
            Self::BitOr => ("__or__", "__ror__", "|"),
            Self::BitXor => ("__xor__", "__rxor__", "^"),
            Self::BitAnd => ("__and__", "__rand__", "&"),
            Self::MatrixMultiply => ("__matmul__", "__rmatmul__", "@"),
        }
    }
}
fn integer(value: &Value) -> Option<BigInt> {
    match value {
        Value::Int(number) => Some(number.clone()),
        Value::Bool(boolean) => Some(u8::from(*boolean).into()),
        _ => None,
    }
}

#[inline]
pub(crate) fn bounded_integer_operation(left: &Value, right: &Value, operator: BinaryOperator) -> Option<Value> {
    use BinaryOperator::{Add, Multiply, Subtract};
    if !matches!(operator, Add | Subtract | Multiply) {
        return None;
    }
    let (Value::Int(left), Value::Int(right)) = (left, right) else {
        return None;
    };
    let (left, right) = (left.to_i64()?, right.to_i64()?);
    let result = match operator {
        Add => left.checked_add(right),
        Subtract => left.checked_sub(right),
        Multiply => left.checked_mul(right),
        _ => unreachable!(),
    };
    result.map(Value::from)
}

fn number(value: &Value) -> RuntimeResult<Option<f64>> {
    Ok(match value {
        Value::Float(number) => Some(*number),
        value => match integer(value) {
            Some(integer) => Some(integer.to_f64().filter(|n| n.is_finite()).ok_or_else(|| {
                RuntimeError::OverflowError("int too large to convert to float".into())
            })?),
            None => None,
        },
    })
}
fn unsupported(heap: &Heap, a: &Value, b: &Value, operator: &str) -> RuntimeResult<Value> {
    Err(RuntimeError::TypeError(format!(
        "unsupported operand type(s) for {operator}: '{}' and '{}'",
        heap.type_metadata(heap.type_of(a)?)?.name,
        heap.type_metadata(heap.type_of(b)?)?.name
    )))
}

/// Correctly rounded integer ratio, without individually rounding or overflowing
/// either operand through f64. The quotient is rounded to nearest, ties to even.
pub(crate) fn integer_true_divide(a: &BigInt, b: &BigInt) -> RuntimeResult<f64> {
    if b.is_zero() {
        return Err(RuntimeError::ZeroDivisionError("division by zero".into()));
    }
    let sign = u64::from((a.sign() == Sign::Minus) ^ (b.sign() == Sign::Minus)) << 63;
    if a.is_zero() {
        return Ok(f64::from_bits(sign));
    }
    let (a, b) = (a.abs(), b.abs());
    let difference = i128::from(a.bits()) - i128::from(b.bits());
    if difference > 1024 {
        return Err(RuntimeError::OverflowError(
            "integer division result too large for a float".into(),
        ));
    }
    if difference < -1076 {
        return Ok(f64::from_bits(sign));
    }
    let mut exponent = difference as i32;
    let less = if exponent >= 0 {
        a < (&b << exponent as usize)
    } else {
        (&a << -exponent as usize) < b
    };
    if less {
        exponent -= 1;
    }
    if exponent > 1023 {
        return Err(RuntimeError::OverflowError(
            "integer division result too large for a float".into(),
        ));
    }
    if exponent < -1075 {
        return Ok(f64::from_bits(sign));
    }
    let subnormal = exponent < -1022;
    let shift = if subnormal { 1074 } else { 52 - exponent };
    let (numerator, denominator) = if shift >= 0 {
        (a << shift as usize, b)
    } else {
        (a, b << -shift as usize)
    };
    let mut quotient = &numerator / &denominator;
    let remainder = numerator % &denominator;
    let twice = remainder << 1usize;
    if twice > denominator || twice == denominator && (&quotient & BigInt::one()) == BigInt::one() {
        quotient += 1;
    }
    let mut significand = quotient
        .to_u64()
        .expect("ratio significand is at most 54 bits");
    if subnormal {
        return Ok(f64::from_bits(sign | significand));
    }
    if significand == 1 << 53 {
        significand >>= 1;
        exponent += 1;
    }
    if exponent > 1023 {
        return Err(RuntimeError::OverflowError(
            "integer division result too large for a float".into(),
        ));
    }
    Ok(f64::from_bits(
        sign | (((exponent + 1023) as u64) << 52) | (significand - (1 << 52)),
    ))
}

fn float_divmod(a: f64, b: f64) -> (f64, f64) {
    let mut remainder = a % b;
    let mut division = (a - remainder) / b;
    if remainder != 0.0 {
        if (b < 0.0) != (remainder < 0.0) {
            remainder += b;
            division -= 1.0;
        }
    } else {
        remainder = 0.0f64.copysign(b);
    }
    let quotient = if division != 0.0 {
        let floor = division.floor();
        if division - floor > 0.5 {
            floor + 1.0
        } else {
            floor
        }
    } else {
        0.0f64.copysign(a / b)
    };
    (quotient, remainder)
}

/// Python's paired division slot is independent of floor-division and modulo
/// overrides; invoking those two operations would call the wrong user methods.
pub fn native_divmod(heap:&Heap,a:Value,b:Value)->RuntimeResult<Value> {
    let _roots=[heap.root(a.clone())?,heap.root(b.clone())?];
    if let Some(result)=crate::ops::binary_special(heap,&a,&b,"__divmod__","__rdivmod__")?{
        return Ok(result);
    }
    let left=heap.native_integer(&a)?.map(Value::Int).unwrap_or_else(||a.clone());
    let right=heap.native_integer(&b)?.map(Value::Int).unwrap_or_else(||b.clone());
    let values=if let (Some(a),Some(b))=(integer(&left),integer(&right)){
        if b.is_zero(){return Err(RuntimeError::ZeroDivisionError("division by zero".into()));}
        let mut remainder=&a%&b;let mut quotient=&a/&b;
        if !remainder.is_zero() && remainder.sign()!=b.sign(){remainder+=&b;quotient-=1;}
        vec![Value::Int(quotient),Value::Int(remainder)]
    }else if matches!(left,Value::Int(_)|Value::Bool(_)|Value::Float(_))&&matches!(right,Value::Int(_)|Value::Bool(_)|Value::Float(_)){
        let a=number(&left)?.unwrap();let b=number(&right)?.unwrap();
        if b==0.0{return Err(RuntimeError::ZeroDivisionError("division by zero".into()));}
        let(q,r)=float_divmod(a,b);vec![Value::Float(q),Value::Float(r)]
    }else{return unsupported(heap,&a,&b,"divmod()");};
    Ok(Value::Object(heap.tuple(values)?))
}
pub(crate) fn builtin_divmod(heap:&mut Heap,_:Option<crate::ObjectHandle>,call:crate::BoundCall)->RuntimeResult<Value>{
    if !call.varkw.is_empty(){return Err(RuntimeError::TypeError("divmod() takes no keyword arguments".into()));}
    if call.varargs.len()!=2{return Err(RuntimeError::TypeError(format!("divmod expected 2 arguments, got {}",call.varargs.len())));}
    native_divmod(heap,call.varargs[0].clone(),call.varargs[1].clone())
}

pub fn binary_operation(
    heap: &Heap,
    a: Value,
    b: Value,
    operator: BinaryOperator,
) -> RuntimeResult<Value> {
    use BinaryOperator::*;
    if let Some(value) = bounded_integer_operation(&a, &b, operator) {
        return Ok(value);
    }
    let _roots = [heap.root(a.clone())?, heap.root(b.clone())?];
    if matches!(operator, Modulo) {
        if let Value::Unicode(format) = &a {
            return crate::unicode_percent_format(heap, format, b).map(Value::from);
        }
    }
    if let (Some(left), Some(method)) = (a.object(), operator.set_method()) {
        if heap.exact_set_operand(&a)? && heap.exact_set_operand(&b)? {
            return heap.set_operation(left, method, &[b]);
        }
    }
    match operator {
        Add => return crate::add(heap, a, b),
        Subtract => return crate::subtract(heap, a, b),
        Multiply => {
            if let Some(result) = crate::ops::binary_special(heap, &a, &b, "__mul__", "__rmul__")? {
                return Ok(result);
            }
            if let Some(result) = repeat_sequence(heap, &a, &b)? {
                return Ok(result);
            }
            if let (Some(left), Some(right)) = (integer(&a), integer(&b)) {
                return Ok(Value::Int(left * right));
            }
            if matches!(&a, Value::Int(_) | Value::Bool(_) | Value::Float(_))
                && matches!(&b, Value::Int(_) | Value::Bool(_) | Value::Float(_))
            {
                return Ok(Value::Float(number(&a)?.unwrap() * number(&b)?.unwrap()));
            }
            return unsupported(heap, &a, &b, "*");
        }
        _ => {}
    }
    let (forward, reflected, symbol) = operator.slots();
    if let Some(result) = crate::ops::binary_special(heap, &a, &b, forward, reflected)? {
        return Ok(result);
    }
    if matches!(operator, MatrixMultiply) {
        return unsupported(heap, &a, &b, symbol);
    }
    if let (Some(left), Some(right)) = (integer(&a), integer(&b)) {
        let result = match operator {
            TrueDivide => return integer_true_divide(&left, &right).map(Value::Float),
            FloorDivide | Modulo => {
                if right.is_zero() {
                    return Err(RuntimeError::ZeroDivisionError("division by zero".into()));
                }
                let mut remainder = &left % &right;
                let mut quotient = &left / &right;
                if !remainder.is_zero() && remainder.sign() != right.sign() {
                    remainder += &right;
                    quotient -= 1;
                }
                if matches!(operator, Modulo) {
                    remainder
                } else {
                    quotient
                }
            }
            Power if right.sign() != Sign::Minus => {
                if left.is_zero() {
                    if right.is_zero() {
                        BigInt::one()
                    } else {
                        BigInt::zero()
                    }
                } else if left == BigInt::one() {
                    BigInt::one()
                } else if left == -BigInt::one() {
                    if (&right & BigInt::one()).is_zero() {
                        BigInt::one()
                    } else {
                        -BigInt::one()
                    }
                } else {
                    left.pow(right.to_u32().ok_or(RuntimeError::Unsupported(
                        "native integer power exceeds current allocation capacity",
                    ))?)
                }
            }
            LeftShift | RightShift => {
                if right.sign() == Sign::Minus {
                    return Err(RuntimeError::ValueError("negative shift count".into()));
                }
                if matches!(operator, RightShift)
                    && right
                        .to_usize()
                        .is_none_or(|count| count as u128 > u128::from(left.bits()))
                {
                    if left.sign() == Sign::Minus {
                        -BigInt::one()
                    } else {
                        BigInt::zero()
                    }
                } else if matches!(operator, LeftShift) && left.is_zero() {
                    BigInt::zero()
                } else {
                    let count = right.to_usize().ok_or(RuntimeError::Unsupported(
                        "native integer left shift exceeds current allocation capacity",
                    ))?;
                    if matches!(operator, LeftShift) {
                        left << count
                    } else {
                        left >> count
                    }
                }
            }
            BitOr | BitXor | BitAnd => {
                if let (Value::Bool(left), Value::Bool(right)) = (&a, &b) {
                    return Ok(Value::Bool(match operator {
                        BitOr => left | right,
                        BitXor => left ^ right,
                        BitAnd => left & right,
                        _ => unreachable!(),
                    }));
                }
                match operator {
                    BitOr => left | right,
                    BitXor => left ^ right,
                    BitAnd => left & right,
                    _ => unreachable!(),
                }
            }
            Power => return float_operation(heap, number(&a)?.unwrap(), number(&b)?.unwrap(), operator),
            _ => unreachable!(),
        };
        return Ok(Value::Int(result));
    }
    if matches!(operator, TrueDivide | FloorDivide | Modulo | Power) {
        if matches!(&a, Value::Int(_) | Value::Bool(_) | Value::Float(_))
            && matches!(&b, Value::Int(_) | Value::Bool(_) | Value::Float(_))
        {
            return float_operation(heap, number(&a)?.unwrap(), number(&b)?.unwrap(), operator);
        }
    }
    unsupported(heap, &a, &b, symbol)
}

fn float_operation(heap: &Heap, a: f64, b: f64, operator: BinaryOperator) -> RuntimeResult<Value> {
    use BinaryOperator::*;
    if b == 0.0 && matches!(operator, TrueDivide | FloorDivide | Modulo) {
        return Err(RuntimeError::ZeroDivisionError("division by zero".into()));
    }
    Ok(Value::Float(match operator {
        TrueDivide => a / b,
        FloorDivide => float_divmod(a, b).0,
        Modulo => float_divmod(a, b).1,
        Power => {
            if a == 0.0 && b < 0.0 {
                return Err(RuntimeError::ZeroDivisionError(
                    "zero to a negative power".into(),
                ));
            }
            if a < 0.0 && b.is_finite() && b.fract() != 0.0 {
                return crate::native_complex::real_power(heap, a, b);
            }
            let result = a.powf(b);
            if result.is_infinite() && a.is_finite() && b.is_finite() {
                return Err(RuntimeError::OverflowError(
                    "Numerical result out of range".into(),
                ));
            }
            result
        }
        _ => unreachable!(),
    }))
}

fn sequence(heap: &Heap, value: &Value, slot: &str) -> RuntimeResult<bool> {
    Ok(match value {
        Value::Unicode(_) | Value::Bytes(_) => true,
        Value::Object(handle) => {
            matches!(heap.kind(*handle)?, ObjectKind::List | ObjectKind::Tuple)
                || heap.bytes_slot_is_canonical(value, slot)?
        }
        _ => false,
    })
}
fn repeat_sequence(heap: &Heap, a: &Value, b: &Value) -> RuntimeResult<Option<Value>> {
    let (source, count) = if sequence(heap, a, "__mul__")? {
        (a, b)
    } else if sequence(heap, b, "__rmul__")? {
        (b, a)
    } else {
        return Ok(None);
    };
    let count = if let Some(count) = integer(count) {
        count
    } else if let Some(result) = invoke_special(heap, count, "__index__", &[])? {
        integer(&result.get()?)
            .ok_or_else(|| RuntimeError::TypeError("__index__ returned non-int".into()))?
    } else {
        return Err(RuntimeError::TypeError(format!(
            "can't multiply sequence by non-int of type '{}'",
            heap.type_metadata(heap.type_of(count)?)?.name
        )));
    };
    let count = count
        .to_isize()
        .ok_or_else(|| {
            RuntimeError::OverflowError("cannot fit 'int' into an index-sized integer".into())
        })?
        .max(0) as usize;
    if let Some(bytes) = heap.native_bytes(source)? {
        return heap.repeat_bytes(source, bytes, count).map(Some);
    }
    let value = match source {
        Value::Unicode(text) => Value::from(text.repeat(count)),
        Value::Object(handle) => {
            let tuple = heap.kind(*handle)? == ObjectKind::Tuple;
            if tuple && count == 1 && heap.tuple_native_class(*handle)?.is_none() {
                return Ok(Some(source.clone()));
            }
            let values = if tuple {
                heap.tuple_items(*handle)?
            } else {
                heap.list_items(*handle)?
            };
            let length = values
                .len()
                .checked_mul(count)
                .filter(|n| *n <= isize::MAX as usize)
                .ok_or_else(|| {
                    RuntimeError::OverflowError("repeated sequence is too long".into())
                })?;
            let repeated = values.iter().cycle().take(length).cloned().collect();
            Value::Object(if tuple {
                heap.tuple(repeated)?
            } else {
                heap.list(repeated)?
            })
        }
        _ => unreachable!(),
    };
    Ok(Some(value))
}

pub fn positive(heap: &Heap, value: Value) -> RuntimeResult<Value> {
    let _root = heap.root(value.clone())?;
    if let Some(result) = invoke_special(heap, &value, "__pos__", &[])? {
        return result.get();
    }
    match value {
        Value::Float(_) => Ok(value),
        other => integer(&other).map(Value::Int).ok_or_else(|| {
            RuntimeError::TypeError(format!("bad operand type for unary +: '{}'", other.kind()))
        }),
    }
}
pub fn invert(heap: &Heap, value: Value) -> RuntimeResult<Value> {
    let _root = heap.root(value.clone())?;
    if let Some(result) = invoke_special(heap, &value, "__invert__", &[])? {
        return result.get();
    }
    integer(&value)
        .map(|number| Value::Int(!number))
        .ok_or_else(|| {
            RuntimeError::TypeError(format!("bad operand type for unary ~: '{}'", value.kind()))
        })
}

pub fn inplace_operation(
    heap: &Heap,
    left: Value,
    right: Value,
    operator: BinaryOperator,
) -> RuntimeResult<Value> {
    if let Some(value) = bounded_integer_operation(&left, &right, operator) {
        return Ok(value);
    }
    let _roots = [heap.root(left.clone())?, heap.root(right.clone())?];
    let forward = operator.slots().0;
    let inplace = format!("__i{}", &forward[2..]);
    if let Some(result) = invoke_special(heap, &left, &inplace, std::slice::from_ref(&right))? {
        let value = result.get()?;
        if !matches!(value, Value::NotImplemented) {
            return Ok(value);
        }
    }
    if let Value::Object(list) = &left {
        if heap.kind(*list)? == ObjectKind::List {
            if matches!(operator, BinaryOperator::Add) {
                if right.object().is_some_and(|handle| handle == *list) {
                    for value in heap.list_items(*list)? {
                        heap.list_append(*list, value)?;
                    }
                } else {
                    let iterator = crate::get_iterator(heap, right)?;
                    while let Some(value) = crate::iterator_next(heap, &iterator.get()?)? {
                        heap.list_append(*list, value.get()?)?;
                    }
                }
                return Ok(left);
            }
            if matches!(operator, BinaryOperator::Multiply) {
                let repeated = repeat_sequence(heap, &left, &right)?.expect("left is a list");
                let _repeated = heap.root(repeated.clone())?;
                heap.list_replace(*list, heap.list_items(repeated.object().unwrap())?)?;
                return Ok(left);
            }
        }
    }
    binary_operation(heap, left, right, operator)
}
