//! Direct operations for source calls whose evaluated callable is canonical.
use crate::{Argument, CallArgs, Heap, RuntimeResult, Value, ranges::RangeInfo};
use num_bigint::{BigInt, Sign};

#[derive(Clone, Copy)]
pub enum SourceIntrinsic {
    Len,
    Abs,
    Range,
}

impl SourceIntrinsic {
    pub(crate) const COUNT: usize = 3;
}

impl Heap {
    /// The emitter keeps the evaluated callee and arguments alive through this
    /// call. The fast cases cannot invoke Python or expose a temporary frame.
    pub fn call_source_intrinsic<const N: usize>(
        &mut self,
        intrinsic: SourceIntrinsic,
        callable: Value,
        mut arguments: [Value; N],
    ) -> RuntimeResult<Value> {
        if self.is_source_intrinsic(intrinsic, &callable)? {
            match (intrinsic, arguments.as_mut_slice()) {
                (SourceIntrinsic::Len, [value]) => {
                    let length = match value {
                        Value::Object(handle) => self.exact_sequence_len(*handle)?,
                        Value::Unicode(text) => Some(text.chars().count()),
                        Value::Bytes(bytes) => Some(bytes.len()),
                        _ => None,
                    };
                    if let Some(length) = length {
                        return Ok(Value::Int(length.into()));
                    }
                }
                (SourceIntrinsic::Abs, [Value::Int(value)]) => {
                    let value = std::mem::take(value);
                    return Ok(Value::Int(if value.sign() == Sign::Minus {
                        -value
                    } else {
                        value
                    }));
                }
                (SourceIntrinsic::Abs, [Value::Float(value)]) => {
                    return Ok(Value::Float(value.abs()));
                }
                (SourceIntrinsic::Abs, [Value::Bool(value)]) => {
                    return Ok(Value::from(i64::from(*value)));
                }
                (SourceIntrinsic::Range, values @ [_] | values @ [_, _] | values @ [_, _, _])
                    if values
                        .iter()
                        .all(|value| matches!(value, Value::Int(_) | Value::Bool(_))) =>
                {
                    let number = |value: &mut Value| match value {
                        Value::Int(value) => std::mem::take(value),
                        Value::Bool(value) => BigInt::from(u8::from(*value)),
                        _ => unreachable!("exact integer argument"),
                    };
                    let (start, stop, step) = match values {
                        [stop] => (0.into(), number(stop), 1.into()),
                        [start, stop] => (number(start), number(stop), 1.into()),
                        [start, stop, step] => (number(start), number(stop), number(step)),
                        _ => unreachable!("guarded range arity"),
                    };
                    let range = self.allocate_range(RangeInfo::new(start, stop, step)?)?;
                    return Ok(Value::Object(range));
                }
                _ => {}
            }
        }
        self.call_value(
            callable,
            CallArgs {
                arguments: arguments.into_iter().map(Argument::Positional).collect(),
            },
        )?
        .get()
    }
}
