use pyrustc_web_compat_runtime::*;
use pyrustc_web_compat_server::*;
use pyrustc_web_runtime as web;
use std::{
    cell::RefCell,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};
thread_local! {static SCOPES:RefCell<Vec<ObjectHandle>>=RefCell::new(vec![]);}
thread_local! {static CALLBACKS:RefCell<Vec<RootGuard>>=RefCell::new(vec![]);}
thread_local! {
    static ASGI_REQUEST_OBJECTS: RefCell<Vec<(&'static str, ObjectHandle)>> = const { RefCell::new(Vec::new()) };
}
fn arguments(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn app(heap: &mut Heap, _: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    let scope = args.get("environ").unwrap().object().unwrap();
    SCOPES.with(|scopes| scopes.borrow_mut().push(scope));
    let input = heap.dict_get(scope, &Value::from("wsgi.input"))?.unwrap();
    let read = heap.get_attribute(input, "read")?.get()?.object().unwrap();
    assert_eq!(
        heap.call(read, CallArgs::default())?.get()?,
        Value::Bytes(vec![0, 255].into())
    );
    let headers = heap.list(vec![
        Value::Object(heap.tuple(vec![Value::from("Content-Length"), Value::from("3")])?),
        Value::Object(heap.tuple(vec![Value::from("Set-Cookie"), Value::from("a=1")])?),
        Value::Object(heap.tuple(vec![Value::from("Set-Cookie"), Value::from("b=2")])?),
    ])?;
    let write = heap
        .call(
            args.get("start_response").unwrap().object().unwrap(),
            arguments(vec![Value::from("201 Created"), Value::Object(headers)]),
        )?
        .get()?
        .object()
        .unwrap();
    heap.call(write, arguments(vec![Value::Bytes(vec![0].into())]))?;
    Ok(Value::Object(heap.list(vec![
        Value::Bytes(vec![255].into()),
        Value::Bytes(vec![128].into()),
    ])?))
}
fn asgi_app(heap: &mut Heap, env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    SCOPES.with(|scopes| {
        scopes
            .borrow_mut()
            .push(args.get("scope").unwrap().object().unwrap())
    });
    CALLBACKS.with(|callbacks| {
        callbacks
            .borrow_mut()
            .push(heap.root(args.get("receive").unwrap().clone()).unwrap())
    });
    let locals = heap.locals_storage(vec![])?;
    let mut metadata = NativeCodeMetadata::new("<bridge-test>", "application", "application", 1);
    metadata.flags = 131;
    let coroutine =
        heap.coroutine_new_resumable(asgi_resume, metadata, env.unwrap(), locals, 0, 2)?;
    heap.resumable_set_temp(coroutine, 0, args.get("send").unwrap().clone())?;
    let context = heap.current_context()?;
    ASGI_REQUEST_OBJECTS.with(|objects| {
        objects
            .borrow_mut()
            .extend([("request context", context), ("application coroutine", coroutine)]);
    });
    Ok(Value::Object(coroutine))
}
fn asgi_resume(
    heap: &mut Heap,
    owner: ObjectHandle,
    input: ResumeInput,
) -> RuntimeResult<ResumeOutcome> {
    let mut input = input;
    if heap.resumable_pc(owner)? == 0 {
        resume_input_value(heap, input)?;
        let head = heap.dict()?;
        heap.dict_set(
            head,
            Value::from("type"),
            Value::from("http.response.start"),
        )?;
        heap.dict_set(head, Value::from("status"), Value::from(201))?;
        let send = heap.resumable_get_temp(owner, 0)?.object().unwrap();
        let called = heap.call(send, arguments(vec![Value::Object(head)]))?;
        let iterator = get_await_iterator(heap, called.get()?)?;
        assert!(matches!(
            resume_await_step(heap, &iterator.get()?, ResumeInput::Send(Value::None))?,
            AwaitStep::Return(Value::None)
        ));
        let message = heap.dict()?;
        heap.dict_set(
            message,
            Value::from("type"),
            Value::from("http.response.body"),
        )?;
        heap.dict_set(
            message,
            Value::from("body"),
            Value::Bytes(vec![0, 255, 128].into()),
        )?;
        let called = heap.call(send, arguments(vec![Value::Object(message)]))?;
        let iterator = get_await_iterator(heap, called.get()?)?;
        heap.resumable_set_temp(owner, 1, iterator.get()?)?;
        heap.resumable_set_pc(owner, 1)?;
        input = ResumeInput::Send(Value::None);
    }
    match resume_await_step(heap, &heap.resumable_get_temp(owner, 1)?, input)? {
        AwaitStep::Yield(value) => Ok(ResumeOutcome::AwaitYield(value)),
        AwaitStep::Return(_) => Ok(ResumeOutcome::Return(Value::None)),
    }
}
fn abandoning_app(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let locals = heap.locals_storage(vec![])?;
    let mut metadata = NativeCodeMetadata::new("<bridge-test>", "abandoning", "abandoning", 1);
    metadata.flags = 131;
    let coroutine =
        heap.coroutine_new_resumable(abandoning_resume, metadata, env.unwrap(), locals, 0, 2)?;
    heap.resumable_set_temp(coroutine, 0, args.get("send").unwrap().clone())?;
    Ok(Value::Object(coroutine))
}

fn projected_item_app(heap: &mut Heap, env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    let scope = args.get("scope").unwrap().object().unwrap();
    let extensions = heap.dict_get(scope, &Value::from("extensions"))?.unwrap().object().unwrap();
    let projection = heap.dict_get(extensions, &Value::from(web::fastapi_item::SCOPE_EXTENSION))?;
    if SCOPES.with(|scopes| scopes.borrow().is_empty()) {
        let fields = projection.unwrap().object().unwrap();
        assert_eq!(heap.dict_get(fields, &Value::from("name"))?, Some(Value::from("Coffee")));
        assert_eq!(heap.dict_get(fields, &Value::from("price_token"))?, Some(Value::from("0.10000000000000001")));
        assert_eq!(heap.dict_get(fields, &Value::from("quantity"))?, None);
        let details = heap.dict_get(fields, &Value::from("details"))?.unwrap().object().unwrap();
        assert_eq!(heap.dict_get(details, &Value::from("note"))?, Some(Value::None));
    } else {
        assert!(projection.is_none());
    }
    asgi_app(heap, env, args)
}

#[test]
fn fastapi_reference_ingress_publishes_only_a_complete_model_projection() {
    let mut heap = Heap::new();
    heap.register_module(ModuleSpec {
        name: "pyrustc_web".into(), filename: None, package: String::new(), search_paths: None,
    }, initialize_module).unwrap();
    let module_root = heap.import_module("pyrustc_web").unwrap();
    let module = module_root.get().unwrap().object().unwrap();
    let app = heap.function(NativeFunction {
        code: projected_item_app,
        environment: Some(module),
        metadata: FunctionMetadata {
            name: "application".into(),
            signature: Signature {
                parameters: ["scope", "receive", "send"].into_iter()
                    .map(|name| Parameter::required(name, ParameterKind::PositionalOnly)).collect(),
                ..Default::default()
            },
            ..Default::default()
        },
    }).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let client = thread::spawn(move || {
        let cases: &[&[u8]] = &[
            br#"{"title":false,"titl\u0065":"Coffee","price":0.10000000000000001,"details":{"note":null}}"#,
            br#"{"title":"Coffee","price":2,}"#,
        ];
        for body in cases {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut socket = loop {
                if let Ok(socket) = TcpStream::connect(("127.0.0.1", port)) {
                    break socket;
                }
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            };
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            write!(socket, "POST /v1/items/7 HTTP/1.1\r\nHost: local\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", body.len()).unwrap();
            socket.write_all(body).unwrap();
            let mut response = Vec::new();
            socket.read_to_end(&mut response).unwrap();
            assert!(response.starts_with(b"HTTP/1.1 201 "));
        }
    });
    let count = serve(&heap, module, Value::Object(app), ServerConfig {
        port, max_requests: 2, lifespan: false, ..Default::default()
    }, Interface::FastApiReference).unwrap();
    client.join().unwrap();
    assert_eq!(count, 2);
}
fn abandoning_resume(
    heap: &mut Heap,
    owner: ObjectHandle,
    input: ResumeInput,
) -> RuntimeResult<ResumeOutcome> {
    match asgi_resume(heap, owner, input)? {
        ResumeOutcome::AwaitYield(_) => Ok(ResumeOutcome::Return(Value::None)),
        other => Ok(other),
    }
}

#[test]
fn typed_request_region_avoids_heap_work_and_unmatched_requests_use_asgi() {
    use std::rc::Rc;

    #[derive(Debug, PartialEq, Eq)]
    struct CompatibilityActivity {
        heap: HeapActivity,
        traced_handles: u64,
        dynamic_calls: u64,
        handle_checks: u64,
        value_copies: u64,
    }

    struct Plan {
        heap: Heap,
        samples: Rc<RefCell<Vec<CompatibilityActivity>>>,
    }
    impl web::NativeRequestPlan for Plan {
        type Input<'request> = &'request [u8];

        fn select<'request>(&'request self, request: &'request web::Request) -> Option<Self::Input<'request>> {
            let phases = self.heap.request_profile_snapshot().unwrap();
            self.samples.borrow_mut().push(CompatibilityActivity {
                heap: self.heap.activity_counters().unwrap().unwrap(),
                traced_handles: phases.iter().map(|(_, m)| m.call_root_slots).sum(),
                dynamic_calls: phases.iter().map(|(_, m)| m.dynamic_calls).sum(),
                handle_checks: phases.iter().map(|(_, m)| m.handle_checks).sum(),
                value_copies: phases.iter().map(|(_, m)| m.rooted_value_copies).sum(),
            });
            (web::request_method_ref(request) == "POST" && web::request_raw_path(request) == b"/native")
                .then(|| web::request_body_ref(request))
        }

        fn execute<'request>(
            &'request self, frame: web::NativeCallFrame<'_, Self::Input<'request>>,
        ) -> web::TransportResult<web::Response> {
            fn assemble(frame: web::NativeCallFrame<'_, &[u8]>) -> (i64, pyrustc_runtime::Bytes) {
                if frame.args.is_empty() {
                    let detail = frame.region.copy_str("request body required");
                    return (422, pyrustc_runtime::Bytes::from_slice(detail.as_bytes()));
                }
                let body = frame.region.copy_bytes(frame.args);
                (201, pyrustc_runtime::Bytes::from_slice(body))
            }
            let (status, body) = assemble(frame);
            web::response_new(status, body).map_err(|error| web::TransportError::Protocol(error.to_string()))
        }
    }

    let mut heap = Heap::new();
    heap.register_module(ModuleSpec {
        name: "pyrustc_web".into(), filename: None, package: String::new(), search_paths: None,
    }, initialize_module).unwrap();
    let module_root = heap.import_module("pyrustc_web").unwrap();
    let module = module_root.get().unwrap().object().unwrap();
    let function = heap.function(NativeFunction {
        code: asgi_app,
        environment: Some(module),
        metadata: FunctionMetadata {
            name: "application".into(),
            signature: Signature {
                parameters: ["scope", "receive", "send"].into_iter()
                    .map(|name| Parameter::required(name, ParameterKind::PositionalOnly)).collect(),
                ..Default::default()
            },
            ..Default::default()
        },
    }).unwrap();
    heap.enable_activity_counters().unwrap();
    heap.enable_request_profile().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let client = thread::spawn(move || {
        let exchange = |path, body: &[u8]| {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut socket = loop {
                if let Ok(socket) = TcpStream::connect(("127.0.0.1", port)) {
                    break socket;
                }
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            };
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            write!(socket, "POST {path} HTTP/1.1\r\nHost: local\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", body.len()).unwrap();
            socket.write_all(body).unwrap();
            let mut response = Vec::new();
            socket.read_to_end(&mut response).unwrap();
            response
        };
        let body = vec![0xAB; 8192];
        let success = exchange("/native", &body);
        assert!(success.starts_with(b"HTTP/1.1 201 "));
        assert!(success.ends_with(&body));
        // A completed native request must not arm the compatibility idle GC.
        thread::sleep(Duration::from_millis(1200));
        let invalid = exchange("/native", b"");
        assert!(invalid.starts_with(b"HTTP/1.1 422 "));
        assert!(invalid.ends_with(b"request body required"));
        assert!(exchange("/fallback", b"").starts_with(b"HTTP/1.1 201 "));
    });
    let samples = Rc::new(RefCell::new(Vec::new()));
    let count = serve_asgi_with_native_plan(&heap, module, Value::Object(function), ServerConfig {
        port, max_requests: 3, lifespan: false, ..Default::default()
    }, Plan { heap: heap.clone(), samples: samples.clone() }).unwrap();
    client.join().unwrap();
    assert_eq!(count, 3);
    let samples = samples.borrow();
    assert_eq!(samples.len(), 3);
    assert_eq!(samples[0], samples[1]);
    assert_eq!(samples[1], samples[2]);
    SCOPES.with(|scopes| assert_eq!(scopes.borrow().len(), 1));
    let after = heap.activity_counters().unwrap().unwrap();
    assert!(after.object_allocations > samples[2].heap.object_allocations);
}

#[test]
fn portable_plan_runs_on_transport_and_leaves_other_requests_to_the_owner() {
    struct Direct(thread::ThreadId);
    impl web::NativeRequestPlan for Direct {
        type Input<'request> = ();

        fn select<'request>(&'request self, request: &'request web::Request) -> Option<()> {
            (web::request_raw_path(request) == b"/native").then_some(())
        }

        fn execute<'request>(
            &'request self,
            _: web::NativeCallFrame<'_, Self::Input<'request>>,
        ) -> web::TransportResult<web::Response> {
            assert_ne!(thread::current().id(), self.0);
            Ok(web::response_new(200, pyrustc_runtime::Bytes::from_slice(b"direct")).unwrap())
        }
    }

    let mut heap = Heap::new();
    heap.register_module(ModuleSpec {
        name: "pyrustc_web".into(), filename: None, package: String::new(), search_paths: None,
    }, initialize_module).unwrap();
    let module_root = heap.import_module("pyrustc_web").unwrap();
    let module = module_root.get().unwrap().object().unwrap();
    let app = heap.function(NativeFunction {
        code: asgi_app,
        environment: Some(module),
        metadata: FunctionMetadata {
            name: "application".into(),
            signature: Signature {
                parameters: ["scope", "receive", "send"].into_iter()
                    .map(|name| Parameter::required(name, ParameterKind::PositionalOnly)).collect(),
                ..Default::default()
            },
            ..Default::default()
        },
    }).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let client = thread::spawn(move || {
        for (path, status, body) in [("/native", b"HTTP/1.1 200 ".as_slice(), b"direct".as_slice()),
            ("/fallback", b"HTTP/1.1 201 ".as_slice(), [0, 255, 128].as_slice())] {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut socket = loop {
                if let Ok(socket) = TcpStream::connect(("127.0.0.1", port)) {
                    break socket;
                }
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            };
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            write!(socket, "GET {path} HTTP/1.1\r\nHost: local\r\nConnection: close\r\n\r\n").unwrap();
            let mut response = Vec::new();
            socket.read_to_end(&mut response).unwrap();
            assert!(response.starts_with(status));
            assert!(response.windows(body.len()).any(|bytes| bytes == body));
        }
    });
    let count = serve_asgi_with_transport_plan(&heap, module, Value::Object(app), ServerConfig {
        port, max_requests: 2, lifespan: false, ..Default::default()
    }, Direct(thread::current().id())).unwrap();
    client.join().unwrap();
    assert_eq!(count, 2);
    SCOPES.with(|scopes| assert_eq!(scopes.borrow().len(), 1));
}

#[test]
fn manually_started_unawaited_send_cannot_fake_a_completed_response() {
    let mut heap = Heap::new();
    heap.register_module(
        ModuleSpec {
            name: "pyrustc_web".into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        initialize_module,
    )
    .unwrap();
    let module_root = heap.import_module("pyrustc_web").unwrap();
    let module = module_root.get().unwrap().object().unwrap();
    let function = heap
        .function(NativeFunction {
            code: abandoning_app,
            environment: Some(module),
            metadata: FunctionMetadata {
                name: "application".into(),
                signature: Signature {
                    parameters: ["scope", "receive", "send"]
                        .into_iter()
                        .map(|name| Parameter::required(name, ParameterKind::PositionalOnly))
                        .collect(),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    let _root = heap.root(Value::Object(function)).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let client = thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(5);
        let mut socket = loop {
            match TcpStream::connect(("127.0.0.1", port)) {
                Ok(socket) => break socket,
                Err(_) => {
                    assert!(Instant::now() < end);
                    thread::sleep(Duration::from_millis(5));
                }
            }
        };
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
            .write_all(b"GET / HTTP/1.1\r\nHost: local\r\nConnection: close\r\n\r\n")
            .unwrap();
        let _ = socket.read_to_end(&mut vec![]);
    });
    let error = serve(
        &heap,
        module,
        Value::Object(function),
        ServerConfig {
            port,
            max_requests: 1,
            lifespan: false,
            ..Default::default()
        },
        Interface::Asgi,
    )
    .err()
    .unwrap();
    assert!(
        heap.render_error(&error)
            .contains("unawaited native receive/send")
    );
    client.join().unwrap();
}
#[test]
fn asgi_native_call_frame_releases_suspended_request_roots_after_transport_ack() {
    let mut heap = Heap::new();
    heap.register_module(
        ModuleSpec {
            name: "pyrustc_web".into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        initialize_module,
    )
    .unwrap();
    let module_root = heap.import_module("pyrustc_web").unwrap();
    let module = module_root.get().unwrap().object().unwrap();
    let function = heap
        .function(NativeFunction {
            code: asgi_app,
            environment: Some(module),
            metadata: FunctionMetadata {
                name: "application".into(),
                signature: Signature {
                    parameters: ["scope", "receive", "send"]
                        .into_iter()
                        .map(|name| Parameter::required(name, ParameterKind::PositionalOnly))
                        .collect(),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    let _app = heap.root(Value::Object(function)).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let client = thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(5);
        let mut socket = loop {
            match TcpStream::connect(("127.0.0.1", port)) {
                Ok(socket) => break socket,
                Err(_) => {
                    assert!(Instant::now() < end);
                    thread::sleep(Duration::from_millis(5));
                }
            }
        };
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
            .write_all(b"GET / HTTP/1.1\r\nHost: local\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut result = vec![];
        socket.read_to_end(&mut result).unwrap();
        result
    });
    let serve = heap
        .get_attribute(Value::Object(module), "serve_asgi")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    let mut call = arguments(vec![Value::Object(function)]);
    call.keyword("port", Value::from(i64::from(port)));
    call.keyword("max_requests", Value::from(1));
    call.keyword("lifespan", Value::Bool(false));
    assert_eq!(
        heap.call(serve, call).unwrap().get().unwrap(),
        Value::from(1)
    );
    let response = client.join().unwrap();
    assert!(response.starts_with(b"HTTP/1.1 201"));
    assert!(response.windows(3).any(|w| w == [0, 255, 128]));
    // The server drains and collects while the native call frame is still
    // active. An explicit collection here could hide roots pinned to that frame.
    ASGI_REQUEST_OBJECTS.with(|objects| {
        let mut objects = objects.borrow_mut();
        assert_eq!(objects.len(), 2);
        for (label, handle) in objects.drain(..) {
            assert_eq!(
                heap.kind(handle),
                Err(RuntimeError::StaleHandle(handle)),
                "ASGI {label} survived the server drain"
            );
        }
    });
    heap.collect().unwrap();
    SCOPES.with(|scopes| {
        for scope in scopes.borrow_mut().drain(..) {
            assert!(
                heap.kind(scope).is_err(),
                "ASGI scope retained in the serve frame"
            );
        }
    });
    CALLBACKS.with(|callbacks| {
        for callback in callbacks.borrow_mut().drain(..) {
            let function = callback.get().unwrap().object().unwrap();
            let error = heap.call(function, CallArgs::default()).err().unwrap();
            assert!(error.to_string().contains("outlived its session"));
        }
    });
}
#[test]
fn owner_thread_wsgi_callback_streams_and_releases_request_scopes() {
    let heap = Heap::new();
    let module = heap.module("pyrustc_web").unwrap();
    let module_root = heap.root(Value::Object(module)).unwrap();
    heap.register_module(
        ModuleSpec {
            name: "pyrustc_web".into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        initialize_module,
    )
    .unwrap();
    let module = heap
        .clone()
        .import_module("pyrustc_web")
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    let function = heap
        .function(NativeFunction {
            code: app,
            environment: Some(module),
            metadata: FunctionMetadata {
                name: "application".into(),
                signature: Signature {
                    parameters: vec![
                        Parameter::required("environ", ParameterKind::PositionalOnly),
                        Parameter::required("start_response", ParameterKind::PositionalOnly),
                    ],
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    let _app = heap.root(Value::Object(function)).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let client = thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(5);
        let mut socket = loop {
            match TcpStream::connect(("127.0.0.1", port)) {
                Ok(socket) => break socket,
                Err(_) => {
                    assert!(Instant::now() < end);
                    thread::sleep(Duration::from_millis(5));
                }
            }
        };
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket.write_all(b"POST / HTTP/1.1\r\nHost: local\r\nConnection: close\r\nContent-Length: 2\r\n\r\n\x00\xff").unwrap();
        let mut result = vec![];
        socket.read_to_end(&mut result).unwrap();
        result
    });
    let count = serve(
        &heap,
        module,
        Value::Object(function),
        ServerConfig {
            port,
            max_requests: 1,
            lifespan: false,
            ..Default::default()
        },
        Interface::Wsgi,
    )
    .unwrap();
    assert_eq!(count, 1);
    let result = client.join().unwrap();
    assert!(result.starts_with(b"HTTP/1.1 201"));
    assert!(result.ends_with(&[0, 255, 128]));
    let text = String::from_utf8_lossy(&result);
    assert!(text.contains("set-cookie: a=1"));
    assert!(text.contains("set-cookie: b=2"));
    SCOPES.with(|scopes| {
        for scope in scopes.borrow_mut().drain(..) {
            assert!(
                heap.kind(scope).is_err(),
                "request scope retained beyond its session"
            );
        }
    });
    drop(module_root);
}
