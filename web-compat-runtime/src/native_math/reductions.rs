//! Compensated native reductions over actual Python iterators and operators.
//! Algorithms and finite/nonfinite transition rules follow CPython 3.14.8
//! Modules/mathmodule.c (PSF-2.0); triple-length products use the published
//! Ogita/Rump/Oishi error-free transformations and pinned libm::fma.
use super::*;

fn next(heap: &Heap, iterator: &RootGuard) -> RuntimeResult<Option<RootGuard>> {
    heap.native_host_scope(|heap| iterator_next(heap, &iterator.get()?))
}
fn snapshot(heap: &Heap, value: &RootGuard) -> RuntimeResult<Value> {
    heap.native_host_scope(|_| value.get())
}
fn memory_error(heap: &Heap) -> RuntimeResult<RuntimeError> {
    let error = heap.builtin_exception(BuiltinType::MemoryError, vec![], None)?;
    heap.raise(error)
}

pub(super) fn fsum(heap: &Heap, values: Value) -> RuntimeResult<Value> {
    let iterator = heap.native_host_scope(|heap| get_iterator(heap, values))?;
    let mut partials: Vec<f64> = Vec::new();
    let (mut specials, mut infinities) = (0.0, 0.0);
    while let Some(item) = next(heap, &iterator)? {
        let incoming = real(heap, &snapshot(heap, &item)?)?;
        let mut carried = incoming;
        let mut retained = 0;
        for index in 0..partials.len() {
            let mut smaller = partials[index];
            if carried.abs() < smaller.abs() {
                std::mem::swap(&mut carried, &mut smaller);
            }
            let rounded = carried + smaller;
            let residual = smaller - (rounded - carried);
            if residual != 0.0 {
                partials[retained] = residual;
                retained += 1;
            }
            carried = rounded;
        }
        partials.truncate(retained);
        if carried != 0.0 {
            if !carried.is_finite() {
                if incoming.is_finite() {
                    return Err(RuntimeError::OverflowError(
                        "intermediate overflow in fsum".into(),
                    ));
                }
                if incoming.is_infinite() {
                    infinities += incoming;
                }
                specials += incoming;
                partials.clear();
            } else {
                if partials.len() == partials.capacity() && partials.try_reserve(1).is_err() {
                    return Err(memory_error(heap)?);
                }
                partials.push(carried);
            }
        }
    }
    if specials != 0.0 {
        if infinities.is_nan() {
            return Err(RuntimeError::ValueError("-inf + inf in fsum".into()));
        }
        return Ok(Value::Float(specials));
    }
    let mut remaining = partials.len();
    let mut rounded = 0.0;
    let mut residual = 0.0;
    if remaining != 0 {
        remaining -= 1;
        rounded = partials[remaining];
        while remaining != 0 {
            remaining -= 1;
            let smaller = partials[remaining];
            let previous = rounded;
            rounded = previous + smaller;
            residual = smaller - (rounded - previous);
            if residual != 0.0 {
                break;
            }
        }
        // The next remaining partial distinguishes an exact halfway tie from
        // a total lying just beyond it; adjust only when the correction is exact.
        if remaining != 0
            && ((residual < 0.0 && partials[remaining - 1] < 0.0)
                || (residual > 0.0 && partials[remaining - 1] > 0.0))
        {
            let correction = residual * 2.0;
            let corrected = rounded + correction;
            if correction == corrected - rounded {
                rounded = corrected;
            }
        }
    }
    Ok(Value::Float(rounded))
}

#[derive(Clone, Copy, Default)]
struct Extended {
    high: f64,
    low: f64,
    tiny: f64,
}
fn two_sum(left: f64, right: f64) -> (f64, f64) {
    let sum = left + right;
    let recovered_right = sum - left;
    (
        sum,
        (left - (sum - recovered_right)) + (right - recovered_right),
    )
}
impl Extended {
    fn add_product(self, left: f64, right: f64) -> Self {
        let product = left * right;
        let product_error = libm::fma(left, right, -product);
        let (high, high_error) = two_sum(self.high, product);
        let (low_sum, low_error) = two_sum(self.low, product_error);
        let (low, mixed_error) = two_sum(low_sum, high_error);
        Self {
            high,
            low,
            tiny: (self.tiny + low_error) + mixed_error,
        }
    }
    fn finish(self) -> f64 {
        let (sum, residual) = two_sum(self.low, self.high);
        (self.tiny + residual) + sum
    }
}
fn c_long(value: &Value) -> Option<i64> {
    let Value::Int(value) = value else {
        return None;
    };
    let value = value.to_i64()?;
    (std::mem::size_of::<libc::c_long>() == 8 || i32::try_from(value).is_ok()).then_some(value)
}
fn c_long_sum(total: i64, left: i64, right: i64) -> Option<i64> {
    let product = left.checked_mul(right)?;
    let sum = total.checked_add(product)?;
    if std::mem::size_of::<libc::c_long>() != 8
        && (i32::try_from(product).is_err() || i32::try_from(sum).is_err())
    {
        return None;
    }
    Some(sum)
}
fn plain_float(value: &Value) -> Option<f64> {
    match value {
        Value::Float(value) => Some(*value),
        Value::Int(value) => value.to_f64().filter(|value| value.is_finite()),
        Value::Bool(value) => Some(f64::from(u8::from(*value))),
        _ => None,
    }
}
fn float_pair(left: &Value, right: &Value) -> Option<(f64, f64)> {
    if !matches!(left, Value::Float(_)) && !matches!(right, Value::Float(_)) {
        return None;
    }
    Some((plain_float(left)?, plain_float(right)?))
}
fn add_total(heap: &Heap, total: &mut RootGuard, value: Value) -> RuntimeResult<()> {
    let _value = heap.root(value.clone())?;
    let updated = heap.native_host_scope(|heap| {
        let value = binary_operation(heap, total.get()?, value, BinaryOperator::Add)?;
        heap.root(value)
    })?;
    total.set(snapshot(heap, &updated)?)
}

pub(super) fn sumprod(heap: &Heap, left: Value, right: Value) -> RuntimeResult<Value> {
    let _inputs = [heap.root(left.clone())?, heap.root(right.clone())?];
    let left = heap.native_host_scope(|heap| get_iterator(heap, left))?;
    let right = heap.native_host_scope(|heap| get_iterator(heap, right))?;
    let mut total = heap.root(Value::from(0))?;
    let (mut integer_path, mut float_path) = (true, true);
    let (mut integer_used, mut float_used) = (false, false);
    let mut integer_total = 0_i64;
    let mut float_total = Extended::default();
    loop {
        // Pull both sides in order, even when the first side is exhausted.
        // An exception from the second iterator takes priority over mismatch.
        let left_item = next(heap, &left)?;
        let right_item = next(heap, &right)?;
        if left_item.is_some() != right_item.is_some() {
            return Err(RuntimeError::ValueError(
                "Inputs are not the same length".into(),
            ));
        }
        let values = match (&left_item, &right_item) {
            (Some(left), Some(right)) => Some((snapshot(heap, left)?, snapshot(heap, right)?)),
            _ => None,
        };
        if integer_path {
            if let Some((left, right)) = &values {
                if let Some(sum) = c_long(left)
                    .zip(c_long(right))
                    .and_then(|(left, right)| c_long_sum(integer_total, left, right))
                {
                    integer_total = sum;
                    integer_used = true;
                    continue;
                }
            }
            integer_path = false;
            if integer_used {
                add_total(heap, &mut total, Value::from(integer_total))?;
            }
        }
        if float_path {
            if let Some((left, right)) = &values {
                if let Some((left, right)) = float_pair(left, right) {
                    let candidate = float_total.add_product(left, right);
                    if candidate.high.is_finite() {
                        float_total = candidate;
                        float_used = true;
                        continue;
                    }
                }
            }
            float_path = false;
            if float_used {
                add_total(heap, &mut total, Value::Float(float_total.finish()))?;
            }
        }
        let Some((left, right)) = values else {
            return total.get();
        };
        // No __float__ coercion for general operands: real Python __mul__ and
        // __add__ retain subclass/reflected/Decimal/etc. behavior and GC roots.
        let product = heap.native_host_scope(|heap| {
            let value = binary_operation(heap, left, right, BinaryOperator::Multiply)?;
            heap.root(value)
        })?;
        add_total(heap, &mut total, snapshot(heap, &product)?)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sequence(heap: &Heap, values: Vec<Value>) -> Value {
        Value::Object(heap.list(values).unwrap())
    }
    fn bits(value: Value) -> u64 {
        let Value::Float(value) = value else {
            panic!("expected float")
        };
        value.to_bits()
    }
    fn floats(values: &[f64]) -> Vec<Value> {
        values.iter().copied().map(Value::Float).collect()
    }

    #[test]
    fn fsum_matches_pinned_binary64_ties_cancellation_and_special_errors() {
        let heap = Heap::new();
        for (values, expected) in [
            (vec![], 0_u64),
            (vec![-0.0], 0),
            (vec![0.1; 10], 0x3ff0000000000000),
            (vec![1e16, 1.0, -1e16], 0x3ff0000000000000),
            (vec![1e-16, 1.0, 1e16], 0x4341c37937e08001),
            (vec![f64::from_bits(1); 7], 7),
            (
                vec![f64::from_bits(0x4340000000000000), 1.0, 1.0],
                0x4340000000000001,
            ),
            (
                vec![
                    1.0,
                    f64::from_bits(0x3ca0000000000000),
                    f64::from_bits(0x3c90000000000000),
                ],
                0x3ff0000000000001,
            ),
        ] {
            assert_eq!(
                bits(fsum(&heap, sequence(&heap, floats(&values))).unwrap()),
                expected
            );
        }
        assert!(
            matches!(fsum(&heap,sequence(&heap,floats(&[1e308,1e308,-1e308]))),Err(RuntimeError::OverflowError(message)) if message=="intermediate overflow in fsum")
        );
        assert!(
            matches!(fsum(&heap,sequence(&heap,floats(&[f64::NAN,f64::INFINITY,f64::NEG_INFINITY]))),Err(RuntimeError::ValueError(message)) if message=="-inf + inf in fsum")
        );
        assert_eq!(
            bits(fsum(&heap, sequence(&heap, floats(&[f64::INFINITY, 1.0]))).unwrap()),
            f64::INFINITY.to_bits()
        );
        assert!(
            matches!(fsum(&heap,sequence(&heap,vec![Value::Int(BigInt::from(10).pow(400))])),Err(RuntimeError::OverflowError(message)) if message=="int too large to convert to float")
        );
    }

    #[test]
    fn sumprod_keeps_exact_bigints_compensated_floats_and_native_nonfinite_fallback() {
        let heap = Heap::new();
        assert_eq!(
            sumprod(&heap, sequence(&heap, vec![]), sequence(&heap, vec![])).unwrap(),
            Value::from(0)
        );
        let huge = BigInt::from(10).pow(100);
        assert_eq!(
            sumprod(
                &heap,
                sequence(
                    &heap,
                    vec![Value::Int(huge.clone()), Value::Int(-huge.clone())]
                ),
                sequence(&heap, vec![Value::Int(huge.clone()), Value::Int(huge)])
            )
            .unwrap(),
            Value::from(0)
        );
        assert_eq!(
            bits(
                sumprod(
                    &heap,
                    sequence(&heap, floats(&[0.1; 10])),
                    sequence(&heap, floats(&[1.0; 10]))
                )
                .unwrap()
            ),
            0x3ff0000000000000
        );
        assert_eq!(
            bits(
                sumprod(
                    &heap,
                    sequence(&heap, floats(&[1e100, 1.0, -1e100])),
                    sequence(&heap, floats(&[1.0; 3]))
                )
                .unwrap()
            ),
            0x3ff0000000000000
        );
        let value = sumprod(
            &heap,
            sequence(&heap, floats(&[1e308, 1e308])),
            sequence(&heap, floats(&[1e308, -1e308])),
        )
        .unwrap();
        assert!(matches!(value,Value::Float(value) if value.is_nan()));
        assert!(
            matches!(sumprod(&heap,sequence(&heap,vec![Value::from(1)]),sequence(&heap,vec![Value::from(2),Value::from(3)])),Err(RuntimeError::ValueError(message)) if message=="Inputs are not the same length")
        );
        assert_eq!(
            bits(
                sumprod(
                    &heap,
                    sequence(
                        &heap,
                        vec![Value::Bool(true), Value::from(2), Value::Float(0.5)]
                    ),
                    sequence(
                        &heap,
                        vec![Value::from(3), Value::Bool(false), Value::Float(4.0)]
                    )
                )
                .unwrap()
            ),
            5.0_f64.to_bits()
        );
        // The C-long shortcut uses the target ABI rather than assuming LP64.
        if std::mem::size_of::<libc::c_long>() == 4 {
            assert_eq!(c_long(&Value::from(2147483648_i64)), None);
        } else {
            assert_eq!(c_long(&Value::from(2147483648_i64)), Some(2147483648_i64));
        }
    }

    fn method(heap: &Heap, env: ObjectHandle, code: NativeCode) -> RootGuard {
        let function = heap
            .function(NativeFunction {
                code,
                environment: Some(env),
                metadata: FunctionMetadata {
                    signature: Signature {
                        varargs: Some("args".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })
            .unwrap();
        heap.root(Value::Object(function)).unwrap()
    }
    fn make_class(heap: &Heap, name: &str) -> RootGuard {
        let class = heap
            .type_object(TypeMetadata {
                name: name.into(),
                module: "test".into(),
                bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
            })
            .unwrap();
        heap.root(Value::Object(class)).unwrap()
    }
    fn log(heap: &Heap, state: ObjectHandle, text: &str) -> RuntimeResult<()> {
        let trace = heap.get_attr(state, "trace")?.unwrap().object().unwrap();
        heap.list_append(trace, Value::from(text))?;
        heap.collect()?;
        Ok(())
    }
    fn as_float(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
        log(heap, env.unwrap(), "float")?;
        Ok(Value::Float(0.25))
    }
    fn multiply(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
        let state = env.unwrap();
        log(heap, state, "mul")?;
        let class = heap
            .get_attr(state, "product_class")?
            .unwrap()
            .object()
            .unwrap();
        Ok(Value::Object(heap.instance(class)?))
    }
    fn reflected_add(
        heap: &mut Heap,
        env: Option<ObjectHandle>,
        call: BoundCall,
    ) -> RuntimeResult<Value> {
        log(heap, env.unwrap(), "radd")?;
        assert_eq!(call.varargs[1], Value::from(0));
        Ok(Value::from(42))
    }
    #[test]
    fn reductions_use_real_conversion_and_arithmetic_callbacks_with_gc() {
        let heap = Heap::new();
        let state = heap.module("math_reduction_test").unwrap();
        let _state = heap.root(Value::Object(state)).unwrap();
        let trace = heap.list(vec![]).unwrap();
        heap.set_attr(state, "trace", Value::Object(trace)).unwrap();
        let real = make_class(&heap, "Real");
        let conversion = method(&heap, state, as_float);
        let real_class = real.get().unwrap().object().unwrap();
        heap.set_attr(real_class, "__float__", conversion.get().unwrap())
            .unwrap();
        let item = heap.instance(real_class).unwrap();
        let _item = heap.root(Value::Object(item)).unwrap();
        assert_eq!(
            bits(
                fsum(
                    &heap,
                    sequence(&heap, vec![Value::Object(item), Value::Object(item)])
                )
                .unwrap()
            ),
            0.5_f64.to_bits()
        );
        let product = make_class(&heap, "Product");
        let product_class = product.get().unwrap().object().unwrap();
        heap.set_attr(state, "product_class", Value::Object(product_class))
            .unwrap();
        let radd = method(&heap, state, reflected_add);
        heap.set_attr(product_class, "__radd__", radd.get().unwrap())
            .unwrap();
        let mul = method(&heap, state, multiply);
        heap.set_attr(real_class, "__mul__", mul.get().unwrap())
            .unwrap();
        let result = sumprod(
            &heap,
            sequence(&heap, vec![Value::Object(item), Value::from(2)]),
            sequence(&heap, vec![Value::from(7), Value::from(3)]),
        )
        .unwrap();
        assert_eq!(result, Value::from(48));
        assert_eq!(
            heap.list_items(trace).unwrap(),
            vec![
                Value::from("float"),
                Value::from("float"),
                Value::from("mul"),
                Value::from("radd")
            ]
        );
    }

    #[test]
    fn erfc_handles_extremes_and_documents_target_libm_rounding() {
        let heap = Heap::new();
        for (input, expected) in [
            (0.0_f64, 1.0_f64),
            (-0.0, 1.0),
            (f64::INFINITY, 0.0),
            (f64::NEG_INFINITY, 2.0),
        ] {
            assert_eq!(
                bits(native_math_call(&heap, "erfc", vec![Value::Float(input)]).unwrap()),
                expected.to_bits()
            );
        }
        for (input, expected) in [
            (0.5, 0x3fdeb02147ce245b_u64),
            (1.0, 0x3fc4226162fbddd4),
            (-1.0, 0x3ffd7bb3d3a08446),
            (2.0, 0x3f7328f5ec350e66),
            (8.0, 0x39ec74fc41217dfd),
        ] {
            let result = bits(native_math_call(&heap, "erfc", vec![Value::Float(input)]).unwrap());
            // CP's C libm and pinned Rust libm can differ by a few last bits.
            assert!(result.abs_diff(expected) <= 4);
        }
        assert!(
            matches!(native_math_call(&heap,"erfc",vec![Value::Float(f64::NAN)]).unwrap(),Value::Float(value) if value.is_nan())
        );
    }
}
