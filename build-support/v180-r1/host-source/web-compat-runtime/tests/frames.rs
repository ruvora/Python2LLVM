use pyrustc_web_compat_runtime::*;

fn function(
    heap: &Heap,
    code: NativeCode,
    environment: Option<ObjectHandle>,
    name: &str,
) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment,
        metadata: FunctionMetadata {
            name: name.into(),
            qualname: name.into(),
            signature: Signature {
                varargs: Some("args".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })
    .unwrap()
}
fn source(
    heap: &Heap,
    module: ObjectHandle,
    name: &str,
    first: u32,
    line: u32,
    optimized: bool,
    names: &[&str],
) -> RuntimeResult<ObjectHandle> {
    let globals = heap.module_dict(module)?;
    let locals = if optimized { heap.dict()? } else { globals };
    let mut metadata = NativeCodeMetadata::new("native_frames_fixture.py", name, name, first);
    metadata.native_key = format!("native_frame_test/{name}");
    metadata.flags = if optimized { 3 } else { 0 };
    metadata.varnames = names.iter().map(|name| (*name).into()).collect();
    heap.set_frame_code(
        metadata,
        line,
        line * 10,
        Value::Object(globals),
        Value::Object(locals),
    )?;
    Ok(locals)
}
fn strings(heap: &Heap, list: ObjectHandle) -> Vec<String> {
    heap.list_items(list)
        .unwrap()
        .into_iter()
        .map(|value| match value {
            Value::Unicode(value) => value.to_string(),
            Value::Int(value) => value.to_string(),
            Value::None => "None".into(),
            _ => panic!(),
        })
        .collect()
}

fn capture(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = env.unwrap();
    let locals = source(
        heap,
        module,
        "capture",
        1,
        2,
        true,
        &["early", "later", "f"],
    )?;
    heap.dict_set(locals, Value::from("later"), Value::from(2i64))?;
    heap.dict_set(locals, Value::from("early"), Value::from(1i64))?;
    let frame = heap.get_frame(0)?;
    heap.dict_set(locals, Value::from("f"), frame.get()?)?;
    heap.dict_set(locals, Value::from("extra"), Value::from(3i64))?;
    heap.set_frame_line(4, 40)?;
    heap.collect()?;
    frame.get()
}
fn hidden_frame(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    heap.get_frame(0)?.get()
}
fn module_capture(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = env.unwrap();
    source(heap, module, "<module>", 1, 6, false, &[])?;
    let capture = function(heap, capture, Some(module), "renamed_function");
    let captured = heap.call(capture, CallArgs::default())?;
    heap.set_attr(module, "saved", captured.get()?)?;
    let visible = heap.get_frame(0)?;
    let hidden = heap.builtin_function(NativeFunction {
        code: hidden_frame,
        environment: None,
        metadata: FunctionMetadata::default(),
    })?;
    let from_hidden = heap.call(hidden, CallArgs::default())?;
    heap.set_attr(
        module,
        "hidden_same",
        Value::Bool(visible.get()? == from_hidden.get()?),
    )?;
    heap.set_frame_line(8, 80)?;
    Ok(Value::None)
}
#[test]
fn actual_frame_code_back_line_namespaces_and_hidden_native_calls_are_preserved() {
    let mut heap = Heap::new();
    heap.register_module(
        ModuleSpec::source("capture_fixture", "native_frames_fixture.py", ""),
        module_capture,
    )
    .unwrap();
    let module = heap.import_module("capture_fixture").unwrap();
    let module = module.get().unwrap().object().unwrap();
    let frame = heap
        .get_attr(module, "saved")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    let info = heap.frame_info(frame).unwrap();
    assert!(!info.active);
    assert_eq!(info.lineno, 4);
    assert_eq!(heap.code_info(info.code).unwrap().name, "capture");
    assert_eq!(heap.code_info(info.code).unwrap().qualname, "capture");
    assert_eq!(info.globals, heap.module_dict(module).unwrap());
    let back = heap.frame_info(info.back.unwrap()).unwrap();
    assert_eq!(heap.code_info(back.code).unwrap().name, "<module>");
    assert_eq!(back.lineno, 8);
    assert_eq!(back.locals, back.globals);
    assert!(!back.active);
    assert_eq!(
        heap.get_attr(module, "hidden_same").unwrap(),
        Some(Value::Bool(true))
    );
    let proxy = heap.frame_locals(frame).unwrap();
    let second = heap.frame_locals(frame).unwrap();
    assert_ne!(proxy.get().unwrap(), second.get().unwrap());
    let proxy = proxy.get().unwrap().object().unwrap();
    assert_eq!(
        heap.frame_local_get(proxy, &Value::from("early")).unwrap(),
        Value::from(1i64)
    );
    heap.frame_local_set(proxy, Value::from("early"), Value::from(7i64))
        .unwrap();
    assert_eq!(
        heap.dict_get(info.locals, &Value::from("early")).unwrap(),
        Some(Value::from(7i64))
    );
    let code = heap.get_attribute(Value::Object(frame), "f_code").unwrap();
    assert_eq!(code.get().unwrap(), Value::Object(info.code));
    assert!(matches!(
        heap.get_attribute(code.get().unwrap(), "co_code"),
        Err(RuntimeError::Unsupported(_))
    ));
    assert!(matches!(
        heap.set_attribute(Value::Object(frame), "f_lineno", Value::from(42i64)),
        Err(RuntimeError::ValueError(_))
    ));
    assert!(matches!(
        heap.set_attribute(Value::Object(frame), "f_code", Value::None),
        Err(RuntimeError::AttributeMissing { .. })
    ));
}

#[test]
fn locals_proxy_orders_fast_names_and_returns_snapshot_iteration_methods_and_copy() {
    let mut heap = Heap::new();
    let module = heap.module("locals").unwrap();
    let callback = function(&heap, capture, Some(module), "capture");
    let frame = heap.call(callback, CallArgs::default()).unwrap();
    let proxy = heap
        .frame_locals(frame.get().unwrap().object().unwrap())
        .unwrap();
    let p = proxy.get().unwrap().object().unwrap();
    let keys = heap.frame_locals_keys(p).unwrap();
    assert_eq!(
        strings(&heap, keys.get().unwrap().object().unwrap()),
        vec!["early", "later", "f", "extra"]
    );
    let iterator = get_iterator(&heap, proxy.get().unwrap()).unwrap();
    let copy = heap.frame_locals_copy(p).unwrap();
    heap.frame_local_set(p, Value::from("early"), Value::from(9i64))
        .unwrap();
    heap.frame_local_set(p, Value::from(7i64), Value::from("integer extra"))
        .unwrap();
    heap.frame_local_set(p, Value::None, Value::from("none extra"))
        .unwrap();
    assert_eq!(
        heap.dict_get(copy.get().unwrap().object().unwrap(), &Value::from("early"))
            .unwrap(),
        Some(Value::from(1i64))
    );
    let mut iterated = Vec::new();
    while let Some(value) = iterator_next(&heap, &iterator.get().unwrap()).unwrap() {
        let Value::Unicode(value) = value.get().unwrap() else {
            panic!()
        };
        iterated.push(value.to_string());
    }
    assert_eq!(iterated, vec!["early", "later", "f", "extra"]);
    assert_eq!(
        strings(
            &heap,
            heap.frame_locals_keys(p)
                .unwrap()
                .get()
                .unwrap()
                .object()
                .unwrap()
        ),
        vec!["early", "later", "f", "extra", "7", "None"]
    );
    assert!(matches!(
        heap.delete_frame_local(p, &Value::from("early")),
        Err(RuntimeError::ValueError(_))
    ));
    heap.delete_frame_local(p, &Value::from(7i64)).unwrap();
    let error = match heap.frame_local_get(p, &Value::from("missing")) {
        Err(RuntimeError::Raised(error)) => error,
        _ => panic!(),
    };
    assert_eq!(
        heap.exception_info(error).unwrap().arguments,
        vec![Value::from("local variable ''missing'' is not defined")]
    );
    heap.clear_exception(error).unwrap();
    let method = heap.get_attribute(proxy.get().unwrap(), "items").unwrap();
    let items = heap
        .call(method.get().unwrap().object().unwrap(), CallArgs::default())
        .unwrap();
    assert_eq!(
        heap.kind(items.get().unwrap().object().unwrap()).unwrap(),
        ObjectKind::List
    );
    heap.collect().unwrap();
    assert_eq!(
        heap.frame_local_get(p, &Value::None).unwrap(),
        Value::from("none extra")
    );
}

fn leaf(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = env.unwrap();
    source(heap, module, "leaf", 1, 2, true, &[])?;
    let error = heap.get_attr(module, "error")?.unwrap();
    Err(heap.raised_value(error, None)?)
}
fn outer(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = env.unwrap();
    source(heap, module, "outer", 3, 4, true, &[])?;
    let function = heap.get_attr(module, "leaf")?.unwrap().object().unwrap();
    heap.call(function, CallArgs::default())
        .map(|value| value.get())
        .and_then(|value| value)
        .map_err(|error| heap.contextual_error(error))
}
fn module_trace(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = env.unwrap();
    source(heap, module, "<module>", 1, 6, false, &[])?;
    let error =
        heap.builtin_exception(BuiltinType::ValueError, vec![Value::from("fixture")], None)?;
    heap.set_attr(module, "error", Value::Object(error))?;
    let leaf = function(heap, leaf, Some(module), "leaf");
    let outer = function(heap, outer, Some(module), "outer");
    heap.set_attr(module, "leaf", Value::Object(leaf))?;
    heap.set_attr(module, "outer", Value::Object(outer))?;
    let error = match heap.call(outer, CallArgs::default()) {
        Err(error) => heap.contextual_error(error),
        Ok(_) => panic!(),
    };
    let RuntimeError::Raised(error) = error else {
        panic!()
    };
    let _scope = heap.enter_exception(error)?;
    heap.set_frame_line(8, 80)?;
    heap.set_attr(module, "caught", Value::Object(error))?;
    Ok(Value::None)
}
fn chain(heap: &Heap, error: ObjectHandle) -> Vec<(String, u32)> {
    let mut result = Vec::new();
    let mut current = heap.exception_info(error).unwrap().traceback;
    while let Some(traceback) = current {
        let tb = heap.traceback_info(traceback).unwrap();
        let frame = heap.frame_info(tb.frame).unwrap();
        result.push((heap.code_info(frame.code).unwrap().name, tb.lineno));
        current = tb.next;
    }
    result
}
#[test]
fn traceback_prepend_order_line_snapshots_identity_dedup_and_rendering_match_source() {
    let mut heap = Heap::new();
    heap.register_module(
        ModuleSpec::source("trace_fixture", "native_frames_fixture.py", ""),
        module_trace,
    )
    .unwrap();
    let module = heap.import_module("trace_fixture").unwrap();
    let module = module.get().unwrap().object().unwrap();
    let error = heap
        .get_attr(module, "caught")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(
        chain(&heap, error),
        vec![
            ("<module>".into(), 6),
            ("outer".into(), 4),
            ("leaf".into(), 2)
        ]
    );
    let tb = heap.exception_info(error).unwrap().traceback.unwrap();
    let frame = heap.traceback_info(tb).unwrap().frame;
    assert_eq!(heap.frame_info(frame).unwrap().lineno, 8);
    let again = heap
        .get_attribute(Value::Object(error), "__traceback__")
        .unwrap();
    assert_eq!(again.get().unwrap(), Value::Object(tb));
    assert_eq!(
        heap.get_attribute(Value::Object(tb), "tb_frame")
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(frame)
    );
    let rendered = heap.render_error(&RuntimeError::Raised(error));
    assert!(rendered.contains("File \"native_frames_fixture.py\", line 6, in <module>"));
    assert!(rendered.ends_with("ValueError: fixture\n"));
    assert!(!rendered.contains("ObjectHandle"));
    heap.collect().unwrap();
    assert_eq!(chain(&heap, error).len(), 3);
    assert!(matches!(
        heap.set_attribute(Value::Object(tb), "tb_next", Value::Object(tb)),
        Err(RuntimeError::ValueError(_))
    ));
    assert!(matches!(
        heap.get_attribute(Value::Object(tb), "tb_lasti"),
        Err(RuntimeError::Unsupported(_))
    ));
}

fn bare_helper(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    source(heap, env.unwrap(), "helper", 10, 11, true, &[])?;
    Err(heap.reraise()?)
}
fn bare_owner(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = env.unwrap();
    source(heap, module, "owner", 1, 2, true, &[])?;
    let error =
        heap.builtin_exception(BuiltinType::ValueError, vec![Value::from("fixture")], None)?;
    let raised = heap.raised_value(Value::Object(error), None)?;
    let RuntimeError::Raised(error) = raised else {
        panic!()
    };
    let _scope = heap.enter_exception(error)?;
    let helper = function(heap, bare_helper, Some(module), "helper");
    heap.set_attr(module, "helper", Value::Object(helper))?;
    for _ in 0..2 {
        heap.set_frame_line(5, 50)?;
        let raised = heap.call(helper, CallArgs::default()).err().unwrap();
        let raised = heap.contextual_error(raised);
        let RuntimeError::Raised(caught) = raised else {
            panic!()
        };
        let _inner = heap.enter_exception(caught)?;
    }
    Ok(Value::Object(error))
}
#[test]
fn bare_helper_adds_each_caller_step_but_never_the_helper_frame() {
    let mut heap = Heap::new();
    let module = heap.module("bare").unwrap();
    let function = function(&heap, bare_owner, Some(module), "owner");
    let error = heap.call(function, CallArgs::default()).unwrap();
    let error = error.get().unwrap().object().unwrap();
    assert_eq!(
        chain(&heap, error),
        vec![
            ("owner".into(), 5),
            ("owner".into(), 5),
            ("owner".into(), 2)
        ]
    );
}

fn explicit_again(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = env.unwrap();
    source(heap, module, "explicit", 1, 2, true, &[])?;
    let error = heap.builtin_exception(BuiltinType::ValueError, vec![], None)?;
    let first = heap.raised_value(Value::Object(error), None)?;
    let RuntimeError::Raised(error) = first else {
        panic!()
    };
    let _scope = heap.enter_exception(error)?;
    heap.set_frame_line(4, 40)?;
    Err(heap.raised_value(Value::Object(error), None)?)
}
fn bare_again(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = env.unwrap();
    source(heap, module, "bare", 1, 2, true, &[])?;
    let error = heap.builtin_exception(BuiltinType::ValueError, vec![], None)?;
    let first = heap.raised_value(Value::Object(error), None)?;
    let RuntimeError::Raised(error) = first else {
        panic!()
    };
    let _scope = heap.enter_exception(error)?;
    heap.set_frame_line(4, 40)?;
    Err(heap.reraise()?)
}
fn clear_finally(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    source(heap, env.unwrap(), "clear", 1, 2, true, &[])?;
    let error = heap.builtin_exception(BuiltinType::ValueError, vec![], None)?;
    let raised = heap.raised_value(Value::Object(error), None)?;
    heap.set_frame_line(4, 40)?;
    heap.set_exception_traceback(error, None)?;
    Err(heap.contextual_error(raised))
}
#[test]
fn explicit_raise_prepends_bare_raise_preserves_and_cleared_traceback_stays_cleared() {
    let mut heap = Heap::new();
    let module = heap.module("events").unwrap();
    for (code, name, expected) in [
        (
            explicit_again as NativeCode,
            "explicit",
            vec![("explicit".into(), 4), ("explicit".into(), 2)],
        ),
        (bare_again, "bare", vec![("bare".into(), 2)]),
        (clear_finally, "clear", vec![]),
    ] {
        let function = function(&heap, code, Some(module), name);
        let error = match heap.call(function, CallArgs::default()) {
            Err(RuntimeError::Raised(error)) => error,
            other => panic!("unexpected result {}", other.is_ok()),
        };
        assert_eq!(chain(&heap, error), expected);
        heap.clear_exception(error).unwrap();
    }
}

fn caught_here(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    source(heap, env.unwrap(), "caught", 1, 2, true, &[])?;
    let error = heap.builtin_exception(BuiltinType::ValueError, vec![], None)?;
    let raised = heap.raised_value(Value::Object(error), None)?;
    let RuntimeError::Raised(error) = raised else {
        panic!()
    };
    let _scope = heap.enter_exception(error)?;
    heap.set_frame_line(4, 40)?;
    let tb = heap.exception_info(error)?.traceback.unwrap();
    let no_caller = heap.traceback_info(tb)?.next.is_none();
    Ok(Value::Bool(no_caller))
}
#[test]
fn error_caught_in_current_frame_has_no_premature_caller_traceback() {
    let mut heap = Heap::new();
    let module = heap.module("local").unwrap();
    let function = function(&heap, caught_here, Some(module), "caught");
    assert_eq!(
        heap.call(function, CallArgs::default())
            .unwrap()
            .get()
            .unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn frame_proxy_keeps_returned_self_cycle_alive_until_last_root_is_released() {
    let mut heap = Heap::new();
    let module = heap.module("gc_frame").unwrap();
    let callback = function(&heap, capture, Some(module), "capture");
    let frame = heap.call(callback, CallArgs::default()).unwrap();
    let handle = frame.get().unwrap().object().unwrap();
    let code = heap.frame_info(handle).unwrap().code;
    let proxy = heap.frame_locals(handle).unwrap();
    drop(frame);
    heap.collect().unwrap();
    assert_eq!(heap.kind(handle).unwrap(), ObjectKind::Frame);
    assert_eq!(
        heap.frame_local_get(proxy.get().unwrap().object().unwrap(), &Value::from("f"))
            .unwrap(),
        Value::Object(handle)
    );
    drop(proxy);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(handle),
        Err(RuntimeError::StaleHandle(_))
    ));
    // Code objects are deliberately cached for stable AOT code identity.
    assert_eq!(heap.kind(code).unwrap(), ObjectKind::Code);
}

#[test]
fn captured_frame_keeps_its_function_and_builtins_alive_until_the_frame_drops() {
    let mut heap = Heap::new();
    let module = heap.module("frame_builtins").unwrap();
    let original = heap.dict().unwrap();
    heap.set_attr(module, "__builtins__", Value::Object(original))
        .unwrap();
    let callback = function(&heap, capture, Some(module), "capture");
    let replacement = heap.dict().unwrap();
    heap.set_attr(module, "__builtins__", Value::Object(replacement))
        .unwrap();
    let frame = heap.call(callback, CallArgs::default()).unwrap();
    let handle = frame.get().unwrap().object().unwrap();
    assert_eq!(
        heap.frame_info(handle).unwrap().builtins,
        Value::Object(original)
    );
    heap.collect().unwrap();
    // CPython 3.14 frames retain f_func, including its live mutable module and
    // captured builtin mapping, after the last external function reference.
    assert_eq!(heap.kind(callback).unwrap(), ObjectKind::Function);
    assert_eq!(heap.kind(original).unwrap(), ObjectKind::Dict);
    assert_eq!(
        heap.get_attribute(Value::Object(handle), "f_builtins")
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(original)
    );
    assert!(matches!(
        heap.set_attribute(Value::Object(handle), "f_builtins", Value::None),
        Err(RuntimeError::AttributeMissing { .. })
    ));
    drop(frame);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(callback),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        heap.kind(original),
        Err(RuntimeError::StaleHandle(_))
    ));
}

#[test]
fn cell_backed_frame_proxy_writes_through_shared_cells_and_snapshots_only_bound_names() {
    fn cell_frame(
        heap: &mut Heap,
        env: Option<ObjectHandle>,
        _: BoundCall,
    ) -> RuntimeResult<Value> {
        let env = env.unwrap();
        let globals = heap.module_dict(env)?;
        let storage = heap.get_attr(env, "storage")?.unwrap();
        let mut metadata = NativeCodeMetadata::new("cells.py", "cell_frame", "cell_frame", 1);
        metadata.flags = 3;
        metadata.varnames = vec!["x".into(), "empty".into()];
        metadata.freevars = vec!["shared".into()];
        heap.set_frame_code(metadata, 2, 10, Value::Object(globals), storage)?;
        heap.get_frame(0)?.get()
    }
    let mut heap = Heap::new();
    let module = heap.module("cell_frames").unwrap();
    let storage = heap
        .locals_storage(vec!["x".into(), "empty".into(), "shared".into()])
        .unwrap();
    let shared = heap.cell(Some(Value::from(7i64))).unwrap();
    heap.locals_bind_cell(storage, "shared", shared).unwrap();
    heap.locals_set(storage, Value::from("x"), Value::from(1i64))
        .unwrap();
    heap.set_attr(module, "storage", Value::Object(storage))
        .unwrap();
    let callback = function(&heap, cell_frame, Some(module), "cell_frame");
    let frame = heap.call(callback, CallArgs::default()).unwrap();
    let proxy = heap
        .frame_locals(frame.get().unwrap().object().unwrap())
        .unwrap();
    let p = proxy.get().unwrap().object().unwrap();
    assert_eq!(
        strings(
            &heap,
            heap.frame_locals_keys(p)
                .unwrap()
                .get()
                .unwrap()
                .object()
                .unwrap()
        ),
        vec!["x", "shared"]
    );
    let iterator = get_iterator(&heap, proxy.get().unwrap()).unwrap();
    let copy = heap.frame_locals_copy(p).unwrap();
    heap.cell_set(shared, Some(Value::from(9i64))).unwrap();
    assert_eq!(
        heap.frame_local_get(p, &Value::from("shared")).unwrap(),
        Value::from(9i64)
    );
    heap.frame_local_set(p, Value::from("shared"), Value::from(11i64))
        .unwrap();
    assert_eq!(heap.cell_get(shared).unwrap(), Some(Value::from(11i64)));
    heap.frame_local_set(p, Value::from("empty"), Value::from(22i64))
        .unwrap();
    heap.frame_local_set(p, Value::from(7i64), Value::from("extra"))
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.locals_get(storage, &Value::from("empty")).unwrap(),
        Some(Value::from(22i64))
    );
    assert_eq!(
        heap.dict_get(
            copy.get().unwrap().object().unwrap(),
            &Value::from("shared")
        )
        .unwrap(),
        Some(Value::from(7i64))
    );
    assert_eq!(
        strings(
            &heap,
            heap.frame_locals_keys(p)
                .unwrap()
                .get()
                .unwrap()
                .object()
                .unwrap()
        ),
        vec!["x", "empty", "shared", "7"]
    );
    let mut before = Vec::new();
    while let Some(value) = iterator_next(&heap, &iterator.get().unwrap()).unwrap() {
        let Value::Unicode(value) = value.get().unwrap() else {
            panic!()
        };
        before.push(value.to_string());
    }
    assert_eq!(before, vec!["x", "shared"]);
    assert!(matches!(
        heap.frame_locals_dictionary(p),
        Err(RuntimeError::Unsupported(_))
    ));
    assert!(matches!(
        heap.delete_frame_local(p, &Value::from("shared")),
        Err(RuntimeError::ValueError(_))
    ));
    heap.delete_frame_local(p, &Value::from(7i64)).unwrap();
    let get = heap.get_attribute(proxy.get().unwrap(), "get").unwrap();
    let result = heap
        .call(
            get.get().unwrap().object().unwrap(),
            CallArgs {
                arguments: vec![Argument::Positional(Value::from("shared"))],
            },
        )
        .unwrap();
    assert_eq!(result.get().unwrap(), Value::from(11i64));
}

/// CPython observations are independently generated by frames_oracle.py.
pub fn observations() -> serde_json::Value {
    use serde_json::json;
    let mut result = serde_json::Map::new();
    let mut heap = Heap::new();
    heap.register_module(
        ModuleSpec::source("capture_fixture", "native_frames_fixture.py", ""),
        module_capture,
    )
    .unwrap();
    let module = heap.import_module("capture_fixture").unwrap();
    let module = module.get().unwrap().object().unwrap();
    let frame = heap
        .get_attr(module, "saved")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    let info = heap.frame_info(frame).unwrap();
    let code = heap.code_info(info.code).unwrap();
    let back = heap.frame_info(info.back.unwrap()).unwrap();
    result.insert("frame_code".into(), json!({"filename":code.filename,"name":code.name,"qualname":code.qualname,"first":code.first_lineno,"argcount":code.argcount,"posonly":code.posonlyargcount,"kwonly":code.kwonlyargcount,"flags":code.flags,"varnames":code.varnames,"cellvars":code.cellvars,"freevars":code.freevars,"line":info.lineno}));
    result.insert(
        "frame_back".into(),
        json!({"name":heap.code_info(back.code).unwrap().name,"line":back.lineno}),
    );
    result.insert("namespace_aliases".into(),json!({"globals":info.globals==heap.module_dict(module).unwrap(),"module_locals":back.locals==back.globals,"hidden_same":heap.get_attr(module,"hidden_same").unwrap()==Some(Value::Bool(true))}));
    let first = heap.frame_locals(frame).unwrap();
    let second = heap.frame_locals(frame).unwrap();
    result.insert(
        "fresh_proxy".into(),
        json!(first.get().unwrap() != second.get().unwrap()),
    );
    let proxy = first.get().unwrap().object().unwrap();
    let initial = strings(
        &heap,
        heap.frame_locals_keys(proxy)
            .unwrap()
            .get()
            .unwrap()
            .object()
            .unwrap(),
    );
    let iterator = get_iterator(&heap, first.get().unwrap()).unwrap();
    let copied = heap.frame_locals_copy(proxy).unwrap();
    heap.frame_local_set(proxy, Value::from("early"), Value::from(9i64))
        .unwrap();
    heap.frame_local_set(proxy, Value::from(7i64), Value::from("integer extra"))
        .unwrap();
    heap.frame_local_set(proxy, Value::None, Value::from("none extra"))
        .unwrap();
    let mut iterated = Vec::new();
    while let Some(value) = iterator_next(&heap, &iterator.get().unwrap()).unwrap() {
        let Value::Unicode(value) = value.get().unwrap() else {
            panic!()
        };
        iterated.push(value.to_string());
    }
    result.insert("proxy_keys".into(),json!({"initial":initial,"iterated":iterated,"after":strings(&heap,heap.frame_locals_keys(proxy).unwrap().get().unwrap().object().unwrap())}));
    result.insert("copy_and_live".into(),json!({"copied_early":heap.dict_get(copied.get().unwrap().object().unwrap(),&Value::from("early")).unwrap()==Some(Value::from(1i64)),"live_early":heap.frame_local_get(proxy,&Value::from("early")).unwrap()==Value::from(9i64),"integer_extra":heap.frame_local_get(proxy,&Value::from(7i64)).unwrap()==Value::from("integer extra"),"none_extra":heap.frame_local_get(proxy,&Value::None).unwrap()==Value::from("none extra")}));
    let fast = matches!(
        heap.delete_frame_local(proxy, &Value::from("early")),
        Err(RuntimeError::ValueError(_))
    );
    heap.delete_frame_local(proxy, &Value::from(7i64)).unwrap();
    result.insert("proxy_deletion".into(),json!({"fast_value_error":fast,"extra_removed":heap.frame_locals_pairs(proxy).unwrap().iter().all(|(key,_)|key!=&Value::from(7i64))}));
    let missing = match heap.frame_local_get(proxy, &Value::from("missing")) {
        Err(RuntimeError::Raised(error)) => error,
        _ => panic!(),
    };
    let Value::Unicode(message) = heap.exception_info(missing).unwrap().arguments[0].clone() else {
        panic!()
    };
    result.insert("missing_local".into(), json!(message.to_string()));
    heap.clear_exception(missing).unwrap();
    let readonly = ["f_code", "f_globals", "f_locals", "f_back", "f_builtins"].map(|name| {
        matches!(
            heap.set_attribute(Value::Object(frame), name, Value::None),
            Err(RuntimeError::AttributeMissing { .. })
        )
    });
    result.insert("frame_readonly".into(), json!(readonly));
    result.insert(
        "line_write_value_error".into(),
        json!(matches!(
            heap.set_attribute(Value::Object(frame), "f_lineno", Value::from(42i64)),
            Err(RuntimeError::ValueError(_))
        )),
    );

    heap.register_module(
        ModuleSpec::source("trace_fixture", "native_frames_fixture.py", ""),
        module_trace,
    )
    .unwrap();
    let traced = heap.import_module("trace_fixture").unwrap();
    let traced = traced.get().unwrap().object().unwrap();
    let error = heap
        .get_attr(traced, "caught")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    result.insert("traceback_chain".into(), json!(chain(&heap, error)));
    let tb = heap.exception_info(error).unwrap().traceback.unwrap();
    let tbinfo = heap.traceback_info(tb).unwrap();
    result.insert("traceback_snapshot".into(),json!({"tb_line":tbinfo.lineno,"frame_line":heap.frame_info(tbinfo.frame).unwrap().lineno,"identity":heap.get_attribute(Value::Object(error),"__traceback__").unwrap().get().unwrap()==Value::Object(tb)}));
    result.insert(
        "rendered".into(),
        json!(heap.render_error(&RuntimeError::Raised(error))),
    );
    result.insert(
        "traceback_cycle_error".into(),
        json!(matches!(
            heap.set_attribute(Value::Object(tb), "tb_next", Value::Object(tb)),
            Err(RuntimeError::ValueError(_))
        )),
    );
    result.insert(
        "traceback_invalid_type".into(),
        json!(matches!(
            heap.set_attribute(Value::Object(error), "__traceback__", Value::from(1i64)),
            Err(RuntimeError::TypeError(_))
        )),
    );
    let event_module = heap.module("events").unwrap();
    let callback = function(&heap, bare_owner, Some(event_module), "owner");
    let bare = heap.call(callback, CallArgs::default()).unwrap();
    result.insert(
        "bare_helper_repeated".into(),
        json!(chain(&heap, bare.get().unwrap().object().unwrap())),
    );
    for (code, name) in [
        (explicit_again as NativeCode, "explicit"),
        (bare_again, "bare"),
        (clear_finally, "clear"),
    ] {
        let callback = function(&heap, code, Some(event_module), name);
        let error = match heap.call(callback, CallArgs::default()) {
            Err(RuntimeError::Raised(error)) => error,
            _ => panic!(),
        };
        result.insert(format!("raise_event_{name}"), json!(chain(&heap, error)));
        heap.clear_exception(error).unwrap();
    }
    let callback = function(&heap, caught_here, Some(event_module), "caught");
    result.insert(
        "caught_no_caller".into(),
        json!(
            heap.call(callback, CallArgs::default())
                .unwrap()
                .get()
                .unwrap()
                == Value::Bool(true)
        ),
    );
    serde_json::Value::Object(result)
}
