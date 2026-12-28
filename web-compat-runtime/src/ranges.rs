//! Native arbitrary-precision arithmetic ranges; no Python interpreter.
use crate::*;
use num_bigint::BigInt;
use num_traits::{One, Signed, ToPrimitive, Zero};

#[derive(Clone, Debug)]
pub(crate) struct RangeInfo {
    pub start: BigInt,
    pub stop: BigInt,
    pub step: BigInt,
    pub length: BigInt,
}
#[derive(Clone, Debug)]
pub(crate) struct RangeIteratorInfo {
    pub next: BigInt,
    pub step: BigInt,
    pub remaining: BigInt,
    pub long: bool,
}
impl RangeInfo {
    pub(crate) fn new(start: BigInt, stop: BigInt, step: BigInt) -> RuntimeResult<Self> {
        if step.is_zero() {
            return Err(RuntimeError::ValueError(
                "range() arg 3 must not be zero".into(),
            ));
        }
        let length = if step.is_positive() && stop > start {
            (&stop - &start - 1) / &step + 1
        } else if step.is_negative() && start > stop {
            (&start - &stop - 1) / (-&step) + 1
        } else {
            BigInt::zero()
        };
        Ok(Self {
            start,
            stop,
            step,
            length,
        })
    }
    fn item(&self, mut index: BigInt) -> RuntimeResult<Value> {
        if index.is_negative() {
            index += &self.length;
        }
        if index.is_negative() || index >= self.length {
            return Err(RuntimeError::IndexError(
                "range object index out of range".into(),
            ));
        }
        Ok(Value::Int(&self.start + index * &self.step))
    }
    fn text(&self) -> String {
        if self.step.is_one() {
            format!("range({}, {})", self.start, self.stop)
        } else {
            format!("range({}, {}, {})", self.start, self.stop, self.step)
        }
    }
}
fn integer(heap: &Heap, value: Value) -> RuntimeResult<BigInt> {
    match value {
        Value::Int(n) => Ok(n),
        Value::Bool(b) => Ok(BigInt::from(u8::from(b))),
        value => {
            if let Some(index) = invoke_special(heap, &value, "__index__", &[])? {
                return match index.get()? {
                    Value::Int(n) => Ok(n),
                    Value::Bool(_) => Err(RuntimeError::Unsupported(
                        "deprecated bool return from __index__",
                    )),
                    other => Err(RuntimeError::TypeError(format!(
                        "__index__ returned non-int (type {})",
                        heap.type_metadata(heap.type_of(&other)?)?.name
                    ))),
                };
            }
            Err(RuntimeError::TypeError(format!(
                "'{}' object cannot be interpreted as an integer",
                heap.type_metadata(heap.type_of(&value)?)?.name
            )))
        }
    }
}
fn receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected range receiver".into()))
}
fn exact(call: &BoundCall, n: usize) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "range method takes no keyword arguments".into(),
        ));
    }
    if call.varargs.len() != n {
        return Err(RuntimeError::TypeError(format!(
            "expected {n} arguments, got {}",
            call.varargs.len()
        )));
    }
    Ok(())
}
impl Heap {
    pub(crate) fn construct_range(&self, arguments: CallArgs) -> RuntimeResult<RootGuard> {
        let mut values = Vec::new();
        for argument in arguments.arguments {
            match argument {
                Argument::Positional(value) => values.push(value),
                _ => {
                    return Err(RuntimeError::TypeError(
                        "range() takes no keyword arguments".into(),
                    ));
                }
            }
        }
        if values.is_empty() {
            return Err(RuntimeError::TypeError(
                "range expected at least 1 argument, got 0".into(),
            ));
        }
        if values.len() > 3 {
            return Err(RuntimeError::TypeError(format!(
                "range expected at most 3 arguments, got {}",
                values.len()
            )));
        }
        let roots = values
            .iter()
            .map(|v| self.root(v.clone()))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let mut numbers = Vec::new();
        for value in values {
            numbers.push(integer(self, value)?);
        }
        let (start, stop, step) = match numbers.len() {
            1 => (BigInt::zero(), numbers[0].clone(), BigInt::one()),
            2 => (numbers[0].clone(), numbers[1].clone(), BigInt::one()),
            _ => (numbers[0].clone(), numbers[1].clone(), numbers[2].clone()),
        };
        let result = self.root(Value::Object(
            self.allocate_range(RangeInfo::new(start, stop, step)?)?,
        ));
        drop(roots);
        result
    }
    pub(crate) fn initialize_range_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        let methods: &[(&str, NativeCode)] = match kind {
            BuiltinType::Range => &[
                ("__iter__", iter),
                ("__reversed__", reversed),
                ("__len__", length),
                ("__bool__", boolean),
                ("__getitem__", getitem),
                ("__contains__", contains),
                ("__repr__", repr),
                ("__str__", repr),
                ("__eq__", equal),
                ("__ne__", unequal),
                ("count", count),
                ("index", index),
            ],
            BuiltinType::RangeIterator | BuiltinType::LongRangeIterator => &[
                ("__iter__", identity),
                ("__next__", next),
                ("__length_hint__", hint),
            ],
            _ => return Ok(()),
        };
        for (name, callback) in methods {
            let descriptor = self.method_descriptor(class, name, None, *callback)?;
            self.set_attr(class, *name, Value::Object(descriptor))?;
        }
        Ok(())
    }
    pub(crate) fn range_attribute(
        &mut self,
        h: ObjectHandle,
        name: &str,
    ) -> RuntimeResult<RootGuard> {
        let class = self.type_of(&Value::Object(h))?;
        if name == "__class__" {
            return self.root(Value::Object(class));
        }
        if self.kind(h)? == ObjectKind::Range {
            let info = self.range_info(h)?;
            let field = match name {
                "start" => Some(info.start),
                "stop" => Some(info.stop),
                "step" => Some(info.step),
                _ => None,
            };
            if let Some(value) = field {
                return self.root(Value::Int(value));
            }
        }
        if let Some(attribute) = self.lookup_type_attr(class, name)? {
            return self.descriptor_get(attribute, Some(Value::Object(h)), class);
        }
        Err(RuntimeError::AttributeMissing {
            object: h,
            name: name.into(),
        })
    }
    pub(crate) fn readonly_range(&self, h: ObjectHandle, name: &str) -> RuntimeResult<()> {
        let known = self.kind(h)? == ObjectKind::Range && ["start", "stop", "step"].contains(&name);
        let message = if known {
            "readonly attribute".into()
        } else {
            format!(
                "'{}' object has no attribute '{name}'",
                self.type_metadata(self.type_of(&Value::Object(h))?)?.name
            )
        };
        let e = self.builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from(message)],
            None,
        )?;
        Err(self.raise(e)?)
    }
    pub(crate) fn range_slice(
        &self,
        h: ObjectHandle,
        start: Option<Value>,
        stop: Option<Value>,
        step: Option<Value>,
    ) -> RuntimeResult<Value> {
        let info = self.range_info(h)?;
        let step = match step {
            None | Some(Value::None) => BigInt::one(),
            Some(v) => integer(self, v)?,
        };
        if step.is_zero() {
            return Err(RuntimeError::ValueError("slice step cannot be zero".into()));
        }
        let start = match start {
            None | Some(Value::None) => None,
            Some(v) => Some(integer(self, v)?),
        };
        let stop = match stop {
            None | Some(Value::None) => None,
            Some(v) => Some(integer(self, v)?),
        };
        let positive = step.is_positive();
        let lower = if positive {
            BigInt::zero()
        } else {
            BigInt::from(-1)
        };
        let upper = if positive {
            info.length.clone()
        } else {
            &info.length - 1
        };
        let bound = |value: Option<BigInt>, default: BigInt| match value {
            Some(mut value) => {
                if value.is_negative() {
                    value += &info.length;
                }
                value.max(lower.clone()).min(upper.clone())
            }
            None => default,
        };
        let start = bound(
            start,
            if positive {
                BigInt::zero()
            } else {
                &info.length - 1
            },
        );
        let stop = bound(
            stop,
            if positive {
                info.length.clone()
            } else {
                BigInt::from(-1)
            },
        );
        Ok(Value::Object(self.allocate_range(RangeInfo::new(
            &info.start + start * &info.step,
            &info.start + stop * &info.step,
            &info.step * step,
        )?)?))
    }
    fn range_search(&self, h: ObjectHandle, value: Value) -> RuntimeResult<Option<BigInt>> {
        let _value = self.root(value.clone())?;
        let info = self.range_info(h)?;
        let numeric = match &value {
            Value::Int(n) => Some(n.clone()),
            Value::Bool(b) => Some(BigInt::from(u8::from(*b))),
            _ => None,
        };
        if let Some(n) = numeric {
            let delta = n - &info.start;
            if (&delta % &info.step).is_zero() {
                let index = delta / &info.step;
                if index >= BigInt::zero() && index < info.length {
                    return Ok(Some(index));
                }
            }
            return Ok(None);
        }
        let mut index = BigInt::zero();
        while index < info.length {
            if truthy(
                self,
                &compare_values(
                    self,
                    Value::Int(&info.start + &index * &info.step),
                    value.clone(),
                    Comparison::Equal,
                )?,
            )? {
                return Ok(Some(index));
            }
            index += 1;
        }
        Ok(None)
    }
}
fn identity(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    Ok(Value::Object(receiver(heap, env)?))
}
fn next(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    let h = receiver(heap, env)?;
    match heap.range_iterator_next(h)? {
        Some(n) => Ok(Value::Int(n)),
        None => {
            let e = heap.builtin_exception(BuiltinType::StopIteration, vec![], None)?;
            Err(heap.raise(e)?)
        }
    }
}
fn hint(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    Ok(Value::Int(
        heap.range_iterator_info(receiver(heap, env)?)?.remaining,
    ))
}
fn iter(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    heap.new_range_iterator(receiver(heap, env)?, false)
}
fn reversed(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    heap.new_range_iterator(receiver(heap, env)?, true)
}
fn length(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    let n = heap.range_info(receiver(heap, env)?)?.length;
    if n.to_isize().is_none() {
        return Err(RuntimeError::OverflowError(
            "Python int too large to convert to C ssize_t".into(),
        ));
    }
    Ok(Value::Int(n))
}
fn boolean(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    Ok(Value::Bool(
        !heap.range_info(receiver(heap, env)?)?.length.is_zero(),
    ))
}
fn repr(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    Ok(Value::from(heap.range_info(receiver(heap, env)?)?.text()))
}
fn getitem(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 1)?;
    let info = heap.range_info(receiver(heap, env)?)?;
    let value = call.varargs[0].clone();
    if !matches!(value, Value::Int(_) | Value::Bool(_)) {
        let has_index = match heap.special_class(&value)? {
            Some(class) => heap.lookup_type_attr(class, "__index__")?.is_some(),
            None => false,
        };
        if !has_index {
            return Err(RuntimeError::TypeError(format!(
                "range indices must be integers or slices, not {}",
                heap.type_metadata(heap.type_of(&value)?)?.name
            )));
        }
    }
    info.item(integer(heap, value)?)
}
fn equal(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 1)?;
    let a = heap.range_info(receiver(heap, env)?)?;
    let Some(h) = call.varargs[0].object() else {
        return Ok(Value::NotImplemented);
    };
    if heap.kind(h)? != ObjectKind::Range {
        return Ok(Value::NotImplemented);
    }
    let b = heap.range_info(h)?;
    Ok(Value::Bool(
        a.length == b.length
            && (a.length.is_zero()
                || (a.start == b.start && (a.length.is_one() || a.step == b.step))),
    ))
}
fn unequal(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    match equal(heap, env, call)? {
        Value::Bool(b) => Ok(Value::Bool(!b)),
        value => Ok(value),
    }
}
fn contains(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 1)?;
    Ok(Value::Bool(
        heap.range_search(receiver(heap, env)?, call.varargs[0].clone())?
            .is_some(),
    ))
}
fn count(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 1)?;
    let h = receiver(heap, env)?;
    let value = call.varargs[0].clone();
    if matches!(value, Value::Int(_) | Value::Bool(_)) {
        return Ok(Value::from(i64::from(
            heap.range_search(h, value)?.is_some(),
        )));
    }
    let _value = heap.root(value.clone())?;
    let info = heap.range_info(h)?;
    let mut index = BigInt::zero();
    let mut total = BigInt::zero();
    while index < info.length {
        if truthy(
            heap,
            &compare_values(
                heap,
                Value::Int(&info.start + &index * &info.step),
                value.clone(),
                Comparison::Equal,
            )?,
        )? {
            total += 1;
        }
        index += 1;
    }
    Ok(Value::Int(total))
}
fn index(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 1)?;
    match heap.range_search(receiver(heap, env)?, call.varargs[0].clone())? {
        Some(n) => Ok(Value::Int(n)),
        None => Err(RuntimeError::ValueError(
            if matches!(call.varargs[0], Value::Int(_) | Value::Bool(_)) {
                "range.index(x): x not in range"
            } else {
                "sequence.index(x): x not in sequence"
            }
            .into(),
        )),
    }
}
