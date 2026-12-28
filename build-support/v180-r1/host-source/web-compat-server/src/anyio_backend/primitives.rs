//! Python bindings over the request scheduler's tasks and cancel scopes.
use super::{Resource, class, get, insert, install_method, make_type};
use crate::asgi_tasks::{CancelScope, TaskGroup, current_task};
use pyrustc_web_compat_runtime::{
    BoundCall, BuiltinType, CallArgs, Heap, NativeCode, NativeCodeMetadata, ObjectHandle,
    ObjectKind, Parameter, ParameterKind, RootGuard, RuntimeError, RuntimeResult, Signature, Value,
    representation_value, string_value, truthy,
};
use std::rc::Rc;

pub(super) fn install(heap: &mut Heap, module: ObjectHandle) -> RuntimeResult<()> {
    let group = make_type(heap, "TaskGroup", BuiltinType::Object)?;
    let _group = heap.root(Value::Object(group))?;
    let scope = make_type(heap, "CancelScope", BuiltinType::Object)?;
    let _scope = heap.root(Value::Object(scope))?;
    let info = make_type(heap, "TaskInfo", BuiltinType::Object)?;
    let _info = heap.root(Value::Object(info))?;

    for (name, code, signature) in [
        (
            "__aenter__",
            group_enter as NativeCode,
            method_signature(vec![]),
        ),
        ("__aexit__", group_exit, exit_signature()),
        ("cancel", group_cancel, cancel_signature()),
        (
            "start_soon",
            group_start_soon,
            Signature {
                varargs: Some("args".into()),
                ..method_signature(vec![
                    Parameter::required("func", ParameterKind::PositionalOrKeyword),
                    Parameter::defaulted("name", ParameterKind::KeywordOnly, Value::None),
                ])
            },
        ),
    ] {
        install_method(heap, group, name, code, signature)?;
    }
    for (name, code, signature) in [
        (
            "__enter__",
            scope_enter as NativeCode,
            method_signature(vec![]),
        ),
        ("__exit__", scope_exit, exit_signature()),
        ("cancel", scope_cancel, cancel_signature()),
    ] {
        install_method(heap, scope, name, code, signature)?;
    }
    for (name, getter, setter) in [
        (
            "deadline",
            get_deadline as NativeCode,
            Some(set_deadline as NativeCode),
        ),
        ("shield", get_shield, Some(set_shield)),
        ("cancel_called", get_cancel_called, None),
        ("cancelled_caught", get_cancelled_caught, None),
    ] {
        let descriptor = heap.getset_descriptor(scope, name, None, Some(getter), setter)?;
        heap.set_attr(scope, name, Value::Object(descriptor))?;
    }
    for (name, code, signature) in [
        (
            "has_pending_cancellation",
            task_pending_cancellation as NativeCode,
            method_signature(vec![]),
        ),
        (
            "__eq__",
            task_equal,
            method_signature(vec![Parameter::required(
                "other",
                ParameterKind::PositionalOnly,
            )]),
        ),
        ("__repr__", task_repr, method_signature(vec![])),
        ("__hash__", task_hash, method_signature(vec![])),
    ] {
        install_method(heap, info, name, code, signature)?;
    }
    for (name, class) in [
        ("TaskGroup", group),
        ("CancelScope", scope),
        ("TaskInfo", info),
    ] {
        heap.set_attr(module, name, Value::Object(class))?;
    }
    Ok(())
}

fn method_signature(mut parameters: Vec<Parameter>) -> Signature {
    parameters.insert(
        0,
        Parameter::required("self", ParameterKind::PositionalOnly),
    );
    Signature {
        parameters,
        ..Signature::default()
    }
}

fn exit_signature() -> Signature {
    method_signature(
        ["exc_type", "exc_val", "exc_tb"]
            .into_iter()
            .map(|name| Parameter::required(name, ParameterKind::PositionalOrKeyword))
            .collect(),
    )
}

fn cancel_signature() -> Signature {
    method_signature(vec![Parameter::defaulted(
        "reason",
        ParameterKind::PositionalOrKeyword,
        Value::None,
    )])
}

fn arg<'a>(call: &'a BoundCall, name: &str) -> &'a Value {
    call.get(name).expect("bound AnyIO primitive argument")
}

fn group_from(heap: &Heap, value: &Value) -> RuntimeResult<Rc<TaskGroup>> {
    match get(heap, value)? {
        Resource::Group(group) => Ok(group),
        _ => Err(RuntimeError::TypeError(
            "expected native AnyIO TaskGroup".into(),
        )),
    }
}

fn scope_from(heap: &Heap, value: &Value) -> RuntimeResult<Rc<CancelScope>> {
    match get(heap, value)? {
        Resource::Scope(scope) => Ok(scope),
        _ => Err(RuntimeError::TypeError(
            "expected native AnyIO CancelScope".into(),
        )),
    }
}

pub(super) fn new_task_group(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let _task = current_task()?;
    let group_class = class(heap, "TaskGroup")?;
    let scope_class = class(heap, "CancelScope")?;
    let cancelled = class(heap, "CancelledError")?;
    let group = TaskGroup::new(cancelled);
    let cancel_scope = insert(heap, scope_class, Resource::Scope(group.scope()))?;
    let _scope = heap.root(cancel_scope.clone())?;
    let value = insert(heap, group_class, Resource::Group(group))?;
    let _value = heap.root(value.clone())?;
    heap.set_attr(
        value.object().expect("TaskGroup instance"),
        "cancel_scope",
        cancel_scope,
    )?;
    Ok(value)
}

pub(super) fn new_cancel_scope(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let _task = current_task()?;
    let value = arg(&call, "deadline");
    if heap.native_unicode(value)?.is_some()
        || matches!(value, Value::Bytes(_))
        || value
            .object()
            .is_some_and(|handle| heap.kind(handle) == Ok(ObjectKind::ByteArray))
    {
        let kind = heap.type_metadata(heap.type_of(value)?)?.name;
        return Err(RuntimeError::TypeError(format!(
            "must be real number, not {kind}"
        )));
    }
    let deadline = deadline_value(heap, value)?;
    let shield = truthy(heap, arg(&call, "shield"))?;
    let scope_class = class(heap, "CancelScope")?;
    let cancelled = class(heap, "CancelledError")?;
    insert(
        heap,
        scope_class,
        Resource::Scope(CancelScope::new(cancelled, deadline, shield)),
    )
}

pub(super) fn get_current_task(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let task = current_task()?;
    let class = class(heap, "TaskInfo")?;
    let coroutine = task.coroutine()?;
    let _coroutine = heap.root(coroutine.clone())?;
    let info = insert(heap, class, Resource::Info(Rc::downgrade(&task)))?;
    let _info = heap.root(info.clone())?;
    let instance = info.object().expect("TaskInfo instance");
    for (name, value) in [
        ("id", Value::Int(task.id().into())),
        (
            "parent_id",
            task.parent_id()
                .map_or(Value::None, |id| Value::Int(id.into())),
        ),
        ("name", Value::from(task.name())),
        ("coro", coroutine),
        (
            "_name",
            Value::from("anyio._core._testing.get_current_task"),
        ),
    ] {
        heap.set_attr(instance, name, value)?;
    }
    Ok(info)
}

fn group_enter(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = arg(&call, "self").clone();
    let class = heap.type_of(&value)?;
    let module = heap.type_metadata(class)?.module;
    let globals = heap.import_module(&module)?;
    let globals = globals
        .get()?
        .object()
        .expect("native AnyIO backend module");
    let locals = heap.dict()?;
    let _locals = heap.root(Value::Object(locals))?;
    heap.dict_set(locals, Value::from("self"), value)?;
    let mut metadata = NativeCodeMetadata::new(
        "<native AnyIO backend>",
        "__aenter__",
        "TaskGroup.__aenter__",
        1,
    );
    metadata.flags = 0x0083;
    metadata.argcount = 1;
    metadata.posonlyargcount = 1;
    metadata.varnames.push("self".into());
    Ok(Value::Object(heap.coroutine_new(
        enter_group_when_awaited,
        metadata,
        globals,
        locals,
        0,
    )?))
}

fn enter_group_when_awaited(heap: &mut Heap, coroutine: ObjectHandle) -> RuntimeResult<Value> {
    let locals = heap
        .coroutine_info(coroutine)?
        .locals
        .expect("native TaskGroup entry locals");
    let value = heap
        .dict_get(locals, &Value::from("self"))?
        .expect("native TaskGroup entry receiver");
    group_from(heap, &value)?.enter()?;
    Ok(value)
}

fn exit_exception(heap: &Heap, call: &BoundCall) -> RuntimeResult<Option<ObjectHandle>> {
    let value = arg(call, "exc_val");
    if *value == Value::None {
        return Ok(None);
    }
    let handle = value.object().ok_or_else(|| {
        RuntimeError::TypeError("context exit requires an exception instance or None".into())
    })?;
    if heap.kind(handle)? != ObjectKind::Exception {
        return Err(RuntimeError::TypeError(
            "context exit requires an exception instance or None".into(),
        ));
    }
    Ok(Some(handle))
}

fn group_exit(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let group = group_from(heap, arg(&call, "self"))?;
    group.exit_awaitable(heap, exit_exception(heap, &call)?)
}

fn group_start_soon(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let group = group_from(heap, arg(&call, "self"))?;
    let callable = arg(&call, "func").clone();
    let name = child_task_name(heap, &callable, arg(&call, "name"))?;
    let mut arguments = CallArgs::default();
    for value in call.varargs {
        arguments.positional(value);
    }
    group.start_soon(heap, callable, arguments, Some(name))?;
    // The Starlette call sites discard the result; the request scheduler does
    // not expose the newer AnyIO task-handle API through this binding.
    Ok(Value::None)
}

fn optional_attribute(
    heap: &mut Heap,
    value: &Value,
    name: &str,
) -> RuntimeResult<Option<RootGuard>> {
    match heap.get_attribute(value.clone(), name) {
        Ok(attribute) => Ok(Some(attribute)),
        Err(error) if heap.error_matches(&error, BuiltinType::AttributeError)? => {
            if let RuntimeError::Raised(exception) = error {
                heap.clear_exception(exception)?;
            }
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn child_task_name(heap: &mut Heap, callable: &Value, name: &Value) -> RuntimeResult<String> {
    if *name != Value::None {
        return string_value(heap, name);
    }
    let module = optional_attribute(heap, callable, "__module__")?;
    let qualname = optional_attribute(heap, callable, "__qualname__")?;
    let attributes = [module, qualname];
    let mut parts = Vec::new();
    for attribute in attributes.iter().flatten() {
        let value = attribute.get()?;
        if truthy(heap, &value)? {
            parts.push(value);
        }
    }
    let mut text = String::new();
    for (index, part) in parts.iter().enumerate() {
        let Some(part_text) = heap.native_unicode(part)? else {
            let kind = heap.type_metadata(heap.type_of(part)?)?.name;
            return Err(RuntimeError::TypeError(format!(
                "sequence item {index}: expected str instance, {kind} found"
            )));
        };
        if index != 0 {
            text.push('.');
        }
        text.push_str(&part_text);
    }
    Ok(text)
}

fn group_cancel(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let group = group_from(heap, arg(&call, "self"))?;
    cancel(heap, &group.scope(), arg(&call, "reason"))
}

fn scope_enter(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = arg(&call, "self");
    scope_from(heap, value)?.enter()?;
    Ok(value.clone())
}

fn scope_exit(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let scope = scope_from(heap, arg(&call, "self"))?;
    Ok(Value::Bool(scope.exit(heap, exit_exception(heap, &call)?)?))
}

fn cancel(heap: &Heap, scope: &Rc<CancelScope>, reason: &Value) -> RuntimeResult<Value> {
    if !scope.cancel_called() && *reason != Value::None && truthy(heap, reason)? {
        return Err(RuntimeError::Unsupported(
            "native AnyIO cancellation reasons are not implemented",
        ));
    }
    scope.cancel();
    Ok(Value::None)
}

fn scope_cancel(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let scope = scope_from(heap, arg(&call, "self"))?;
    cancel(heap, &scope, arg(&call, "reason"))
}

fn deadline_value(heap: &mut Heap, value: &Value) -> RuntimeResult<f64> {
    let value = if let Value::Float(value) = value {
        *value
    } else {
        let float = Value::Object(heap.builtin_type(BuiltinType::Float)?);
        let mut arguments = CallArgs::default();
        arguments.positional(value.clone());
        let Value::Float(value) = heap.call_value(float, arguments)?.get()? else {
            unreachable!("canonical float constructor")
        };
        value
    };
    if value.is_nan() {
        return Err(RuntimeError::ValueError("deadline must not be NaN".into()));
    }
    Ok(value)
}

fn scope_getset(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<Rc<CancelScope>> {
    scope_from(heap, &heap.native_method_receiver(env)?)
}

fn get_deadline(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Float(scope_getset(heap, env)?.deadline()))
}

fn get_shield(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Bool(scope_getset(heap, env)?.shield()))
}

fn get_cancel_called(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::Bool(scope_getset(heap, env)?.cancel_called()))
}

fn get_cancelled_caught(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::Bool(scope_getset(heap, env)?.cancelled_caught()))
}

fn set_property_value<'a>(
    heap: &Heap,
    call: &'a BoundCall,
    name: &str,
) -> RuntimeResult<&'a Value> {
    if let Some(value) = call.varargs.first() {
        return Ok(value);
    }
    let message = format!("property '{name}' of 'CancelScope' object has no deleter");
    let exception = heap.builtin_exception(
        BuiltinType::AttributeError,
        vec![Value::from(message)],
        None,
    )?;
    Err(heap.raise(exception)?)
}

fn set_deadline(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let scope = scope_getset(heap, env)?;
    let value = set_property_value(heap, &call, "deadline")?;
    scope.set_deadline(deadline_value(heap, value)?);
    Ok(Value::None)
}

fn set_shield(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let scope = scope_getset(heap, env)?;
    scope.set_shield(truthy(heap, set_property_value(heap, &call, "shield")?)?);
    Ok(Value::None)
}

fn task_pending_cancellation(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    match get(heap, arg(&call, "self"))? {
        Resource::Info(task) => Ok(Value::Bool(
            task.upgrade()
                .is_some_and(|task| task.has_pending_cancellation()),
        )),
        _ => Err(RuntimeError::TypeError(
            "expected native AnyIO TaskInfo".into(),
        )),
    }
}

fn task_equal(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let receiver = arg(&call, "self");
    let other = arg(&call, "other");
    if heap.type_of(other)? != heap.type_of(receiver)? {
        return Ok(Value::NotImplemented);
    }
    let left = heap.get_attribute(receiver.clone(), "id")?;
    let right = heap.get_attribute(other.clone(), "id")?;
    pyrustc_web_compat_runtime::compare_values(
        heap,
        left.get()?,
        right.get()?,
        pyrustc_web_compat_runtime::Comparison::Equal,
    )
}

fn task_repr(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let receiver = arg(&call, "self");
    let kind = heap.type_metadata(heap.type_of(receiver)?)?.name;
    let id = heap.get_attribute(receiver.clone(), "id")?;
    let name = heap.get_attribute(receiver.clone(), "name")?;
    let id = representation_value(heap, &id.get()?)?;
    let name = representation_value(heap, &name.get()?)?;
    Ok(Value::from(format!("{kind}(id={id}, name={name})")))
}

fn task_hash(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let id = heap.get_attribute(arg(&call, "self").clone(), "id")?;
    let hash = heap
        .lookup_builtin("hash")?
        .ok_or_else(|| RuntimeError::NameError("name 'hash' is not defined".into()))?;
    let mut arguments = CallArgs::default();
    arguments.positional(id.get()?);
    heap.call_value(hash.get()?, arguments)?.get()
}
