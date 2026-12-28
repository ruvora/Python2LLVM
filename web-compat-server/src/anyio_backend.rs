//! Owner-thread backend selected by the original AnyIO through sniffio.
use crate::{asgi_tasks, protocol_error};
use pyrustc_web_compat_runtime::*;
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
};

mod primitives;

const MODULE: &str = "anyio._backends._pyrustc";
const REGISTERED: &str = "\0pyrustc_anyio_registered";

#[derive(Clone)]
enum Resource {
    Event(Rc<asgi_tasks::Event>),
    Group(Rc<asgi_tasks::TaskGroup>),
    Scope(Rc<asgi_tasks::CancelScope>),
    Info(Weak<asgi_tasks::Task>),
}

struct Objects {
    token: RootGuard,
    resources: HashMap<ObjectHandle, Resource>,
    allocations: usize,
}

thread_local! {
    static ACTIVE: RefCell<HashMap<u64, Objects>> = RefCell::new(HashMap::new());
}

pub(crate) struct BackendRun(u64);

impl Drop for BackendRun {
    fn drop(&mut self) {
        let _ = ACTIVE.try_with(|active| {
            let objects = active.borrow_mut().remove(&self.0);
            drop(objects);
        });
    }
}

pub(crate) fn begin(heap: &Heap, server_module: ObjectHandle) -> RuntimeResult<Option<BackendRun>> {
    let modules = heap.modules_dict()?;
    if heap.dict_get(modules, &Value::from("anyio"))?.is_none() {
        return Ok(None);
    }
    let sniffio = heap.native_host_scope(|heap| match heap.import_module("sniffio") {
        Ok(_) => Ok(true),
        Err(error) if heap.error_matches(&error, BuiltinType::ModuleNotFoundError)? => {
            if let RuntimeError::Raised(exception) = error {
                heap.clear_exception(exception)?;
            }
            Ok(false)
        }
        Err(error) => Err(error),
    })?;
    if !sniffio {
        return Ok(None);
    }
    if heap.get_attr(server_module, REGISTERED)?.is_none() {
        heap.register_module(
            ModuleSpec {
                name: MODULE.into(),
                filename: None,
                package: "anyio._backends".into(),
                search_paths: None,
            },
            initialize,
        )?;
        heap.set_attr(server_module, REGISTERED, Value::Bool(true))?;
    }
    let token = heap.root(Value::Object(
        heap.instance(heap.builtin_type(BuiltinType::Object)?)?,
    ))?;
    ACTIVE.with(|active| {
        let mut active = active.borrow_mut();
        if active.contains_key(&heap.id()) {
            return Err(protocol_error(
                "native AnyIO backend is already serving on this heap",
            ));
        }
        active.insert(
            heap.id(),
            Objects {
                token,
                resources: HashMap::new(),
                allocations: 0,
            },
        );
        Ok(Some(BackendRun(heap.id())))
    })
}

pub(crate) fn activate(heap: &mut Heap) -> RuntimeResult<()> {
    if !ACTIVE.with(|active| active.borrow().contains_key(&heap.id())) {
        return Ok(());
    }
    let sniffio = heap.import_module("sniffio")?;
    let variable = heap.get_attribute(sniffio.get()?, "current_async_library_cvar")?;
    let handle = variable
        .get()?
        .object()
        .ok_or_else(|| protocol_error("sniffio has no context variable"))?;
    heap.context_var_set(handle, Value::from("pyrustc"))?;
    Ok(())
}

fn insert(heap: &Heap, class: ObjectHandle, value: Resource) -> RuntimeResult<Value> {
    let handle = heap.instance(class)?;
    let _handle = heap.root(Value::Object(handle))?;
    ACTIVE.with(|active| {
        let mut active = active.borrow_mut();
        let objects = active
            .get_mut(&heap.id())
            .ok_or_else(|| protocol_error("no native AnyIO backend is active"))?;
        objects.allocations = objects.allocations.wrapping_add(1);
        if objects.allocations % 128 == 0 {
            objects.resources.retain(|handle, _| {
                !matches!(heap.kind(*handle), Err(RuntimeError::StaleHandle(_)))
            });
        }
        objects.resources.insert(handle, value);
        Ok(Value::Object(handle))
    })
}

fn get(heap: &Heap, value: &Value) -> RuntimeResult<Resource> {
    heap.validate(value)?;
    let handle = value
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected native AnyIO resource".into()))?;
    ACTIVE.with(|active| {
        active
            .borrow()
            .get(&heap.id())
            .and_then(|objects| objects.resources.get(&handle))
            .cloned()
            .ok_or_else(|| protocol_error("native AnyIO resource has no active server"))
    })
}

fn class(heap: &mut Heap, name: &str) -> RuntimeResult<ObjectHandle> {
    let module = heap.import_module(MODULE)?;
    heap.get_attribute(module.get()?, name)?
        .get()?
        .object()
        .ok_or_else(|| protocol_error(format!("native AnyIO backend has no {name} type")))
}

fn make_type(heap: &Heap, name: &str, base: BuiltinType) -> RuntimeResult<ObjectHandle> {
    let class = heap.type_object(TypeMetadata {
        name: name.into(),
        module: MODULE.into(),
        bases: vec![heap.builtin_type(base)?],
    })?;
    let _class = heap.root(Value::Object(class))?;
    heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type)?))?;
    heap.set_attr(class, "__module__", Value::from(MODULE))?;
    Ok(class)
}

fn install_method(
    heap: &Heap,
    class: ObjectHandle,
    name: &str,
    code: NativeCode,
    signature: Signature,
) -> RuntimeResult<()> {
    install_function(heap, class, name, code, signature, false)
}

fn install_function(
    heap: &Heap,
    class: ObjectHandle,
    name: &str,
    code: NativeCode,
    signature: Signature,
    static_method: bool,
) -> RuntimeResult<()> {
    let function = heap.function(NativeFunction {
        code,
        environment: None,
        metadata: FunctionMetadata {
            name: name.into(),
            qualname: format!("{}.{name}", heap.type_metadata(class)?.name),
            module: MODULE.into(),
            signature,
            ..Default::default()
        },
    })?;
    let _function = heap.root(Value::Object(function))?;
    let value = if static_method {
        heap.static_method(function)?
    } else {
        function
    };
    heap.set_attr(class, name, Value::Object(value))
}

fn initialize(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment.ok_or_else(|| protocol_error("native AnyIO backend has no module"))?;
    let backend = make_type(heap, "PyrustcBackend", BuiltinType::Object)?;
    let _backend = heap.root(Value::Object(backend))?;
    let event = make_type(heap, "Event", BuiltinType::Object)?;
    let _event = heap.root(Value::Object(event))?;
    let cancelled = make_type(heap, "CancelledError", BuiltinType::BaseException)?;
    let _cancelled = heap.root(Value::Object(cancelled))?;
    heap.set_attr(module, "backend_class", Value::Object(backend))?;
    heap.set_attr(module, "Event", Value::Object(event))?;
    heap.set_attr(module, "CancelledError", Value::Object(cancelled))?;
    primitives::install(heap, module)?;

    let receiver = Signature {
        parameters: vec![Parameter::required("self", ParameterKind::PositionalOnly)],
        ..Default::default()
    };
    for (name, code) in [
        ("set", event_set as NativeCode),
        ("is_set", event_is_set),
        ("wait", event_wait),
    ] {
        install_method(heap, event, name, code, receiver.clone())?;
    }
    for (name, code) in [
        (
            "create_task_group",
            primitives::new_task_group as NativeCode,
        ),
        ("create_event", create_event),
        ("get_current_task", primitives::get_current_task),
        ("cancelled_exception_class", cancelled_class),
        ("checkpoint", checkpoint),
        ("cancel_shielded_checkpoint", shielded_checkpoint),
        ("checkpoint_if_cancelled", checkpoint_if_cancelled),
        ("current_time", current_time),
        ("current_token", current_token),
    ] {
        install_function(heap, backend, name, code, Signature::default(), true)?;
    }
    let optional = ParameterKind::PositionalOrKeyword;
    install_function(
        heap,
        backend,
        "sleep",
        sleep,
        Signature {
            parameters: vec![Parameter::required("delay", optional)],
            ..Default::default()
        },
        true,
    )?;
    install_function(
        heap,
        backend,
        "create_cancel_scope",
        primitives::new_cancel_scope,
        Signature {
            parameters: vec![
                Parameter::defaulted("deadline", optional, Value::Float(f64::INFINITY)),
                Parameter::defaulted("shield", optional, Value::Bool(false)),
            ],
            ..Default::default()
        },
        true,
    )?;
    Ok(Value::None)
}

fn create_event(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let class = class(heap, "Event")?;
    insert(heap, class, Resource::Event(asgi_tasks::Event::new()))
}

fn event(heap: &Heap, call: &BoundCall) -> RuntimeResult<Rc<asgi_tasks::Event>> {
    match get(heap, call.get("self").expect("bound event receiver"))? {
        Resource::Event(event) => Ok(event),
        _ => Err(RuntimeError::TypeError(
            "expected native AnyIO event".into(),
        )),
    }
}

fn event_set(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    event(heap, &call)?.set();
    Ok(Value::None)
}

fn event_is_set(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Bool(event(heap, &call)?.is_set()))
}

fn event_wait(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    event(heap, &call)?.wait(heap)
}

fn cancelled_class(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    class(heap, "CancelledError").map(Value::Object)
}

fn checkpoint(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    asgi_tasks::checkpoint(heap, false)
}

fn shielded_checkpoint(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    asgi_tasks::checkpoint(heap, true)
}

fn checkpoint_if_cancelled(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    asgi_tasks::checkpoint_if_cancelled(heap)
}

fn current_time(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Float(asgi_tasks::current_time()))
}

fn current_token(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    ACTIVE.with(|active| {
        active
            .borrow()
            .get(&heap.id())
            .ok_or_else(|| protocol_error("no native AnyIO backend is active"))?
            .token
            .get()
    })
}

fn sleep(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let delay = call.get("delay").expect("bound sleep delay");
    let mut args = CallArgs::default();
    args.positional(delay.clone());
    let delay = heap.call(heap.builtin_type(BuiltinType::Float)?, args)?;
    let Value::Float(delay) = delay.get()? else {
        return Err(RuntimeError::TypeError("sleep delay must be real".into()));
    };
    asgi_tasks::sleep(heap, delay)
}
