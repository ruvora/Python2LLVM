use crate::{ErrorKind, PyError, PyResult};

#[inline]
pub fn int_add(left: i64, right: i64) -> PyResult<i64> {
    left.checked_add(right).ok_or_else(PyError::overflow)
}

#[inline]
pub fn int_sub(left: i64, right: i64) -> PyResult<i64> {
    left.checked_sub(right).ok_or_else(PyError::overflow)
}

#[inline]
pub fn int_mul(left: i64, right: i64) -> PyResult<i64> {
    left.checked_mul(right).ok_or_else(PyError::overflow)
}

#[inline]
pub fn int_neg(value: i64) -> PyResult<i64> {
    value.checked_neg().ok_or_else(PyError::overflow)
}

#[inline]
pub fn int_abs(value: i64) -> PyResult<i64> {
    value.checked_abs().ok_or_else(PyError::overflow)
}

#[inline]
pub fn int_floordiv(left: i64, right: i64) -> PyResult<i64> {
    if right == 0 {
        return Err(PyError::new(
            ErrorKind::ZeroDivisionError,
            "integer division or modulo by zero",
        ));
    }
    let quotient = left.checked_div(right).ok_or_else(PyError::overflow)?;
    let remainder = left.checked_rem(right).ok_or_else(PyError::overflow)?;
    if remainder != 0 && (remainder < 0) != (right < 0) {
        return quotient.checked_sub(1).ok_or_else(PyError::overflow);
    }
    Ok(quotient)
}

#[inline]
pub fn int_mod(left: i64, right: i64) -> PyResult<i64> {
    if right == 0 {
        return Err(PyError::new(
            ErrorKind::ZeroDivisionError,
            "integer division or modulo by zero",
        ));
    }
    // MIN % -1 is mathematically zero, though native signed remainder traps.
    if right == -1 {
        return Ok(0);
    }
    let remainder = left % right;
    if remainder != 0 && (remainder < 0) != (right < 0) {
        return Ok(remainder + right);
    }
    Ok(remainder)
}

pub fn int_truediv(left: i64, right: i64) -> PyResult<f64> {
    float_div(left as f64, right as f64)
}

pub fn int_pow(mut base: i64, exponent: i64) -> PyResult<i64> {
    if exponent < 0 {
        return Err(PyError::new(
            ErrorKind::ValueError,
            "negative integer exponent requires a floating-point result",
        ));
    }
    let mut remaining = exponent as u64;
    let mut result = 1_i64;
    while remaining != 0 {
        if remaining & 1 != 0 {
            result = int_mul(result, base)?;
        }
        remaining >>= 1;
        if remaining != 0 {
            base = int_mul(base, base)?;
        }
    }
    Ok(result)
}

pub fn int_lshift(value: i64, shift: i64) -> PyResult<i64> {
    if shift < 0 {
        return Err(PyError::new(ErrorKind::ValueError, "negative shift count"));
    }
    if value == 0 {
        return Ok(0);
    }
    if shift >= 64 {
        return Err(PyError::overflow());
    }
    let widened = (value as i128) << (shift as u32);
    i64::try_from(widened).map_err(|_| PyError::overflow())
}

pub fn int_rshift(value: i64, shift: i64) -> PyResult<i64> {
    if shift < 0 {
        return Err(PyError::new(ErrorKind::ValueError, "negative shift count"));
    }
    if shift >= 64 {
        return Ok(if value < 0 { -1 } else { 0 });
    }
    Ok(value >> (shift as u32))
}

pub fn float_div(left: f64, right: f64) -> PyResult<f64> {
    if right == 0.0 {
        return Err(PyError::new(
            ErrorKind::ZeroDivisionError,
            "float division by zero",
        ));
    }
    fresh_float(left / right)
}

pub fn float_mod(left: f64, right: f64) -> PyResult<f64> {
    if right == 0.0 {
        return Err(PyError::new(ErrorKind::ZeroDivisionError, "float modulo"));
    }
    let mut remainder = left % right;
    if remainder != 0.0 {
        if remainder.is_sign_negative() != right.is_sign_negative() {
            remainder += right;
        }
    } else {
        remainder = 0.0_f64.copysign(right);
    }
    fresh_float(remainder)
}

pub fn float_floordiv(left: f64, right: f64) -> PyResult<f64> {
    if right == 0.0 {
        return Err(PyError::new(
            ErrorKind::ZeroDivisionError,
            "float floor division by zero",
        ));
    }
    let remainder = left % right;
    let mut quotient = (left - remainder) / right;
    if remainder != 0.0 && remainder.is_sign_negative() != right.is_sign_negative() {
        quotient -= 1.0;
    }
    if quotient == 0.0 {
        return Ok(0.0_f64.copysign(left / right));
    }
    let mut floored = quotient.floor();
    if quotient - floored > 0.5 {
        floored += 1.0;
    }
    fresh_float(floored)
}

pub fn pow_float(base: f64, exponent: f64) -> PyResult<f64> {
    if base == 0.0 && exponent < 0.0 {
        return Err(PyError::new(
            ErrorKind::ZeroDivisionError,
            "0.0 cannot be raised to a negative power",
        ));
    }
    if base < 0.0 && exponent.fract() != 0.0 {
        return Err(PyError::new(
            ErrorKind::ValueError,
            "complex exponentiation requires a complex result type",
        ));
    }
    let result = base.powf(exponent);
    if result.is_infinite() && base.is_finite() && exponent.is_finite() {
        return Err(PyError::new(
            ErrorKind::OverflowError,
            "floating-point exponentiation overflow",
        ));
    }
    fresh_float(result)
}

pub fn int_from_str(value: &str) -> PyResult<i64> {
    let trimmed = value.trim();
    let normalized = remove_numeric_underscores(trimmed).ok_or_else(|| {
        PyError::new(
            ErrorKind::ValueError,
            format!("invalid integer literal {value:?}"),
        )
    })?;
    match normalized.parse::<i64>() {
        Ok(value) => Ok(value),
        Err(error) => {
            let kind = match error.kind() {
                std::num::IntErrorKind::PosOverflow | std::num::IntErrorKind::NegOverflow => {
                    ErrorKind::OverflowError
                }
                _ => ErrorKind::ValueError,
            };
            Err(PyError::new(
                kind,
                format!("invalid integer literal {value:?}"),
            ))
        }
    }
}

pub fn int_from_float(value: f64) -> PyResult<i64> {
    if value.is_nan() {
        return Err(PyError::new(
            ErrorKind::ValueError,
            "cannot convert float NaN to integer",
        ));
    }
    let truncated = value.trunc();
    if !truncated.is_finite() || truncated < i64::MIN as f64 || truncated >= 9223372036854775808.0 {
        return Err(PyError::overflow());
    }
    Ok(truncated as i64)
}

pub fn float_from_str(value: &str) -> PyResult<f64> {
    let trimmed = value.trim();
    let normalized = remove_numeric_underscores(trimmed).ok_or_else(|| {
        PyError::new(
            ErrorKind::ValueError,
            format!("could not convert string to float {value:?}"),
        )
    })?;
    normalized
        .parse::<f64>()
        .map_err(|_| {
            PyError::new(
                ErrorKind::ValueError,
                format!("could not convert string to float {value:?}"),
            )
        })
        .and_then(fresh_float)
}

/// NaN's otherwise unused mantissa payload keeps its object identity when a
/// native f64 is copied. Ordinary floats retain their unboxed representation.
#[inline]
pub fn fresh_float(value: f64) -> PyResult<f64> {
    if !value.is_nan() {
        return Ok(value);
    }
    const LIMIT: u64 = (1_u64 << 51) - 1;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT
        .try_update(
            std::sync::atomic::Ordering::Relaxed,
            std::sync::atomic::Ordering::Relaxed,
            |current| (current <= LIMIT).then_some(current + 1),
        )
        .map_err(|_| PyError::overflow())?;
    Ok(f64::from_bits(
        (value.to_bits() & (1_u64 << 63)) | 0x7ff8_0000_0000_0000 | id,
    ))
}

pub fn nan_identity(value: f64) -> Option<usize> {
    let id = value.to_bits() & ((1_u64 << 51) - 1);
    (value.is_nan() && id != 0).then_some(((id << 1) | 1) as usize)
}

fn remove_numeric_underscores(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'_'
            && (index == 0
                || index + 1 == bytes.len()
                || !bytes[index - 1].is_ascii_digit()
                || !bytes[index + 1].is_ascii_digit())
        {
            return None;
        }
    }
    Some(value.replace('_', ""))
}
