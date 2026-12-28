//! Builtin pow uses the ordinary power operator and native modular integers.
use crate::{
    BinaryOperator, BoundCall, BuiltinType, Heap, ObjectHandle, Parameter, ParameterKind,
    RuntimeError, RuntimeResult, Signature, Value, binary_operation,
};
use num_bigint::BigInt;
use num_traits::{One, Signed, Zero};

pub(crate) fn signature() -> Signature {
    let named = ParameterKind::PositionalOrKeyword;
    Signature {
        parameters: vec![
            Parameter::required("base", named),
            Parameter::required("exp", named),
            Parameter::defaulted("mod", named, Value::None),
        ],
        ..Default::default()
    }
}

fn modular_power(mut base: BigInt, mut exponent: BigInt, modulus: BigInt) -> RuntimeResult<Value> {
    if modulus.is_zero() {
        return Err(RuntimeError::ValueError(
            "pow() 3rd argument cannot be 0".into(),
        ));
    }
    // Modulo either unit is always zero, including for negative exponents.
    if modulus.magnitude().is_one() {
        return Ok(Value::Int(BigInt::zero()));
    }
    if exponent.is_negative() {
        base = base.modinv(&modulus).ok_or_else(|| {
            RuntimeError::ValueError("base is not invertible for the given modulus".into())
        })?;
        exponent = -exponent;
    }
    Ok(Value::Int(base.modpow(&exponent, &modulus)))
}

fn custom_slot(heap: &Heap, value: &Value, name: &str) -> RuntimeResult<bool> {
    let Some(class) = heap.special_class(value)? else {
        return Ok(false);
    };
    let Some(slot) = heap.lookup_type_attr(class, name)? else {
        return Ok(false);
    };
    for kind in [BuiltinType::Int, BuiltinType::Complex] {
        let canonical = heap.builtin_type(kind)?;
        if heap.is_subclass(class, canonical)?
            && heap.lookup_type_attr(canonical, name)?.as_ref() == Some(&slot)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn unsupported_custom_power() -> RuntimeError {
    RuntimeError::Unsupported("custom __pow__ or __rpow__ with a modulus")
}

fn integer_operands_error(heap: &Heap, args: [&Value; 3]) -> RuntimeResult<Value> {
    let classes = [
        heap.type_of(args[0])?,
        heap.type_of(args[1])?,
        heap.type_of(args[2])?,
    ];
    let complex = heap.builtin_type(BuiltinType::Complex)?;
    let complex_operands = [
        heap.is_subclass(classes[0], complex)?,
        heap.is_subclass(classes[1], complex)?,
        heap.is_subclass(classes[2], complex)?,
    ];
    let numeric = |index: usize| -> RuntimeResult<bool> {
        Ok(complex_operands[index]
            || matches!(args[index], Value::Float(_))
            || heap.native_integer(args[index])?.is_some())
    };
    for (index, arg) in args.into_iter().enumerate() {
        if matches!(arg, Value::Float(_)) {
            return Err(RuntimeError::TypeError(
                "pow() 3rd argument not allowed unless all arguments are integers".into(),
            ));
        }
        if complex_operands[index] && numeric(0)? && numeric(1)? {
            return Err(RuntimeError::ValueError("complex modulo".into()));
        }
    }
    Err(RuntimeError::TypeError(format!(
        "unsupported operand type(s) for ** or pow(): '{}', '{}', '{}'",
        heap.type_metadata(classes[0])?.name,
        heap.type_metadata(classes[1])?.name,
        heap.type_metadata(classes[2])?.name,
    )))
}

pub(crate) fn builtin_pow(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let base = call.get("base").expect("bound pow base");
    let exponent = call.get("exp").expect("bound pow exponent");
    let modulus = call.get("mod").expect("bound pow modulus");
    if *modulus == Value::None {
        return binary_operation(heap, base.clone(), exponent.clone(), BinaryOperator::Power);
    }

    if custom_slot(heap, base, "__pow__")? || custom_slot(heap, exponent, "__rpow__")? {
        return Err(unsupported_custom_power());
    }
    if let (Some(base), Some(exponent), Some(modulus)) = (
        heap.native_integer(base)?,
        heap.native_integer(exponent)?,
        heap.native_integer(modulus)?,
    ) {
        return modular_power(base, exponent, modulus);
    }
    if custom_slot(heap, modulus, "__pow__")? || custom_slot(heap, modulus, "__rpow__")? {
        return Err(unsupported_custom_power());
    }
    integer_operands_error(heap, [base, exponent, modulus])
}
