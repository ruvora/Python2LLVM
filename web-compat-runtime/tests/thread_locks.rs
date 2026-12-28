use pyrustc_web_compat_runtime::*;
use std::{
    sync::{Arc, Barrier},
    time::Duration,
};

fn call(
    heap: &mut Heap,
    object: ObjectHandle,
    name: &str,
    values: Vec<Value>,
) -> RuntimeResult<RootGuard> {
    let method = heap.get_attribute(Value::Object(object), name)?;
    heap.call(
        method.get()?.object().unwrap(),
        CallArgs {
            arguments: values.into_iter().map(Argument::Positional).collect(),
        },
    )
}
fn field(heap: &mut Heap, object: ObjectHandle, name: &str) -> Value {
    heap.get_attribute(Value::Object(object), name)
        .unwrap()
        .get()
        .unwrap()
}

#[test]
fn native_lock_waits_times_out_and_can_be_released_by_another_host_thread() {
    // The native synchronization state is Send + Sync; Heap and Python Value
    // never cross this boundary. This exercises the real Condvar path.
    let lock = Arc::new(NativeThreadLock::new(false));
    assert!(lock.acquire(false, None).unwrap());
    assert!(!lock.acquire(false, None).unwrap());
    let blocked = lock.clone();
    assert!(
        !std::thread::spawn(move || blocked
            .acquire(true, Some(Duration::from_millis(15)))
            .unwrap())
        .join()
        .unwrap()
    );
    let ready = Arc::new(Barrier::new(2));
    let worker = lock.clone();
    let start = ready.clone();
    let task = std::thread::spawn(move || {
        start.wait();
        worker.release().unwrap();
        assert!(worker.acquire(true, Some(Duration::from_secs(2))).unwrap());
        worker.release().unwrap();
    });
    ready.wait();
    task.join().unwrap();
    assert!(!lock.locked().unwrap());
    assert!(
        matches!(lock.release(),Err(RuntimeError::RuntimeError(ref s)) if s=="release unlocked lock")
    );
}

#[test]
fn reentrant_lock_tracks_real_owner_and_restores_recursion_state_after_wakeup() {
    let lock = Arc::new(NativeThreadLock::new(true));
    assert!(lock.acquire(true, None).unwrap());
    assert!(lock.acquire(false, None).unwrap());
    assert_eq!(lock.recursion_count().unwrap(), 2);
    let other = lock.clone();
    std::thread::spawn(move||{
        assert!(!other.owned().unwrap());assert_eq!(other.recursion_count().unwrap(),0);
        assert!(!other.acquire(false,None).unwrap());
        assert!(matches!(other.release(),Err(RuntimeError::RuntimeError(ref s))if s=="cannot release un-acquired lock"));
    }).join().unwrap();
    let saved = lock.release_save().unwrap();
    assert_eq!(saved, (2, native_thread_ident()));
    assert!(!lock.locked().unwrap());
    let other = lock.clone();
    std::thread::spawn(move || {
        assert!(other.acquire(true, None).unwrap());
        other.release().unwrap();
    })
    .join()
    .unwrap();
    lock.acquire_restore(saved.0, saved.1).unwrap();
    assert!(lock.owned().unwrap());
    assert_eq!(lock.recursion_count().unwrap(), 2);
    lock.release().unwrap();
    assert!(lock.locked().unwrap());
    lock.release().unwrap();
    assert!(!lock.locked().unwrap());
}

#[test]
fn native_module_uses_actual_types_descriptors_and_cache_identity_with_spawn_explicitly_pending() {
    let mut heap = Heap::new();
    let module = heap.import_module("_thread").unwrap();
    let handle = module.get().unwrap().object().unwrap();
    assert_eq!(
        heap.import_module("_thread").unwrap().get().unwrap(),
        module.get().unwrap()
    );
    assert_eq!(
        field(&mut heap, handle, "error"),
        Value::Object(heap.builtin_type(BuiltinType::RuntimeError).unwrap())
    );
    assert_eq!(
        field(&mut heap, handle, "LockType"),
        Value::Object(heap.builtin_type(BuiltinType::ThreadLock).unwrap())
    );
    assert_eq!(
        field(&mut heap, handle, "RLock"),
        Value::Object(heap.builtin_type(BuiltinType::ThreadRLock).unwrap())
    );
    let allocate = field(&mut heap, handle, "allocate_lock").object().unwrap();
    let lock = heap.call(allocate, CallArgs::default()).unwrap();
    let h = lock.get().unwrap().object().unwrap();
    assert_eq!(heap.kind(h).unwrap(), ObjectKind::ThreadLock);
    assert_eq!(
        heap.type_of(&lock.get().unwrap()).unwrap(),
        heap.builtin_type(BuiltinType::ThreadLock).unwrap()
    );
    assert_eq!(
        call(&mut heap, h, "acquire", vec![Value::Bool(false)])
            .unwrap()
            .get()
            .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        call(&mut heap, h, "locked", vec![]).unwrap().get().unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        call(&mut heap, h, "release", vec![])
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
    let spawn = field(&mut heap, handle, "start_new_thread")
        .object()
        .unwrap();
    assert!(matches!(
        heap.call(spawn, CallArgs::default()),
        Err(RuntimeError::Unsupported(_))
    ));
    let spec = field(&mut heap, handle, "__spec__").object().unwrap();
    assert_eq!(field(&mut heap, spec, "origin"), Value::from("built-in"));
    // A caller override of the actual cache wins over the native provider.
    heap.dict_set(
        heap.modules_dict().unwrap(),
        Value::from("_thread"),
        Value::from(42i64),
    )
    .unwrap();
    assert_eq!(
        heap.import_module("_thread").unwrap().get().unwrap(),
        Value::from(42i64)
    );
}

#[test]
fn python_rlock_context_save_restore_and_weak_lifetime_do_not_root_native_lock_forever() {
    let mut heap = Heap::new();
    let lock = heap.thread_lock(true).unwrap();
    let root = heap.root(Value::Object(lock)).unwrap();
    let weak = heap.weak_reference(lock).unwrap();
    let weak_handle = weak.get().unwrap().object().unwrap();
    let core = heap.thread_lock_state(lock).unwrap();
    assert_eq!(
        call(&mut heap, lock, "__enter__", vec![])
            .unwrap()
            .get()
            .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        call(&mut heap, lock, "acquire", vec![])
            .unwrap()
            .get()
            .unwrap(),
        Value::Bool(true)
    );
    let saved = call(&mut heap, lock, "_release_save", vec![]).unwrap();
    assert_eq!(
        call(&mut heap, lock, "locked", vec![])
            .unwrap()
            .get()
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        call(
            &mut heap,
            lock,
            "_acquire_restore",
            vec![saved.get().unwrap()]
        )
        .unwrap()
        .get()
        .unwrap(),
        Value::None
    );
    assert_eq!(
        call(&mut heap, lock, "_recursion_count", vec![])
            .unwrap()
            .get()
            .unwrap(),
        Value::from(2i64)
    );
    call(&mut heap, lock, "release", vec![]).unwrap();
    call(
        &mut heap,
        lock,
        "__exit__",
        vec![Value::None, Value::None, Value::None],
    )
    .unwrap();
    assert!(!core.locked().unwrap());
    drop(saved);
    drop(root);
    heap.collect().unwrap();
    assert!(matches!(heap.kind(lock), Err(RuntimeError::StaleHandle(_))));
    assert_eq!(
        heap.weak_reference_target(weak_handle)
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
    // Holding the pure Rust state never retains a collected Python object.
    assert!(core.acquire(false, None).unwrap());
    core.release().unwrap();
}

fn collect_bool(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let environment = environment.unwrap();
    heap.collect()?;
    let exception = heap
        .get_attr(environment, "exception")?
        .unwrap()
        .object()
        .unwrap();
    Err(heap.raise(exception)?)
}
#[test]
fn acquisition_conversion_preserves_callback_exception_identity_and_receiver_across_gc() {
    let mut heap = Heap::new();
    let class = heap
        .type_object(TypeMetadata {
            name: "Blocking".into(),
            module: "tests".into(),
            bases: vec![],
        })
        .unwrap();
    let _class = heap.root(Value::Object(class)).unwrap();
    let state = heap.module("callback").unwrap();
    let _state = heap.root(Value::Object(state)).unwrap();
    let exception = heap
        .builtin_exception(
            BuiltinType::ValueError,
            vec![Value::from("callback body")],
            None,
        )
        .unwrap();
    heap.set_attr(state, "exception", Value::Object(exception))
        .unwrap();
    let function = heap
        .function(NativeFunction {
            code: collect_bool,
            environment: Some(state),
            metadata: FunctionMetadata {
                name: "__bool__".into(),
                qualname: "Blocking.__bool__".into(),
                module: "tests".into(),
                signature: Signature {
                    parameters: vec![Parameter::required("self",ParameterKind::PositionalOrKeyword)],
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.set_attr(class, "__bool__", Value::Object(function))
        .unwrap();
    let argument = heap.instance(class).unwrap();
    let lock = heap.thread_lock(false).unwrap();
    let error = call(&mut heap, lock, "acquire", vec![Value::Object(argument)]).err().unwrap();
    assert!(matches!(error,RuntimeError::Raised(h)if h==exception));
    heap.clear_exception(exception).unwrap();
    assert!(!heap.thread_lock_state(lock).unwrap().locked().unwrap());
}

#[test]
fn nonfinite_and_zero_timeout_errors_are_real_acquisition_errors_without_mutation() {
    let mut heap=Heap::new();let lock=heap.thread_lock(false).unwrap();let _root=heap.root(Value::Object(lock)).unwrap();
    for (timeout,kind,message) in [
        (f64::NAN,BuiltinType::ValueError,"Invalid value NaN (not a number)"),
        (f64::INFINITY,BuiltinType::OverflowError,"timestamp out of range for C PyTime_t"),
        (-2.0,BuiltinType::ValueError,"timeout value must be a non-negative number"),
        // The Linux limit is already near the signed nanosecond clock bound;
        // its +1s input fails clock conversion before the OS wait limit check.
        (thread_timeout_max()+1.0,BuiltinType::OverflowError,if cfg!(windows){"timeout value is too large"}else{"timestamp out of range for C PyTime_t"}),
    ] {
        let error=call(&mut heap,lock,"acquire",vec![Value::Bool(true),Value::Float(timeout)]).err().unwrap();
        assert!(heap.error_matches(&error,kind).unwrap());
        match error {
            RuntimeError::Raised(exception)=>{assert_eq!(heap.exception_info(exception).unwrap().arguments[0],Value::from(message));heap.clear_exception(exception).unwrap();}
            RuntimeError::ValueError(actual)|RuntimeError::OverflowError(actual)=>assert_eq!(actual,message),
            other=>panic!("unexpected acquisition error: {other:?}"),
        }
        assert!(!heap.thread_lock_state(lock).unwrap().locked().unwrap());
    }
    assert_eq!(call(&mut heap,lock,"acquire",vec![Value::Bool(true),Value::Float(0.0)]).unwrap().get().unwrap(),Value::Bool(true));
    assert_eq!(call(&mut heap,lock,"acquire",vec![Value::Bool(true),Value::Float(0.0)]).unwrap().get().unwrap(),Value::Bool(false));
    call(&mut heap,lock,"release",vec![]).unwrap();
}
