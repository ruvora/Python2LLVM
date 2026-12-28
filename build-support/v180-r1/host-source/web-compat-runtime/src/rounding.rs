//! Round exact native integer/binary64 payloads, or invoke the actual __round__
//! slot. Decimal rounding uses exact ratios, avoiding an intermediate f64 scale.
use crate::*;
use num_bigint::BigInt;
use num_traits::{FromPrimitive, One, Signed, ToPrimitive, Zero};

fn nearest_even(numerator: BigInt, denominator: &BigInt) -> BigInt {
    let negative = numerator.is_negative();
    let numerator = numerator.abs();
    let mut quotient = &numerator / denominator;
    let remainder = numerator % denominator;
    let twice = remainder << 1usize;
    if twice > *denominator || twice == *denominator && (&quotient & BigInt::one()) == BigInt::one()
    {
        quotient += 1;
    }
    if negative { -quotient } else { quotient }
}
pub fn native_round(heap: &Heap, number: Value, ndigits: Option<Value>) -> RuntimeResult<Value> {
    let _number = heap.root(number.clone())?;
    let ndigits = ndigits.filter(|v| *v != Value::None);
    let _digits = ndigits.as_ref().map(|v| heap.root(v.clone())).transpose()?;
    let args = ndigits.clone().into_iter().collect::<Vec<_>>();
    if let Some(result) = invoke_special(heap, &number, "__round__", &args)? {
        return result.get();
    }
    let integer = heap.native_integer(&number)?;
    if integer.is_none() && !matches!(number, Value::Float(_)) {
        return Err(RuntimeError::TypeError(format!(
            "type {} doesn't define __round__ method",
            heap.type_metadata(heap.type_of(&number)?)?.name
        )));
    }
    let digits = ndigits
        .as_ref()
        .map(|v| native_operator_index(heap, v))
        .transpose()?
        .map(|v| match v {
            Value::Int(v) => v,
            _ => unreachable!(),
        });
    if let Some(integer) = integer {
        let Some(digits) = digits else {
            return Ok(Value::Int(integer));
        };
        if !digits.is_negative() {
            return Ok(Value::Int(integer));
        }
        let magnitude = -digits;
        if magnitude > BigInt::from(integer.bits() + 1) {
            return Ok(Value::from(0));
        }
        let power = BigInt::from(10).pow(magnitude.to_u32().ok_or(RuntimeError::Unsupported(
            "round integer decimal scale exceeds native allocation capacity",
        ))?);
        return Ok(Value::Int(nearest_even(integer, &power) * power));
    }
    let Value::Float(value) = number else {
        unreachable!()
    };
    let Some(digits) = digits else {
        if value.is_nan() {
            return Err(RuntimeError::ValueError(
                "cannot convert float NaN to integer".into(),
            ));
        }
        if !value.is_finite() {
            return Err(RuntimeError::OverflowError(
                "cannot convert float infinity to integer".into(),
            ));
        }
        return Ok(Value::Int(
            BigInt::from_f64(value.round_ties_even())
                .expect("finite rounded float converts to integer"),
        ));
    };
    if !value.is_finite() || digits > BigInt::from(323) {
        return Ok(Value::Float(value));
    }
    if digits < BigInt::from(-308) {
        return Ok(Value::Float(0.0f64.copysign(value)));
    }
    let digits = digits.to_i32().expect("bounded digits");
    let bits = value.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let mantissa = (bits & ((1u64 << 52) - 1)) | if exponent == 0 { 0 } else { 1u64 << 52 };
    let shift = if exponent == 0 {
        -1074
    } else {
        exponent - 1023 - 52
    };
    let mut numerator = BigInt::from(mantissa);
    let mut denominator = BigInt::one();
    if shift >= 0 {
        numerator <<= shift as usize;
    } else {
        denominator <<= (-shift) as usize;
    }
    if value.is_sign_negative() {
        numerator = -numerator;
    }
    let scale = BigInt::from(10).pow(digits.unsigned_abs());
    if digits >= 0 {
        numerator *= &scale;
    } else {
        denominator *= &scale;
    }
    let rounded = nearest_even(numerator, &denominator);
    if rounded.is_zero() {
        return Ok(Value::Float(0.0f64.copysign(value)));
    }
    let result = if digits >= 0 {
        crate::arithmetic::integer_true_divide(&rounded, &scale)
    } else {
        crate::arithmetic::integer_true_divide(&(rounded * scale), &BigInt::one())
    };
    result.map(Value::Float).map_err(|error| match error {
        RuntimeError::OverflowError(_) => {
            RuntimeError::OverflowError("rounded value too large to represent".into())
        }
        other => other,
    })
}
pub(crate) fn builtin_round(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let total = call.varargs.len() + call.varkw.len();
    if total > 2 {
        return Err(RuntimeError::TypeError(format!(
            "round() takes at most 2 arguments ({total} given)"
        )));
    }
    let args = CallArgs {
        arguments: call
            .varargs
            .into_iter()
            .map(Argument::Positional)
            .chain(
                call.varkw
                    .into_iter()
                    .map(|(name, v)| Argument::Keyword(name, v)),
            )
            .collect(),
    };
    let call = Signature {
        parameters: vec![
            Parameter::required("number", ParameterKind::PositionalOrKeyword),
            Parameter::defaulted("ndigits", ParameterKind::PositionalOrKeyword, Value::None),
        ],
        ..Default::default()
    }
    .bind(&args)
    .map_err(|error| {
        RuntimeError::TypeError(match error {
            BindError::MissingRequired(_) => {
                "round() missing required argument 'number' (pos 1)".into()
            }
            BindError::UnexpectedKeyword(name) => {
                format!("round() got an unexpected keyword argument '{name}'")
            }
            BindError::MultipleValues(name) => format!(
                "argument for round() given by name ('{name}') and position ({})",
                if name == "number" { 1 } else { 2 }
            ),
            other => format!("{other:?}"),
        })
    })?;
    native_round(
        heap,
        call.get("number").unwrap().clone(),
        Some(call.get("ndigits").unwrap().clone()),
    )
}
