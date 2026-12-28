//! Finite native math adapter. Scalar calculations use Rust/target libm, with
//! explicit Python conversion/domain rules; there is no Python evaluator.
use crate::*;
use num_bigint::BigInt;
use num_traits::{FromPrimitive, One, Signed, ToPrimitive, Zero};
mod reductions;

fn typename(heap: &Heap, value: &Value) -> RuntimeResult<String> {
    Ok(heap.type_metadata(heap.type_of(value)?)?.name)
}
fn range_error() -> RuntimeError {
    RuntimeError::OverflowError("math range error".into())
}
fn real(heap: &Heap, value: &Value) -> RuntimeResult<f64> {
    match real_conversion(heap, value)? {
        Some(value) => Ok(value),
        None => Err(RuntimeError::TypeError(format!(
            "must be real number, not {}",
            typename(heap, value)?
        ))),
    }
}

pub(crate) fn real_conversion(heap: &Heap, value: &Value) -> RuntimeResult<Option<f64>> {
    let _value = heap.root(value.clone())?;
    if let Value::Float(value) = value {
        return Ok(Some(*value));
    }
    if matches!(value, Value::Int(_) | Value::Bool(_)) {
        return heap
            .native_integer(value)?
            .unwrap()
            .to_f64()
            .filter(|n| n.is_finite())
            .map(Some)
            .ok_or_else(|| {
                RuntimeError::OverflowError("int too large to convert to float".into())
            });
    }
    if let Some(result) = invoke_special(heap, value, "__float__", &[])? {
        return match result.get()? {
            Value::Float(number) => Ok(Some(number)),
            other => Err(RuntimeError::TypeError(format!(
                "{}.__float__ returned non-float (type {})",
                typename(heap, value)?,
                typename(heap, &other)?
            ))),
        };
    }
    // Actual integer-layout objects can override __float__. Their inherited
    // integer conversion is a fallback, not permission to bypass that slot.
    if let Some(integer) = heap.native_integer(value)? {
        return integer
            .to_f64()
            .filter(|n| n.is_finite())
            .map(Some)
            .ok_or_else(|| {
                RuntimeError::OverflowError("int too large to convert to float".into())
            });
    }
    if let Some(result) = invoke_special(heap, value, "__index__", &[])? {
        let result = result.get()?;
        let integer = match heap.native_integer(&result)? {
            Some(integer) => integer,
            None => {
                return Err(RuntimeError::TypeError(format!(
                    "__index__ returned non-int (type {})",
                    typename(heap, &result)?
                )));
            }
        };
        return integer
            .to_f64()
            .filter(|n| n.is_finite())
            .map(Some)
            .ok_or_else(|| {
                RuntimeError::OverflowError("int too large to convert to float".into())
            });
    }
    Ok(None)
}
fn rounded_integer(value: f64) -> RuntimeResult<Value> {
    if value.is_nan() {
        return Err(RuntimeError::ValueError(
            "cannot convert float NaN to integer".into(),
        ));
    }
    BigInt::from_f64(value).map(Value::Int).ok_or_else(|| {
        RuntimeError::OverflowError("cannot convert float infinity to integer".into())
    })
}
fn integral(heap: &Heap, name: &str, value: &Value) -> RuntimeResult<Value> {
    if matches!(value, Value::Int(_) | Value::Bool(_)) {
        return Ok(Value::Int(heap.native_integer(value)?.unwrap()));
    }
    if !matches!(value, Value::Float(_)) {
        if let Some(result) = invoke_special(heap, value, &format!("__{name}__"), &[])? {
            // CPython deliberately returns a user special method's exact value.
            return result.get();
        }
        if let Some(number) = heap.native_integer(value)? {
            return Ok(Value::Int(number));
        }
        if name == "trunc" {
            return Err(RuntimeError::TypeError(format!(
                "type {} doesn't define __trunc__ method",
                typename(heap, value)?
            )));
        }
    }
    let value = real(heap, value)?;
    rounded_integer(match name {
        "floor" => value.floor(),
        "ceil" => value.ceil(),
        _ => value.trunc(),
    })
}
fn split_exponent(value: f64) -> (f64, i32) {
    if value == 0.0 || !value.is_finite() {
        return (value, 0);
    }
    let mut bits = value.to_bits();
    let mut correction = 0;
    if (bits >> 52) & 0x7ff == 0 {
        bits = (value * 18014398509481984.0).to_bits();
        correction = -54;
    }
    let exponent = ((bits >> 52) & 0x7ff) as i32 - 1022 + correction;
    (
        f64::from_bits((bits & 0x800fffffffffffff) | (1022u64 << 52)),
        exponent,
    )
}
fn scale_exponent(value: f64, exponent: &BigInt) -> RuntimeResult<f64> {
    if value == 0.0 || !value.is_finite() {
        return Ok(value);
    }
    let Some(mut exponent) = exponent.to_i32() else {
        return if exponent.is_positive() {
            Err(range_error())
        } else {
            Ok(0.0_f64.copysign(value))
        };
    };
    if exponent > 4096 {
        return Err(range_error());
    }
    if exponent < -4096 {
        return Ok(0.0_f64.copysign(value));
    }
    let mut result = value;
    // Keep intermediate factors normal so the final multiplication performs
    // the sole subnormal rounding, including halfway-to-zero ties.
    while exponent > 1023 {
        result *= f64::from_bits(2046u64 << 52);
        exponent -= 1023;
    }
    while exponent < -1022 {
        result *= f64::from_bits(54u64 << 52);
        exponent += 969;
    }
    result *= f64::from_bits(((1023 + exponent) as u64) << 52);
    if result.is_infinite() {
        Err(range_error())
    } else {
        Ok(result)
    }
}
fn logarithm(heap: &Heap, name: &str, value: &Value) -> RuntimeResult<f64> {
    let apply = |x: f64| match name {
        "log2" => x.log2(),
        "log10" => x.log10(),
        _ => x.ln(),
    };
    if let Some(integer) = heap.native_integer(value)? {
        if integer <= BigInt::zero() {
            return Err(RuntimeError::ValueError("expected a positive input".into()));
        }
        if let Some(number) = integer.to_f64().filter(|n| n.is_finite()) {
            return Ok(apply(number));
        }
        let mut exponent = integer.bits();
        let shift = exponent - 53;
        let mut leading = &integer >> (shift as usize);
        let tail = &integer - (&leading << (shift as usize));
        let half = BigInt::one() << ((shift - 1) as usize);
        if tail > half || (tail == half && (&leading & BigInt::one()) == BigInt::one()) {
            leading += 1;
        }
        let mut mantissa = leading.to_f64().unwrap() / 9007199254740992.0;
        if mantissa == 1.0 {
            mantissa = 0.5;
            exponent += 1;
        }
        return Ok(apply(mantissa) + apply(2.0) * (exponent as f64));
    }
    let value = real(heap, value)?;
    if value <= 0.0 {
        return Err(RuntimeError::ValueError(format!(
            "expected a positive input, got {}",
            format_float(value)
        )));
    }
    Ok(apply(value))
}
fn unary(heap: &Heap, name: &str, value: &Value) -> RuntimeResult<Value> {
    if matches!(name, "floor" | "ceil" | "trunc") {
        return integral(heap, name, value);
    }
    if matches!(name, "log" | "log2" | "log10") {
        return logarithm(heap, name, value).map(Value::Float);
    }
    let x = real(heap, value)?;
    if name == "lgamma" {
        return logarithmic_gamma(x).map(Value::Float);
    }
    if name == "modf" {
        let integral = x.trunc();
        let fraction = if x.is_infinite() {
            0.0_f64.copysign(x)
        } else if x.is_nan() {
            x
        } else {
            (x - integral).copysign(x)
        };
        return Ok(Value::Object(
            heap.tuple(vec![Value::Float(fraction), Value::Float(integral)])?,
        ));
    }
    if name == "frexp" {
        let (m, e) = split_exponent(x);
        return Ok(Value::Object(
            heap.tuple(vec![Value::Float(m), Value::from(e as i64)])?,
        ));
    }
    if matches!(name, "isfinite" | "isinf" | "isnan") {
        return Ok(Value::Bool(match name {
            "isfinite" => x.is_finite(),
            "isinf" => x.is_infinite(),
            _ => x.is_nan(),
        }));
    }
    let domain = match name {
        "sqrt" if x < 0.0 => Some("expected a nonnegative input"),
        "log1p" if x <= -1.0 => Some("expected argument value > -1"),
        "sin" | "cos" | "tan" if x.is_infinite() => Some("expected a finite input"),
        "asin" | "acos" if x.abs() > 1.0 => Some("expected a number in range from -1 up to 1"),
        "acosh" if x < 1.0 => Some("expected argument value not less than 1"),
        "atanh" if x.abs() >= 1.0 => Some("expected a number between -1 and 1"),
        _ => None,
    };
    if let Some(message) = domain {
        return Err(RuntimeError::ValueError(format!(
            "{message}, got {}",
            format_float(x)
        )));
    }
    let result = match name {
        "sqrt" => x.sqrt(),
        "cbrt" => x.cbrt(),
        "fabs" => x.abs(),
        "erfc" => libm::erfc(x),
        "exp" => x.exp(),
        "exp2" => x.exp2(),
        "expm1" => x.exp_m1(),
        "log1p" => x.ln_1p(),
        "sin" => libm::sin(x),
        "cos" => libm::cos(x),
        "tan" => x.tan(),
        "asin" => x.asin(),
        "acos" => x.acos(),
        "atan" => x.atan(),
        "sinh" => x.sinh(),
        "cosh" => x.cosh(),
        "tanh" => x.tanh(),
        "asinh" => x.asinh(),
        "acosh" => x.acosh(),
        "atanh" => x.atanh(),
        "degrees" => x * (180.0 / std::f64::consts::PI),
        "radians" => x * (std::f64::consts::PI / 180.0),
        _ => {
            return Err(RuntimeError::Unsupported(
                "this native math function is not implemented",
            ));
        }
    };
    if result.is_infinite()
        && x.is_finite()
        && matches!(name, "exp" | "exp2" | "expm1" | "sinh" | "cosh")
    {
        return Err(range_error());
    }
    Ok(Value::Float(result))
}
fn logarithmic_gamma(x: f64) -> RuntimeResult<f64> {
    if x.is_nan() {
        return Ok(x);
    }
    if x.is_infinite() {
        return Ok(f64::INFINITY);
    }
    if x <= 0.0 && x == x.floor() {
        return Err(RuntimeError::ValueError(format!(
            "expected a noninteger or positive integer, got {}",
            format_float(x)
        )));
    }
    if x == 1.0 || x == 2.0 {
        return Ok(0.0);
    }
    let result = libm::lgamma(x);
    if result.is_infinite() {
        return Err(range_error());
    }
    if result.is_nan() {
        return Err(RuntimeError::Unsupported(
            "native lgamma produced NaN for a finite non-pole argument",
        ));
    }
    Ok(result)
}
/// Scalar math dispatch used by the real native module and host ABI tests.
pub fn native_math_call(heap: &Heap, name: &str, arguments: Vec<Value>) -> RuntimeResult<Value> {
    let _roots = arguments
        .iter()
        .cloned()
        .map(|value| heap.root(value))
        .collect::<RuntimeResult<Vec<_>>>()?;
    if name == "fsum" && arguments.len() == 1 {
        return reductions::fsum(heap, arguments[0].clone());
    }
    if name == "sumprod" && arguments.len() == 2 {
        return reductions::sumprod(heap, arguments[0].clone(), arguments[1].clone());
    }
    if name == "hypot" {
        let values = arguments
            .iter()
            .map(|value| real(heap, value))
            .collect::<RuntimeResult<Vec<_>>>()?;
        if values.iter().any(|x| x.is_infinite()) {
            return Ok(Value::Float(f64::INFINITY));
        }
        return Ok(Value::Float(values.into_iter().fold(0.0, f64::hypot)));
    }
    if name == "log" {
        if arguments.is_empty() {
            return Err(RuntimeError::TypeError(
                "log expected at least 1 argument, got 0".into(),
            ));
        }
        if arguments.len() > 2 {
            return Err(RuntimeError::TypeError(format!(
                "log expected at most 2 arguments, got {}",
                arguments.len()
            )));
        }
        let numerator = logarithm(heap, "log", &arguments[0])?;
        if arguments.len() == 1 {
            return Ok(Value::Float(numerator));
        }
        let denominator = logarithm(heap, "log", &arguments[1])?;
        if denominator == 0.0 {
            return Err(RuntimeError::ZeroDivisionError("division by zero".into()));
        }
        return Ok(Value::Float(numerator / denominator));
    }
    let count = if matches!(
        name,
        "ldexp" | "fmod" | "copysign" | "atan2" | "pow" | "sumprod"
    ) {
        2
    } else {
        1
    };
    if arguments.len() != count {
        return Err(RuntimeError::TypeError(if count == 1 {
            format!(
                "math.{name}() takes exactly one argument ({} given)",
                arguments.len()
            )
        } else {
            format!("{name} expected {count} arguments, got {}", arguments.len())
        }));
    }
    if count == 1 {
        return unary(heap, name, &arguments[0]);
    }
    let x = real(heap, &arguments[0])?;
    if name == "ldexp" {
        let exponent = heap.native_integer(&arguments[1])?.ok_or_else(|| {
            RuntimeError::TypeError("Expected an int as second argument to ldexp.".into())
        })?;
        return scale_exponent(x, &exponent).map(Value::Float);
    }
    let y = real(heap, &arguments[1])?;
    let result = match name {
        "copysign" => x.copysign(y),
        "atan2" => x.atan2(y),
        "fmod" => {
            if (x.is_infinite() || y == 0.0) && !x.is_nan() && !y.is_nan() {
                return Err(RuntimeError::ValueError("math domain error".into()));
            }
            x % y
        }
        "pow" => {
            if x == 0.0 && y.is_finite() && y < 0.0
                || x.is_finite() && x < 0.0 && y.is_finite() && y.fract() != 0.0
            {
                return Err(RuntimeError::ValueError("math domain error".into()));
            }
            let value = x.powf(y);
            if value.is_infinite() && x.is_finite() && y.is_finite() {
                return Err(range_error());
            }
            value
        }
        _ => unreachable!(),
    };
    Ok(Value::Float(result))
}
fn dispatch(heap: &Heap, name: &str, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "math.{name}() takes no keyword arguments"
        )));
    }
    native_math_call(heap, name, call.varargs)
}
macro_rules! functions {
    ($($name:ident),*)=>{$(fn $name(heap:&mut Heap,_:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{dispatch(heap,stringify!($name),call)})*};
}
functions!(
    floor, ceil, trunc, modf, frexp, ldexp, fmod, copysign, isfinite, isinf, isnan, fabs, sqrt,
    cbrt, exp, exp2, expm1, log, log2, log10, log1p, sin, cos, tan, asin, acos, atan, atan2, sinh,
    cosh, tanh, asinh, acosh, atanh, degrees, radians, pow, hypot, lgamma, erfc, fsum, sumprod
);
pub fn initialize_math(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment.ok_or(RuntimeError::Unsupported(
        "math initializer requires a module",
    ))?;
    for (name, code) in [
        ("floor", floor as NativeCode),
        ("ceil", ceil),
        ("trunc", trunc),
        ("modf", modf),
        ("frexp", frexp),
        ("ldexp", ldexp),
        ("fmod", fmod),
        ("copysign", copysign),
        ("isfinite", isfinite),
        ("isinf", isinf),
        ("isnan", isnan),
        ("fabs", fabs),
        ("sqrt", sqrt),
        ("cbrt", cbrt),
        ("exp", exp),
        ("exp2", exp2),
        ("expm1", expm1),
        ("log", log),
        ("log2", log2),
        ("log10", log10),
        ("log1p", log1p),
        ("sin", sin),
        ("cos", cos),
        ("tan", tan),
        ("asin", asin),
        ("acos", acos),
        ("atan", atan),
        ("atan2", atan2),
        ("sinh", sinh),
        ("cosh", cosh),
        ("tanh", tanh),
        ("asinh", asinh),
        ("acosh", acosh),
        ("atanh", atanh),
        ("degrees", degrees),
        ("radians", radians),
        ("pow", pow),
        ("hypot", hypot),
        ("lgamma", lgamma),
        ("erfc", erfc),
        ("fsum", fsum),
        ("sumprod", sumprod),
    ] {
        let function = heap.builtin_function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: name.into(),
                module: "math".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        heap.bind_builtin_receiver(function, Value::Object(module))?;
        if name == "lgamma" {
            heap.store_native_method_text_signature(function, Some("($module, x, /)".into()))?;
            heap.store_native_method_doc(
                function,
                Some("Natural logarithm of absolute value of Gamma function at x.".into()),
            )?;
        }
        if let Some((signature, doc)) = match name {
            "erfc" => Some(("($module, x, /)", "Complementary error function at x.")),
            "fsum" => Some((
                "($module, seq, /)",
                "Return an accurate floating-point sum of values in the iterable seq.\n\nAssumes IEEE-754 floating-point arithmetic.",
            )),
            "sumprod" => Some((
                "($module, p, q, /)",
                "Return the sum of products of values from two iterables p and q.\n\nRoughly equivalent to:\n    sum(map(operator.mul, p, q, strict=True))\n\nFor float and mixed int/float inputs, the intermediate products\nand sums are computed with extended precision.",
            )),
            _ => None,
        } {
            heap.store_native_method_text_signature(function, Some(signature.into()))?;
            heap.store_native_method_doc(function, Some(doc.into()))?;
        }
        heap.set_attr(module, name, Value::Object(function))?;
    }
    for (name, value) in [
        ("pi", std::f64::consts::PI),
        ("e", std::f64::consts::E),
        ("tau", std::f64::consts::TAU),
        ("inf", f64::INFINITY),
        ("nan", f64::NAN),
    ] {
        heap.set_attr(module, name, Value::Float(value))?;
    }
    Ok(Value::None)
}
pub(crate) fn math_definition() -> crate::modules::RegisteredModule {
    crate::modules::RegisteredModule::Native {
        spec: ModuleSpec {
            name: "math".into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize_math,
        provenance: ModuleProvenance::default(),
    }
}

#[cfg(test)]
mod lgamma_tests {
    use super::*;
    #[test]
    fn lgamma_nonfinite_poles_range_and_finite_values_follow_the_cpython_domain_contract() {
        for value in [0.0, -0.0, -1.0, -2.0, -1000.0] {
            assert_eq!(
                logarithmic_gamma(value),
                Err(RuntimeError::ValueError(format!(
                    "expected a noninteger or positive integer, got {}",
                    format_float(value)
                )))
            );
        }
        assert_eq!(logarithmic_gamma(f64::INFINITY).unwrap(), f64::INFINITY);
        assert_eq!(logarithmic_gamma(f64::NEG_INFINITY).unwrap(), f64::INFINITY);
        let nan = f64::from_bits(0x7ff8_0000_0000_0042);
        assert_eq!(logarithmic_gamma(nan).unwrap().to_bits(), nan.to_bits());
        assert_eq!(logarithmic_gamma(1.0).unwrap().to_bits(), 0);
        assert_eq!(logarithmic_gamma(2.0).unwrap().to_bits(), 0);
        assert_eq!(logarithmic_gamma(1e306), Err(range_error()));
        for (input, expected) in [
            (0.5, 0.5723649429247004),
            (-0.5, 1.265512123484645),
            (-1.5, 0.8600470153764812),
            (3.0, 0.693147180559945),
            (10.0, 12.801827480081467),
        ] {
            let actual = logarithmic_gamma(input).unwrap();
            // CP uses a different Lanczos implementation; the pinned libm
            // path promises numerical agreement, not bit-identical rounding.
            assert!((actual - expected).abs() <= 1e-13 * (1.0 + expected.abs()));
        }
    }
    fn real_with_gc(
        heap: &mut Heap,
        environment: Option<ObjectHandle>,
        _: BoundCall,
    ) -> RuntimeResult<Value> {
        let environment = environment.unwrap();
        let calls = heap
            .native_integer(&heap.get_attr(environment, "calls")?.unwrap())?
            .unwrap();
        heap.set_attr(environment, "calls", Value::Int(calls + 1))?;
        heap.collect()?;
        Ok(Value::Float(1.5))
    }
    #[test]
    fn lgamma_uses_actual_real_conversion_and_module_metadata() {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            let module = heap.module("math")?;
            initialize_math(heap, Some(module), BoundCall::default())?;
            let function = heap.get_attr(module, "lgamma")?.unwrap();
            assert_eq!(
                heap.get_attribute(function.clone(), "__self__")?.get()?,
                Value::Object(module)
            );
            let environment = heap.module("lgamma_conversion")?;
            heap.set_attr(environment, "calls", Value::from(0))?;
            let class = heap.type_object(TypeMetadata {
                name: "Real".into(),
                module: "fixture".into(),
                bases: vec![heap.builtin_type(BuiltinType::Object)?],
            })?;
            let conversion = heap.function(NativeFunction {
                code: real_with_gc,
                environment: Some(environment),
                metadata: FunctionMetadata {
                    signature: Signature {
                        parameters: vec![Parameter::required(
                            "self",
                            ParameterKind::PositionalOnly,
                        )],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })?;
            heap.set_attr(class, "__float__", Value::Object(conversion))?;
            let object = heap.instance(class)?;
            let result = heap.call_value(
                function,
                CallArgs {
                    arguments: vec![Argument::Positional(Value::Object(object))],
                },
            )?;
            let Value::Float(result) = result.get()? else {
                panic!("lgamma must return float")
            };
            assert!((result - (-0.12078223763524543)).abs() < 1e-13);
            assert_eq!(heap.get_attr(environment, "calls")?, Some(Value::from(1)));
            let huge = Value::Int(BigInt::from(1) << 4000usize);
            assert_eq!(
                native_math_call(heap, "lgamma", vec![huge]),
                Err(RuntimeError::OverflowError(
                    "int too large to convert to float".into()
                ))
            );
            Ok(())
        })
        .unwrap();
    }
}
