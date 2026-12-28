use num_bigint::BigInt;
use pyrustc_web_compat_runtime::*;

fn metadata(name: &str, signature: Signature) -> FunctionMetadata {
    FunctionMetadata {
        name: name.into(),
        qualname: format!("tests.{name}"),
        module: "tests".into(),
        signature,
        ..Default::default()
    }
}
fn inert(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::None)
}

#[test]
fn alias_identity_and_shared_mutation_are_not_deep_copied() {
    let heap = Heap::new();
    let big: BigInt = BigInt::from(1u8) << 100;
    let list = heap
        .list(vec![
            Value::None,
            Value::Bool(true),
            Value::Int(big.clone()),
            Value::Float(1.25),
            Value::from("한글"),
            Value::from(vec![0, 255]),
        ])
        .unwrap();
    let alias = Value::Object(list).clone();
    let root = heap.root(alias.clone()).unwrap();
    heap.list_append(alias.object().unwrap(), Value::from(7i64))
        .unwrap();
    assert_eq!(root.get().unwrap(), Value::Object(list));
    assert_eq!(heap.list_items(list).unwrap().len(), 7);
    assert_eq!(heap.list_items(list).unwrap()[2], Value::Int(big));
}

#[test]
fn mixed_dictionary_numeric_keys_coalesce_and_unhashable_keys_fail() {
    let heap = Heap::new();
    let dict = heap.dict().unwrap();
    heap.dict_set(dict, Value::Bool(true), Value::from("first"))
        .unwrap();
    heap.dict_set(dict, Value::from(1i64), Value::from("second"))
        .unwrap();
    heap.dict_set(dict, Value::Float(1.0), Value::from("third"))
        .unwrap();
    heap.dict_set(dict, Value::from("one"), Value::from(vec![0, 255]))
        .unwrap();
    heap.dict_set(dict, Value::None, Value::Float(2.5)).unwrap();
    assert_eq!(heap.dict_items(dict).unwrap().len(), 3);
    assert_eq!(
        heap.dict_get(dict, &Value::from(1i64)).unwrap(),
        Some(Value::from("third"))
    );
    let list = heap.list(vec![]).unwrap();
    assert_eq!(
        heap.dict_set(dict, Value::Object(list), Value::None),
        Err(RuntimeError::Unhashable("list"))
    );
    assert!(matches!(
        heap.dict_get(dict, &Value::Float(f64::NAN)),
        Err(RuntimeError::Unsupported(_))
    ));
}

#[test]
fn rooted_recursive_graph_survives_then_entire_cycle_is_collected() {
    let heap = Heap::new();
    let list = heap.list(vec![]).unwrap();
    let dict = heap.dict().unwrap();
    heap.list_append(list, Value::Object(dict)).unwrap();
    heap.dict_set(dict, Value::from("cycle"), Value::Object(list))
        .unwrap();
    let root = heap.root(Value::Object(list)).unwrap();
    assert_eq!(heap.collect().unwrap().retained, 2);
    drop(root);
    assert_eq!(heap.collect().unwrap().reclaimed, 2);
    assert!(matches!(heap.kind(list), Err(RuntimeError::StaleHandle(_))));
    assert!(matches!(heap.kind(dict), Err(RuntimeError::StaleHandle(_))));
}

#[test]
fn heap_activity_counts_distinct_events_and_slot_reuse() -> RuntimeResult<()> {
    let heap = Heap::new();
    assert_eq!(heap.activity_counters()?, None);
    let list = heap.list(vec![])?;
    heap.enable_activity_counters()?;
    let root = heap.root(Value::Object(list))?;
    let _scalar = heap.root(Value::from(42))?;
    assert!(heap.root_object(&Value::from(1))?.is_none());
    let temporary = heap.native_host_scope(|heap| {
        assert_eq!(root.get()?, Value::Object(list));
        heap.dict()
    })?;

    assert!(heap.collect_if_allocated(usize::MAX)?.is_none());
    assert_eq!(heap.collect()?.reclaimed, 1);
    assert_eq!(heap.dict()?.slot(), temporary.slot());
    heap.enable_activity_counters()?;
    assert_eq!(heap.activity_counters()?, Some(HeapActivity {
        object_allocations: 2,
        root_registrations: 2,
        frame_pins: 2,
        collection_calls: 1,
    }));
    Ok(())
}

#[test]
fn request_profile_separates_nested_phases_and_restores_source_frames() -> RuntimeResult<()> {
    let heap = Heap::new();
    assert!(heap.request_profile_snapshot()?.is_empty());
    heap.enable_request_profile()?;
    let route = heap.request_phase(RequestPhase::Routing);
    let _before = heap.dict()?;
    let validation = heap.request_phase(RequestPhase::Validation);
    let _root = heap.root(Value::from(1))?;
    drop(route);
    let _still_validating = heap.dict()?;
    drop(validation);

    heap.native_host_scope(|heap| {
        let globals = Value::Object(heap.dict()?);
        let locals = Value::Object(heap.dict()?);
        heap.set_frame_source("/app/fastapi/dependencies/utils.py", "solve_dependencies", 1, 1, globals, locals)?;
        heap.dict()?;
        Ok(())
    })?;

    let _after = heap.dict()?;
    heap.collect()?;
    let rows = heap.request_profile_snapshot()?;
    let phase = |name| rows.iter().find(|(key, _)| *key == name).unwrap().1;
    assert_eq!(phase(RequestPhase::Routing).object_allocations, 1);
    assert_eq!(phase(RequestPhase::Validation).object_allocations, 1);
    assert_eq!(phase(RequestPhase::Validation).root_registrations, 1);
    assert_eq!(phase(RequestPhase::Validation).object_roots, 0);
    assert_eq!(phase(RequestPhase::Dependencies).object_allocations, 1);
    assert_eq!(phase(RequestPhase::GcMark).collections, 1);
    Ok(())
}

#[test]
fn call_slots_keep_aliased_inputs_alive_and_roll_back_invalid_calls() -> RuntimeResult<()> {
    fn collect_inputs(heap: &mut Heap, _: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
        heap.collect()?;
        let first = args.get("first").unwrap();
        assert_eq!(args.get("alias"), Some(first));
        assert_eq!(heap.list_items(first.object().unwrap())?, vec![Value::from(7)]);
        assert_eq!(args.get("scalar"), Some(&Value::from(42)));
        Ok(first.clone())
    }

    let mut heap = Heap::new();
    let function = heap.function(NativeFunction {
        code: collect_inputs,
        environment: None,
        metadata: metadata("collect_inputs", Signature {
            parameters: ["first", "alias", "scalar"].into_iter()
                .map(|name| Parameter::required(name, ParameterKind::PositionalOnly)).collect(),
            ..Default::default()
        }),
    })?;
    let owner = heap.root(Value::Object(function))?;
    let object = heap.list(vec![Value::from(7)])?;
    heap.enable_request_profile()?;
    let mut args = CallArgs::default();
    args.positional(Value::Object(object));
    args.positional(Value::Object(object));
    args.positional(Value::from(42));
    let result = heap.call(function, args)?;
    assert_eq!(result.get()?, Value::Object(object));
    let (_, call) = heap.request_profile_snapshot()?.into_iter()
        .find(|(phase, _)| *phase == RequestPhase::CompatibilityCall).unwrap();
    assert_eq!(call.call_root_slots, 2);
    assert_eq!(call.root_registrations, 0);
    assert_eq!(call.rooted_value_copies, 0);

    let foreign = Heap::new();
    let mut args = CallArgs::default();
    args.positional(Value::Object(object));
    args.positional(Value::Object(foreign.list(vec![])?));
    assert!(matches!(heap.call(function, args), Err(RuntimeError::ForeignHeap { .. })));
    drop(result);
    drop(owner);
    heap.collect()?;
    assert!(matches!(heap.kind(object), Err(RuntimeError::StaleHandle(_))));
    assert!(matches!(heap.kind(function), Err(RuntimeError::StaleHandle(_))));
    Ok(())
}

#[test]
fn selective_roots_preserve_object_liveness_and_validation() -> RuntimeResult<()> {
    let heap = Heap::new();
    let text = Value::from("owned text");
    assert!(heap.root_object(&text)?.is_none());
    assert!(heap.root_object(&Value::from(42))?.is_none());
    assert_eq!(heap.collect()?.roots, 0);
    let scalar_root = heap.root(text.clone())?;
    assert_eq!(heap.collect()?.roots, 1);
    assert_eq!(scalar_root.get()?, text);
    drop(scalar_root);

    let object = heap.list(vec![text])?;
    let value = Value::Object(object);
    let root = heap.root_object(&value)?.unwrap();
    assert!(matches!(
        Heap::new().root_object(&value),
        Err(RuntimeError::ForeignHeap { .. })
    ));
    assert_eq!(heap.collect()?.retained, 1);
    assert_eq!(root.get()?, value);
    drop(root);
    assert_eq!(heap.collect()?.reclaimed, 1);
    assert!(matches!(
        heap.root_object(&value),
        Err(RuntimeError::StaleHandle(_))
    ));
    Ok(())
}

#[test]
fn stale_generation_never_aliases_a_reused_slot() {
    let heap = Heap::new();
    let old = heap.list(vec![]).unwrap();
    heap.list_append(old, Value::Object(old)).unwrap();
    assert_eq!(heap.collect().unwrap().reclaimed, 1);
    let new = heap.list(vec![Value::from(9i64)]).unwrap();
    assert_eq!(old.slot(), new.slot());
    assert_ne!(old.generation(), new.generation());
    assert!(matches!(
        heap.list_append(old, Value::None),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert_eq!(heap.list_items(new).unwrap(), vec![Value::from(9i64)]);
}

#[test]
fn sparse_sweeps_keep_live_edges_to_reused_slots() -> RuntimeResult<()> {
    let heap = Heap::new();
    let objects = (0..512)
        .map(|_| heap.list(Vec::new()))
        .collect::<RuntimeResult<Vec<_>>>()?;
    let _first = heap.root(Value::Object(objects[1]))?;
    let middle = heap.root(Value::Object(objects[68]))?;
    let _last = heap.root(Value::Object(objects[511]))?;

    let initial = heap.collect()?;
    assert_eq!(
        (initial.before, initial.retained, initial.reclaimed),
        (512, 3, 509)
    );

    let reused = (0..8)
        .map(|_| heap.list(Vec::new()))
        .collect::<RuntimeResult<Vec<_>>>()?;
    assert_eq!(reused[0].slot(), objects[510].slot());
    assert_eq!(
        heap.kind(objects[510]),
        Err(RuntimeError::StaleHandle(objects[510]))
    );
    heap.list_append(objects[1], Value::Object(reused[0]))?;
    drop(middle);

    let after_reuse = heap.collect()?;
    assert_eq!(
        (after_reuse.before, after_reuse.retained, after_reuse.reclaimed),
        (11, 3, 8)
    );
    assert_eq!(heap.kind(reused[0])?, ObjectKind::List);
    assert_eq!(
        heap.kind(reused[1]),
        Err(RuntimeError::StaleHandle(reused[1]))
    );
    assert_eq!(
        heap.kind(objects[68]),
        Err(RuntimeError::StaleHandle(objects[68]))
    );
    assert_eq!(heap.list_items(objects[1])?, vec![Value::Object(reused[0])]);
    assert_eq!(heap.collect()?.reclaimed, 0);
    let stats = heap.arena_stats()?;
    assert_eq!((stats.slots, stats.free), (512, 509));
    assert!(stats.capacity < 32, "vacant handles retain compact indices");
    Ok(())
}

#[test]
fn unobserved_frame_locals_allocate_extras_only_for_an_extra_key() -> RuntimeResult<()> {
    let heap = Heap::new();
    heap.enable_activity_counters()?;
    let locals = heap.locals_storage_layout(vec![("value".into(), false)])?;
    let _root = heap.root(Value::Object(locals))?;
    let known = Value::from("value");
    let extra = Value::from("extra");
    heap.locals_set(locals, known.clone(), Value::from(10))?;
    assert_eq!(heap.locals_get(locals, &known)?, Some(Value::from(10)));
    assert_eq!(heap.locals_get(locals, &extra)?, None);
    assert_eq!(heap.locals_remove(locals, &extra)?, None);
    assert_eq!(heap.activity_counters()?.unwrap().object_allocations, 1);

    let referenced = heap.list(vec![Value::from(11)])?;
    heap.locals_set(locals, extra.clone(), Value::Object(referenced))?;
    assert_eq!(heap.activity_counters()?.unwrap().object_allocations, 3);
    assert_eq!(heap.collect()?.retained, 3);
    assert_eq!(heap.locals_get(locals, &extra)?, Some(Value::Object(referenced)));
    heap.locals_remove(locals, &extra)?;
    assert_eq!(heap.collect()?.reclaimed, 1);
    Ok(())
}

#[cfg(target_pointer_width = "64")]
#[test]
fn arena_slots_stay_compact() {
    let slot_bytes = Heap::new().arena_stats().unwrap().slot_bytes;
    assert!(slot_bytes <= 480, "arena slot is {slot_bytes} bytes");
}

#[test]
fn allocation_pressure_keeps_roots_and_counts_reused_slots() -> RuntimeResult<()> {
    let heap = Heap::new();
    let cycle = heap.list(vec![])?;
    heap.list_append(cycle, Value::Object(cycle))?;
    assert_eq!(heap.collect_if_allocated(2)?, None);

    let shared = heap.list(vec![Value::from(42)])?;
    let _shared = heap.root(Value::Object(shared))?;
    let collection = heap.collect_if_allocated(2)?.unwrap();
    assert_eq!((collection.retained, collection.reclaimed), (1, 1));
    assert_eq!(heap.list_items(shared)?, vec![Value::from(42)]);
    assert!(matches!(heap.kind(cycle), Err(RuntimeError::StaleHandle(_))));
    assert_eq!(heap.collect_if_allocated(1)?, None);

    let reused = heap.list(vec![])?;
    assert_eq!(reused.slot(), cycle.slot());
    assert_eq!(heap.collect_if_allocated(1)?.unwrap().reclaimed, 1);

    heap.list(vec![])?;
    assert_eq!(heap.collect()?.reclaimed, 1);
    assert_eq!(heap.collect_if_allocated(1)?, None);
    Ok(())
}

#[test]
fn root_replace_release_and_heap_drop_lifetime_are_explicit() {
    let heap = Heap::new();
    let alias = heap.clone();
    let first = heap.list(vec![]).unwrap();
    let second = heap.list(vec![]).unwrap();
    let mut root = heap.root(Value::Object(first)).unwrap();
    root.set(Value::Object(second)).unwrap();
    assert_eq!(heap.collect().unwrap().reclaimed, 1);
    drop(heap);
    assert_eq!(root.get().unwrap(), Value::Object(second));
    drop(alias);
    assert_eq!(root.get(), Err(RuntimeError::HeapDropped));
    root.release().unwrap();
    root.release().unwrap();
    assert_eq!(root.get(), Err(RuntimeError::RootReleased));
    drop(root);
}

#[test]
fn foreign_heap_and_cross_thread_handles_are_rejected_without_unsafe_send() {
    let first = Heap::new();
    let second = Heap::new();
    let handle = first.list(vec![]).unwrap();
    assert!(matches!(
        second.kind(handle),
        Err(RuntimeError::ForeignHeap { .. })
    ));
    assert!(matches!(
        second.list(vec![Value::Object(handle)]),
        Err(RuntimeError::ForeignHeap { .. })
    ));
    assert_eq!(second.collect().unwrap().before, 0);
    let rejected = std::thread::spawn(move || {
        matches!(
            Heap::new().kind(handle),
            Err(RuntimeError::WrongThread { .. })
        )
    })
    .join()
    .unwrap();
    assert!(rejected);
}

#[test]
fn module_instance_type_and_base_edges_are_traced() {
    let heap = Heap::new();
    let base = heap
        .type_object(TypeMetadata {
            name: "Base".into(),
            module: "example".into(),
            bases: vec![],
        })
        .unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "Child".into(),
            module: "example".into(),
            bases: vec![base],
        })
        .unwrap();
    let object = heap.instance(class).unwrap();
    let module = heap.module("example").unwrap();
    heap.set_attr(object, "self", Value::Object(object))
        .unwrap();
    heap.set_attr(module, "instance", Value::Object(object))
        .unwrap();
    let root = heap.root(Value::Object(module)).unwrap();
    assert_eq!(heap.collect().unwrap().retained, 4);
    assert_eq!(heap.module_name(module).unwrap(), "example");
    assert_eq!(heap.type_metadata(class).unwrap().bases, vec![base]);
    assert_eq!(
        heap.get_attr(object, "self").unwrap(),
        Some(Value::Object(object))
    );
    drop(root);
    assert_eq!(heap.collect().unwrap().reclaimed, 4);
}

#[test]
fn signature_defaults_kinds_variadics_and_duplicate_errors() {
    use ParameterKind::*;
    let signature = Signature {
        parameters: vec![
            Parameter::required("x", PositionalOnly),
            Parameter::defaulted("y", PositionalOrKeyword, Value::from(2i64)),
            Parameter::required("z", KeywordOnly),
        ],
        varargs: Some("args".into()),
        varkw: Some("kwargs".into()),
    };
    let mut args = CallArgs::default();
    args.positional(Value::from(1i64));
    args.keyword("z", Value::from(3i64));
    args.keyword("x", Value::from(9i64));
    args.keyword("extra", Value::None);
    let bound = signature.bind(&args).unwrap();
    assert_eq!(bound.get("y"), Some(&Value::from(2i64)));
    assert_eq!(
        bound.varkw,
        vec![
            ("x".into(), Value::from(9i64)),
            ("extra".into(), Value::None)
        ]
    );
    let mut duplicate = args.clone();
    duplicate.keyword("z", Value::None);
    assert_eq!(
        signature.bind(&duplicate).unwrap_err(),
        BindError::DuplicateKeyword("z".into())
    );
    let mut multiple = args.clone();
    multiple.positional(Value::from(7i64));
    multiple.keyword("y", Value::None);
    assert_eq!(
        signature.bind(&multiple).unwrap_err(),
        BindError::MultipleValues("y".into())
    );
    assert_eq!(
        signature.bind(&CallArgs::default()).unwrap_err(),
        BindError::MissingRequired(vec!["x".into(), "z".into()])
    );
    let simple = Signature {
        parameters: vec![Parameter::required("x", PositionalOnly)],
        ..Default::default()
    };
    let mut keyword = CallArgs::default();
    keyword.keyword("x", Value::None);
    assert_eq!(
        simple.bind(&keyword).unwrap_err(),
        BindError::PositionalOnlyKeyword("x".into())
    );
    let mut extra = CallArgs::default();
    extra.positional(Value::None);
    extra.positional(Value::None);
    assert!(matches!(
        simple.bind(&extra),
        Err(BindError::TooManyPositional { .. })
    ));
}

fn collecting_callback(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    bound: BoundCall,
) -> RuntimeResult<Value> {
    let environment = environment.unwrap();
    let callee = heap
        .get_attr(environment, "callee")?
        .unwrap()
        .object()
        .unwrap();
    let metadata = heap.function_metadata(callee)?;
    heap.collect()?;
    let argument = bound.get("argument").unwrap().object().unwrap();
    let default = bound.get("default").unwrap().object().unwrap();
    heap.kind(argument)?;
    heap.kind(default)?;
    heap.kind(metadata.annotations[0].1.object().unwrap())?;
    heap.kind(metadata.wrapped.unwrap())?;
    heap.set_attr(environment, "called", Value::Bool(true))?;
    let returned = heap.list(vec![Value::Object(argument), Value::Object(default)])?;
    heap.collect()?; // Fresh frame allocations are roots even before native return.
    heap.kind(returned)?;
    Ok(Value::Object(returned))
}

#[test]
fn callback_collect_reentry_roots_callee_environment_arguments_metadata_and_return() {
    let mut heap = Heap::new();
    let environment = heap.module("closure").unwrap();
    let argument = heap.list(vec![Value::from(1i64)]).unwrap();
    let default = heap.list(vec![Value::from(2i64)]).unwrap();
    let annotation = heap.list(vec![]).unwrap();
    let wrapped = heap
        .function(NativeFunction {
            code: inert,
            environment: None,
            metadata: metadata("wrapped", Signature::default()),
        })
        .unwrap();
    let mut information = metadata(
        "collecting",
        Signature {
            parameters: vec![
                Parameter::required("argument", ParameterKind::PositionalOrKeyword),
                Parameter::defaulted(
                    "default",
                    ParameterKind::KeywordOnly,
                    Value::Object(default),
                ),
            ],
            ..Default::default()
        },
    );
    information
        .annotations
        .push(("return".into(), Value::Object(annotation)));
    information.wrapped = Some(wrapped);
    let callee = heap
        .function(NativeFunction {
            code: collecting_callback,
            environment: Some(environment),
            metadata: information,
        })
        .unwrap();
    heap.set_attr(environment, "callee", Value::Object(callee))
        .unwrap();
    let mut args = CallArgs::default();
    args.positional(Value::Object(argument));
    let result = heap.call(callee, args).unwrap();
    let returned = result.get().unwrap().object().unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.list_items(returned).unwrap(),
        vec![Value::Object(argument), Value::Object(default)]
    );
    assert!(matches!(
        heap.kind(callee),
        Err(RuntimeError::StaleHandle(_))
    ));
    drop(result);
    assert_eq!(heap.collect().unwrap().reclaimed, 3);
}

fn replace_defaults_and_collect(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    bound: BoundCall,
) -> RuntimeResult<Value> {
    let callee = heap.get_attr(environment.unwrap(), "callee")?.unwrap();
    let defaults = heap.tuple(vec![Value::from(3)])?;
    let keyword_defaults = heap.dict()?;
    heap.dict_set(keyword_defaults, Value::from("keyword"), Value::from(4))?;
    heap.set_attribute(callee.clone(), "__defaults__", Value::Object(defaults))?;
    heap.set_attribute(callee, "__kwdefaults__", Value::Object(keyword_defaults))?;
    heap.collect()?;
    let items = ["positional", "keyword"]
        .into_iter()
        .map(|name| match bound.get(name).unwrap() {
            Value::Object(handle) => Ok(heap.list_items(*handle)?[0].clone()),
            value => Ok(value.clone()),
        })
        .collect::<RuntimeResult<Vec<_>>>()?;
    Ok(Value::Object(heap.tuple(items)?))
}

#[test]
fn replacing_live_defaults_keeps_the_current_call_bound_across_collection() -> RuntimeResult<()> {
    let mut heap = Heap::new();
    let environment = heap.module("defaults")?;
    let callee = heap.function(NativeFunction {
        code: replace_defaults_and_collect,
        environment: Some(environment),
        metadata: metadata(
            "replace_defaults_and_collect",
            Signature {
                parameters: vec![
                    Parameter::required("positional", ParameterKind::PositionalOrKeyword),
                    Parameter::required("keyword", ParameterKind::KeywordOnly),
                ],
                ..Default::default()
            },
        ),
    })?;
    heap.set_attr(environment, "callee", Value::Object(callee))?;
    let _callee = heap.root(Value::Object(callee))?;
    let old_positional = heap.list(vec![Value::from(1)])?;
    let old_keyword = heap.list(vec![Value::from(2)])?;
    let defaults = heap.tuple(vec![Value::Object(old_positional)])?;
    let keyword_defaults = heap.dict()?;
    heap.dict_set(
        keyword_defaults,
        Value::from("keyword"),
        Value::Object(old_keyword),
    )?;
    heap.set_attribute(
        Value::Object(callee),
        "__defaults__",
        Value::Object(defaults),
    )?;
    heap.set_attribute(
        Value::Object(callee),
        "__kwdefaults__",
        Value::Object(keyword_defaults),
    )?;

    let first = heap.call(callee, CallArgs::default())?;
    assert_eq!(
        heap.tuple_items(first.get()?.object().unwrap())?,
        vec![Value::from(1), Value::from(2)]
    );
    heap.collect()?;
    for previous in [old_positional, old_keyword] {
        assert!(matches!(
            heap.kind(previous),
            Err(RuntimeError::StaleHandle(_))
        ));
    }

    let second = heap.call(callee, CallArgs::default())?;
    assert_eq!(
        heap.tuple_items(second.get()?.object().unwrap())?,
        vec![Value::from(3), Value::from(4)]
    );
    Ok(())
}

fn make_list(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.list(vec![Value::from(7i64)])?))
}
fn nested_call(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let inner = heap.list_items(environment.unwrap())?[0].object().unwrap();
    let root = heap.call(inner, CallArgs::default())?;
    let result = root.get()?;
    drop(root);
    heap.collect()?;
    heap.kind(result.object().unwrap())?;
    Ok(result)
}

#[test]
fn nested_result_borrow_is_protected_until_outer_frame_returns() {
    let mut heap = Heap::new();
    let inner = heap
        .function(NativeFunction {
            code: make_list,
            environment: None,
            metadata: metadata("inner", Signature::default()),
        })
        .unwrap();
    let environment = heap.list(vec![Value::Object(inner)]).unwrap();
    let outer = heap
        .function(NativeFunction {
            code: nested_call,
            environment: Some(environment),
            metadata: metadata("outer", Signature::default()),
        })
        .unwrap();
    let result = heap.call(outer, CallArgs::default()).unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.list_items(result.get().unwrap().object().unwrap())
            .unwrap(),
        vec![Value::from(7i64)]
    );
}

fn failing_callback(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    heap.list(vec![])?;
    Err(RuntimeError::TypeError("fixture error".into()))
}
fn panicking_callback(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    heap.list(vec![])?;
    panic!("fixture panic")
}

#[test]
fn error_and_panic_unwinding_release_call_frames_and_temporary_roots() {
    let mut heap = Heap::new();
    let failed = heap
        .function(NativeFunction {
            code: failing_callback,
            environment: None,
            metadata: metadata("failed", Signature::default()),
        })
        .unwrap();
    assert!(matches!(
        heap.call(failed, CallArgs::default()),
        Err(RuntimeError::TypeError(_))
    ));
    let after = heap.collect().unwrap();
    assert_eq!(after.roots, 0);
    assert_eq!(after.frames, 0);
    assert_eq!(after.reclaimed, 2);
    let panicking = heap
        .function(NativeFunction {
            code: panicking_callback,
            environment: None,
            metadata: metadata("panic", Signature::default()),
        })
        .unwrap();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || heap.call(panicking, CallArgs::default())
        ))
        .is_err()
    );
    let after = heap.collect().unwrap();
    assert_eq!(after.roots, 0);
    assert_eq!(after.frames, 0);
    assert_eq!(after.reclaimed, 2);
}

fn eval_first(heap: &mut Heap, environment: Option<ObjectHandle>) -> RuntimeResult<Value> {
    heap.list_append(environment.unwrap(), Value::from("first"))?;
    Ok(Value::Object(heap.list(vec![])?))
}
fn eval_second(heap: &mut Heap, environment: Option<ObjectHandle>) -> RuntimeResult<Value> {
    heap.list_append(environment.unwrap(), Value::from("second"))?;
    heap.collect()?;
    Ok(Value::Object(heap.list(vec![])?))
}

#[test]
fn keyword_evaluation_order_and_temporary_argument_roots_precede_binding_error() {
    let mut heap = Heap::new();
    let log = heap.list(vec![]).unwrap();
    let log_root = heap.root(Value::Object(log)).unwrap();
    let arguments = RootedCallArgs::evaluate(
        &mut heap,
        vec![
            ArgumentExpression {
                keyword: Some("x".into()),
                code: eval_first,
                environment: Some(log),
            },
            ArgumentExpression {
                keyword: Some("x".into()),
                code: eval_second,
                environment: Some(log),
            },
        ],
    )
    .unwrap();
    assert_eq!(
        heap.list_items(log).unwrap(),
        vec![Value::from("first"), Value::from("second")]
    );
    let signature = Signature {
        parameters: vec![Parameter::required("x", ParameterKind::PositionalOrKeyword)],
        ..Default::default()
    };
    assert_eq!(
        signature.bind(arguments.arguments()).unwrap_err(),
        BindError::DuplicateKeyword("x".into())
    );
    assert_eq!(heap.collect().unwrap().retained, 3);
    drop(arguments);
    assert_eq!(heap.collect().unwrap().reclaimed, 2);
    drop(log_root);
}

#[test]
fn user_name_conversion_runs_before_arena_borrow() {
    struct CollectingName {
        heap: Heap,
        temporary: Option<RootGuard>,
    }
    impl From<CollectingName> for String {
        fn from(mut name: CollectingName) -> String {
            drop(name.temporary.take());
            assert_eq!(name.heap.collect().unwrap().reclaimed, 1);
            "field".into()
        }
    }
    let heap = Heap::new();
    let module = heap.module("example").unwrap();
    let module_root = heap.root(Value::Object(module)).unwrap();
    let unused = heap.list(vec![]).unwrap();
    let temporary = heap.root(Value::Object(unused)).unwrap();
    heap.set_attr(
        module,
        CollectingName {
            heap: heap.clone(),
            temporary: Some(temporary),
        },
        Value::from(7i64),
    )
    .unwrap();
    assert_eq!(
        heap.get_attr(module, "field").unwrap(),
        Some(Value::from(7i64))
    );
    drop(module_root);
}

fn first_argument(
    _: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    Ok(arguments.get("x").unwrap().clone())
}

#[test]
fn evaluated_call_roots_callee_before_argument_gc_and_keeps_return() {
    let mut heap = Heap::new();
    let log = heap.list(vec![]).unwrap();
    let log_root = heap.root(Value::Object(log)).unwrap();
    let callee = heap
        .function(NativeFunction {
            code: first_argument,
            environment: None,
            metadata: metadata(
                "first",
                Signature {
                    parameters: vec![
                        Parameter::required("x", ParameterKind::PositionalOrKeyword),
                        Parameter::required("y", ParameterKind::PositionalOrKeyword),
                    ],
                    ..Default::default()
                },
            ),
        })
        .unwrap();
    let result = heap
        .call_evaluated(
            callee,
            vec![
                ArgumentExpression {
                    keyword: Some("x".into()),
                    code: eval_first,
                    environment: Some(log),
                },
                ArgumentExpression {
                    keyword: Some("y".into()),
                    code: eval_second,
                    environment: Some(log),
                },
            ],
        )
        .unwrap();
    heap.collect().unwrap();
    heap.kind(result.get().unwrap().object().unwrap()).unwrap();
    assert_eq!(
        heap.list_items(log).unwrap(),
        vec![Value::from("first"), Value::from("second")]
    );
    drop(log_root);
}
