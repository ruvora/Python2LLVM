//! The depth-first definition-reference traversal of pydantic-core 2.50.5
//! (`src/schema_gather.rs`, MIT). The original notice is in
//! compat/web/pydantic-port/UPSTREAM-LICENSE.
use super::*;
use std::collections::HashMap;

fn mapping(heap: &Heap, value: &Value) -> RuntimeResult<ObjectHandle> {
    let object = value
        .object()
        .ok_or_else(|| RuntimeError::TypeError("CoreSchema must be a dictionary".into()))?;
    if heap.kind(object)? != ObjectKind::Dict {
        return Err(RuntimeError::TypeError(
            "CoreSchema must be a dictionary".into(),
        ));
    }
    Ok(object)
}

fn required(heap: &Heap, schema: ObjectHandle, key: &str) -> RuntimeResult<Value> {
    heap.dict_get(schema, &Value::from(key))?
        .ok_or_else(|| RuntimeError::KeyError(key.into()))
}

fn rooted_iterable(heap: &Heap, items: Value) -> RuntimeResult<Vec<RootGuard>> {
    let iterator = get_iterator(heap, items)?;
    let iterator_value = iterator.get()?;
    let mut result = Vec::new();
    while let Some(item) = iterator_next(heap, &iterator_value)? {
        result.push(item);
    }
    Ok(result)
}

fn child(
    heap: &Heap,
    children: &mut Vec<RootGuard>,
    schema: ObjectHandle,
    key: &str,
    optional: bool,
) -> RuntimeResult<()> {
    let value = if optional {
        heap.dict_get(schema, &Value::from(key))?
    } else {
        Some(required(heap, schema, key)?)
    };
    if let Some(value) = value {
        children.push(heap.root(value)?);
    }
    Ok(())
}

fn children_iterable(
    heap: &Heap,
    children: &mut Vec<RootGuard>,
    schema: ObjectHandle,
    key: &str,
    optional: bool,
) -> RuntimeResult<()> {
    let value = if optional {
        heap.dict_get(schema, &Value::from(key))?
    } else {
        Some(required(heap, schema, key)?)
    };
    if let Some(value) = value {
        children.extend(rooted_iterable(heap, value)?);
    }
    Ok(())
}

fn children_values(
    heap: &mut Heap,
    children: &mut Vec<RootGuard>,
    schema: ObjectHandle,
    key: &str,
) -> RuntimeResult<()> {
    let value = required(heap, schema, key)?;
    if heap.type_of(&value)? == heap.builtin_type(BuiltinType::Dict)? {
        let object = mapping(heap, &value)?;
        for (_, value) in heap.dict_items(object)? {
            children.push(heap.root(value)?);
        }
    } else {
        let values = heap.get_attribute(value, "values")?;
        let result = heap.call_value(values.get()?, CallArgs::default())?;
        children.extend(rooted_iterable(heap, result.get()?)?);
    }
    Ok(())
}

fn child_schemas(
    heap: &mut Heap,
    schema: ObjectHandle,
    kind: &str,
) -> RuntimeResult<Vec<RootGuard>> {
    let mut children = Vec::new();
    match kind {
        "definitions" => {
            child(heap, &mut children, schema, "schema", false)?;
            children_iterable(heap, &mut children, schema, "definitions", false)?;
        }
        "list" | "deque" | "set" | "frozenset" | "generator" => {
            child(heap, &mut children, schema, "items_schema", true)?
        }
        "tuple" => children_iterable(heap, &mut children, schema, "items_schema", true)?,
        "dict" | "frozendict" | "ordered-dict" | "counter" => {
            for key in ["keys_schema", "values_schema"] {
                child(heap, &mut children, schema, key, true)?;
            }
        }
        "union" => {
            for choice in rooted_iterable(heap, required(heap, schema, "choices")?)? {
                let value = choice.get()?;
                if heap.is_subclass(
                    heap.type_of(&value)?,
                    heap.builtin_type(BuiltinType::Tuple)?,
                )? {
                    children.push(heap.root(get_item(heap, value, Value::from(0_i64))?)?);
                } else {
                    children.push(choice);
                }
            }
        }
        "tagged-union" => children_values(heap, &mut children, schema, "choices")?,
        "chain" => children_iterable(heap, &mut children, schema, "steps", false)?,
        "lax-or-strict" => {
            for key in ["lax_schema", "strict_schema"] {
                child(heap, &mut children, schema, key, false)?;
            }
        }
        "json-or-python" => {
            for key in ["json_schema", "python_schema"] {
                child(heap, &mut children, schema, key, false)?;
            }
        }
        "model-fields" | "typed-dict" => {
            child(heap, &mut children, schema, "extras_schema", true)?;
            children_iterable(heap, &mut children, schema, "computed_fields", true)?;
            children_values(heap, &mut children, schema, "fields")?;
        }
        "dataclass-args" | "named-tuple" => {
            if kind == "dataclass-args" {
                children_iterable(heap, &mut children, schema, "computed_fields", true)?;
            }
            children_iterable(heap, &mut children, schema, "fields", false)?;
        }
        "arguments" | "arguments-v3" => {
            for parameter in rooted_iterable(heap, required(heap, schema, "arguments_schema")?)? {
                let item = mapping(heap, &parameter.get()?)?;
                child(heap, &mut children, item, "schema", false)?;
            }
            if kind == "arguments" {
                for key in ["var_args_schema", "var_kwargs_schema"] {
                    child(heap, &mut children, schema, key, true)?;
                }
            }
        }
        "call" => {
            child(heap, &mut children, schema, "arguments_schema", false)?;
            child(heap, &mut children, schema, "return_schema", true)?;
        }
        "computed-field" => child(heap, &mut children, schema, "return_schema", false)?,
        "function-before" => {
            for key in ["schema", "json_schema_input_schema"] {
                child(heap, &mut children, schema, key, true)?;
            }
        }
        "function-plain" | "function-wrap" => {
            child(heap, &mut children, schema, "return_schema", true)?;
            if kind == "function-wrap" {
                child(heap, &mut children, schema, "schema", true)?;
            }
            child(
                heap,
                &mut children,
                schema,
                "json_schema_input_schema",
                true,
            )?;
        }
        _ => child(heap, &mut children, schema, "schema", true)?,
    }
    child(heap, &mut children, schema, "serialization", true)?;
    Ok(children)
}

enum Step {
    Enter(RootGuard),
    Leave {
        schema: ObjectHandle,
        span: usize,
        metadata: bool,
    },
}

fn gather(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let args = parse_arguments(
        &call,
        "gather_schemas_for_cleaning",
        &["schema", "definitions"],
        2,
        2,
    )?;
    let schema = heap.root(args[0].clone().expect("required schema"))?;
    let definitions = mapping(heap, args[1].as_ref().expect("required definitions"))?;
    let module = environment
        .ok_or_else(|| RuntimeError::TypeError("missing schema gather module".into()))?;
    let references = heap.dict()?;
    let _references = heap.root(Value::Object(references))?;
    let deferred = heap.list(Vec::new())?;
    let _deferred = heap.root(Value::Object(deferred))?;
    let mut steps = vec![Step::Enter(schema)];
    let mut visited: HashMap<ObjectHandle, (usize, RootGuard)> = HashMap::new();
    let mut spans: Vec<(usize, Option<usize>)> = Vec::new();
    let mut encountered = Vec::<RootGuard>::new();
    while let Some(step) = steps.pop() {
        match step {
            Step::Enter(root) => {
                let value = root.get()?;
                let schema = mapping(heap, &value)?;
                if let Some((span, _)) = visited.get(&schema) {
                    let (start, end) = spans[*span];
                    for reference in &encountered[start..end.unwrap_or(encountered.len())] {
                        heap.dict_set(references, reference.get()?, Value::None)?;
                    }
                    continue;
                }
                let span = spans.len();
                spans.push((encountered.len(), None));
                visited.insert(schema, (span, root));
                let kind = heap
                    .native_unicode(&required(heap, schema, "type")?)?
                    .ok_or_else(|| {
                        RuntimeError::TypeError("CoreSchema type must be a string".into())
                    })?;
                let mut metadata = true;
                let children = if kind.as_ref() == "definition-ref" {
                    let reference = required(heap, schema, "schema_ref")?;
                    encountered.push(heap.root(reference.clone())?);
                    if heap.dict_get(references, &reference)?.is_some() {
                        heap.dict_set(references, reference, Value::None)?;
                        metadata = false;
                        Vec::new()
                    } else {
                        let Some(definition) = heap
                            .dict_get(definitions, &reference)?
                            .filter(|value| *value != Value::None)
                        else {
                            let class = module_export(heap, module, "MissingDefinitionError")?;
                            let error = heap.exception_of(class, vec![reference], None)?;
                            return Err(heap.raise(error)?);
                        };
                        heap.dict_set(references, reference, value)?;
                        let mut children = vec![heap.root(definition)?];
                        child(heap, &mut children, schema, "serialization", true)?;
                        children
                    }
                } else {
                    child_schemas(heap, schema, kind.as_ref())?
                };
                steps.push(Step::Leave {
                    schema,
                    span,
                    metadata,
                });
                steps.extend(children.into_iter().rev().map(Step::Enter));
            }
            Step::Leave {
                schema,
                span,
                metadata,
            } => {
                if metadata {
                    if let Some(value) = heap
                        .dict_get(schema, &Value::from("metadata"))?
                        .filter(|value| *value != Value::None)
                    {
                        let needle = Value::from("pydantic_internal_union_discriminator");
                        let contains = compare_values(heap, needle, value, Comparison::In)?;
                        if truthy(heap, &contains)? {
                            heap.list_append(deferred, Value::Object(schema))?;
                        }
                    }
                }
                spans[span].1 = Some(encountered.len());
            }
        }
    }
    Ok(Value::Object(heap.tuple(vec![
        Value::Object(references),
        Value::Object(deferred),
    ])?))
}

fn missing_new(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (class, call) = constructor_arguments(call)?;
    if !call.varkw.is_empty() || call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(
            "MissingDefinitionError takes one positional argument".into(),
        ));
    }
    Ok(Value::Object(heap.exception_of(
        class,
        call.varargs,
        None,
    )?))
}

fn missing_reference(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    heap.exception_info(receiver(heap, env)?)?
        .arguments
        .first()
        .cloned()
        .ok_or_else(|| {
            RuntimeError::TypeError("MissingDefinitionError has no schema reference".into())
        })
}

pub(super) fn initialize(heap: &Heap, parent: ObjectHandle) -> RuntimeResult<()> {
    let module = heap.module("_pydantic_core._schema_gather")?;
    let _module = heap.root(Value::Object(module))?;
    heap.set_attr(
        module,
        "__name__",
        Value::from("_pydantic_core._schema_gather"),
    )?;
    heap.set_attr(module, "__package__", Value::None)?;
    let missing = class(
        heap,
        module,
        "MissingDefinitionError",
        BuiltinType::LookupError,
        Some(missing_new),
    )?;
    install_getter(heap, missing, "schema_reference", missing_reference)?;
    let function = native_function(heap, module, "gather_schemas_for_cleaning", gather)?;
    heap.set_attr(
        module,
        "gather_schemas_for_cleaning",
        Value::Object(function),
    )?;
    let exports = heap.list(vec![
        Value::from("MissingDefinitionError"),
        Value::from("gather_schemas_for_cleaning"),
    ])?;
    heap.set_attr(module, "__all__", Value::Object(exports))?;
    heap.set_attr(parent, "_schema_gather", Value::Object(module))
}
