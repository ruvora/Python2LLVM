use pyrustc_web_compat_runtime::*;
fn function(heap: &Heap, env: ObjectHandle, code: NativeCode) -> ObjectHandle {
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
fn hook(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let globals = heap.module_dict(env)?;
    assert_eq!(call.varargs.len(), 5);
    assert_eq!(call.varargs[0], Value::from("typing"));
    assert_eq!(call.varargs[1], Value::Object(globals));
    assert_eq!(call.varargs[2], Value::Object(globals));
    assert_eq!(
        heap.kind(call.varargs[3].object().unwrap())?,
        ObjectKind::List
    );
    assert!(heap
        .list_items(call.varargs[3].object().unwrap())?
        .is_empty());
    assert_eq!(call.varargs[4], Value::from(0));
    let log = heap.get_attr(env, "log")?.unwrap().object().unwrap();
    heap.list_append(log, Value::from("hook"))?;
    heap.collect()?;
    Ok(heap.get_attr(env, "returned")?.unwrap())
}
fn alias_factory(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from("cached-module"))
}
fn entry(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let locals = heap.locals_storage(vec![])?;
    let code = NativeCodeMetadata::new("intrinsic.py", "entry", "entry", 1);
    heap.set_frame_code(code, 1, 0, Value::Object(env), Value::Object(locals))?;
    let params = heap.get_attr(env, "params")?.unwrap().object().unwrap();
    heap.type_parameter_generic_base(params)?.get()
}
fn fixture() -> (Heap, RootGuard, ObjectHandle, ObjectHandle, ObjectHandle) {
    let heap = Heap::new();
    let module = heap.module("intrinsic").unwrap();
    let root = heap.root(Value::Object(module)).unwrap();
    let globals = heap.module_dict(module).unwrap();
    heap.dict_set(
        globals,
        Value::from("__builtins__"),
        Value::Object(heap.builtins().unwrap()),
    )
    .unwrap();
    let p = heap
        .new_type_parameter("T", TypeParameterKind::TypeVar, None, None)
        .unwrap();
    heap.set_attr(
        module,
        "params",
        Value::Object(heap.tuple(vec![p.get().unwrap()]).unwrap()),
    )
    .unwrap();
    heap.set_attr(module, "log", Value::Object(heap.list(vec![]).unwrap()))
        .unwrap();
    let cached = heap.module("typing").unwrap();
    heap.set_attr(
        cached,
        "_GenericAlias",
        Value::Object(function(&heap, module, alias_factory)),
    )
    .unwrap();
    heap.dict_set(
        heap.modules_dict().unwrap(),
        Value::from("typing"),
        Value::Object(cached),
    )
    .unwrap();
    let returned = heap.module("other").unwrap();
    heap.set_attr(module, "returned", Value::Object(returned))
        .unwrap();
    let callable = function(&heap, module, entry);
    heap.set_attr(module, "entry", Value::Object(callable))
        .unwrap();
    let hook = function(&heap, module, hook);
    let replacement = heap.dict().unwrap();
    heap.dict_set(replacement, Value::from("__import__"), Value::Object(hook))
        .unwrap();
    // The entry was defined with the canonical builtins; the C intrinsic reads
    // the new raw global mapping, not the function's captured f_builtins.
    heap.dict_set(
        globals,
        Value::from("__builtins__"),
        Value::Object(replacement),
    )
    .unwrap();
    (heap, root, callable, replacement, globals)
}
#[test]
fn intrinsic_uses_current_global_builtins_actual_empty_list_and_cache_instead_of_hook_return() {
    let (heap, _root, entry, _, _) = fixture();
    assert_eq!(
        heap.clone()
            .call(entry, CallArgs::default())
            .unwrap()
            .get()
            .unwrap(),
        Value::from("cached-module")
    );
}
#[test]
fn missing_import_and_cached_none_or_absent_preserve_python_error_type_and_key_payload() {
    for mode in ["missing-hook", "none", "absent", "missing-builtins"] {
        let (heap, _root, entry, replacement, globals) = fixture();
        match mode {
            "missing-hook" => {
                heap.dict_remove(replacement, &Value::from("__import__"))
                    .unwrap();
            }
            "missing-builtins" => {
                heap.dict_remove(globals, &Value::from("__builtins__"))
                    .unwrap();
            }
            "none" => heap
                .dict_set(
                    heap.modules_dict().unwrap(),
                    Value::from("typing"),
                    Value::None,
                )
                .unwrap(),
            _ => {
                heap.dict_remove(heap.modules_dict().unwrap(), &Value::from("typing"))
                    .unwrap();
            }
        }
        let error = heap.clone().call(entry, CallArgs::default()).err().unwrap();
        assert!(
            heap.error_matches(
                &error,
                if mode == "none" {
                    BuiltinType::AttributeError
                } else {
                    BuiltinType::KeyError
                }
            )
            .unwrap(),
            "{mode}: {error:?}"
        );
        let h = heap.exception_value(&error).unwrap().object().unwrap();
        let info = heap.exception_info(h).unwrap();
        if mode != "none" {
            assert_eq!(
                info.arguments,
                vec![Value::from(match mode {
                    "missing-hook" => "__import__",
                    "missing-builtins" => "__builtins__",
                    _ => "typing",
                })]
            );
        }
        heap.clear_exception(h).unwrap();
    }
}
