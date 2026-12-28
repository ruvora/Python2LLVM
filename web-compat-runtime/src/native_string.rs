//! Native providers for the parsers used by stock string.Formatter.
use crate::iterators::{IteratorKind, IteratorState};
use crate::modules::RegisteredModule;
use crate::strings::{FieldAccess, next_field_access, next_format_part, split_field_name};
use crate::*;
use std::rc::Rc;

const MODULE: &str = "_string";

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

fn initialize(heap: &mut Heap, environment: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = environment.ok_or(RuntimeError::Unsupported("_string initializer requires a module"))?;
    for (name, code, doc) in [
        ("formatter_parser", formatter_parser as NativeCode, "parse the argument as a format string"),
        ("formatter_field_name_split", formatter_field_name_split, "split the argument as a field name"),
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
                    ..Signature::default()
                },
                ..FunctionMetadata::default()
            },
        })?;
        let _function = heap.root(Value::Object(function))?;
        heap.bind_builtin_receiver(function, Value::Object(module))?;
        heap.store_native_method_text_signature(function, Some("($self, object, /)".into()))?;
        heap.store_native_method_doc(function, Some(doc.into()))?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    Ok(Value::None)
}

fn text_argument<'a>(heap: &Heap, call: &'a BoundCall, name: &str) -> RuntimeResult<(&'a Value, Rc<str>)> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!("{MODULE}.{name}() takes no keyword arguments")));
    }
    let [argument] = call.varargs.as_slice() else {
        return Err(RuntimeError::TypeError(format!(
            "{MODULE}.{name}() takes exactly one argument ({} given)", call.varargs.len()
        )));
    };
    let Some(text) = heap.native_unicode(argument)? else {
        let kind = crate::async_protocol::type_name(heap, argument)?;
        return Err(RuntimeError::TypeError(format!("expected str, got {kind}")));
    };
    Ok((argument, text))
}

fn formatter_parser(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (argument, _) = text_argument(heap, &call, "formatter_parser")?;
    Ok(Value::Object(heap.native_iterator(IteratorState {
        source: Some(argument.clone()),
        index: 0,
        kind: IteratorKind::Formatter,
    })?))
}

fn formatter_field_name_split(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (argument, text) = text_argument(heap, &call, "formatter_field_name_split")?;
    let (first, index) = split_field_name(&text)?;
    let remainder = Value::Object(heap.native_iterator(IteratorState {
        source: Some(argument.clone()),
        index: first.len(),
        kind: IteratorKind::FormatterFieldName,
    })?);
    let _remainder = heap.root(remainder.clone())?;
    Ok(Value::Object(heap.tuple(vec![key_value(first, index), remainder])?))
}

fn key_value(text: &str, index: Option<usize>) -> Value {
    index.map_or_else(|| Value::from(text), |index| Value::Int(index.into()))
}

pub(crate) fn next_part(heap: &Heap, text: &str, cursor: &mut usize) -> RuntimeResult<Option<Value>> {
    let Some(part) = next_format_part(text, cursor)? else { return Ok(None) };
    let (field, spec, conversion) = part.field.map_or((Value::None, Value::None, Value::None), |field| {
        (Value::from(field.name), Value::from(field.spec),
         field.conversion.map_or(Value::None, |character| Value::from(character.to_string())))
    });
    let tuple = heap.tuple(vec![Value::from(part.literal), field, spec, conversion])?;
    Ok(Some(Value::Object(tuple)))
}

pub(crate) fn next_access(heap: &Heap, text: &str, cursor: &mut usize) -> RuntimeResult<Option<Value>> {
    let Some(access) = next_field_access(text, cursor)? else { return Ok(None) };
    let (is_attribute, value) = match access {
        FieldAccess::Attribute(name) => (true, Value::from(name)),
        FieldAccess::Item(key, index) => (false, key_value(key, index)),
    };
    Ok(Some(Value::Object(heap.tuple(vec![Value::Bool(is_attribute), value])?)))
}
