use super::{parse_arguments, reject_options};
use crate::*;
use pyrustc_web_compat_core::{bigint_json, json_integer};
use serde_json::{Map, Value as Json};
use std::collections::HashSet;

/// JSON projection preserves numeric precision. Validation and serialization
/// have distinct input domains because a Python tuple is not a strict list.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Projection {
    Validation,
    Serialization,
}

/// The primitive CoreSchema compiler consumes only known schema edges.
/// Metadata in default values and fields named metadata are ordinary data.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SchemaPosition {
    Data,
    Node,
    Fields,
}

fn schema_child(key: &str) -> SchemaPosition {
    match key {
        "schema" | "items_schema" | "serialization" | "return_schema" => SchemaPosition::Node,
        "fields" => SchemaPosition::Fields,
        _ => SchemaPosition::Data,
    }
}

pub(super) fn project(heap: &Heap, value: &Value, mode: Projection) -> RuntimeResult<Json> {
    project_inner(
        heap, value, mode, SchemaPosition::Data, &mut HashSet::new(), 0,
    )
}

pub(super) fn project_serialized_field(heap: &Heap, value: &Value) -> RuntimeResult<Json> {
    // One level belongs to the model dictionary the direct JSON path omits.
    project_inner(heap, value, Projection::Serialization, SchemaPosition::Data, &mut HashSet::new(), 1)
}

pub(super) fn project_schema_option(heap: &Heap, key: &str, value: &Value) -> RuntimeResult<Json> {
    project_inner(
        heap, value, Projection::Validation, schema_child(key), &mut HashSet::new(), 0,
    )
}

fn project_inner(
    heap: &Heap,
    value: &Value,
    mode: Projection,
    schema: SchemaPosition,
    ancestors: &mut HashSet<ObjectHandle>,
    depth: usize,
) -> RuntimeResult<Json> {
    heap.record_request_profile(|m| m.compat_to_json += 1);
    if depth > 128 {
        return Err(RuntimeError::Unsupported(
            "pydantic-core JSON projection depth exceeds 128",
        ));
    }
    match value {
        Value::None => Ok(Json::Null),
        Value::Bool(value) => Ok(Json::Bool(*value)),
        Value::Int(value) => Ok(bigint_json(value)),
        Value::Unicode(value) => Ok(Json::String(value.to_string())),
        Value::Float(value) => match serde_json::Number::from_f64(*value) {
            Some(number) => Ok(Json::Number(number)),
            None if mode == Projection::Serialization => Ok(Json::Null),
            None => Err(RuntimeError::Unsupported(
                "pydantic-core nonfinite Python input projection",
            )),
        },
        Value::Bytes(value) if mode == Projection::Serialization => {
            let text = std::str::from_utf8(value).map_err(|_| {
                RuntimeError::ValueError("JSON serialization requires UTF-8 bytes".into())
            })?;
            Ok(Json::String(text.into()))
        }
        Value::Object(object) => {
            if !ancestors.insert(*object) {
                return Err(RuntimeError::ValueError(
                    "Circular reference detected (id repeated)".into(),
                ));
            }
            let kind = heap.kind(*object)?;
            let result = match kind {
                ObjectKind::List | ObjectKind::Tuple
                    if kind == ObjectKind::List || mode == Projection::Serialization =>
                {
                    let items = if kind == ObjectKind::List {
                        heap.list_items(*object)?
                    } else {
                        heap.tuple_items(*object)?
                    };
                    items
                        .iter()
                        .map(|item| {
                            project_inner(heap, item, mode, SchemaPosition::Data, ancestors, depth + 1)
                        })
                        .collect::<RuntimeResult<Vec<_>>>()
                        .map(Json::Array)
                }
                ObjectKind::Dict => {
                    let mut output = Map::new();
                    for (key, item) in heap.dict_items(*object)? {
                        let Some(text) = heap.native_unicode(&key)? else {
                            return Err(RuntimeError::Unsupported(
                                "pydantic-core mapping key is not a string",
                            ));
                        };
                        if schema == SchemaPosition::Node && text.as_ref() == "metadata" {
                            continue;
                        }
                        let child = match schema {
                            SchemaPosition::Data => SchemaPosition::Data,
                            SchemaPosition::Node => schema_child(&text),
                            SchemaPosition::Fields => SchemaPosition::Node,
                        };
                        output.insert(
                            text.to_string(),
                            project_inner(heap, &item, mode, child, ancestors, depth + 1)?,
                        );
                    }
                    Ok(Json::Object(output))
                }
                ObjectKind::UnicodeSubclass => Ok(Json::String(
                    heap.native_unicode(value)?
                        .expect("native Unicode")
                        .to_string(),
                )),
                ObjectKind::Instance if mode == Projection::Serialization => {
                    if let Some(text) = super::model_decimal::decimal_string(heap, value)? {
                        Ok(Json::String(text))
                    } else {
                        match heap.native_instance_payload(*object)? {
                            Some(NativeInstancePayload::Pydantic(data)) => match &*data {
                                super::PydanticObject::Url(url) => {
                                    Ok(Json::String(url.text(false)))
                                }
                                _ => Err(RuntimeError::Unsupported(
                                    "pydantic-core JSON projection for this instance",
                                )),
                            },
                            _ => Err(RuntimeError::Unsupported(
                                "pydantic-core JSON projection for this instance",
                            )),
                        }
                    }
                }
                _ => Err(RuntimeError::Unsupported(
                    "pydantic-core projection for this Python object type",
                )),
            };
            ancestors.remove(object);
            result
        }
        _ => Err(RuntimeError::Unsupported(
            "pydantic-core projection for this Python value",
        )),
    }
}

pub(super) fn materialize(heap: &Heap, value: &Json) -> RuntimeResult<Value> {
    heap.record_request_profile(|m| m.json_to_compat += 1);
    match value {
        Json::Null => Ok(Value::None),
        Json::Bool(value) => Ok(Value::Bool(*value)),
        Json::String(value) => Ok(Value::from(value.clone())),
        Json::Number(value) => {
            if let Some(integer) = json_integer(&Json::Number(value.clone())) {
                return Ok(Value::Int(integer));
            }
            let number = value
                .as_f64()
                .ok_or(RuntimeError::Unsupported("JSON float exceeds f64 range"))?;
            Ok(Value::Float(number))
        }
        Json::Array(values) => {
            let roots = values
                .iter()
                .map(|value| heap.root(materialize(heap, value)?))
                .collect::<RuntimeResult<Vec<_>>>()?;
            let values = roots
                .iter()
                .map(RootGuard::get)
                .collect::<RuntimeResult<Vec<_>>>()?;
            Ok(Value::Object(heap.list(values)?))
        }
        Json::Object(values) => {
            let dict = heap.dict()?;
            let _dict = heap.root(Value::Object(dict))?;
            for (name, value) in values {
                let value = materialize(heap, value)?;
                heap.dict_set(dict, Value::from(name.clone()), value)?;
            }
            Ok(Value::Object(dict))
        }
    }
}

pub(super) fn input_bytes(heap: &Heap, value: &Value) -> RuntimeResult<Vec<u8>> {
    match value {
        Value::Bytes(bytes) => Ok(bytes.to_vec()),
        Value::Object(object) if heap.kind(*object)? == ObjectKind::ByteArray => {
            heap.bytearray_data(*object, |bytes| bytes.to_vec())
        }
        value => heap
            .native_unicode(value)?
            .map(|text| text.as_bytes().to_vec())
            .ok_or_else(|| {
                RuntimeError::TypeError("JSON input should be string, bytes or bytearray".into())
            }),
    }
}

pub(super) fn dump(value: &Json, indent: Option<&Value>) -> RuntimeResult<String> {
    let result = match indent {
        None | Some(Value::None) => serde_json::to_string(value),
        Some(Value::Int(width)) if *width == 2.into() => serde_json::to_string_pretty(value),
        Some(_) => {
            return Err(RuntimeError::Unsupported(
                "pydantic-core JSON indentation other than two spaces",
            ));
        }
    };
    result.map_err(|error| RuntimeError::ValueError(error.to_string()))
}

pub(super) fn from_json(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let values = parse_arguments(
        &call,
        "from_json",
        &["data", "allow_inf_nan", "cache_strings", "allow_partial"],
        1,
        1,
    )?;
    reject_options(&values[1..], |index, value| match index {
        0 => matches!(value, Value::Bool(_)),
        1 => matches!(value, Value::Bool(true)),
        2 => *value == Value::Bool(false) || *value == Value::from("off"),
        _ => false,
    })?;
    let bytes = input_bytes(heap, values[0].as_ref().expect("required input"))?;
    let value = serde_json::from_slice(&bytes)
        .map_err(|error| RuntimeError::ValueError(error.to_string()))?;
    materialize(heap, &value)
}

fn serialization_options(values: &[Option<Value>]) -> RuntimeResult<()> {
    reject_options(values, |index, value| match index {
        0 | 1 => *value == Value::None,
        2 | 3 => *value == Value::Bool(false),
        4 => *value == Value::from("iso8601"),
        5 => *value == Value::from("utf8"),
        6 => *value == Value::from("null"),
        7 | 9 => *value == Value::Bool(false),
        8 | 10 => *value == Value::None,
        _ => false,
    })
}

const SERIAL_OPTIONS: &[&str] = &[
    "include",
    "exclude",
    "by_alias",
    "exclude_none",
    "timedelta_mode",
    "bytes_mode",
    "inf_nan_mode",
    "serialize_unknown",
    "fallback",
    "serialize_as_any",
    "context",
];

pub(super) fn to_json(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let names: Vec<_> = ["value", "indent", "ensure_ascii"]
        .into_iter()
        .chain(SERIAL_OPTIONS.iter().copied())
        .collect();
    let values = parse_arguments(&call, "to_json", &names, 1, 1)?;
    if values[2]
        .as_ref()
        .is_some_and(|value| *value != Value::Bool(false))
    {
        return Err(RuntimeError::Unsupported("pydantic-core JSON ensure_ascii"));
    }
    serialization_options(&values[3..])?;
    let value = project(
        heap,
        values[0].as_ref().expect("required input"),
        Projection::Serialization,
    )?;
    Ok(Value::from(dump(&value, values[1].as_ref())?.into_bytes()))
}

pub(super) fn to_jsonable_python(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let names: Vec<_> = ["value"]
        .into_iter()
        .chain(SERIAL_OPTIONS.iter().copied())
        .collect();
    let values = parse_arguments(&call, "to_jsonable_python", &names, 1, 1)?;
    serialization_options(&values[1..])?;
    let value = project(
        heap,
        values[0].as_ref().expect("required input"),
        Projection::Serialization,
    )?;
    materialize(heap, &value)
}
