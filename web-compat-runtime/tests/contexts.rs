use pyrustc_web_compat_runtime::*;

fn native(heap: &Heap, code: NativeCode, env: ObjectHandle) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment: Some(env),
        metadata: FunctionMetadata {
            signature: Signature {
                varargs: Some("args".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })
    .unwrap()
}
fn typ(heap: &Heap, name: &str) -> ObjectHandle {
    heap.type_object(TypeMetadata {
        name: name.into(),
        module: "__main__".into(),
        bases: vec![],
    })
    .unwrap()
}
fn attr(heap: &Heap, env: ObjectHandle, name: &str) -> Value {
    heap.get_attr(env, name).unwrap().unwrap()
}
fn log(heap: &Heap, env: ObjectHandle, name: &str) -> RuntimeResult<()> {
    heap.list_append(attr(heap, env, "log").object().unwrap(), Value::from(name))
}
fn logs(heap: &Heap, env: ObjectHandle) -> Vec<String> {
    heap.list_items(attr(heap, env, "log").object().unwrap())
        .unwrap()
        .into_iter()
        .map(|value| {
            let Value::Unicode(value) = value else {
                panic!()
            };
            value.to_string()
        })
        .collect()
}
fn enter(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "enter")?;
    let mode = attr(heap, env, "mode");
    if mode == Value::from("enter-error") {
        return Err(heap.raise(attr(heap, env, "exit_error").object().unwrap())?);
    }
    if mode == Value::from("mutate-exit") {
        let class = attr(heap, env, "manager_class").object().unwrap();
        heap.set_attr(class, "__exit__", Value::None)?;
    }
    let value = heap.list(vec![Value::from("entered")])?;
    heap.collect()?;
    Ok(Value::Object(value))
}
fn exit(heap: &mut Heap, env: Option<ObjectHandle>, arguments: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "exit")?;
    let values = &arguments.varargs[arguments.varargs.len() - 3..];
    let triple = heap.list(values.to_vec())?;
    heap.set_attr(env, "triple", Value::Object(triple))?;
    heap.set_attr(
        env,
        "active",
        heap.active_exception()?
            .map(Value::Object)
            .unwrap_or(Value::None),
    )?;
    heap.collect()?;
    match attr(heap, env, "mode") {
        Value::Unicode(mode) if mode.as_ref() == "exit-error" => {
            Err(heap.raise(attr(heap, env, "exit_error").object().unwrap())?)
        }
        Value::Unicode(mode) if mode.as_ref() == "bare" => Err(heap.reraise()?),
        _ => Ok(attr(heap, env, "exit_result")),
    }
}
fn bool_result(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "bool")?;
    heap.set_attr(
        env,
        "bool_active",
        heap.active_exception()?
            .map(Value::Object)
            .unwrap_or(Value::None),
    )?;
    heap.collect()?;
    if attr(heap, env, "mode") == Value::from("bool-error") {
        return Err(heap.raise(attr(heap, env, "exit_error").object().unwrap())?);
    }
    Ok(attr(heap, env, "truth"))
}
fn descriptor_get(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let descriptor = arguments.varargs[0].object().unwrap();
    let Value::Unicode(name) = heap.get_attr(descriptor, "name")?.unwrap() else {
        panic!()
    };
    log(heap, env, &format!("get {name}"))?;
    heap.collect()?;
    Ok(heap.get_attr(descriptor, "target")?.unwrap())
}
struct Fixture {
    heap: Heap,
    env: ObjectHandle,
    manager: Value,
    error: ObjectHandle,
    exit_error: ObjectHandle,
}
fn fixture(mode: &str, truth: bool, descriptors: bool) -> Fixture {
    let heap = Heap::new();
    let env = heap.module("context_fixture").unwrap();
    let log = heap.list(vec![]).unwrap();
    heap.set_attr(env, "log", Value::Object(log)).unwrap();
    heap.set_attr(env, "mode", Value::from(mode)).unwrap();
    heap.set_attr(env, "truth", Value::Bool(truth)).unwrap();
    let error = heap
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("body")], None)
        .unwrap();
    let exit_error = heap
        .builtin_exception(BuiltinType::TypeError, vec![Value::from("exit")], None)
        .unwrap();
    heap.set_attr(env, "error", Value::Object(error)).unwrap();
    heap.set_attr(env, "exit_error", Value::Object(exit_error))
        .unwrap();
    let truth_class = typ(&heap, "Truth");
    let function = native(&heap, bool_result, env);
    heap.set_attr(truth_class, "__bool__", Value::Object(function))
        .unwrap();
    let truth_value = heap.instance(truth_class).unwrap();
    heap.set_attr(env, "exit_result", Value::Object(truth_value))
        .unwrap();
    let class = typ(&heap, "C");
    heap.set_attr(env, "manager_class", Value::Object(class))
        .unwrap();
    for (name, code) in [("enter", enter as NativeCode), ("exit", exit)] {
        let function = native(&heap, code, env);
        let method = if descriptors {
            let descriptor_class = typ(&heap, "Descriptor");
            let get = native(&heap, descriptor_get, env);
            heap.set_attr(descriptor_class, "__get__", Value::Object(get))
                .unwrap();
            let descriptor = heap.instance(descriptor_class).unwrap();
            heap.set_attr(descriptor, "name", Value::from(name))
                .unwrap();
            heap.set_attr(descriptor, "target", Value::Object(function))
                .unwrap();
            descriptor
        } else {
            function
        };
        heap.set_attr(class, &format!("__{name}__"), Value::Object(method))
            .unwrap();
    }
    let manager = Value::Object(heap.instance(class).unwrap());
    Fixture {
        heap,
        env,
        manager,
        error,
        exit_error,
    }
}
fn incoming(f: &Fixture) -> CapturedFlow {
    fn body(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
        let env = env.unwrap();
        let globals = heap.module_dict(env)?;
        let locals = heap.dict()?;
        heap.set_frame_source(
            "context_fixture.py",
            "body",
            1,
            2,
            Value::Object(globals),
            Value::Object(locals),
        )?;
        Err(heap.raised_value(attr(heap, env, "error"), None)?)
    }
    let callback = native(&f.heap, body, f.env);
    let mut facade = f.heap.clone();
    CapturedFlow::new(
        &f.heap,
        Err(facade.call(callback, CallArgs::default()).err().unwrap()),
    )
    .unwrap()
}
fn summary(mode: &str, truth: bool, exception: bool, descriptors: bool) -> serde_json::Value {
    use serde_json::json;
    let f = fixture(mode, truth, descriptors);
    let entry = match enter_context(&f.heap, f.manager.clone()) {
        Ok(entry) => entry,
        Err(RuntimeError::Raised(error)) => {
            return json!({"events":logs(&f.heap,f.env),"enter_error_identity":error==f.exit_error});
        }
        Err(error) => panic!("{error:?}"),
    };
    let entered = entry.entered_value().unwrap().object().unwrap();
    let flow = if exception {
        incoming(&f)
    } else {
        CapturedFlow::new(&f.heap, Ok(Flow::Return(Value::from(42i64)))).unwrap()
    };
    let outcome = complete_context(&f.heap, &entry, flow).unwrap();
    let flow = match outcome.outcome {
        Ok(Flow::Next) => "next",
        Ok(Flow::Return(_)) => "return",
        Err(RuntimeError::Raised(error)) if error == f.error => "body",
        Err(RuntimeError::Raised(error)) if error == f.exit_error => "exit",
        other => panic!("{other:?}"),
    };
    let triple = f
        .heap
        .list_items(attr(&f.heap, f.env, "triple").object().unwrap())
        .unwrap();
    json!({"events":logs(&f.heap,f.env),"flow":flow,"entered_alive":f.heap.list_items(entered).unwrap()==vec![Value::from("entered")],"triple":if exception{vec![triple[0]==Value::Object(f.heap.builtin_type(BuiltinType::ValueError).unwrap()),triple[1]==Value::Object(f.error),triple[2].object().is_some()&&triple[2].object()==f.heap.exception_info(f.error).unwrap().traceback]}else{vec![triple==vec![Value::None;3]]},"active_body":attr(&f.heap,f.env,"active")==if exception{Value::Object(f.error)}else{Value::None},"active_restored":f.heap.active_exception().unwrap().is_none(),"new_error_context":if flow=="exit"{f.heap.exception_info(f.exit_error).unwrap().context==Some(f.error)}else{false}})
}
pub fn observations() -> serde_json::Value {
    let mut result = serde_json::Map::new();
    for (name, mode, truth, exception, descriptors) in [
        ("descriptor_order", "normal", false, false, true),
        ("normal_no_truth", "normal", true, false, false),
        ("propagate", "normal", false, true, false),
        ("suppress", "normal", true, true, false),
        ("exit_raises", "exit-error", false, true, false),
        ("truth_raises", "bool-error", false, true, false),
        ("bare_exit", "bare", false, true, false),
        ("saved_exit", "mutate-exit", false, false, false),
        ("enter_failure", "enter-error", false, false, false),
    ] {
        result.insert(name.into(), summary(mode, truth, exception, descriptors));
    }
    serde_json::Value::Object(result)
}
#[test]
fn descriptor_lookup_order_saved_exit_suppression_and_exception_identity() {
    let result = observations();
    assert_eq!(
        result["descriptor_order"]["events"],
        serde_json::json!(["get exit", "get enter", "enter", "exit"])
    );
    assert_eq!(
        result["normal_no_truth"]["events"],
        serde_json::json!(["enter", "exit"])
    );
    assert_eq!(result["suppress"]["flow"], "next");
    assert_eq!(result["propagate"]["flow"], "body");
    assert_eq!(result["bare_exit"]["flow"], "body");
    assert_eq!(result["saved_exit"]["flow"], "return");
    assert_eq!(result["exit_raises"]["new_error_context"], true);
    assert_eq!(result["truth_raises"]["new_error_context"], true);
    assert_eq!(
        result["enter_failure"]["events"],
        serde_json::json!(["enter"])
    );
}

#[test]
fn nonexception_control_flows_do_not_test_exit_result_and_internal_failures_are_not_swallowed() {
    for next in [
        Flow::Next,
        Flow::Return(Value::None),
        Flow::Break,
        Flow::Continue,
    ] {
        let f = fixture("bool-error", true, false);
        let entry = enter_context(&f.heap, f.manager.clone()).unwrap();
        let flow = CapturedFlow::new(&f.heap, Ok(next.clone())).unwrap();
        let outcome = complete_context(&f.heap, &entry, flow).unwrap();
        assert_eq!(
            std::mem::discriminant(outcome.outcome.as_ref().unwrap()),
            std::mem::discriminant(&next)
        );
        assert_eq!(logs(&f.heap, f.env), vec!["enter", "exit"]);
    }
    for mode in ["normal", "exit-error", "bool-error"] {
        let f = fixture(mode, true, false);
        let entry = enter_context(&f.heap, f.manager.clone()).unwrap();
        let flow = CapturedFlow::new(&f.heap, Err(RuntimeError::Unsupported("compiler boundary")))
            .unwrap();
        let outcome = complete_context(&f.heap, &entry, flow).unwrap();
        assert!(matches!(
            outcome.outcome,
            Err(RuntimeError::Unsupported("compiler boundary"))
        ));
        assert_eq!(logs(&f.heap, f.env), vec!["enter", "exit"]);
    }
}

#[test]
fn real_traceback_is_passed_and_preserved_even_when_exit_collects() {
    let mut f = fixture("normal", false, false);
    fn body(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
        let env = env.unwrap();
        let globals = heap.module_dict(env)?;
        let locals = heap.dict()?;
        heap.set_frame_source(
            "context_fixture.py",
            "body",
            1,
            2,
            Value::Object(globals),
            Value::Object(locals),
        )?;
        let error = attr(heap, env, "error");
        Err(heap.raised_value(error, None)?)
    }
    let function = native(&f.heap, body, f.env);
    let error = f.heap.call(function, CallArgs::default()).err().unwrap();
    let tb = f.heap.exception_info(f.error).unwrap().traceback.unwrap();
    let entry = enter_context(&f.heap, f.manager.clone()).unwrap();
    let flow = CapturedFlow::new(&f.heap, Err(error)).unwrap();
    let outcome = complete_context(&f.heap, &entry, flow).unwrap();
    assert!(matches!(outcome.outcome,Err(RuntimeError::Raised(error))if error==f.error));
    let triple = f
        .heap
        .list_items(attr(&f.heap, f.env, "triple").object().unwrap())
        .unwrap();
    assert_eq!(triple[2], Value::Object(tb));
    assert_eq!(f.heap.exception_info(f.error).unwrap().traceback, Some(tb));
    assert_eq!(f.heap.traceback_info(tb).unwrap().lineno, 2);
}

#[test]
fn cleanup_keeps_pending_return_and_outer_active_exception_roots_alive() {
    let f = fixture("normal", false, false);
    let old = f
        .heap
        .builtin_exception(BuiltinType::IndexError, vec![], None)
        .unwrap();
    let _outer = f.heap.enter_exception(old).unwrap();
    let entry = enter_context(&f.heap, f.manager.clone()).unwrap();
    let returned = f.heap.list(vec![Value::from("return-root")]).unwrap();
    let flow = CapturedFlow::new(&f.heap, Ok(Flow::Return(Value::Object(returned)))).unwrap();
    let outcome = complete_context(&f.heap, &entry, flow).unwrap();
    assert_eq!(attr(&f.heap, f.env, "active"), Value::Object(old));
    assert_eq!(f.heap.active_exception().unwrap(), Some(old));
    assert!(matches!(&outcome.outcome,Ok(Flow::Return(Value::Object(handle)))if *handle==returned));
    assert_eq!(
        f.heap.list_items(returned).unwrap(),
        vec![Value::from("return-root")]
    );
    drop(outcome);
    f.heap.collect().unwrap();
    assert!(matches!(
        f.heap.kind(returned),
        Err(RuntimeError::StaleHandle(_))
    ));
}

#[test]
fn missing_methods_none_callables_and_instance_shadowing_match_type_lookup() {
    let heap = Heap::new();
    let env = heap.module("missing").unwrap();
    let class = typ(&heap, "C");
    let manager = heap.instance(class).unwrap();
    for (name, expected) in [("__exit__", "__exit__"), ("__enter__", "__enter__")] {
        let error = match enter_context(&heap, Value::Object(manager)) {
            Err(error) => error,
            _ => panic!(),
        };
        assert_eq!(
            error,
            RuntimeError::TypeError(format!(
                "'C' object does not support the context manager protocol (missed {expected} method)"
            ))
        );
        let function = native(&heap, enter, env);
        heap.set_attr(class, name, Value::Object(function)).unwrap();
    }
    heap.set_attr(class, "__enter__", Value::None).unwrap();
    assert!(
        matches!(enter_context(&heap,Value::Object(manager)),Err(RuntimeError::TypeError(message))if message=="'NoneType' object is not callable")
    );
    let f = fixture("normal", false, false);
    let handle = f.manager.object().unwrap();
    f.heap.set_attr(handle, "__enter__", Value::None).unwrap();
    f.heap.set_attr(handle, "__exit__", Value::None).unwrap();
    let entry = enter_context(&f.heap, f.manager.clone()).unwrap();
    let flow = CapturedFlow::new(&f.heap, Ok(Flow::Next)).unwrap();
    assert!(complete_context(&f.heap, &entry, flow).unwrap().is_next());
}

#[test]
fn suspension_snapshot_restores_original_exit_and_entered_alias_without_reentry() {
    let f = fixture("normal", true, true);
    let entry = enter_context(&f.heap, f.manager.clone()).unwrap();
    let entered = entry.entered_value().unwrap();
    let values = entry.suspension_values().unwrap();
    let stored = f.heap.list(values.clone()).unwrap();
    fn resume(_: &mut Heap, _: ObjectHandle, _: ResumeInput) -> RuntimeResult<ResumeOutcome> {
        Ok(ResumeOutcome::Return(Value::None))
    }
    let locals = f.heap.locals_storage(vec![]).unwrap();
    let mut code = NativeCodeMetadata::new("context_fixture.py", "paused", "paused", 1);
    code.flags = 35;
    let owner = f
        .heap
        .generator_new_resumable(resume, code, f.env, locals, 0, 1)
        .unwrap();
    let owner_root = f.heap.root(Value::Object(owner)).unwrap();
    f.heap
        .resumable_set_temp(owner, 0, Value::Object(stored))
        .unwrap();
    // This forms owner -> saved context -> manager -> owner. A suspension
    // snapshot must store values rather than permanent RootGuards.
    f.heap
        .set_attr(f.manager.object().unwrap(), "owner", Value::Object(owner))
        .unwrap();
    drop(entry);
    // Both class methods become unusable; cleanup must use the saved binding.
    let class = attr(&f.heap, f.env, "manager_class").object().unwrap();
    f.heap.set_attr(class, "__enter__", Value::None).unwrap();
    f.heap.set_attr(class, "__exit__", Value::None).unwrap();
    f.heap.collect().unwrap();
    let values = f
        .heap
        .list_items(
            f.heap
                .resumable_get_temp(owner, 0)
                .unwrap()
                .object()
                .unwrap(),
        )
        .unwrap();
    let restored = ContextEntry::from_suspension_values(&f.heap, &values).unwrap();
    assert_eq!(restored.entered_value().unwrap(), entered);
    f.heap.resumable_clear_temp(owner, 0).unwrap();
    f.heap.collect().unwrap();
    let flow = CapturedFlow::new(&f.heap, Err(f.heap.raise(f.error).unwrap())).unwrap();
    assert!(
        complete_context(&f.heap, &restored, flow)
            .unwrap()
            .is_next()
    );
    assert_eq!(
        logs(&f.heap, f.env),
        vec!["get exit", "get enter", "enter", "exit", "bool"]
    );
    drop(restored);
    drop(owner_root);
    f.heap.collect().unwrap();
    assert!(matches!(
        f.heap.kind(owner),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        f.heap.kind(stored),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        f.heap.kind(entered.object().unwrap()),
        Err(RuntimeError::StaleHandle(_))
    ));
}

#[test]
fn suspension_snapshot_rejects_arity_foreign_and_stale_values_without_hidden_roots() {
    let heap = Heap::new();
    assert!(matches!(
        ContextEntry::from_suspension_values(&heap, &[Value::None, Value::None]),
        Err(RuntimeError::Unsupported(
            "invalid context suspension snapshot"
        ))
    ));
    let foreign_heap = Heap::new();
    let foreign = foreign_heap.list(vec![]).unwrap();
    let roots = heap.collect().unwrap().roots;
    // The first temporary RootGuard succeeds before the later foreign value
    // fails; that temporary must be dropped on the error path.
    let manager = heap.list(vec![]).unwrap();
    assert!(matches!(
        ContextEntry::from_suspension_values(
            &heap,
            &[Value::Object(manager), Value::Object(foreign), Value::None]
        ),
        Err(RuntimeError::ForeignHeap { .. })
    ));
    assert_eq!(heap.collect().unwrap().roots, roots);
    assert!(matches!(
        heap.kind(manager),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        AsyncContextEntry::from_suspension_values(
            &heap,
            &[Value::None, Value::None, Value::Object(manager)]
        ),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert_eq!(heap.collect().unwrap().roots, roots);
}
