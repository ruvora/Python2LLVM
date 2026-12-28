use pyrustc_web_compat_runtime::*;

fn long_lived_callback(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let before = heap.collect()?.frames;
    for _ in 0..3 {
        let object = heap.native_host_scope(|heap| {
            let object = heap.list(vec![])?;
            heap.set_attr(env, "request", Value::Object(object))?;
            assert_eq!(heap.get_attr(env, "request")?, Some(Value::Object(object)));
            heap.delete_binding(env, "request")?;
            assert_eq!(heap.collect()?.frames, before + 1);
            heap.list_items(object)?;
            Ok(object)
        })?;
        heap.collect()?;
        assert!(matches!(
            heap.kind(object),
            Err(RuntimeError::StaleHandle(_))
        ));
    }
    let escaped = heap.native_host_scope(|heap| {
        let object = heap.list(vec![Value::from("rooted response")])?;
        heap.root(Value::Object(object))
    })?;
    let object = heap.native_host_scope(|_| escaped.get())?.object().unwrap();
    heap.collect()?;
    heap.native_host_scope(|heap| heap.list_items(object))?;
    drop(escaped);
    heap.collect()?;
    assert!(matches!(
        heap.kind(object),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert_eq!(heap.collect()?.frames, before);
    Ok(Value::None)
}

#[test]
fn request_pins_do_not_leak_into_a_long_lived_server_call_frame() {
    let mut heap = Heap::new();
    let env = heap.module("native_server_scope").unwrap();
    let function = heap
        .function(NativeFunction {
            code: long_lived_callback,
            environment: Some(env),
            metadata: FunctionMetadata::default(),
        })
        .unwrap();
    assert_eq!(
        heap.call(function, CallArgs::default())
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
}

#[test]
fn host_scope_drops_its_frame_after_error_and_panic() {
    let heap = Heap::new();
    let before = heap.collect().unwrap().frames;
    let result: RuntimeResult<()> =
        heap.native_host_scope(|_| Err(RuntimeError::Unsupported("host failure")));
    assert_eq!(result, Err(RuntimeError::Unsupported("host failure")));
    assert_eq!(heap.collect().unwrap().frames, before);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _: RuntimeResult<()> = heap.native_host_scope(|_| panic!("host callback unwind"));
    }));
    assert!(result.is_err());
    assert_eq!(heap.collect().unwrap().frames, before);
}
