//! The current Linux thread and owner-confined storage used by original threading.
use super::{exact, native_thread_id, native_thread_ident};
use crate::*;
use num_traits::{ToPrimitive, Zero};

const HANDLE_CLASS: &str = "_thread._ThreadHandle";
const LOCAL_CLASS: &str = "_thread._local";
const HANDLE_SLOT: usize = 0;

pub(super) fn initialize(heap: &mut Heap, module: ObjectHandle) -> RuntimeResult<()> {
    let local = if let Some(class) = heap.cached_native_class(LOCAL_CLASS)? {
        class
    } else {
        let class = heap.type_object(TypeMetadata {
            name: "_local".into(),
            module: "_thread".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object)?],
        })?;
        let _class = heap.root(Value::Object(class))?;
        let namespace = heap.dict()?;
        let _namespace = heap.root(Value::Object(namespace))?;
        // Each heap is confined to a single native thread. A local object's
        // dictionary is therefore the dictionary for its owning thread.
        heap.configure_type_slots(class, namespace)?;
        heap.cache_native_class(LOCAL_CLASS, class)?;
        class
    };
    heap.set_attr(module, "_local", Value::Object(local))?;

    let class = if let Some(class) = heap.cached_native_class(HANDLE_CLASS)? {
        class
    } else {
        initialize_handle(heap)?
    };
    heap.set_attr(module, "_ThreadHandle", Value::Object(class))
}

fn initialize_handle(heap: &mut Heap) -> RuntimeResult<ObjectHandle> {
    let class = heap.type_object(TypeMetadata {
        name: "_ThreadHandle".into(),
        module: "_thread".into(),
        bases: vec![heap.builtin_type(BuiltinType::Object)?],
    })?;
    let _class = heap.root(Value::Object(class))?;
    let namespace = heap.dict()?;
    let _namespace = heap.root(Value::Object(namespace))?;
    heap.dict_set(namespace, Value::from("__slots__"), Value::from("ident"))?;
    heap.configure_type_slots(class, namespace)?;
    let getter = heap.builtin_function(NativeFunction {
        code: ident,
        environment: None,
        metadata: FunctionMetadata {
            name: "ident".into(),
            qualname: "_ThreadHandle.ident".into(),
            module: "_thread".into(),
            signature: Signature {
                parameters: vec![Parameter::required("self", ParameterKind::PositionalOnly)],
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    let property = heap.call_value(
        Value::Object(heap.builtin_type(BuiltinType::Property)?),
        CallArgs { arguments: vec![Argument::Positional(Value::Object(getter))] },
    )?;
    heap.set_attr(class, "ident", property.get()?)?;
    for (name, code) in [
        ("is_done", is_done as NativeCode),
        ("_set_done", set_done),
        ("join", join),
        ("__repr__", representation),
    ] {
        let descriptor = if name == "__repr__" {
            heap.slot_wrapper_descriptor(class, name, None, code)?
        } else {
            heap.method_descriptor(class, name, None, code)?
        };
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    heap.cache_native_class(HANDLE_CLASS, class)?;
    Ok(class)
}

#[derive(Clone, Copy)]
struct CurrentThread {
    ident: u64,
    pid: libc::pid_t,
    tid: libc::pid_t,
    done: bool,
}

impl CurrentThread {
    fn read(heap: &Heap, handle: ObjectHandle) -> RuntimeResult<Option<Self>> {
        let Some(value) = heap.instance_slot_value(handle, HANDLE_SLOT)? else {
            return Ok(None);
        };
        let fields = heap.tuple_items(value.object().expect("native thread state"))?;
        let [Value::Int(ident), Value::Int(pid), Value::Int(tid), Value::Bool(done)] =
            fields.as_slice()
        else {
            unreachable!("native thread state contains primitive fields");
        };
        Ok(Some(Self {
            ident: ident.to_u64().expect("pthread identity"),
            pid: pid.to_i32().expect("Linux process ID"),
            tid: tid.to_i32().expect("Linux thread ID"),
            done: *done,
        }))
    }

    fn store(self, heap: &Heap, handle: ObjectHandle) -> RuntimeResult<()> {
        let state = heap.tuple(vec![
            Value::Int(self.ident.into()),
            Value::from(i64::from(self.pid)),
            Value::from(i64::from(self.tid)),
            Value::Bool(self.done),
        ])?;
        heap.store_instance_slot_value(handle, HANDLE_SLOT, Some(Value::Object(state)))
    }

    fn finished(self, heap: &Heap) -> RuntimeResult<bool> {
        if self.done || self.pid != unsafe { libc::getpid() } {
            return Ok(true);
        }
        // Signal zero queries the specific thread in this process without
        // delivering a signal or changing its disposition.
        if unsafe { libc::syscall(libc::SYS_tgkill, self.pid, self.tid, 0) } == 0 {
            return Ok(false);
        }
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            return Ok(true);
        }
        Err(heap.raise(heap.os_error_from_io(error, None, None)?)?)
    }
}

fn native_class(heap: &Heap) -> RuntimeResult<ObjectHandle> {
    heap.cached_native_class(HANDLE_CLASS)?
        .ok_or(RuntimeError::Unsupported("native thread handle type is not initialized"))
}

pub(super) fn make_thread_handle(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    exact(&call, 1)?;
    let ident = heap.native_integer(&call.varargs[0])?
        .ok_or_else(|| RuntimeError::TypeError("ident must be an integer".into()))?;
    let ident = ident.to_u64().ok_or_else(|| {
        RuntimeError::OverflowError("thread ident does not fit in an unsigned 64-bit integer".into())
    })?;
    if ident != native_thread_ident() {
        return Err(RuntimeError::Unsupported("native handles for foreign threads are not supported"));
    }
    let tid = native_thread_id()?.try_into().map_err(|_| {
        RuntimeError::OverflowError("native thread ID does not fit in pid_t".into())
    })?;
    let handle = heap.instance(native_class(heap)?)?;
    let _handle = heap.root(Value::Object(handle))?;
    CurrentThread { ident, pid: unsafe { libc::getpid() }, tid, done: false }.store(heap, handle)?;
    Ok(Value::Object(handle))
}

pub(super) fn main_thread_ident(
    _: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    if !is_process_main()? {
        return Err(RuntimeError::Unsupported("main-thread ident from a foreign heap owner is not supported"));
    }
    Ok(Value::Int(native_thread_ident().into()))
}

pub(super) fn is_main_interpreter(
    _: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    // The executable's main runtime has its heap on the Linux thread-group
    // leader. Independent host-owned heaps cannot join that interpreter.
    Ok(Value::Bool(is_process_main()?))
}

fn is_process_main() -> RuntimeResult<bool> {
    Ok(native_thread_id()? == unsafe { libc::getpid() } as u64)
}

fn receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(env)?.object()
        .ok_or_else(|| RuntimeError::TypeError("expected _ThreadHandle".into()))
}

fn ident(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = call.get("self").expect("bound thread handle getter");
    let class = heap.type_of(value)?;
    if !heap.is_subclass(class, native_class(heap)?)? {
        return Err(RuntimeError::TypeError("expected _ThreadHandle".into()));
    }
    let handle = value.object().expect("native thread handle");
    Ok(Value::Int(CurrentThread::read(heap, handle)?.map_or(0, |thread| thread.ident).into()))
}

fn is_done(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    let thread = CurrentThread::read(heap, receiver(heap, env)?)?;
    let done = thread.map(|thread| thread.finished(heap)).transpose()?.unwrap_or(false);
    Ok(Value::Bool(done))
}

fn set_done(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    let handle = receiver(heap, env)?;
    let mut thread = CurrentThread::read(heap, handle)?
        .ok_or_else(|| RuntimeError::RuntimeError("thread not started".into()))?;
    thread.done = true;
    thread.store(heap, handle)?;
    Ok(Value::None)
}

fn join(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() || call.varargs.len() > 1 {
        return Err(RuntimeError::TypeError("join() accepts at most one positional argument".into()));
    }
    if let Some(timeout) = call.varargs.first().filter(|value| **value != Value::None) {
        let seconds = super::number(heap, timeout.clone())?;
        if seconds.is_nan() {
            return Err(RuntimeError::ValueError("Invalid value NaN (not a number)".into()));
        }
        if !seconds.is_finite() || seconds.abs() >= 9_223_372_036.854_776 {
            return Err(RuntimeError::OverflowError("timestamp out of range for C PyTime_t".into()));
        }
    }
    let thread = CurrentThread::read(heap, receiver(heap, env)?)?
        .ok_or_else(|| RuntimeError::RuntimeError("thread not started".into()))?;
    if thread.finished(heap)? {
        return Ok(Value::None);
    }
    if thread.ident == native_thread_ident() {
        return Err(RuntimeError::RuntimeError("Cannot join current thread".into()));
    }
    Err(RuntimeError::Unsupported("joining foreign native threads is not supported"))
}

fn representation(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    exact(&call, 0)?;
    let handle = receiver(heap, env)?;
    let ident = CurrentThread::read(heap, handle)?.map_or(0, |thread| thread.ident);
    Ok(Value::from(format!("<_thread._ThreadHandle object: ident={ident}>")))
}

pub(super) fn stack_size(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() || call.varargs.len() > 1 {
        return Err(RuntimeError::TypeError("stack_size() accepts at most one positional argument".into()));
    }
    if let Some(value) = call.varargs.first() {
        let size = heap.native_integer(value)?.ok_or_else(|| {
            RuntimeError::TypeError("stack size must be an integer".into())
        })?;
        if size.sign() == num_bigint::Sign::Minus {
            return Err(RuntimeError::ValueError("size must be 0 or a positive value".into()));
        }
        if !size.is_zero() {
            return Err(RuntimeError::Unsupported("custom stacks require Python-managed native workers"));
        }
    }
    // The heap can neither spawn workers nor override their host default stack.
    Ok(Value::from(0))
}
