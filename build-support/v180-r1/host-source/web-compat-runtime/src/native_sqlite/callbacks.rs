//! Runs SQLite callbacks on the currently executing owner-thread heap.
use super::*;
use rusqlite::functions::{Aggregate, Context, FunctionFlags};
use rusqlite::types::Value as SqlValue;
use std::collections::HashMap;

struct Frame {
    heap: Heap,
    aggregate_roots: HashMap<usize, RootGuard>,
    next_aggregate: usize,
}

thread_local! {
    static FRAMES: RefCell<Vec<Frame>> = const { RefCell::new(Vec::new()) };
}

struct Entry;

impl Drop for Entry {
    fn drop(&mut self) {
        FRAMES.with(|frames| {
            let finished = frames.borrow_mut().pop();
            drop(finished);
        });
    }
}

pub(super) fn with_heap<R>(heap: &Heap, operation: impl FnOnce() -> R) -> R {
    FRAMES.with(|frames| {
        frames.borrow_mut().push(Frame {
            heap: heap.clone(),
            aggregate_roots: HashMap::new(),
            next_aggregate: 0,
        })
    });
    let _entry = Entry;
    operation()
}

fn callback<R>(
    description: &'static str,
    operation: impl FnOnce(&mut Heap) -> RuntimeResult<R>,
) -> rusqlite::Result<R> {
    let Some(mut heap) =
        FRAMES.with(|frames| frames.borrow().last().map(|frame| frame.heap.clone()))
    else {
        return Err(callback_error(description));
    };
    match operation(&mut heap) {
        Ok(value) => Ok(value),
        Err(error) => {
            if let RuntimeError::Raised(exception) = error {
                let _ = heap.clear_exception(exception);
            }
            Err(callback_error(description))
        }
    }
}

fn callback_error(description: &str) -> rusqlite::Error {
    rusqlite::Error::UserFunctionError(description.to_owned().into())
}

fn arguments(heap: &mut Heap, ctx: &Context<'_>) -> RuntimeResult<CallArgs> {
    let factory = Value::Object(heap.builtin_type(BuiltinType::Str)?);
    let values = (0..ctx.len())
        .map(|index| {
            values::materialize(heap, ctx.get_raw(index).into(), None, &factory, "argument")
        })
        .collect::<RuntimeResult<Vec<_>>>()?;
    Ok(positional_call(values))
}

fn result(heap: &Heap, value: &Value) -> RuntimeResult<SqlValue> {
    values::sql_value(heap, value)?.ok_or_else(|| {
        RuntimeError::TypeError("SQLite callback returned an unsupported value".into())
    })
}

struct AggregateClass(ObjectHandle);

// rusqlite requires a Send aggregation state. Only the numeric key enters
// SQLite; the non-Send Python-shaped instance stays rooted in its local frame.
impl Aggregate<usize, SqlValue> for AggregateClass {
    fn init(&self, _: &mut Context<'_>) -> rusqlite::Result<usize> {
        callback(
            "user-defined aggregate's '__init__' method raised error",
            |heap| {
                let instance = heap.call_value(Value::Object(self.0), CallArgs::default())?;
                FRAMES.with(|frames| {
                    let mut frames = frames.borrow_mut();
                    let frame = frames.last_mut().expect("active SQLite callback");
                    let key = frame.next_aggregate;
                    frame.next_aggregate = key.checked_add(1).ok_or(RuntimeError::Unsupported(
                        "SQLite aggregate identity exhausted",
                    ))?;
                    frame.aggregate_roots.insert(key, instance);
                    Ok(key)
                })
            },
        )
    }

    fn step(&self, ctx: &mut Context<'_>, accumulator: &mut usize) -> rusqlite::Result<()> {
        callback(
            "user-defined aggregate's 'step' method raised error",
            |heap| {
                let instance = FRAMES.with(|frames| {
                    frames
                        .borrow()
                        .last()
                        .and_then(|frame| frame.aggregate_roots.get(accumulator))
                        .ok_or(RuntimeError::RuntimeError(
                            "missing SQLite aggregate state".into(),
                        ))?
                        .get()
                })?;
                let method = heap.get_attribute(instance, "step")?;
                let arguments = arguments(heap, ctx)?;
                heap.call_value(method.get()?, arguments)?;
                Ok(())
            },
        )
    }

    fn finalize(
        &self,
        _: &mut Context<'_>,
        accumulator: Option<usize>,
    ) -> rusqlite::Result<SqlValue> {
        let Some(accumulator) = accumulator else {
            return Ok(SqlValue::Null);
        };
        callback(
            "user-defined aggregate's 'finalize' method raised error",
            |heap| {
                let instance = FRAMES
                    .with(|frames| {
                        frames
                            .borrow_mut()
                            .last_mut()
                            .and_then(|frame| frame.aggregate_roots.remove(&accumulator))
                    })
                    .ok_or(RuntimeError::RuntimeError(
                        "missing SQLite aggregate state".into(),
                    ))?;
                let method = heap.get_attribute(instance.get()?, "finalize")?;
                let value = heap.call_value(method.get()?, CallArgs::default())?.get()?;
                result(heap, &value)
            },
        )
    }
}

fn register(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    aggregate: bool,
) -> RuntimeResult<Value> {
    use ParameterKind::{KeywordOnly, PositionalOnly};
    let parameter = if aggregate { "aggregate_class" } else { "func" };
    let mut parameters = vec![
        Parameter::required("name", PositionalOnly),
        Parameter::required("narg", PositionalOnly),
        Parameter::required(parameter, PositionalOnly),
    ];
    if !aggregate {
        parameters.push(Parameter::defaulted(
            "deterministic",
            KeywordOnly,
            Value::Bool(false),
        ));
    }
    let call = bind(call, parameters)?;
    let name = values::text(heap, call.get("name").unwrap(), "name")?;
    let count = i32::try_from(values::integer(heap, call.get("narg").unwrap())?)
        .map_err(|_| RuntimeError::OverflowError("narg exceeds C int".into()))?;
    let value = call.get(parameter).unwrap().clone();
    let data = connection::get(heap, receiver(heap, env)?)?;
    let engine = connection::engine(heap, &data)?;
    let key = (name.to_ascii_lowercase(), count);
    if matches!(value, Value::None) {
        engine
            .remove_function(name.as_str(), count)
            .map_err(|err| sqlite_error(heap, err))?;
        connection::discard_callback(&data, &key);
        return Ok(Value::None);
    }
    let handle = value
        .object()
        .ok_or_else(|| RuntimeError::TypeError("parameter must be callable".into()))?;
    if !matches!(
        heap.kind(handle)?,
        ObjectKind::Type
            | ObjectKind::Function
            | ObjectKind::BoundMethod
            | ObjectKind::MethodDescriptor
            | ObjectKind::ClassMethodDescriptor
            | ObjectKind::MethodWrapper
    ) && !heap
        .special_class(&value)?
        .map(|class| heap.lookup_type_attr(class, "__call__"))
        .transpose()?
        .flatten()
        .is_some()
    {
        return Err(RuntimeError::TypeError("parameter must be callable".into()));
    }
    let mut flags = FunctionFlags::SQLITE_UTF8;
    if let Some(deterministic) = call.get("deterministic") {
        if truthy(heap, deterministic)? {
            flags |= FunctionFlags::SQLITE_DETERMINISTIC;
        }
    }
    if aggregate {
        engine
            .create_aggregate_function(name.as_str(), count, flags, AggregateClass(handle))
            .map_err(|err| sqlite_error(heap, err))?;
    } else {
        engine
            .create_scalar_function(name.as_str(), count, flags, move |ctx| {
                callback("user-defined function raised exception", |heap| {
                    let arguments = arguments(heap, ctx)?;
                    let value = heap.call_value(Value::Object(handle), arguments)?.get()?;
                    result(heap, &value)
                })
            })
            .map_err(|err| sqlite_error(heap, err))?;
    }
    connection::remember_callback(&data, key, value);
    Ok(Value::None)
}

pub(super) fn create_function(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    register(heap, env, call, false)
}

pub(super) fn create_aggregate(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    register(heap, env, call, true)
}
