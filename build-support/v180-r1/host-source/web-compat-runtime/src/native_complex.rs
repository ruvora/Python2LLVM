//! Canonical complex scalars backed by two native doubles.
use crate::*;
use num_traits::ToPrimitive;
use std::hash::{Hash, Hasher};

mod text;

#[derive(Clone, Copy, Debug)]
pub(crate) struct ComplexValue {
    real: f64,
    imag: f64,
}

impl ComplexValue {
    fn real(real: f64) -> Self {
        Self { real, imag: 0.0 }
    }

    fn conjugate(self) -> Self {
        Self {
            real: self.real,
            imag: -self.imag,
        }
    }

    fn multiply(self, other: Self) -> Self {
        let products = [
            self.real * other.real,
            self.imag * other.imag,
            self.real * other.imag,
            self.imag * other.real,
        ];
        let (real, imag) = (products[0] - products[1], products[2] + products[3]);
        if !(real.is_nan() && imag.is_nan()) {
            return Self { real, imag };
        }

        // Preserve directional infinities when ordinary IEEE products create
        // two NaNs. This is the complex multiplication recovery rule.
        let a_inf = self.real.is_infinite() || self.imag.is_infinite();
        let b_inf = other.real.is_infinite() || other.imag.is_infinite();
        if !(a_inf || b_inf || products.iter().any(|value| value.is_infinite())) {
            return Self { real, imag };
        }
        let normalize = |value: f64, infinite: bool| {
            if infinite {
                f64::from(u8::from(value.is_infinite())).copysign(value)
            } else if value.is_nan() {
                0.0f64.copysign(value)
            } else {
                value
            }
        };
        let (a, b) = (normalize(self.real, a_inf), normalize(self.imag, a_inf));
        let (c, d) = (normalize(other.real, b_inf), normalize(other.imag, b_inf));
        Self {
            real: f64::INFINITY * (a * c - b * d),
            imag: f64::INFINITY * (a * d + b * c),
        }
    }

    fn divide(self, other: Self) -> RuntimeResult<Self> {
        let (a, b, c, d) = (self.real, self.imag, other.real, other.imag);
        if c == 0.0 && d == 0.0 {
            return Err(RuntimeError::ZeroDivisionError(
                "complex division by zero".into(),
            ));
        }
        let (real, imag) = if c.abs() >= d.abs() {
            let ratio = d / c;
            let denominator = c + d * ratio;
            ((a + b * ratio) / denominator, (b - a * ratio) / denominator)
        } else if d.abs() >= c.abs() {
            let ratio = c / d;
            let denominator = c * ratio + d;
            ((a * ratio + b) / denominator, (b * ratio - a) / denominator)
        } else {
            (f64::NAN, f64::NAN)
        };
        if !(real.is_nan() && imag.is_nan()) {
            return Ok(Self { real, imag });
        }
        let (real, imag) = if (a.is_infinite() || b.is_infinite()) && c.is_finite() && d.is_finite()
        {
            let a = f64::from(u8::from(a.is_infinite())).copysign(a);
            let b = f64::from(u8::from(b.is_infinite())).copysign(b);
            (
                f64::INFINITY * (a * c + b * d),
                f64::INFINITY * (b * c - a * d),
            )
        } else if (c.is_infinite() || d.is_infinite()) && a.is_finite() && b.is_finite() {
            let c = f64::from(u8::from(c.is_infinite())).copysign(c);
            let d = f64::from(u8::from(d.is_infinite())).copysign(d);
            (0.0 * (a * c + b * d), 0.0 * (b * c - a * d))
        } else {
            (real, imag)
        };
        Ok(Self { real, imag })
    }

    fn pow(self, exponent: Self) -> RuntimeResult<Self> {
        if exponent.real == 0.0 && exponent.imag == 0.0 {
            return Ok(Self::real(1.0));
        }
        if self.real == 0.0 && self.imag == 0.0 {
            if exponent.real < 0.0 || exponent.imag != 0.0 {
                return Err(RuntimeError::ZeroDivisionError(
                    "0.0 to a negative or complex power".into(),
                ));
            }
            return Ok(Self::real(0.0));
        }
        if ![self.real, self.imag, exponent.real, exponent.imag]
            .into_iter()
            .all(f64::is_finite)
        {
            return Err(RuntimeError::Unsupported(
                "native complex power with nonfinite operands",
            ));
        }
        let result =
            if exponent.imag == 0.0 && exponent.real.fract() == 0.0 && exponent.real.abs() <= 100.0
            {
                let integer = exponent.real as i32;
                let mut remaining = integer.unsigned_abs();
                let mut base = self;
                let mut product = Self::real(1.0);
                while remaining > 0 {
                    if remaining & 1 != 0 {
                        product = product.multiply(base);
                    }
                    remaining >>= 1;
                    if remaining > 0 {
                        base = base.multiply(base);
                    }
                }
                if integer < 0 {
                    Self::real(1.0).divide(product)?
                } else {
                    product
                }
            } else {
                let radius = self.real.hypot(self.imag);
                let angle = self.imag.atan2(self.real);
                let mut magnitude = radius.powf(exponent.real);
                let mut phase = angle * exponent.real;
                if exponent.imag != 0.0 {
                    magnitude /= (angle * exponent.imag).exp();
                    phase += radius.ln() * exponent.imag;
                }
                Self {
                    real: magnitude * libm::cos(phase),
                    imag: magnitude * libm::sin(phase),
                }
            };
        if !result.real.is_finite() || !result.imag.is_finite() {
            return Err(RuntimeError::OverflowError("complex exponentiation".into()));
        }
        Ok(result)
    }
}

pub(crate) fn real_power(heap: &Heap, base: f64, exponent: f64) -> RuntimeResult<Value> {
    let result = ComplexValue::real(base).pow(ComplexValue::real(exponent))?;
    heap.complex(result.real, result.imag)
}

impl Heap {
    pub fn complex(&self, real: f64, imag: f64) -> RuntimeResult<Value> {
        let class = self.builtin_type(BuiltinType::Complex)?;
        self.complex_instance(class, ComplexValue { real, imag })
    }

    fn complex_instance(&self, class: ObjectHandle, value: ComplexValue) -> RuntimeResult<Value> {
        let object =
            self.allocate_instance_payload(class, Some(NativeInstancePayload::Complex(value)))?;
        Ok(Value::Object(object))
    }

    pub(crate) fn initialize_complex_type(&self, class: ObjectHandle) -> RuntimeResult<()> {
        let namespace = self.dict()?;
        let _namespace = self.root(Value::Object(namespace))?;
        let slots = self.tuple(Vec::new())?;
        self.dict_set(namespace, Value::from("__slots__"), Value::Object(slots))?;
        self.configure_type_slots(class, namespace)?;
        let constructor = self.builtin_function(NativeFunction {
            code: constructor,
            environment: None,
            metadata: FunctionMetadata {
                name: "__new__".into(),
                qualname: "complex.__new__".into(),
                module: "builtins".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        let descriptor = self.static_method(constructor)?;
        self.set_attr(class, "__new__", Value::Object(descriptor))?;
        for (name, code) in [
            ("__repr__", representation as NativeCode),
            ("__str__", representation),
            ("__bool__", boolean),
            ("__pos__", positive),
            ("__neg__", negative),
            ("__abs__", absolute),
            ("__eq__", equal),
            ("__ne__", not_equal),
            ("__hash__", hash),
            ("__add__", add),
            ("__radd__", reverse_add),
            ("__sub__", subtract),
            ("__rsub__", reverse_subtract),
            ("__mul__", multiply),
            ("__rmul__", reverse_multiply),
            ("__truediv__", divide),
            ("__rtruediv__", reverse_divide),
            ("__pow__", power),
            ("__rpow__", reverse_power),
        ] {
            let method = self.slot_wrapper_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(method))?;
        }
        for (name, code) in [
            ("conjugate", conjugate as NativeCode),
            ("__complex__", positive),
            ("__getnewargs__", new_args),
        ] {
            let method = self.method_descriptor(class, name, None, code)?;
            self.set_attr(class, name, Value::Object(method))?;
        }
        for (name, code) in [("real", real_part as NativeCode), ("imag", imag_part)] {
            let property = self.getset_descriptor(class, name, None, Some(code), None)?;
            self.set_attr(class, name, Value::Object(property))?;
        }
        Ok(())
    }
}

fn complex_payload(heap: &Heap, value: &Value) -> RuntimeResult<Option<ComplexValue>> {
    let Some(object) = value
        .object()
        .filter(|handle| heap.kind(*handle) == Ok(ObjectKind::Instance))
    else {
        return Ok(None);
    };
    match heap.native_instance_payload(object)? {
        Some(NativeInstancePayload::Complex(value)) => Ok(Some(value)),
        _ => Ok(None),
    }
}

pub(crate) fn canonical_key(
    heap: &Heap,
    object: &Value,
) -> RuntimeResult<Option<crate::heap::CanonicalDictionaryKey>> {
    use crate::heap::CanonicalDictionaryKey;

    let Some(value) = complex_payload(heap, object)? else {
        return Ok(None);
    };
    let base = heap.builtin_type(BuiltinType::Complex)?;
    let class = heap.type_of(object)?;
    if class != base {
        let hash = heap.lookup_type_attr(class, "__hash__")?;
        if hash == Some(Value::None) {
            let name = heap.type_metadata(class)?.name;
            return Err(RuntimeError::TypeError(format!(
                "unhashable type: '{name}'"
            )));
        }
        if hash != heap.lookup_type_attr(base, "__hash__")?
            || heap.lookup_type_attr(class, "__eq__")? != heap.lookup_type_attr(base, "__eq__")?
        {
            return Err(RuntimeError::Unsupported(
                "complex subclass keys with custom hash or equality",
            ));
        }
    }
    Ok(Some(if value.imag == 0.0 && !value.real.is_nan() {
        CanonicalDictionaryKey::Value(Value::Float(value.real))
    } else {
        CanonicalDictionaryKey::Complex {
            identity: object.object().expect("complex handle"),
            real: value.real,
            imag: value.imag,
        }
    }))
}

fn receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<(Value, ComplexValue)> {
    let object = heap.native_method_receiver(env)?;
    let value = complex_payload(heap, &object)?
        .ok_or_else(|| RuntimeError::TypeError("expected a complex value".into()))?;
    Ok((object, value))
}

enum Number {
    Real(f64),
    Complex(ComplexValue),
}

impl Number {
    fn as_complex(&self) -> ComplexValue {
        match self {
            Self::Real(real) => ComplexValue::real(*real),
            Self::Complex(value) => *value,
        }
    }
}

fn parse_number(heap: &Heap, value: &Value, name: &str) -> RuntimeResult<Number> {
    let exact = heap.builtin_type(BuiltinType::Complex)?;
    if heap.type_of(value)? == exact {
        return complex_payload(heap, value)?
            .map(Number::Complex)
            .ok_or_else(|| RuntimeError::TypeError("expected a complex value".into()));
    }
    if let Some(result) = invoke_special(heap, value, "__complex__", &[])? {
        let result = result.get()?;
        if let Some(value) = complex_payload(heap, &result)? {
            return Ok(Number::Complex(value));
        }
        return Err(RuntimeError::TypeError(format!(
            "__complex__ returned non-complex (type {})",
            heap.type_metadata(heap.type_of(&result)?)?.name
        )));
    }
    if let Some(real) = crate::native_math::real_conversion(heap, value)? {
        return Ok(Number::Real(real));
    }
    let actual = heap.type_metadata(heap.type_of(value)?)?.name;
    let message = if name.is_empty() {
        format!("complex() argument must be a string or a number, not {actual}")
    } else {
        format!("complex() argument '{name}' must be a real number, not {actual}")
    };
    Err(RuntimeError::TypeError(message))
}

fn constructor(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let class = call
        .varargs
        .first()
        .and_then(Value::object)
        .ok_or_else(|| RuntimeError::TypeError("complex.__new__() requires a type".into()))?;
    let base = heap.builtin_type(BuiltinType::Complex)?;
    if !heap.is_subclass(class, base)? {
        return Err(RuntimeError::TypeError(
            "complex.__new__() requires a complex subtype".into(),
        ));
    }
    let positional_count = call.varargs.len() - 1;
    let count = positional_count + call.varkw.len();
    if count > 2 {
        return Err(RuntimeError::TypeError(format!(
            "complex() takes at most 2 arguments ({count} given)"
        )));
    }
    let single_positional = positional_count == 1 && call.varkw.is_empty();
    let mut positional = call.varargs.into_iter().skip(1);
    let mut real = positional.next();
    let mut imag = positional.next();
    for (keyword, value) in call.varkw {
        let (argument, index) = match keyword.as_str() {
            "real" => (&mut real, 1),
            "imag" => (&mut imag, 2),
            _ => {
                return Err(RuntimeError::TypeError(format!(
                    "complex() got an unexpected keyword argument '{keyword}'"
                )));
            }
        };
        if argument.replace(value).is_some() {
            return Err(RuntimeError::TypeError(format!(
                "argument for complex() given by name ('{keyword}') and position ({index})"
            )));
        }
    }
    let real = real.unwrap_or(Value::Float(0.0));
    if imag.is_none() {
        if single_positional {
            if let Some(string) = heap.native_unicode(&real)? {
                return heap.complex_instance(class, text::parse(&string)?);
            }
            if class == base && heap.type_of(&real)? == base {
                return Ok(real);
            }
        }
        let label = if single_positional { "" } else { "real" };
        return heap.complex_instance(class, parse_number(heap, &real, label)?.as_complex());
    }
    let real = parse_number(heap, &real, "real")?;
    let imag = parse_number(heap, &imag.expect("imaginary component supplied"), "imag")?;
    let value = match (real, imag) {
        (Number::Real(real), Number::Real(imag)) => ComplexValue { real, imag },
        (Number::Complex(value), Number::Real(imag)) => ComplexValue {
            real: value.real,
            imag: value.imag + imag,
        },
        (Number::Real(real), Number::Complex(value)) => ComplexValue {
            real: real - value.imag,
            imag: value.real,
        },
        (Number::Complex(real), Number::Complex(imag)) => ComplexValue {
            real: real.real - imag.imag,
            imag: real.imag + imag.real,
        },
    };
    heap.complex_instance(class, value)
}

fn no_arguments(call: &BoundCall, method: &str) -> RuntimeResult<()> {
    if call.varargs.is_empty() && call.varkw.is_empty() {
        return Ok(());
    }
    Err(RuntimeError::TypeError(format!(
        "{method}() takes no arguments"
    )))
}

fn argument<'a>(call: &'a BoundCall, method: &str) -> RuntimeResult<&'a Value> {
    if let [value] = call.varargs.as_slice() {
        if call.varkw.is_empty() {
            return Ok(value);
        }
    }
    Err(RuntimeError::TypeError(format!(
        "{method}() takes exactly one argument"
    )))
}

fn representation(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    no_arguments(&call, "complex.__repr__")?;
    Ok(Value::from(text::repr(receiver(heap, env)?.1)))
}

fn boolean(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(&call, "complex.__bool__")?;
    let (_, value) = receiver(heap, env)?;
    Ok(Value::Bool(value.real != 0.0 || value.imag != 0.0))
}

fn real_part(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Float(receiver(heap, env)?.1.real))
}

fn imag_part(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Float(receiver(heap, env)?.1.imag))
}

fn positive(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(&call, "complex.__pos__")?;
    let (object, value) = receiver(heap, env)?;
    if heap.type_of(&object)? == heap.builtin_type(BuiltinType::Complex)? {
        return Ok(object);
    }
    heap.complex(value.real, value.imag)
}

fn negative(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(&call, "complex.__neg__")?;
    let (_, value) = receiver(heap, env)?;
    heap.complex(-value.real, -value.imag)
}

fn conjugate(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(&call, "complex.conjugate")?;
    let value = receiver(heap, env)?.1.conjugate();
    heap.complex(value.real, value.imag)
}

fn absolute(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(&call, "complex.__abs__")?;
    let (_, value) = receiver(heap, env)?;
    let magnitude = value.real.hypot(value.imag);
    if magnitude.is_infinite() && value.real.is_finite() && value.imag.is_finite() {
        return Err(RuntimeError::OverflowError(
            "absolute value too large".into(),
        ));
    }
    Ok(Value::Float(magnitude))
}

fn new_args(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(&call, "complex.__getnewargs__")?;
    let (_, value) = receiver(heap, env)?;
    Ok(Value::Object(heap.tuple(vec![
        Value::Float(value.real),
        Value::Float(value.imag),
    ])?))
}

fn equal(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (_, left) = receiver(heap, env)?;
    let right = argument(&call, "complex.__eq__")?;
    if let Some(right) = complex_payload(heap, right)? {
        return Ok(Value::Bool(
            left.real == right.real && left.imag == right.imag,
        ));
    }
    let right = match right {
        Value::Float(_) => right.clone(),
        _ => {
            let Some(integer) = heap.native_integer(right)? else {
                return Ok(Value::NotImplemented);
            };
            Value::Int(integer)
        }
    };
    if left.imag != 0.0 {
        return Ok(Value::Bool(false));
    }
    compare_values(heap, Value::Float(left.real), right, Comparison::Equal)
}

fn not_equal(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    match equal(heap, env, call)? {
        Value::Bool(equal) => Ok(Value::Bool(!equal)),
        result => Ok(result),
    }
}

fn float_hash(value: f64, identity_hash: i64) -> i64 {
    use crate::native_sys_hash_info::{NUMERIC_HASH_BITS, NUMERIC_HASH_INFINITY, NUMERIC_HASH_MODULUS};
    if value.is_nan() {
        return identity_hash;
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            -NUMERIC_HASH_INFINITY
        } else {
            NUMERIC_HASH_INFINITY
        };
    }
    let bits = value.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1 << 52) - 1);
    let (significand, shift) = if exponent == 0 {
        (fraction, -1074i32)
    } else {
        (fraction | (1 << 52), exponent - 1075)
    };
    let hash = ((significand as u128) << shift.rem_euclid(NUMERIC_HASH_BITS)) % NUMERIC_HASH_MODULUS as u128;
    let signed = if value.is_sign_negative() {
        -(hash as i64)
    } else {
        hash as i64
    };
    if signed == -1 { -2 } else { signed }
}

fn hash(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(&call, "complex.__hash__")?;
    let (object, value) = receiver(heap, env)?;
    let mut identity_hash = std::collections::hash_map::DefaultHasher::new();
    object
        .object()
        .expect("complex handle")
        .hash(&mut identity_hash);
    let identity_hash = identity_hash.finish() as i64;
    let value = float_hash(value.real, identity_hash)
        .wrapping_add(float_hash(value.imag, identity_hash).wrapping_mul(
            crate::native_sys_hash_info::COMPLEX_HASH_IMAGINARY_MULTIPLIER,
        ));
    Ok(Value::from(if value == -1 { -2 } else { value }))
}

enum Operation {
    Add,
    Subtract,
    Multiply,
    Divide,
    Power,
}

fn binary(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    mut call: BoundCall,
    operation: Operation,
    reversed: bool,
    name: &str,
) -> RuntimeResult<Value> {
    let (_, left) = receiver(heap, env)?;
    if matches!(operation, Operation::Power) && call.varargs.len() == 2 {
        if call.varargs[1] != Value::None {
            return Err(RuntimeError::ValueError("complex modulo".into()));
        }
        call.varargs.pop();
    }
    let right = argument(&call, name)?;
    let right = if let Some(right) = complex_payload(heap, right)? {
        Number::Complex(right)
    } else if let Value::Float(right) = right {
        Number::Real(*right)
    } else if let Some(integer) = heap.native_integer(right)? {
        let real = integer
            .to_f64()
            .filter(|value| value.is_finite())
            .ok_or_else(|| {
                RuntimeError::OverflowError("int too large to convert to float".into())
            })?;
        Number::Real(real)
    } else {
        return Ok(Value::NotImplemented);
    };
    let value = if let Number::Real(right) = right {
        match (operation, reversed) {
            (Operation::Add, _) => ComplexValue {
                real: left.real + right,
                imag: left.imag,
            },
            (Operation::Subtract, false) => ComplexValue {
                real: left.real - right,
                imag: left.imag,
            },
            (Operation::Subtract, true) => ComplexValue {
                real: right - left.real,
                imag: -left.imag,
            },
            (Operation::Multiply, _) => ComplexValue {
                real: left.real * right,
                imag: left.imag * right,
            },
            (Operation::Divide, false) => {
                if right == 0.0 {
                    return Err(RuntimeError::ZeroDivisionError("division by zero".into()));
                }
                ComplexValue {
                    real: left.real / right,
                    imag: left.imag / right,
                }
            }
            (Operation::Divide, true) => ComplexValue::real(right).divide(left)?,
            (Operation::Power, false) => left.pow(ComplexValue::real(right))?,
            (Operation::Power, true) => ComplexValue::real(right).pow(left)?,
        }
    } else {
        let right = right.as_complex();
        let (left, right) = if reversed {
            (right, left)
        } else {
            (left, right)
        };
        match operation {
            Operation::Add => ComplexValue {
                real: left.real + right.real,
                imag: left.imag + right.imag,
            },
            Operation::Subtract => ComplexValue {
                real: left.real - right.real,
                imag: left.imag - right.imag,
            },
            Operation::Multiply => left.multiply(right),
            Operation::Divide => left.divide(right)?,
            Operation::Power => left.pow(right)?,
        }
    };
    heap.complex(value.real, value.imag)
}

macro_rules! binary_slots {
    ($(($direct:ident, $reverse:ident, $operation:ident, $name:literal, $reverse_name:literal)),+ $(,)?) => {
        $(
            fn $direct(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
                binary(heap, env, call, Operation::$operation, false, $name)
            }
            fn $reverse(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
                binary(heap, env, call, Operation::$operation, true, $reverse_name)
            }
        )+
    };
}

binary_slots! {
    (add, reverse_add, Add, "complex.__add__", "complex.__radd__"),
    (subtract, reverse_subtract, Subtract, "complex.__sub__", "complex.__rsub__"),
    (multiply, reverse_multiply, Multiply, "complex.__mul__", "complex.__rmul__"),
    (divide, reverse_divide, Divide, "complex.__truediv__", "complex.__rtruediv__"),
    (power, reverse_power, Power, "complex.__pow__", "complex.__rpow__"),
}
