use pyrustc_web_compat_runtime::*;
use std::ops::ControlFlow;

fn value(heap: &Heap, env: ObjectHandle, name: &str) -> RuntimeResult<Value> {
    heap.get_attr(env, name)?
        .ok_or(RuntimeError::Unsupported("test fixture value missing"))
}
fn log(heap: &Heap, env: ObjectHandle, text: &str) -> RuntimeResult<()> {
    heap.list_append(
        value(heap, env, "log")?.object().unwrap(),
        Value::from(text),
    )
}
fn mode(heap: &Heap, env: ObjectHandle) -> String {
    let Value::Unicode(s) = value(heap, env, "mode").unwrap() else {
        panic!()
    };
    s.to_string()
}
fn function(heap: &Heap, env: ObjectHandle, code: NativeCode) -> RuntimeResult<ObjectHandle> {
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
}
fn class(heap: &Heap, name: &str) -> ObjectHandle {
    heap.type_object(TypeMetadata {
        name: name.into(),
        module: "__main__".into(),
        bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
    })
    .unwrap()
}
fn child(heap: &mut Heap, c: ObjectHandle, input: ResumeInput) -> RuntimeResult<ResumeOutcome> {
    let info = heap.coroutine_info(c)?;
    let env = info.globals.unwrap();
    let locals = info.locals.unwrap();
    let Value::Unicode(tag) = heap.locals_get(locals, &Value::from("tag"))?.unwrap() else {
        panic!()
    };
    let tag = tag.to_string();
    let label = if heap.resumable_pc(c)? == 0 {
        "start"
    } else {
        "resume"
    };
    log(heap, env, &format!("{tag}.{label}"))?;
    heap.set_attr(
        env,
        &format!("{tag}_{label}_active"),
        heap.active_exception()?
            .map(Value::Object)
            .unwrap_or(Value::None),
    )?;
    heap.collect()?;
    if heap.resumable_pc(c)? == 0 {
        heap.resumable_set_pc(c, 1)?;
        return Ok(ResumeOutcome::AwaitYield(Value::from(
            format!("{tag}-yield").as_str(),
        )));
    }
    resume_input_value(heap, input)?;
    if tag == "exit" && mode(heap, env) == "exiterror" {
        return Err(heap.raise(value(heap, env, "exit_error")?.object().unwrap())?);
    }
    Ok(ResumeOutcome::Return(value(
        heap,
        env,
        if tag == "enter" { "entered" } else { "result" },
    )?))
}
fn make_child(heap: &Heap, env: ObjectHandle, tag: &str) -> RuntimeResult<Value> {
    let locals = heap.locals_storage(vec!["tag".into()])?;
    heap.locals_set(locals, Value::from("tag"), Value::from(tag))?;
    let mut meta = NativeCodeMetadata::new("async_context_fixture.py", tag, tag, 1);
    meta.flags = 131;
    Ok(Value::Object(
        heap.coroutine_new_resumable(child, meta, env, locals, 0, 0)?,
    ))
}
fn enter(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "enter.call")?;
    if mode(heap, env) == "enterbad" {
        return Ok(Value::from(7i64));
    }
    make_child(heap, env, "enter")
}
fn exit(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "exit.call")?;
    let args = heap.tuple(call.varargs)?;
    heap.set_attr(env, "exit_args", Value::Object(args))?;
    if mode(heap, env) == "exitbad" {
        return Ok(Value::from(7i64));
    }
    make_child(heap, env, "exit")
}
fn replacement(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    panic!("saved bound exit was replaced")
}
fn boolean(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    log(heap, env, "truth")?;
    heap.set_attr(
        env,
        "truth_active",
        heap.active_exception()?
            .map(Value::Object)
            .unwrap_or(Value::None),
    )?;
    heap.collect()?;
    if mode(heap, env) == "trutherror" {
        return Err(heap.raise(value(heap, env, "exit_error")?.object().unwrap())?);
    }
    Ok(value(heap, env, "suppress")?)
}
fn clear_await(heap: &Heap, c: ObjectHandle) -> RuntimeResult<()> {
    heap.resumable_set_awaiting(c, None)?;
    heap.resumable_clear_temp(c, 3)?;
    heap.resumable_clear_temp(c, 4)
}
fn save_pair(heap: &Heap, c: ObjectHandle, pair: AsyncContextAwait) -> RuntimeResult<()> {
    heap.resumable_set_temp(c, 3, pair.iterator.get()?)?;
    heap.resumable_set_temp(c, 4, pair.awaitable.get()?)
}
fn body(heap: &mut Heap, c: ObjectHandle, mut input: ResumeInput) -> RuntimeResult<ResumeOutcome> {
    let env = heap.coroutine_info(c)?.globals.unwrap();
    loop {
        match heap.resumable_pc(c)? {
            0 => {
                let acquired = acquire_async_context_enter(heap, value(heap, env, "manager")?)?;
                heap.resumable_set_temp(c, 0, acquired.manager.get()?)?;
                heap.resumable_set_temp(c, 1, acquired.exit.get()?)?;
                heap.resumable_set_temp(c, 2, Value::None)?;
                heap.resumable_set_temp(c, 3, acquired.iterator.get()?)?;
                heap.resumable_set_temp(c, 4, acquired.awaitable.get()?)?;
                heap.set_attr(env, "manager", Value::None)?;
                heap.resumable_set_pc(c, 1)?;
            }
            1 => {
                let iterator = heap.resumable_get_temp(c, 3)?;
                match resume_await_step(heap, &iterator, input) {
                    Ok(AwaitStep::Yield(v)) => {
                        heap.resumable_set_awaiting(c, Some(heap.resumable_get_temp(c, 4)?))?;
                        return Ok(ResumeOutcome::AwaitYield(v));
                    }
                    Err(e) => {
                        for i in 0..5 {
                            heap.resumable_clear_temp(c, i)?;
                        }
                        heap.resumable_set_awaiting(c, None)?;
                        return Err(e);
                    }
                    Ok(AwaitStep::Return(v)) => {
                        heap.resumable_set_temp(c, 2, v.clone())?;
                        heap.set_attr(env, "actual_entered", v)?;
                        clear_await(heap, c)?;
                        log(heap, env, "body")?;
                        if value(heap, env, "monkeypatch")? == Value::Bool(true) {
                            let manager = heap.resumable_get_temp(c, 0)?;
                            let class = heap.type_of(&manager)?;
                            let f = function(heap, env, replacement)?;
                            heap.set_attr(class, "__aexit__", Value::Object(f))?;
                        }
                        let pending = match value(heap, env, "flow")? {
                            Value::Unicode(s) if s.as_ref() == "return" => {
                                ResumableFlow::Return(value(heap, env, "entered")?)
                            }
                            Value::Unicode(s) if s.as_ref() == "internal" => ResumableFlow::Raise(
                                RuntimeError::Unsupported("test capability boundary"),
                            ),
                            Value::Unicode(s) if s.as_ref() == "error" => {
                                let e = value(heap, env, "body_error")?.object().unwrap();
                                ResumableFlow::Raise(heap.raise_explicit(e)?)
                            }
                            _ => ResumableFlow::Jump { pc: 99, depth: 0 },
                        };
                        heap.resumable_push_flow(c, pending)?;
                        heap.resumable_set_pc(c, 2)?;
                        save_pair(heap, c, acquire_async_context_exit(heap, c, 0)?)?;
                    }
                }
            }
            2 => {
                let iterator = heap.resumable_get_temp(c, 3)?;
                match resume_await_step(heap, &iterator, input) {
                    Ok(AwaitStep::Yield(v)) => {
                        heap.resumable_set_awaiting(c, Some(heap.resumable_get_temp(c, 4)?))?;
                        return Ok(ResumeOutcome::AwaitYield(v));
                    }
                    Err(e) => {
                        let e = fail_async_context_exit(heap, c, 0, e)?;
                        clear_await(heap, c)?;
                        return Err(e);
                    }
                    Ok(AwaitStep::Return(v)) => {
                        let flow = finish_async_context_exit(heap, c, 0, 99, v);
                        clear_await(heap, c)?;
                        match flow? {
                            ControlFlow::Break(outcome) => return Ok(outcome),
                            ControlFlow::Continue(pc) => heap.resumable_set_pc(c, pc)?,
                        }
                    }
                }
            }
            99 => return Ok(ResumeOutcome::Return(Value::from("normal"))),
            _ => panic!(),
        }
        input = ResumeInput::Send(Value::None);
    }
}
fn fixture(heap: &Heap) -> (ObjectHandle, ObjectHandle, RootGuard) {
    let env = heap.module("async_context_fixture").unwrap();
    let envroot = heap.root(Value::Object(env)).unwrap();
    heap.set_attr(env, "log", Value::Object(heap.list(vec![]).unwrap()))
        .unwrap();
    for (key, v) in [
        ("mode", Value::from("normal")),
        ("flow", Value::from("jump")),
        ("monkeypatch", Value::Bool(false)),
        ("suppress", Value::Bool(false)),
    ] {
        heap.set_attr(env, key, v).unwrap();
    }
    let entered = heap.list(vec![Value::from("entered")]).unwrap();
    heap.set_attr(env, "entered", Value::Object(entered))
        .unwrap();
    for (key, kind) in [
        ("body_error", BuiltinType::ValueError),
        ("exit_error", BuiltinType::KeyError),
    ] {
        heap.set_attr(
            env,
            key,
            Value::Object(
                heap.builtin_exception(kind, vec![Value::from(key)], None)
                    .unwrap(),
            ),
        )
        .unwrap();
    }
    let truthclass = class(heap, "Truth");
    heap.set_attr(
        truthclass,
        "__bool__",
        Value::Object(function(heap, env, boolean).unwrap()),
    )
    .unwrap();
    heap.set_attr(
        env,
        "result",
        Value::Object(heap.instance(truthclass).unwrap()),
    )
    .unwrap();
    let managerclass = class(heap, "Manager");
    for (name, f) in [("__aenter__", enter as NativeCode), ("__aexit__", exit)] {
        heap.set_attr(
            managerclass,
            name,
            Value::Object(function(heap, env, f).unwrap()),
        )
        .unwrap();
    }
    heap.set_attr(
        env,
        "manager",
        Value::Object(heap.instance(managerclass).unwrap()),
    )
    .unwrap();
    let mut meta = NativeCodeMetadata::new("async_context_fixture.py", "body", "body", 1);
    meta.flags = 131;
    let locals = heap.locals_storage(vec![]).unwrap();
    let c = heap
        .coroutine_new_resumable(body, meta, env, locals, 0, 5)
        .unwrap();
    (env, c, envroot)
}
fn logs(heap: &Heap, env: ObjectHandle) -> Vec<Value> {
    heap.list_items(value(heap, env, "log").unwrap().object().unwrap())
        .unwrap()
}
fn next(heap: &Heap, c: ObjectHandle, expected: &str) {
    assert_eq!(
        heap.coroutine_send(c, Value::None).unwrap().get().unwrap(),
        Value::from(expected)
    );
}
fn stop(heap: &Heap, error: RuntimeError) -> Value {
    let RuntimeError::Raised(e) = error else {
        panic!("{error:?}")
    };
    assert!(
        heap.exception_matches(e, heap.builtin_type(BuiltinType::StopIteration).unwrap())
            .unwrap()
    );
    let v = heap.exception_info(e).unwrap().value;
    heap.clear_exception(e).unwrap();
    v
}

#[test]
fn enter_and_exit_suspend_once_keep_saved_binding_frame_and_aliases_through_gc() {
    let heap = Heap::new();
    let (env, c, _env) = fixture(&heap);
    let _c = heap.root(Value::Object(c)).unwrap();
    heap.set_attr(env, "monkeypatch", Value::Bool(true))
        .unwrap();
    let frame = heap.coroutine_info(c).unwrap().frame.unwrap();
    next(&heap, c, "enter-yield");
    heap.collect().unwrap();
    next(&heap, c, "exit-yield");
    heap.collect().unwrap();
    assert_eq!(heap.coroutine_info(c).unwrap().frame, Some(frame));
    assert!(heap.frame_info(frame).unwrap().back.is_none());
    assert_eq!(
        value(&heap, env, "actual_entered").unwrap(),
        value(&heap, env, "entered").unwrap()
    );
    assert_eq!(
        stop(&heap, heap.coroutine_send(c, Value::None).err().unwrap()),
        Value::from("normal")
    );
    assert_eq!(
        logs(&heap, env),
        [
            "enter.call",
            "enter.start",
            "enter.resume",
            "body",
            "exit.call",
            "exit.start",
            "exit.resume"
        ]
        .map(Value::from)
    );
    let args = heap
        .tuple_items(value(&heap, env, "exit_args").unwrap().object().unwrap())
        .unwrap();
    assert_eq!(&args[1..], &vec![Value::None; 3]);
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
}
#[test]
fn pending_exception_scope_survives_exit_suspension_and_suppression_uses_original_identity() {
    let heap = Heap::new();
    let (env, c, _env) = fixture(&heap);
    let _c = heap.root(Value::Object(c)).unwrap();
    heap.set_attr(env, "flow", Value::from("error")).unwrap();
    heap.set_attr(env, "suppress", Value::Bool(true)).unwrap();
    let e = value(&heap, env, "body_error").unwrap().object().unwrap();
    let a = heap
        .builtin_exception(BuiltinType::RuntimeError, vec![], None)
        .unwrap();
    {
        let _scope = heap.enter_exception(a).unwrap();
        next(&heap, c, "enter-yield");
        next(&heap, c, "exit-yield");
        assert_eq!(heap.active_exception().unwrap(), Some(a));
    }
    let b = heap
        .builtin_exception(BuiltinType::TypeError, vec![], None)
        .unwrap();
    {
        let _scope = heap.enter_exception(b).unwrap();
        assert_eq!(
            stop(&heap, heap.coroutine_send(c, Value::None).err().unwrap()),
            Value::from("normal")
        );
        assert_eq!(heap.active_exception().unwrap(), Some(b));
    }
    for key in ["exit_start_active", "exit_resume_active", "truth_active"] {
        assert_eq!(value(&heap, env, key).unwrap(), Value::Object(e));
    }
    let args = heap
        .tuple_items(value(&heap, env, "exit_args").unwrap().object().unwrap())
        .unwrap();
    assert_eq!(
        args[1],
        Value::Object(heap.builtin_type(BuiltinType::ValueError).unwrap())
    );
    assert_eq!(args[2], Value::Object(e));
    assert!(matches!(args[3],Value::Object(tb)if heap.kind(tb).unwrap()==ObjectKind::Traceback));
    assert_eq!(heap.exception_info(e).unwrap().context, Some(a));
    assert!(heap.active_exception().unwrap().is_none());
}
#[test]
fn exit_failure_and_truth_failure_retain_body_context_and_release_owned_scope() {
    for mode in ["exiterror", "trutherror"] {
        let heap = Heap::new();
        let (env, c, _env) = fixture(&heap);
        let _c = heap.root(Value::Object(c)).unwrap();
        heap.set_attr(env, "flow", Value::from("error")).unwrap();
        heap.set_attr(env, "mode", Value::from(mode)).unwrap();
        next(&heap, c, "enter-yield");
        next(&heap, c, "exit-yield");
        let caller = heap
            .builtin_exception(BuiltinType::RuntimeError, vec![], None)
            .unwrap();
        let _caller = heap.enter_exception(caller).unwrap();
        let error = heap.coroutine_send(c, Value::None).err().unwrap();
        let child = value(&heap, env, "exit_error").unwrap().object().unwrap();
        assert_eq!(error, RuntimeError::Raised(child));
        assert_eq!(
            heap.exception_info(child).unwrap().context,
            value(&heap, env, "body_error").unwrap().object()
        );
        assert_eq!(heap.active_exception().unwrap(), Some(caller));
        heap.clear_exception(child).unwrap();
    }
}
#[test]
fn enter_cancel_does_not_call_exit_and_none_exit_fails_only_after_body() {
    let heap = Heap::new();
    let (env, c, _env) = fixture(&heap);
    let _c = heap.root(Value::Object(c)).unwrap();
    next(&heap, c, "enter-yield");
    assert_eq!(heap.coroutine_close(c).unwrap(), Value::None);
    assert_eq!(
        logs(&heap, env),
        ["enter.call", "enter.start", "enter.resume"].map(Value::from)
    );
    let heap = Heap::new();
    let (env, c, _env) = fixture(&heap);
    let _c = heap.root(Value::Object(c)).unwrap();
    let manager = value(&heap, env, "manager").unwrap();
    let class = heap.type_of(&manager).unwrap();
    heap.set_attr(class, "__aexit__", Value::None).unwrap();
    next(&heap, c, "enter-yield");
    let error = heap.coroutine_send(c, Value::None).err().unwrap();
    assert!(heap.error_matches(&error, BuiltinType::TypeError).unwrap());
    assert_eq!(
        logs(&heap, env),
        ["enter.call", "enter.start", "enter.resume", "body"].map(Value::from)
    );
    if let RuntimeError::Raised(e) = error {
        heap.clear_exception(e).unwrap();
    }
}
#[test]
fn invalid_await_result_has_contextual_stage_error_and_exit_keeps_original_body_context() {
    for mode in ["enterbad", "exitbad"] {
        let heap = Heap::new();
        let (env, c, _env) = fixture(&heap);
        let _c = heap.root(Value::Object(c)).unwrap();
        heap.set_attr(env, "mode", Value::from(mode)).unwrap();
        heap.set_attr(env, "flow", Value::from("error")).unwrap();
        if mode == "exitbad" {
            next(&heap, c, "enter-yield");
        }
        let error = heap.coroutine_send(c, Value::None).err().unwrap();
        let RuntimeError::Raised(e) = error else {
            panic!()
        };
        let info = heap.exception_info(e).unwrap();
        let slot = if mode == "enterbad" {
            "__aenter__"
        } else {
            "__aexit__"
        };
        assert_eq!(info.arguments,vec![Value::from(format!("'async with' received an object from {slot} that does not implement __await__: int").as_str())]);
        assert!(info.cause.is_none());
        assert_eq!(
            info.context,
            if mode == "exitbad" {
                value(&heap, env, "body_error").unwrap().object()
            } else {
                None
            }
        );
        heap.clear_exception(e).unwrap();
        assert!(heap.active_exception().unwrap().is_none());
    }
}
#[test]
fn normal_return_never_tests_exit_truth_and_internal_failure_cannot_be_suppressed_or_replaced() {
    for flow in ["jump", "return", "internal"] {
        for mode in ["normal", "exiterror"] {
            if flow != "internal" && mode == "exiterror" {
                continue;
            }
            let heap = Heap::new();
            let (env, c, _env) = fixture(&heap);
            let _c = heap.root(Value::Object(c)).unwrap();
            heap.set_attr(env, "flow", Value::from(flow)).unwrap();
            heap.set_attr(env, "mode", Value::from(mode)).unwrap();
            next(&heap, c, "enter-yield");
            next(&heap, c, "exit-yield");
            let error = heap.coroutine_send(c, Value::None).err().unwrap();
            if flow == "internal" {
                assert_eq!(error, RuntimeError::Unsupported("test capability boundary"));
            } else {
                assert_eq!(
                    stop(&heap, error),
                    if flow == "return" {
                        value(&heap, env, "entered").unwrap()
                    } else {
                        Value::from("normal")
                    }
                );
            }
            assert!(!logs(&heap, env).contains(&Value::from("truth")));
            assert_eq!(heap.collect().unwrap().pending_errors, 0);
        }
    }
}

#[test]
fn enter_acquisition_roots_both_await_identities_and_saved_manager_until_plain_snapshot_transfer() {
    let heap = Heap::new();
    let (env, _c, envroot) = fixture(&heap);
    let acquired =
        acquire_async_context_enter(&heap, value(&heap, env, "manager").unwrap()).unwrap();
    let manager = acquired.manager.get().unwrap().object().unwrap();
    let awaitable = acquired.awaitable.get().unwrap().object().unwrap();
    let iterator = acquired.iterator.get().unwrap().object().unwrap();
    assert_ne!(awaitable, iterator);
    heap.set_attr(env, "manager", Value::None).unwrap();
    drop(envroot);
    heap.collect().unwrap();
    assert_eq!(heap.kind(manager).unwrap(), ObjectKind::Instance);
    assert_eq!(heap.kind(awaitable).unwrap(), ObjectKind::Coroutine);
    assert_eq!(heap.kind(iterator).unwrap(), ObjectKind::CoroutineWrapper);
    heap.coroutine_close(awaitable).unwrap();
    drop(acquired);
    heap.collect().unwrap();
    for h in [manager, awaitable, iterator, env] {
        assert!(matches!(heap.kind(h), Err(RuntimeError::StaleHandle(_))));
    }
}

fn error_json(
    heap: &Heap,
    error: RuntimeError,
    original: Option<ObjectHandle>,
) -> serde_json::Value {
    let RuntimeError::Raised(e) = heap.prepare_error(error).unwrap() else {
        panic!()
    };
    let info = heap.exception_info(e).unwrap();
    let result = serde_json::json!({"class":info.type_name,"message":string_value(heap,&Value::Object(e)).unwrap(),
        "context":info.context.map(|h|heap.exception_info(h).unwrap().type_name),"cause":info.cause.map(|h|heap.exception_info(h).unwrap().type_name),
        "suppressed":info.suppress_context,"same":original==Some(e)});
    heap.clear_exception(e).unwrap();
    result
}
pub fn observations() -> serde_json::Value {
    use serde_json::{Map, json};
    fn strings(heap: &Heap, env: ObjectHandle) -> Vec<String> {
        logs(heap, env)
            .into_iter()
            .map(|v| {
                let Value::Unicode(s) = v else { panic!() };
                s.to_string()
            })
            .collect()
    }
    let mut rows = Map::new();
    for (key, flow, md, suppress) in [
        ("normal", "jump", "normal", false),
        ("return", "return", "normal", false),
        ("suppressed", "error", "normal", true),
    ] {
        let heap = Heap::new();
        let (env, c, _env) = fixture(&heap);
        let _c = heap.root(Value::Object(c)).unwrap();
        heap.set_attr(env, "flow", Value::from(flow)).unwrap();
        heap.set_attr(env, "mode", Value::from(md)).unwrap();
        heap.set_attr(env, "suppress", Value::Bool(suppress))
            .unwrap();
        heap.set_attr(env, "monkeypatch", Value::Bool(true))
            .unwrap();
        let frame = heap.coroutine_info(c).unwrap().frame.unwrap();
        next(&heap, c, "enter-yield");
        next(&heap, c, "exit-yield");
        let sameframe = heap.coroutine_info(c).unwrap().frame == Some(frame);
        let returned = stop(&heap, heap.coroutine_send(c, Value::None).err().unwrap());
        let expected = if flow == "return" {
            value(&heap, env, "entered").unwrap()
        } else {
            Value::from("normal")
        };
        let e = value(&heap, env, "body_error").unwrap().object().unwrap();
        rows.insert(key.into(),json!({"returned":returned==expected,"same_frame":sameframe,"entered_alias":value(&heap,env,"entered").unwrap()==value(&heap,env,"actual_entered").unwrap(),"log":strings(&heap,env),"active_restored":heap.active_exception().unwrap().is_none(),"truth_active":if suppress{value(&heap,env,"truth_active").unwrap()==Value::Object(e)}else{false}}));
    }
    for (key, flow, md, noneexit) in [
        ("enter_bad", "jump", "enterbad", false),
        ("exit_bad", "error", "exitbad", false),
        ("exit_error", "error", "exiterror", false),
        ("truth_error", "error", "trutherror", false),
        ("unsuppressed", "error", "normal", false),
        ("none_exit", "jump", "normal", true),
    ] {
        let heap = Heap::new();
        let (env, c, _env) = fixture(&heap);
        let _c = heap.root(Value::Object(c)).unwrap();
        heap.set_attr(env, "flow", Value::from(flow)).unwrap();
        heap.set_attr(env, "mode", Value::from(md)).unwrap();
        if noneexit {
            let manager = value(&heap, env, "manager").unwrap();
            heap.set_attr(heap.type_of(&manager).unwrap(), "__aexit__", Value::None)
                .unwrap();
        }
        let error = loop {
            match heap.coroutine_send(c, Value::None) {
                Ok(_) => {}
                Err(e) => break e,
            }
        };
        let original = if md == "exiterror" || md == "trutherror" {
            value(&heap, env, "exit_error").unwrap().object()
        } else {
            value(&heap, env, "body_error").unwrap().object()
        };
        rows.insert(key.into(),json!({"error":error_json(&heap,error,original),"log":strings(&heap,env),"active_restored":heap.active_exception().unwrap().is_none()}));
    }
    let heap = Heap::new();
    let (env, c, _env) = fixture(&heap);
    let _c = heap.root(Value::Object(c)).unwrap();
    next(&heap, c, "enter-yield");
    let closed = heap.coroutine_close(c).unwrap() == Value::None;
    rows.insert("enter_cancel".into(),json!({"closed":closed,"log":strings(&heap,env),"active_restored":heap.active_exception().unwrap().is_none()}));
    json!(rows)
}
