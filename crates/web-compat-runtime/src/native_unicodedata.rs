//! Unicode scalar properties and normalization from pinned CPython UCD 16.0.0.
use crate::modules::RegisteredModule;
use crate::*;
use std::rc::Rc;

mod data;
mod normalization;

const MODULE: &str = "unicodedata";

pub(crate) fn definition() -> RegisteredModule {
    RegisteredModule::Native {
        spec: ModuleSpec {
            name: MODULE.into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize,
        provenance: ModuleProvenance::default(),
    }
}

fn initialize(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = env.expect("native Unicode module initializer");
    heap.set_attr(module, "unidata_version", Value::from("16.0.0"))?;
    heap.set_attr(module, "__doc__", Value::from("Unicode character database."))?;
    for (name, code) in [
        ("category", category as NativeCode),
        ("combining", combining),
        ("normalize", normalize),
        ("__getattr__", missing),
    ] {
        let function = heap.builtin_function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: name.into(),
                module: MODULE.into(),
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
    Ok(Value::None)
}

fn arity(call: &BoundCall, name: &str, count: usize) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{MODULE}.{name}() takes no keyword arguments"
        )));
    }
    if call.varargs.len() != count {
        let given = call.varargs.len();
        let message = if count == 1 {
            format!("{MODULE}.{name}() takes exactly one argument ({given} given)")
        } else {
            format!("{name} expected {count} arguments, got {given}")
        };
        return Err(RuntimeError::TypeError(message));
    }
    Ok(())
}

fn scalar_arg(heap: &Heap, call: &BoundCall, function: &str) -> RuntimeResult<char> {
    arity(call, function, 1)?;
    let value = &call.varargs[0];
    let Some(text) = heap.native_unicode(value)? else {
        let name = if *value == Value::None {
            "None".to_owned()
        } else {
            heap.type_metadata(heap.type_of(value)?)?.name
        };
        return Err(RuntimeError::TypeError(format!(
            "{function}() argument must be a unicode character, not {name}"
        )));
    };
    let mut chars = text.chars();
    if let (Some(character), None) = (chars.next(), chars.next()) {
        return Ok(character);
    }
    Err(RuntimeError::TypeError(format!(
        "{function}(): argument must be a unicode character, not a string of length {}",
        text.chars().count()
    )))
}

fn category(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let code = u32::from(scalar_arg(heap, &call, "category")?);
    let index = data::CATEGORY_ENDS.partition_point(|&(end, _)| end < code);
    Ok(Value::from(data::CATEGORY_NAMES[usize::from(data::CATEGORY_ENDS[index].1)]))
}

fn combining(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let scalar = scalar_arg(heap, &call, "combining")?;
    Ok(Value::from(i64::from(normalization::combining_class(scalar))))
}

fn normalize_arg(heap: &Heap, value: &Value, position: usize) -> RuntimeResult<Rc<str>> {
    if let Some(text) = heap.native_unicode(value)? {
        return Ok(text);
    }
    let name = if *value == Value::None {
        "None".to_owned()
    } else {
        heap.type_metadata(heap.type_of(value)?)?.name
    };
    Err(RuntimeError::TypeError(format!(
        "normalize() argument {position} must be str, not {name}"
    )))
}

fn normalize(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    arity(&call, "normalize", 2)?;
    let form = normalize_arg(heap, &call.varargs[0], 1)?;
    let text_value = &call.varargs[1];
    let text = normalize_arg(heap, text_value, 2)?;
    if text.is_empty() {
        return Ok(Value::Unicode(text));
    }
    let (compatibility, compose) = match form.as_ref() {
        "NFC" => (false, true),
        "NFD" => (false, false),
        "NFKC" => (true, true),
        "NFKD" => (true, false),
        _ => return Err(RuntimeError::ValueError("invalid normalization form".into())),
    };
    let result = normalization::normalize(&text, compatibility, compose);
    if result == text.as_ref() {
        return Ok(Value::Unicode(text));
    }
    Ok(Value::from(result))
}

fn missing(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    arity(&call, "__getattr__", 1)?;
    let name = heap.native_unicode(&call.varargs[0])?
        .ok_or_else(|| RuntimeError::TypeError("attribute name must be str".into()))?;
    match name.as_ref() {
        "ucd_3_2_0" | "UCD" => {
            return Err(RuntimeError::Unsupported("legacy Unicode 3.2 database is not implemented"));
        }
        "bidirectional" | "decimal" | "decomposition" | "digit" | "east_asian_width"
        | "is_normalized" | "lookup" | "mirrored" | "name" | "numeric" => {
            return Err(RuntimeError::Unsupported("this unicodedata API is not implemented"));
        }
        _ => {}
    }
    let exception = heap.builtin_exception(
        BuiltinType::AttributeError,
        vec![Value::from(format!("module '{MODULE}' has no attribute '{name}'"))],
        None,
    )?;
    Err(heap.raise(exception)?)
}
