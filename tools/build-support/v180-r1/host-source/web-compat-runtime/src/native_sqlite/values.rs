use super::*;
use num_traits::ToPrimitive;
use rusqlite::types::{Value as SqlValue, ValueRef};

pub(super) fn text(heap: &Heap, value: &Value, argument: &str) -> RuntimeResult<String> {
    heap.native_unicode(value)?
        .map(|value| value.to_string())
        .ok_or_else(|| RuntimeError::TypeError(format!("{argument} must be str")))
}

pub(super) fn integer(heap: &Heap, value: &Value) -> RuntimeResult<i64> {
    let Value::Int(number) = native_operator_index(heap, value)? else {
        unreachable!("index returns an integer")
    };
    number.to_i64().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to SQLite INTEGER".into())
    })
}

fn registry(heap: &mut Heap, name: &str) -> RuntimeResult<ObjectHandle> {
    let module = heap.import_module(MODULE)?.get()?;
    let dictionary = heap.get_attribute(module, name)?.get()?;
    dictionary
        .object()
        .ok_or_else(|| RuntimeError::TypeError(format!("sqlite3.{name} must be a dictionary")))
}

pub(super) fn register_adapter(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let call = bind(
        call,
        vec![
            Parameter::required("type", ParameterKind::PositionalOnly),
            Parameter::required("adapter", ParameterKind::PositionalOnly),
        ],
    )?;
    let protocol = Value::Object(native_class(heap, "sqlite3.PrepareProtocol")?);
    let key = tuple_key(heap, call.get("type").unwrap().clone(), protocol)?;
    let adapters = registry(heap, "adapters")?;
    heap.dict_set(adapters, key, call.get("adapter").unwrap().clone())?;
    Ok(Value::None)
}

pub(super) fn register_converter(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let call = bind(
        call,
        vec![
            Parameter::required("typename", ParameterKind::PositionalOnly),
            Parameter::required("converter", ParameterKind::PositionalOnly),
        ],
    )?;
    let name = text(heap, call.get("typename").unwrap(), "typename")?.to_uppercase();
    let converters = registry(heap, "converters")?;
    heap.dict_set(
        converters,
        Value::from(name),
        call.get("converter").unwrap().clone(),
    )?;
    Ok(Value::None)
}

pub(super) fn converter(heap: &mut Heap, name: &str) -> RuntimeResult<Option<Value>> {
    let converters = registry(heap, "converters")?;
    heap.dict_get(converters, &Value::from(name.to_uppercase()))
}

fn tuple_key(heap: &Heap, value: Value, protocol: Value) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.tuple(vec![value, protocol])?))
}

fn optional_attribute(heap: &mut Heap, object: Value, name: &str) -> RuntimeResult<Option<Value>> {
    if object.object().is_none() {
        // Exact primitives have no instance dictionary. Their class lookup
        // can establish absence without the broader primitive dispatch gate.
        let class = heap.type_of(&object)?;
        return match heap.lookup_type_attr(class, name)? {
            Some(descriptor) => Ok(Some(
                heap.descriptor_get(descriptor, Some(object), class)?
                    .get()?,
            )),
            None => Ok(None),
        };
    }
    match heap.get_attribute(object, name) {
        Ok(value) => Ok(Some(value.get()?)),
        Err(error) if heap.import_attribute_missing(&error)? => Ok(None),
        Err(error) => Err(error),
    }
}

fn adapt(heap: &mut Heap, object: &Value, protocol: Value) -> RuntimeResult<Option<Value>> {
    let key = tuple_key(heap, Value::Object(heap.type_of(object)?), protocol.clone())?;
    let adapters = registry(heap, "adapters")?;
    if let Some(adapter) = heap.dict_get(adapters, &key)? {
        return Ok(Some(
            heap.call_value(adapter, positional_call([object.clone()]))?
                .get()?,
        ));
    }
    if let Some(method) = optional_attribute(heap, protocol.clone(), "__adapt__")? {
        let adapted = heap
            .call_value(method, positional_call([object.clone()]))?
            .get()?;
        if !matches!(adapted, Value::None) {
            return Ok(Some(adapted));
        }
    }
    if let Some(method) = optional_attribute(heap, object.clone(), "__conform__")? {
        let adapted = heap
            .call_value(method, positional_call([protocol]))?
            .get()?;
        if !matches!(adapted, Value::None) {
            return Ok(Some(adapted));
        }
    }
    Ok(None)
}

pub(super) fn adapt_function(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let alternative_supplied = call.varargs.len() == 3;
    let call = bind(
        call,
        vec![
            Parameter::required("obj", ParameterKind::PositionalOnly),
            Parameter::defaulted(
                "proto",
                ParameterKind::PositionalOnly,
                Value::Object(native_class(heap, "sqlite3.PrepareProtocol")?),
            ),
            Parameter::defaulted("alt", ParameterKind::PositionalOnly, Value::None),
        ],
    )?;
    if let Some(value) = adapt(
        heap,
        call.get("obj").unwrap(),
        call.get("proto").unwrap().clone(),
    )? {
        Ok(value)
    } else if alternative_supplied {
        Ok(call.get("alt").unwrap().clone())
    } else {
        Err(error(heap, "sqlite3.ProgrammingError", "can't adapt")?)
    }
}

pub(super) fn sql_value(heap: &Heap, value: &Value) -> RuntimeResult<Option<SqlValue>> {
    let converted = match value {
        Value::None => SqlValue::Null,
        Value::Float(value) => SqlValue::Real(*value),
        Value::Bytes(bytes) => SqlValue::Blob(bytes.to_vec()),
        value => {
            if let Some(integer) = heap.native_integer(value)? {
                let integer = integer.to_i64().ok_or_else(|| {
                    RuntimeError::OverflowError(
                        "Python int too large to convert to SQLite INTEGER".into(),
                    )
                })?;
                return Ok(Some(SqlValue::Integer(integer)));
            }
            if let Some(text) = heap.native_unicode(value)? {
                return Ok(Some(SqlValue::Text(text.to_string())));
            }
            let Some(handle) = value.object() else {
                return Ok(None);
            };
            match heap.kind(handle)? {
                ObjectKind::ByteArray => {
                    SqlValue::Blob(heap.bytearray_data(handle, |bytes| bytes.to_vec())?)
                }
                ObjectKind::MemoryView => SqlValue::Blob(heap.memory_view(handle)?.bytes(heap)?),
                _ => return Ok(None),
            }
        }
    };
    Ok(Some(converted))
}

pub(super) fn bind_parameters(
    heap: &mut Heap,
    statement: &mut rusqlite::Statement<'_>,
    source: Option<&Value>,
) -> RuntimeResult<()> {
    let count = statement.parameter_count();
    let mapping = if let Some(handle) = source.and_then(Value::object) {
        heap.kind(handle)? == ObjectKind::Dict
    } else {
        false
    };
    if !mapping {
        let received = match source {
            None => 0,
            Some(value) => match length(heap, value) {
                Ok(len) => len,
                Err(err) if heap.error_matches(&err, BuiltinType::TypeError)? => {
                    if let RuntimeError::Raised(exception) = err {
                        heap.clear_exception(exception)?;
                    }
                    return Err(error(
                        heap,
                        "sqlite3.ProgrammingError",
                        "parameters are of unsupported type",
                    )?);
                }
                Err(err) => return Err(err),
            },
        };
        if count != received {
            return Err(error(
                heap,
                "sqlite3.ProgrammingError",
                format!(
                    "Incorrect number of bindings supplied. The current statement uses {count}, and there are {received} supplied."
                ),
            )?);
        }
    }
    let protocol = Value::Object(native_class(heap, "sqlite3.PrepareProtocol")?);
    for index in 1..=count {
        let name = statement.parameter_name(index);
        let value = if mapping {
            let Some(name) = name else {
                return Err(error(
                    heap,
                    "sqlite3.ProgrammingError",
                    format!(
                        "Binding {index} has no name, but you supplied a dictionary (which has only names)."
                    ),
                )?);
            };
            let key = &name[1..];
            match get_item(heap, source.unwrap().clone(), Value::from(key)) {
                Ok(value) => value,
                Err(err) if heap.error_matches(&err, BuiltinType::KeyError)? => {
                    if let RuntimeError::Raised(exception) = err {
                        heap.clear_exception(exception)?;
                    }
                    return Err(error(
                        heap,
                        "sqlite3.ProgrammingError",
                        format!("You did not supply a value for binding parameter :{key}."),
                    )?);
                }
                Err(err) => return Err(err),
            }
        } else {
            if let Some(name) = name.filter(|name| !name.starts_with('?')) {
                return Err(error(
                    heap,
                    "sqlite3.ProgrammingError",
                    format!(
                        "Binding {index} ('{name}') is a named parameter, but you supplied a sequence which requires nameless (qmark) placeholders."
                    ),
                )?);
            }
            get_item(
                heap,
                source.unwrap().clone(),
                Value::Int((index - 1).into()),
            )?
        };
        let value = adapt(heap, &value, protocol.clone())?.unwrap_or(value);
        let converted = sql_value(heap, &value)?.ok_or_else(|| {
            let name = heap
                .type_of(&value)
                .and_then(|class| heap.type_metadata(class))
                .map(|metadata| metadata.name);
            name.and_then(|name| {
                error(
                    heap,
                    "sqlite3.ProgrammingError",
                    format!("Error binding parameter {index}: type '{name}' is not supported"),
                )
            })
            .unwrap_or_else(|err| err)
        })?;
        statement
            .raw_bind_parameter(index, converted)
            .map_err(|err| sqlite_error(heap, err))?;
    }
    Ok(())
}

#[derive(Debug)]
pub(super) enum Cell {
    Null,
    Integer(i64),
    Real(f64),
    Text(Vec<u8>),
    Blob(Vec<u8>),
}

impl From<ValueRef<'_>> for Cell {
    fn from(value: ValueRef<'_>) -> Self {
        match value {
            ValueRef::Null => Self::Null,
            ValueRef::Integer(value) => Self::Integer(value),
            ValueRef::Real(value) => Self::Real(value),
            ValueRef::Text(value) => Self::Text(value.to_vec()),
            ValueRef::Blob(value) => Self::Blob(value.to_vec()),
        }
    }
}

fn conversion_bytes(value: Cell) -> Option<Vec<u8>> {
    match value {
        Cell::Null => None,
        Cell::Integer(value) => Some(value.to_string().into_bytes()),
        Cell::Real(value) => Some(format_float(value).into_bytes()),
        Cell::Text(bytes) | Cell::Blob(bytes) if !bytes.is_empty() => Some(bytes),
        Cell::Text(_) | Cell::Blob(_) => None,
    }
}

pub(super) fn materialize(
    heap: &mut Heap,
    cell: Cell,
    converter: Option<&Value>,
    text_factory: &Value,
    name: &str,
) -> RuntimeResult<Value> {
    if let Some(converter) = converter {
        if let Some(bytes) = conversion_bytes(cell) {
            return heap
                .call_value(converter.clone(), positional_call([Value::from(bytes)]))?
                .get();
        }
        return Ok(Value::None);
    }
    match cell {
        Cell::Null => Ok(Value::None),
        Cell::Integer(value) => Ok(Value::from(value)),
        Cell::Real(value) => Ok(Value::Float(value)),
        Cell::Blob(bytes) => Ok(Value::from(bytes)),
        Cell::Text(bytes)
            if text_factory.object() == Some(heap.builtin_type(BuiltinType::Str)?) =>
        {
            match String::from_utf8(bytes) {
                Ok(string) => Ok(Value::from(string)),
                Err(err) => Err(error(
                    heap,
                    "sqlite3.OperationalError",
                    format!(
                        "Could not decode to UTF-8 column '{name}' with text '{}'",
                        String::from_utf8_lossy(err.as_bytes())
                    ),
                )?),
            }
        }
        Cell::Text(bytes)
            if text_factory.object() == Some(heap.builtin_type(BuiltinType::Bytes)?) =>
        {
            Ok(Value::from(bytes))
        }
        Cell::Text(bytes) => heap
            .call_value(text_factory.clone(), positional_call([Value::from(bytes)]))?
            .get(),
    }
}
