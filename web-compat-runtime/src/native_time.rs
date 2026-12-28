//! Actual native clocks, blocking sleep and OS calendar conversion. Formatting,
//! clock mutation and Python signal handlers remain explicit gates.
use crate::*;
mod calendar;
use num_bigint::BigInt;
use num_traits::ToPrimitive;
use std::{
    sync::OnceLock,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
static MONOTONIC_EPOCH: OnceLock<Instant> = OnceLock::new();

fn wall_nanoseconds() -> BigInt {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(value) => BigInt::from(value.as_nanos()),
        Err(error) => -BigInt::from(error.duration().as_nanos()),
    }
}
fn monotonic_nanoseconds() -> u128 {
    MONOTONIC_EPOCH
        .get_or_init(Instant::now)
        .elapsed()
        .as_nanos()
}
fn seconds(heap: &Heap, value: Value) -> RuntimeResult<f64> {
    let value = if let Some(integer) = heap.native_integer(&value)? {
        Value::Int(integer)
    } else {
        value
    };
    let value = match value {
        value @ Value::Float(_) | value @ Value::Int(_) | value @ Value::Bool(_) => value,
        value => match invoke_special(heap, &value, "__index__", &[])? {
            Some(index) => match index.get()? {
                value @ Value::Int(_) => value,
                Value::Bool(_) => {
                    return Err(RuntimeError::Unsupported(
                        "deprecated bool return from __index__",
                    ));
                }
                other => {
                    return Err(RuntimeError::TypeError(format!(
                        "__index__ returned non-int (type {})",
                        heap.type_metadata(heap.type_of(&other)?)?.name
                    )));
                }
            },
            None => {
                return Err(RuntimeError::TypeError(format!(
                    "'{}' object cannot be interpreted as an integer or float",
                    heap.type_metadata(heap.type_of(&value)?)?.name
                )));
            }
        },
    };
    match value {
        Value::Float(value) => {
            if value.is_nan() {
                return Err(RuntimeError::ValueError(
                    "Invalid value NaN (not a number)".into(),
                ));
            }
            if !value.is_finite() || value.abs() >= 9223372036.854776 {
                return Err(RuntimeError::OverflowError(
                    "timestamp out of range for C PyTime_t".into(),
                ));
            }
            Ok(value)
        }
        Value::Int(value) => {
            let nanos = &value * BigInt::from(1_000_000_000i64);
            if nanos.to_i64().is_none() {
                return Err(RuntimeError::OverflowError(
                    "timestamp out of range for C PyTime_t".into(),
                ));
            }
            Ok(value.to_f64().expect("bounded integer converts to float"))
        }
        Value::Bool(value) => Ok(u8::from(value) as f64),
        _ => unreachable!(),
    }
}
pub fn native_time_call(heap: &Heap, name: &str, call: BoundCall) -> RuntimeResult<Value> {
    if matches!(name,"gmtime"|"localtime") { return calendar::call(heap,name,call); }
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "time.{name}() takes no keyword arguments"
        )));
    }
    let count = usize::from(name == "sleep");
    if call.varargs.len() != count {
        return Err(RuntimeError::TypeError(if name == "sleep" {
            format!(
                "time.sleep() takes exactly one argument ({} given)",
                call.varargs.len()
            )
        } else {
            format!(
                "time.{name}() takes no arguments ({} given)",
                call.varargs.len()
            )
        }));
    }
    let _roots = call
        .varargs
        .iter()
        .map(|v| heap.root(v.clone()))
        .collect::<RuntimeResult<Vec<_>>>()?;
    match name {
        "time_ns" => Ok(Value::Int(wall_nanoseconds())),
        "time" => Ok(Value::Float(
            wall_nanoseconds()
                .to_f64()
                .expect("native system clock is finite")
                / 1e9,
        )),
        "monotonic_ns" | "perf_counter_ns" => Ok(Value::Int(monotonic_nanoseconds().into())),
        "monotonic" | "perf_counter" => Ok(Value::Float(monotonic_nanoseconds() as f64 / 1e9)),
        "sleep" => {
            let value = seconds(heap, call.varargs[0].clone())?;
            if value < 0.0 {
                return Err(RuntimeError::ValueError(
                    "sleep length must be non-negative".into(),
                ));
            }
            if value == 0.0 {
                std::thread::yield_now();
            } else {
                std::thread::sleep(Duration::from_nanos((value * 1e9).ceil() as u64));
            }
            Ok(Value::None)
        }
        _ => Err(RuntimeError::Unsupported(
            "this time function requires a native calendar/clock adapter",
        )),
    }
}
macro_rules! callbacks{($($name:ident),*)=>{$(fn $name(heap:&mut Heap,_:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{native_time_call(heap,stringify!($name),call)})*};}
callbacks!(
    time,
    time_ns,
    monotonic,
    monotonic_ns,
    perf_counter,
    perf_counter_ns,
    sleep,
    gmtime,
    localtime
);
pub fn initialize_time(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment
        .ok_or_else(|| RuntimeError::TypeError("time initializer requires a module".into()))?;
    for (name, code) in [
        ("time", time as NativeCode),
        ("time_ns", time_ns),
        ("monotonic", monotonic),
        ("monotonic_ns", monotonic_ns),
        ("perf_counter", perf_counter),
        ("perf_counter_ns", perf_counter_ns),
        ("sleep", sleep),
        ("gmtime", gmtime),
        ("localtime", localtime),
    ] {
        let function = heap.builtin_function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: name.into(),
                module: "time".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        heap.bind_builtin_receiver(function, Value::Object(module))?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    heap.set_attr(module,"struct_time",Value::Object(heap.builtin_type(BuiltinType::TimeStruct)?))?;
    Ok(Value::None)
}
pub(crate) fn time_definition() -> crate::modules::RegisteredModule {
    crate::modules::RegisteredModule::Native {
        spec: ModuleSpec {
            name: "time".into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize_time,
        provenance: ModuleProvenance::default(),
    }
}
