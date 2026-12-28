//! Constructor for the initialization forms emitted by dataclasses._init_fn.
use super::{Factory, FieldKind, checked_object};
use crate::*;

pub(super) fn build(heap: &mut Heap, factory: &Factory<'_>) -> RuntimeResult<Value> {
    let frozen = flag(heap, &factory.params, "frozen")?;
    let slotted = flag(heap, &factory.params, "slots")?;
    let self_name = if factory.fields.iter().any(|field| field.name == "self") {
        "__dataclass_self__"
    } else {
        "self"
    };
    let has_post_init = match heap.get_attribute(Value::Object(factory.class), "__post_init__") {
        Ok(_) => true,
        Err(error) if heap.error_matches(&error, BuiltinType::AttributeError)? => {
            if let RuntimeError::Raised(exception) = error {
                heap.clear_exception(exception)?;
            }
            false
        }
        Err(error) => return Err(error),
    };
    let default_factory_marker = captured(factory, "__dataclass_HAS_DEFAULT_FACTORY__")?;
    let builtins_object = captured(factory, "__dataclass_builtins_object__")?;
    let mut positional = vec![Parameter::required(self_name, ParameterKind::PositionalOrKeyword)];
    let mut keyword_only = Vec::new();
    let mut actions = Vec::new();
    let mut init_vars = Vec::new();
    for field in &factory.fields {
        if field.kind == FieldKind::ClassVar {
            continue;
        }
        if field.kind == FieldKind::InitVar {
            init_vars.push(Value::from(field.name.as_str()));
        }
        let takes_argument = flag(heap, &field.value, "init")?;
        let default = heap.get_attribute(field.value.clone(), "default")?;
        let default_factory = heap.get_attribute(field.value.clone(), "default_factory")?;
        let has_default = default.get()? != factory.missing;
        let calls_factory = default_factory.get()? != factory.missing;
        let operand = if calls_factory || (has_default && (takes_argument || slotted)) {
            Some(captured(factory, &format!("__dataclass_dflt_{}__", field.name))?)
        } else {
            None
        };

        if takes_argument {
            let target = if flag(heap, &field.value, "kw_only")? {
                (&mut keyword_only, ParameterKind::KeywordOnly)
            } else {
                (&mut positional, ParameterKind::PositionalOrKeyword)
            };
            let (parameters, kind) = target;
            let default = if has_default {
                operand.clone()
            } else if calls_factory {
                Some(default_factory_marker.clone())
            } else {
                None
            };
            parameters.push(match default {
                Some(default) => Parameter::defaulted(&field.name, kind, default),
                None => Parameter::required(&field.name, kind),
            });
        }

        if field.kind == FieldKind::Real && (takes_argument || operand.is_some()) {
            let assignment = heap.tuple(vec![
                Value::from(field.name.as_str()),
                Value::Bool(takes_argument),
                Value::Bool(calls_factory),
                operand.unwrap_or(Value::None),
            ])?;
            actions.push(heap.root(Value::Object(assignment))?);
        }
    }

    positional.extend(keyword_only);
    let assignments = heap.tuple(actions.iter().map(RootGuard::get).collect::<RuntimeResult<_>>()?)?;
    let assignments = heap.root(Value::Object(assignments))?;
    let post_init = if has_post_init { Value::Object(heap.tuple(init_vars)?) } else { Value::None };
    let post_init = heap.root(post_init)?;
    factory.function(
        heap,
        "__init__",
        initialize,
        Signature { parameters: positional, ..Default::default() },
        vec![
            Value::from(self_name),
            Value::Bool(frozen),
            builtins_object,
            default_factory_marker,
            assignments.get()?,
            post_init.get()?,
            Value::Object(factory.global_namespace),
        ],
    )?.get()
}

fn flag(heap: &mut Heap, owner: &Value, name: &str) -> RuntimeResult<bool> {
    // The stock builder already tested these fields, so do not replay a
    // custom truth-testing callback while reconstructing the same selection.
    match heap.get_attribute(owner.clone(), name)?.get()? {
        Value::Bool(value) => Ok(value),
        Value::None => Ok(false),
        _ => Err(RuntimeError::Unsupported(
            "native dataclass initialization requires boolean field and class flags",
        )),
    }
}

fn captured(factory: &Factory<'_>, name: &str) -> RuntimeResult<Value> {
    factory.locals.get(name).cloned().ok_or(RuntimeError::Unsupported(
        "missing captured dataclass initializer local",
    ))
}

fn initialize(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let captures = heap.tuple_items(env.ok_or(RuntimeError::Unsupported("missing dataclass initializer captures"))?)?;
    let [
        Value::Unicode(self_name),
        Value::Bool(frozen),
        builtins_object,
        default_factory_marker,
        Value::Object(assignments),
        post_init,
        Value::Object(globals),
    ] = captures.as_slice() else {
        return Err(RuntimeError::Unsupported("invalid dataclass initializer captures"));
    };
    let receiver = call.get(self_name).expect("bound dataclass receiver");
    for assignment in heap.tuple_items(*assignments)? {
        let assignment = checked_object(heap, &assignment, ObjectKind::Tuple, "dataclass assignment must be a tuple")?;
        let operands = heap.tuple_items(assignment)?;
        let [Value::Unicode(name), Value::Bool(takes_argument), Value::Bool(calls_factory), operand] = operands.as_slice() else {
            return Err(RuntimeError::Unsupported("invalid dataclass field assignment captures"));
        };
        let selected = if *takes_argument {
            call.get(name).expect("bound dataclass field")
        } else {
            operand
        };
        let value = if *calls_factory && (!*takes_argument || selected == default_factory_marker) {
            heap.call_value(operand.clone(), CallArgs::default())?
        } else {
            heap.root(selected.clone())?
        };
        if *frozen {
            let setter = heap.get_attribute(builtins_object.clone(), "__setattr__")?;
            let mut arguments = CallArgs::default();
            arguments.positional(receiver.clone());
            arguments.positional(Value::from(name.as_ref()));
            arguments.positional(value.get()?);
            heap.call_value(setter.get()?, arguments)?;
        } else {
            heap.set_attribute(receiver.clone(), name, value.get()?)?;
        }
    }

    if let Some(init_vars) = post_init.object() {
        let callback = heap.get_attribute(receiver.clone(), "__post_init__")?;
        let mut arguments = CallArgs::default();
        let mut roots = Vec::new();
        for name in heap.tuple_items(init_vars)? {
            let Value::Unicode(name) = name else {
                return Err(RuntimeError::Unsupported("invalid dataclass InitVar name"));
            };
            let value = match call.get(&name) {
                Some(value) => value.clone(),
                None => heap.source_load_global(*globals, &name)?,
            };
            roots.push(heap.root(value.clone())?);
            arguments.positional(value);
        }
        heap.call_value(callback.get()?, arguments)?;
    }
    Ok(Value::None)
}
