//! Native sum with exact integer reduction and a compensated float total.
use crate::*;
use num_traits::ToPrimitive;

struct FloatTotal {
    high: f64,
    correction: f64,
}

impl FloatTotal {
    fn add(&mut self, next: f64) {
        let high = self.high + next;
        self.correction += if self.high.abs() >= next.abs() {
            (self.high - high) + next
        } else {
            (next - high) + self.high
        };
        self.high = high;
    }

    fn value(self) -> Value {
        let total = if self.correction != 0.0 && self.correction.is_finite() {
            self.high + self.correction
        } else {
            self.high
        };
        Value::Float(total)
    }
}

pub(crate) fn builtin_sum(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let Some(iterable) = call.varargs.first() else {
        return Err(RuntimeError::TypeError(
            "sum() takes at least 1 positional argument (0 given)".into(),
        ));
    };
    let count = call.varargs.len() + call.varkw.len();
    if count > 2 {
        return Err(RuntimeError::TypeError(format!(
            "sum() takes at most 2 arguments ({count} given)"
        )));
    }
    let start = match call.varkw.first() {
        Some((name, value)) if name == "start" => Some(value),
        Some((name, _)) => {
            return Err(RuntimeError::TypeError(format!(
                "sum() got an unexpected keyword argument '{name}'"
            )));
        }
        None => call.varargs.get(1),
    }
    .cloned()
    .unwrap_or_else(|| Value::from(0));

    let iterator_root = get_iterator(heap, iterable.clone())?;
    let iterator = iterator_root.get()?;
    let invalid = match &start {
        Value::Unicode(_) => Some("strings [use ''.join(seq) instead]"),
        Value::Bytes(_) => Some("bytes [use b''.join(seq) instead]"),
        Value::Object(handle) if heap.kind(*handle)? == ObjectKind::ByteArray => {
            Some("bytearray [use b''.join(seq) instead]")
        }
        _ => None,
    };
    if let Some(kind) = invalid {
        return Err(RuntimeError::TypeError(format!("sum() can't sum {kind}")));
    }

    let mut result = match start {
        Value::Int(mut total) => loop {
            let Some(item) = iterator_next(heap, &iterator)? else {
                return Ok(Value::Int(total));
            };
            match item.get()? {
                Value::Int(number) => total += number,
                Value::Bool(number) => total += u8::from(number),
                other => {
                    break binary_operation(heap, Value::Int(total), other, BinaryOperator::Add)?;
                }
            }
        },
        other => other,
    };

    if let Value::Float(high) = result {
        let mut total = FloatTotal {
            high,
            correction: 0.0,
        };
        result = loop {
            let Some(item) = iterator_next(heap, &iterator)? else {
                return Ok(total.value());
            };
            let number = match item.get()? {
                Value::Float(number) => number,
                Value::Bool(number) => f64::from(u8::from(number)),
                Value::Int(number) => number
                    .to_f64()
                    .filter(|value| value.is_finite())
                    .ok_or_else(|| {
                        RuntimeError::OverflowError("int too large to convert to float".into())
                    })?,
                other => break binary_operation(heap, total.value(), other, BinaryOperator::Add)?,
            };
            total.add(number);
        };
    }

    let mut result = heap.root(result)?;
    while let Some(item) = iterator_next(heap, &iterator)? {
        result = heap.root(binary_operation(
            heap,
            result.get()?,
            item.get()?,
            BinaryOperator::Add,
        )?)?;
    }
    result.get()
}
