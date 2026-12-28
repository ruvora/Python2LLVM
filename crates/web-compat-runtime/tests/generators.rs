use pyrustc_web_compat_runtime::*;

fn metadata() -> NativeCodeMetadata {
    let mut metadata = NativeCodeMetadata::new(
        "native_generators_fixture.py",
        "<genexpr>",
        "factory.<locals>.<genexpr>",
        10,
    );
    metadata.native_key = "native_generators_fixture/expression".into();
    metadata.flags = 0x33;
    metadata.argcount = 1;
    metadata.varnames = vec![".0".into(), "item".into()];
    metadata.freevars = vec!["prefix".into()];
    metadata
}
fn generator(heap: &Heap, step: GeneratorStep, values: Vec<Value>) -> ObjectHandle {
    let module = heap.module("generator_fixture").unwrap();
    let locals = heap
        .locals_storage(vec![".0".into(), "item".into()])
        .unwrap();
    let input = heap.list(values).unwrap();
    let iterator = get_iterator(heap, Value::Object(input)).unwrap();
    heap.locals_set(locals, Value::from(".0"), iterator.get().unwrap())
        .unwrap();
    let free = heap.cell(Some(Value::from("shared"))).unwrap();
    heap.locals_bind_free_cell(locals, "prefix", free).unwrap();
    heap.generator_new(
        step,
        metadata(),
        module,
        locals,
        iterator.get().unwrap(),
        100,
    )
    .unwrap()
}
fn identity_step(heap: &mut Heap, generator: ObjectHandle) -> RuntimeResult<Option<Value>> {
    let info = heap.generator_info(generator)?;
    let iterator = info.iterator.unwrap();
    match iterator_next(heap, &iterator)? {
        Some(value) => {
            let value = value.get()?;
            heap.locals_set(info.locals.unwrap(), Value::from("item"), value.clone())?;
            heap.set_frame_line(12, 120)?;
            heap.collect()?;
            Ok(Some(value))
        }
        None => Ok(None),
    }
}
#[test]
fn generator_is_lazy_iterator_with_stable_detached_frame_and_live_cell_locals() {
    let heap = Heap::new();
    let g = generator(&heap, identity_step, vec![Value::None, Value::from(2i64)]);
    let root = heap.root(Value::Object(g)).unwrap();
    let info = heap.generator_info(g).unwrap();
    assert_eq!(info.state, GeneratorState::Created);
    let frame = info.frame.unwrap();
    let _frame = heap.root(Value::Object(frame)).unwrap();
    assert_eq!(heap.kind(g).unwrap(), ObjectKind::Generator);
    assert_eq!(
        heap.type_of(&root.get().unwrap()).unwrap(),
        heap.builtin_type(BuiltinType::Generator).unwrap()
    );
    assert_eq!(
        get_iterator(&heap, root.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        root.get().unwrap()
    );
    assert_eq!(heap.frame_info(frame).unwrap().back, None);
    assert!(!heap.frame_info(frame).unwrap().active);
    let proxy = heap.frame_locals(frame).unwrap();
    let proxy = proxy.get().unwrap().object().unwrap();
    let _proxy = heap.root(Value::Object(proxy)).unwrap();
    assert!(
        heap.error_matches(
            &heap
                .frame_local_get(proxy, &Value::from("item"))
                .unwrap_err(),
            BuiltinType::KeyError
        )
        .unwrap()
    );
    assert_eq!(heap.generator_next(g).unwrap().get().unwrap(), Value::None);
    assert_eq!(heap.generator_info(g).unwrap().frame, Some(frame));
    assert_eq!(
        heap.generator_info(g).unwrap().state,
        GeneratorState::Suspended
    );
    assert_eq!(heap.frame_info(frame).unwrap().lineno, 12);
    assert_eq!(heap.frame_info(frame).unwrap().back, None);
    assert!(!heap.frame_info(frame).unwrap().active);
    heap.frame_local_set(proxy, Value::from("prefix"), Value::from("changed"))
        .unwrap();
    assert_eq!(
        heap.locals_get_free(info.locals.unwrap(), "prefix")
            .unwrap(),
        Some(Value::from("changed"))
    );
    assert_eq!(
        heap.generator_send(g, Value::from("ignored"))
            .unwrap()
            .get()
            .unwrap(),
        Value::from(2i64)
    );
    assert!(
        iterator_next(&heap, &root.get().unwrap())
            .unwrap()
            .is_none()
    );
    let info = heap.generator_info(g).unwrap();
    assert_eq!(info.state, GeneratorState::Closed);
    assert!(
        info.frame.is_none()
            && info.locals.is_none()
            && info.globals.is_none()
            && info.iterator.is_none()
    );
    assert_eq!(
        heap.frame_local_get(proxy, &Value::from("item")).unwrap(),
        Value::from(2i64)
    );
    heap.collect().unwrap();
    assert_eq!(heap.frame_info(frame).unwrap().back, None);
    assert!(
        iterator_next(&heap, &root.get().unwrap())
            .unwrap()
            .is_none()
    );
}
fn inspect_step(heap: &mut Heap, g: ObjectHandle) -> RuntimeResult<Option<Value>> {
    let info = heap.generator_info(g)?;
    let frame = heap.get_frame(0)?;
    assert_eq!(frame.get()?, Value::Object(info.frame.unwrap()));
    assert!(heap.frame_info(info.frame.unwrap())?.active);
    assert_eq!(
        heap.frame_info(info.frame.unwrap())?.back,
        Some(heap.get_frame(1)?.get()?.object().unwrap())
    );
    assert_eq!(info.state, GeneratorState::Running);
    for error in [
        heap.generator_next(g).err().unwrap(),
        heap.generator_close(g).err().unwrap(),
        heap.generator_throw(g, Value::None).err().unwrap(),
    ] {
        assert!(
            matches!(error,RuntimeError::ValueError(message)if message=="generator already executing")
        );
    }
    heap.collect()?;
    identity_step(heap, g)
}
fn source_caller(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let locals = heap.locals_storage(vec![])?;
    let mut code = NativeCodeMetadata::new("native_generators_fixture.py", "caller", "caller", 1);
    code.flags = 3;
    heap.set_frame_code(code, 2, 20, Value::Object(env), Value::Object(locals))?;
    let g = generator(heap, inspect_step, vec![Value::from(7i64)]);
    let _root = heap.root(Value::Object(g))?;
    let frame = heap.generator_info(g)?.frame.unwrap();
    assert_eq!(heap.generator_next(g)?.get()?, Value::from(7i64));
    assert_eq!(heap.frame_info(frame)?.back, None);
    Ok(Value::Object(g))
}
#[test]
fn generator_resume_attaches_real_caller_and_rejects_reentry_without_mutating_call_guards() {
    let mut heap = Heap::new();
    let module = heap.module("caller").unwrap();
    let function = heap
        .function(NativeFunction {
            code: source_caller,
            environment: Some(module),
            metadata: FunctionMetadata::default(),
        })
        .unwrap();
    let result = heap.call(function, CallArgs::default()).unwrap();
    let g = result.get().unwrap().object().unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.generator_info(g).unwrap().state,
        GeneratorState::Suspended
    );
    assert_eq!(heap.collect().unwrap().frames, 0);
}
fn fails(heap: &mut Heap, g: ObjectHandle) -> RuntimeResult<Option<Value>> {
    heap.set_frame_line(13, 130)?;
    let info = heap.generator_info(g)?;
    let error = heap
        .get_attr(info.globals.unwrap(), "failure")?
        .unwrap()
        .object()
        .unwrap();
    Err(heap.raise(error)?)
}
#[test]
fn generator_errors_keep_identity_traceback_and_pep479_cause_without_duplicate_generator_tb() {
    let heap = Heap::new();
    for kind in [BuiltinType::ValueError, BuiltinType::StopIteration] {
        let g = generator(&heap, fails, vec![]);
        let _g = heap.root(Value::Object(g)).unwrap();
        let info = heap.generator_info(g).unwrap();
        let frame = info.frame.unwrap();
        let original = heap
            .builtin_exception(kind, vec![Value::from("identity")], None)
            .unwrap();
        let _original = heap.root(Value::Object(original)).unwrap();
        heap.set_attr(info.globals.unwrap(), "failure", Value::Object(original))
            .unwrap();
        let error = heap.generator_next(g).err().unwrap();
        let RuntimeError::Raised(error) = error else {
            panic!("{error:?}")
        };
        let actual = heap.exception_info(error).unwrap();
        if kind == BuiltinType::StopIteration {
            assert!(
                heap.exception_matches(
                    error,
                    heap.builtin_type(BuiltinType::RuntimeError).unwrap()
                )
                .unwrap()
            );
            assert_eq!(actual.cause, Some(original));
            assert_eq!(actual.context, Some(original));
            assert!(actual.suppress_context);
            assert!(actual.traceback.is_none());
        } else {
            assert_eq!(error, original);
        }
        let traceback = heap.exception_info(original).unwrap().traceback.unwrap();
        let tb = heap.traceback_info(traceback).unwrap();
        assert_eq!(tb.frame, frame);
        assert_eq!(tb.lineno, 13);
        assert!(tb.next.is_none());
        heap.clear_exception(error).unwrap();
        assert!(heap.generator_info(g).unwrap().frame.is_none());
        heap.collect().unwrap();
        assert_eq!(heap.frame_info(frame).unwrap().back, None);
    }
}
#[test]
fn generator_throw_close_and_send_preserve_expression_lifecycle_and_error_identity() {
    let heap = Heap::new();
    let g = generator(
        &heap,
        identity_step,
        vec![Value::from(1i64), Value::from(2i64)],
    );
    let _g = heap.root(Value::Object(g)).unwrap();
    assert!(
        matches!(heap.generator_send(g,Value::from(1i64)),Err(RuntimeError::TypeError(message))if message=="can't send non-None value to a just-started generator")
    );
    assert_eq!(
        heap.generator_info(g).unwrap().state,
        GeneratorState::Created
    );
    assert!(
        matches!(heap.generator_throw(g,Value::from(1i64)),Err(RuntimeError::TypeError(message))if message=="exceptions must be classes or instances deriving from BaseException, not int")
    );
    assert_eq!(
        heap.generator_info(g).unwrap().state,
        GeneratorState::Created
    );
    let iterator = heap.generator_info(g).unwrap().iterator.unwrap();
    let _iterator = heap.root(iterator.clone()).unwrap();
    heap.generator_next(g).unwrap();
    heap.generator_close(g).unwrap();
    heap.generator_close(g).unwrap();
    assert!(heap.generator_info(g).unwrap().frame.is_none());
    assert_eq!(
        next_value(&heap, &iterator).unwrap().get().unwrap(),
        Value::from(2i64)
    );
    for started in [false, true] {
        let g = generator(&heap, identity_step, vec![Value::from(1i64)]);
        let _g = heap.root(Value::Object(g)).unwrap();
        if started {
            heap.generator_next(g).unwrap();
        }
        let error = heap
            .builtin_exception(
                BuiltinType::StopIteration,
                vec![Value::from("payload")],
                None,
            )
            .unwrap();
        let actual = heap.generator_throw(g, Value::Object(error)).err().unwrap();
        let RuntimeError::Raised(actual) = actual else {
            panic!()
        };
        if started {
            assert_eq!(heap.exception_info(actual).unwrap().cause, Some(error));
        } else {
            assert_eq!(actual, error);
        }
        heap.clear_exception(actual).unwrap();
        assert_eq!(
            heap.generator_info(g).unwrap().state,
            GeneratorState::Closed
        );
    }
}
fn unsupported(_: &mut Heap, _: ObjectHandle) -> RuntimeResult<Option<Value>> {
    Err(RuntimeError::Unsupported("test capability failure"))
}
#[test]
fn generator_gc_cycles_internal_failures_and_rust_panic_unwind_release_resume_frames() {
    let heap = Heap::new();
    let g = generator(&heap, identity_step, vec![]);
    let info = heap.generator_info(g).unwrap();
    heap.locals_set(info.locals.unwrap(), Value::from("cycle"), Value::Object(g))
        .unwrap();
    heap.collect().unwrap();
    assert!(matches!(heap.kind(g), Err(RuntimeError::StaleHandle(_))));
    let g = generator(&heap, unsupported, vec![]);
    let _g = heap.root(Value::Object(g)).unwrap();
    assert!(matches!(
        heap.generator_next(g),
        Err(RuntimeError::Unsupported("test capability failure"))
    ));
    assert_eq!(
        heap.generator_info(g).unwrap().state,
        GeneratorState::Closed
    );
    assert_eq!(heap.collect().unwrap().frames, 0);
    fn panic_step(_: &mut Heap, _: ObjectHandle) -> RuntimeResult<Option<Value>> {
        panic!("native panic")
    }
    let g = generator(&heap, panic_step, vec![]);
    let _g = heap.root(Value::Object(g)).unwrap();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| heap.generator_next(g))).is_err()
    );
    assert_eq!(
        heap.generator_info(g).unwrap().state,
        GeneratorState::Closed
    );
    assert_eq!(heap.collect().unwrap().frames, 0);
}

#[test]
fn frame_zero_iterator_write_before_start_is_live_but_suspended_loop_keeps_saved_iterator() {
    let heap = Heap::new();
    let g = generator(
        &heap,
        identity_step,
        vec![Value::from(1i64), Value::from(2i64)],
    );
    let _g = heap.root(Value::Object(g)).unwrap();
    let proxy = heap
        .frame_locals(heap.generator_info(g).unwrap().frame.unwrap())
        .unwrap();
    let proxy = proxy.get().unwrap().object().unwrap();
    let _proxy = heap.root(Value::Object(proxy)).unwrap();
    let replacement = heap
        .list(vec![Value::from(7i64), Value::from(8i64)])
        .unwrap();
    let iterator = get_iterator(&heap, Value::Object(replacement)).unwrap();
    heap.frame_local_set(proxy, Value::from(".0"), iterator.get().unwrap())
        .unwrap();
    assert_eq!(
        heap.generator_next(g).unwrap().get().unwrap(),
        Value::from(7i64)
    );
    let replacement = heap.list(vec![Value::from(99i64)]).unwrap();
    let iterator = get_iterator(&heap, Value::Object(replacement)).unwrap();
    heap.frame_local_set(proxy, Value::from(".0"), iterator.get().unwrap())
        .unwrap();
    assert_eq!(
        heap.generator_next(g).unwrap().get().unwrap(),
        Value::from(8i64)
    );
    assert!(iterator_next(&heap, &Value::Object(g)).unwrap().is_none());
}

fn error_json(heap: &Heap, error: RuntimeError) -> serde_json::Value {
    let error = heap.prepare_error(error).unwrap();
    let RuntimeError::Raised(handle) = error else {
        panic!("{error:?}")
    };
    let info = heap.exception_info(handle).unwrap();
    let message = string_value(heap, &Value::Object(handle)).unwrap();
    heap.clear_exception(handle).unwrap();
    serde_json::json!({"class":info.type_name,"message":message})
}
pub fn observations() -> serde_json::Value {
    use serde_json::json;
    let mut result = serde_json::Map::new();
    let mut heap = Heap::new();
    let g = generator(&heap, identity_step, vec![Value::None, Value::from(2i64)]);
    let _g = heap.root(Value::Object(g)).unwrap();
    let frame = heap.generator_info(g).unwrap().frame.unwrap();
    let _frame = heap.root(Value::Object(frame)).unwrap();
    result.insert(
        "created".into(),
        json!([
            heap.generator_info(g).unwrap().state == GeneratorState::Created,
            heap.frame_info(frame).unwrap().back.is_none(),
            heap.code_info(heap.generator_info(g).unwrap().code)
                .unwrap()
                .name
                == "<genexpr>",
            get_iterator(&heap, Value::Object(g))
                .unwrap()
                .get()
                .unwrap()
                == Value::Object(g)
        ]),
    );
    let error = heap.generator_send(g, Value::from(42i64)).err().unwrap();
    result.insert("initial_send".into(), error_json(&heap, error));
    let error = heap.generator_throw(g, Value::from(42i64)).err().unwrap();
    result.insert("invalid_throw".into(), error_json(&heap, error));
    assert_eq!(heap.generator_next(g).unwrap().get().unwrap(), Value::None);
    result.insert(
        "suspended".into(),
        json!([
            heap.generator_info(g).unwrap().state == GeneratorState::Suspended,
            heap.generator_info(g).unwrap().frame == Some(frame),
            heap.frame_info(frame).unwrap().back.is_none(),
            heap.generator_send(g, Value::from("ignored"))
                .unwrap()
                .get()
                .unwrap()
                == Value::from(2i64)
        ]),
    );
    let error = heap.generator_next(g).err().unwrap();
    result.insert("exhaustion".into(), error_json(&heap, error));
    result.insert(
        "closed".into(),
        json!([
            heap.generator_info(g).unwrap().state == GeneratorState::Closed,
            heap.generator_info(g).unwrap().frame.is_none(),
            heap.frame_info(frame).unwrap().back.is_none()
        ]),
    );
    let g = generator(&heap, identity_step, vec![Value::from(1i64)]);
    let _g = heap.root(Value::Object(g)).unwrap();
    let mut methods = Vec::new();
    for (name, arguments) in [
        ("send", vec![]),
        (
            "send",
            vec![
                Argument::Positional(Value::None),
                Argument::Positional(Value::None),
            ],
        ),
        ("close", vec![Argument::Positional(Value::None)]),
        ("throw", vec![]),
        ("send", vec![Argument::Keyword("x".into(), Value::None)]),
        ("__iter__", vec![Argument::Positional(Value::None)]),
        ("__next__", vec![Argument::Positional(Value::None)]),
    ] {
        let f = heap.get_attribute(Value::Object(g), name).unwrap();
        let error = heap
            .call(f.get().unwrap().object().unwrap(), CallArgs { arguments })
            .err()
            .unwrap();
        methods.push(error_json(&heap, error));
    }
    result.insert("method_errors".into(), json!(methods));
    let mut attributes = Vec::new();
    for name in [
        "gi_frame",
        "gi_running",
        "__name__",
        "__qualname__",
        "__class__",
        "absent",
    ] {
        let error = heap
            .set_attribute(Value::Object(g), name, Value::from(42i64))
            .err()
            .unwrap();
        attributes.push(error_json(&heap, error));
    }
    result.insert("attribute_errors".into(), json!(attributes));
    heap.set_attribute(Value::Object(g), "__name__", Value::from("renamed"))
        .unwrap();
    heap.set_attribute(Value::Object(g), "__qualname__", Value::from("q"))
        .unwrap();
    let info = heap.generator_info(g).unwrap();
    result.insert(
        "name_mutation".into(),
        json!([
            info.name == "renamed",
            info.qualname == "q",
            heap.code_info(info.code).unwrap().name == "<genexpr>"
        ]),
    );
    let mut throws = Vec::new();
    for started in [false, true] {
        for kind in [BuiltinType::ValueError, BuiltinType::StopIteration] {
            let g = generator(&heap, identity_step, vec![Value::from(1i64)]);
            let _g = heap.root(Value::Object(g)).unwrap();
            if started {
                heap.generator_next(g).unwrap();
            }
            let original = heap
                .builtin_exception(kind, vec![Value::from("payload")], None)
                .unwrap();
            let error = heap
                .generator_throw(g, Value::Object(original))
                .err()
                .unwrap();
            let RuntimeError::Raised(handle) = error else {
                panic!()
            };
            let info = heap.exception_info(handle).unwrap();
            throws.push(json!({"class":info.type_name,"message":string_value(&heap,&Value::Object(handle)).unwrap(),"same":handle==original,"cause":info.cause==Some(original),"context":info.context==Some(original),"suppressed":info.suppress_context,"own_frame":info.traceback.is_some(),"closed":heap.generator_info(g).unwrap().frame.is_none()}));
            heap.clear_exception(handle).unwrap();
        }
    }
    result.insert("throw_states".into(), json!(throws));
    serde_json::Value::Object(result)
}
