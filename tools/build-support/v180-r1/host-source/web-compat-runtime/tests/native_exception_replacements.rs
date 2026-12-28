use pyrustc_web_compat_runtime::*;
fn escaping_stop(
    heap: &mut Heap,
    owner: ObjectHandle,
    _: ResumeInput,
) -> RuntimeResult<ResumeOutcome> {
    let error = heap.resumable_get_temp(owner, 0)?.object().unwrap();
    Err(heap.raise(error)?)
}
#[test]
fn pep479_native_replacement_preserves_original_cause_and_context_inside_caller_except() {
    for family in ["generator", "coroutine", "async_generator"] {
        let heap = Heap::new();
        let globals = heap.module("replacement_fixture").unwrap();
        let locals = heap.locals_storage(vec![]).unwrap();
        let stop = heap
            .builtin_exception(BuiltinType::StopIteration, vec![Value::from("stop")], None)
            .unwrap();
        let _stop = heap.root(Value::Object(stop)).unwrap();
        let caller = heap
            .builtin_exception(BuiltinType::KeyError, vec![], None)
            .unwrap();
        let _caller = heap.enter_exception(caller).unwrap();
        let mut code = NativeCodeMetadata::new("replacement_fixture.py", "body", "body", 1);
        code.flags = match family {
            "generator" => 35,
            "coroutine" => 131,
            _ => 515,
        };
        let owner = match family {
            "generator" => heap.generator_new_resumable(escaping_stop, code, globals, locals, 0, 1),
            "coroutine" => heap.coroutine_new_resumable(escaping_stop, code, globals, locals, 0, 1),
            _ => heap.async_generator_new(escaping_stop, code, globals, locals, 0, 1),
        }
        .unwrap();
        let _owner = heap.root(Value::Object(owner)).unwrap();
        heap.resumable_set_temp(owner, 0, Value::Object(stop))
            .unwrap();
        let error = match family {
            "generator" => heap.generator_next(owner).err().unwrap(),
            "coroutine" => heap.coroutine_send(owner, Value::None).err().unwrap(),
            _ => {
                let op = heap.async_generator_anext(owner).unwrap();
                iterator_next(&heap, &op.get().unwrap()).err().unwrap()
            }
        };
        let RuntimeError::Raised(replacement) = heap.prepare_error(error).unwrap() else {
            panic!()
        };
        let info = heap.exception_info(replacement).unwrap();
        assert_eq!(info.cause, Some(stop), "{family}");
        assert_eq!(info.context, Some(stop), "{family}");
        assert!(info.suppress_context);
        assert_eq!(heap.exception_info(stop).unwrap().context, Some(caller));
        assert_eq!(heap.active_exception().unwrap(), Some(caller));
        heap.clear_exception(replacement).unwrap();
    }
}

fn native(heap: &Heap, env: ObjectHandle, code: NativeCode) -> ObjectHandle {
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
fn bad_await(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Err(heap.raise(
        heap.get_attr(env.unwrap(), "original")?
            .unwrap()
            .object()
            .unwrap(),
    )?)
}
fn anext(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(heap.get_attr(env.unwrap(), "awaitable")?.unwrap())
}
#[test]
fn async_for_native_acquisition_replacement_preserves_explicit_cause_context_in_caller_except() {
    let heap = Heap::new();
    let env = heap.module("replacement_fixture").unwrap();
    let _env = heap.root(Value::Object(env)).unwrap();
    let original = heap
        .builtin_exception(BuiltinType::ValueError, vec![], None)
        .unwrap();
    heap.set_attr(env, "original", Value::Object(original))
        .unwrap();
    let caller = heap
        .builtin_exception(BuiltinType::KeyError, vec![], None)
        .unwrap();
    let _caller = heap.enter_exception(caller).unwrap();
    let base = heap.builtin_type(BuiltinType::Object).unwrap();
    let awaitclass = heap
        .type_object(TypeMetadata {
            name: "Awaitable".into(),
            module: "__main__".into(),
            bases: vec![base],
        })
        .unwrap();
    heap.set_attr(
        awaitclass,
        "__await__",
        Value::Object(native(&heap, env, bad_await)),
    )
    .unwrap();
    heap.set_attr(
        env,
        "awaitable",
        Value::Object(heap.instance(awaitclass).unwrap()),
    )
    .unwrap();
    let sourceclass = heap
        .type_object(TypeMetadata {
            name: "Source".into(),
            module: "__main__".into(),
            bases: vec![base],
        })
        .unwrap();
    heap.set_attr(
        sourceclass,
        "__anext__",
        Value::Object(native(&heap, env, anext)),
    )
    .unwrap();
    let source = heap.instance(sourceclass).unwrap();
    let error = acquire_async_next(&heap, &Value::Object(source))
        .err()
        .unwrap();
    let RuntimeError::Raised(replacement) = heap.prepare_error(error).unwrap() else {
        panic!()
    };
    let info = heap.exception_info(replacement).unwrap();
    assert_eq!(info.cause, Some(original));
    assert_eq!(info.context, Some(original));
    assert!(info.suppress_context);
    assert_eq!(heap.exception_info(original).unwrap().context, Some(caller));
    heap.clear_exception(replacement).unwrap();
}
