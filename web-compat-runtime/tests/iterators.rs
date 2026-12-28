use pyrustc_web_compat_runtime::*;

fn function(heap: &Heap, code: NativeCode, environment: Option<ObjectHandle>) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment,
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
fn class(heap: &Heap, name: &str, bases: Vec<ObjectHandle>) -> ObjectHandle {
    heap.type_object(TypeMetadata {
        name: name.into(),
        module: "tests".into(),
        bases,
    })
    .unwrap()
}
fn int(value: Value) -> i64 {
    let Value::Int(value) = value else {
        panic!("not int")
    };
    value.to_string().parse().unwrap()
}

#[test]
fn container_iterators_read_one_value_at_a_time_without_snapshots() -> RuntimeResult<()> {
    let heap = Heap::new();
    let values = (0..64_i64).map(Value::from).collect::<Vec<_>>();
    let list = heap.list(values.clone())?;
    let tuple = heap.tuple(values.clone())?;
    let dictionary = heap.dict()?;
    let set = heap.set_from_values(values)?;
    let containers = [list, tuple, dictionary, set];
    let _roots = containers.map(|handle| heap.root(Value::Object(handle)).unwrap());
    for index in 0..64_i64 {
        heap.dict_set(dictionary, Value::from(index), Value::None)?;
    }
    heap.dict_remove(dictionary, &Value::from(1))?;
    heap.dict_set(dictionary, Value::from(64), Value::None)?;
    heap.enable_request_profile()?;
    for handle in containers {
        let iterator = get_iterator(&heap, Value::Object(handle))?;
        let iterator = iterator.get()?;
        for index in 0..64_i64 {
            let expected = if handle == dictionary && index >= 1 { index + 1 } else { index };
            if handle == set {
                assert!(iterator_next(&heap, &iterator)?.is_some());
            } else {
                assert_eq!(iterator_next(&heap, &iterator)?.unwrap().get()?, Value::from(expected));
            }
        }
        assert!(iterator_next(&heap, &iterator)?.is_none());
    }
    let profile = heap.request_profile_snapshot()?;
    assert_eq!(profile.iter().map(|(_, row)| row.container_snapshot_values).sum::<u64>(), 0);
    assert_eq!(profile.iter().map(|(_, row)| row.container_selected_values).sum::<u64>(), 4 * 64);
    Ok(())
}

#[test]
fn native_iterators_preserve_none_unicode_bytes_alias_and_live_list_mutation() {
    let heap = Heap::new();
    let list = heap.list(vec![Value::None, Value::from(1i64)]).unwrap();
    let iterator = get_iterator(&heap, Value::Object(list)).unwrap();
    assert_eq!(
        get_iterator(&heap, iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        iterator.get().unwrap()
    );
    assert_eq!(
        iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
    heap.list_append(list, Value::from(2i64)).unwrap();
    assert_eq!(
        int(iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .unwrap()
            .get()
            .unwrap()),
        1
    );
    assert_eq!(
        int(iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .unwrap()
            .get()
            .unwrap()),
        2
    );
    assert!(
        iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .is_none()
    );
    heap.collect().unwrap();
    assert!(
        matches!(heap.kind(list), Err(RuntimeError::StaleHandle(_))),
        "exhaustion releases source edge"
    );
    assert!(
        iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .is_none()
    );
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
    let unicode = get_iterator(&heap, Value::from("A한😀")).unwrap();
    for expected in ["A", "한", "😀"] {
        assert_eq!(
            iterator_next(&heap, &unicode.get().unwrap())
                .unwrap()
                .unwrap()
                .get()
                .unwrap(),
            Value::from(expected)
        );
    }
    assert!(
        iterator_next(&heap, &unicode.get().unwrap())
            .unwrap()
            .is_none()
    );
    let bytes = get_iterator(&heap, Value::from(vec![0, 128, 255])).unwrap();
    for expected in [0, 128, 255] {
        assert_eq!(
            int(iterator_next(&heap, &bytes.get().unwrap())
                .unwrap()
                .unwrap()
                .get()
                .unwrap()),
            expected
        );
    }
}

#[test]
fn dictionary_iterator_keeps_insertion_positions_and_detects_size_and_keys_changes() {
    let heap = Heap::new();
    let dict = heap.dict().unwrap();
    heap.dict_set(dict, Value::from("a"), Value::None).unwrap();
    heap.dict_set(dict, Value::from("b"), Value::None).unwrap();
    let iterator = get_iterator(&heap, Value::Object(dict)).unwrap();
    assert_eq!(
        next_value(&heap, &iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::from("a")
    );
    heap.dict_remove(dict, &Value::from("a")).unwrap();
    heap.dict_set(dict, Value::from("c"), Value::None).unwrap();
    assert_eq!(
        next_value(&heap, &iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::from("b")
    );
    assert!(
        matches!(next_value(&heap,&iterator.get().unwrap()),Err(RuntimeError::RuntimeError(message)) if message=="dictionary keys changed during iteration")
    );
    assert!(
        iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .is_none()
    );
    let iterator = get_iterator(&heap, Value::Object(dict)).unwrap();
    heap.dict_set(dict, Value::from("d"), Value::None).unwrap();
    assert!(matches!(
        next_value(&heap, &iterator.get().unwrap()),
        Err(RuntimeError::RuntimeError(_))
    ));
    heap.dict_remove(dict, &Value::from("d")).unwrap();
    assert!(
        matches!(
            next_value(&heap, &iterator.get().unwrap()),
            Err(RuntimeError::RuntimeError(_))
        ),
        "size failure is sticky"
    );
}

fn sequence_getitem(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    let index = int(arguments.varargs[1].clone());
    heap.collect()?;
    if index == 0 {
        return Ok(Value::None);
    }
    if index == 1 {
        return Ok(Value::from(9i64));
    }
    if let Some(error) = heap.get_attr(env.unwrap(), "error")? {
        return Err(heap.raise(error.object().unwrap())?);
    }
    Err(RuntimeError::IndexError("done".into()))
}
#[test]
fn sequence_fallback_stops_on_index_subclasses_but_never_name_lookalikes() {
    let heap = Heap::new();
    let env = heap.module("sequence").unwrap();
    let owner = class(&heap, "Sequence", vec![]);
    let getitem = function(&heap, sequence_getitem, Some(env));
    heap.set_attr(owner, "__getitem__", Value::Object(getitem))
        .unwrap();
    let value = Value::Object(heap.instance(owner).unwrap());
    let root = heap.root(value.clone()).unwrap();
    let iterator = get_iterator(&heap, value.clone()).unwrap();
    assert_eq!(
        next_value(&heap, &iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
    assert_eq!(
        int(next_value(&heap, &iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap()),
        9
    );
    assert!(
        iterator_next(&heap, &iterator.get().unwrap())
            .unwrap()
            .is_none()
    );
    let fake = heap.exception("IndexError", "unclassified", None).unwrap();
    heap.set_attr(env, "error", Value::Object(fake)).unwrap();
    let iterator = get_iterator(&heap, value.clone()).unwrap();
    next_value(&heap, &iterator.get().unwrap()).unwrap();
    next_value(&heap, &iterator.get().unwrap()).unwrap();
    assert!(
        matches!(iterator_next(&heap,&iterator.get().unwrap()),Err(RuntimeError::Raised(error)) if error==fake)
    );
    heap.clear_exception(fake).unwrap();
    heap.set_attr(owner, "__iter__", Value::None).unwrap();
    assert!(
        matches!(
            get_iterator(&heap, root.get().unwrap()),
            Err(RuntimeError::TypeError(_))
        ),
        "explicit None forbids getitem fallback"
    );
}

fn user_next(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let count = int(heap.get_attr(env, "count")?.unwrap());
    heap.set_attr(env, "count", Value::from(count + 1))?;
    heap.collect()?;
    if count == 0 {
        return Err(heap.raise(heap.get_attr(env, "error")?.unwrap().object().unwrap())?);
    }
    Ok(Value::from("resumed"))
}
fn return_self(
    _: &mut Heap,
    _: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    Ok(arguments.varargs[0].clone())
}
#[test]
fn user_stop_subclass_preserves_identity_value_and_can_resume_after_stop() {
    let mut heap = Heap::new();
    let stop = heap.builtin_type(BuiltinType::StopIteration).unwrap();
    let subclass = class(&heap, "Done", vec![stop]);
    let mut arguments = CallArgs::default();
    arguments.positional(Value::from("payload"));
    let error = heap.call(subclass, arguments).unwrap();
    let handle = error.get().unwrap().object().unwrap();
    assert!(heap.exception_matches(handle, stop).unwrap());
    assert_eq!(
        heap.get_attribute(error.get().unwrap(), "value")
            .unwrap()
            .get()
            .unwrap(),
        Value::from("payload")
    );
    let env = heap.module("user_iter").unwrap();
    heap.set_attr(env, "count", Value::from(0i64)).unwrap();
    heap.set_attr(env, "error", error.get().unwrap()).unwrap();
    let owner = class(&heap, "UserIterator", vec![]);
    let next = function(&heap, user_next, Some(env));
    let iter = function(&heap, return_self, None);
    heap.set_attr(owner, "__next__", Value::Object(next))
        .unwrap();
    heap.set_attr(owner, "__iter__", Value::Object(iter))
        .unwrap();
    let value = Value::Object(heap.instance(owner).unwrap());
    let iterator = get_iterator(&heap, value.clone()).unwrap();
    assert_eq!(iterator.get().unwrap(), value);
    assert!(matches!(next_value(&heap,&value),Err(RuntimeError::Raised(error)) if error==handle));
    heap.clear_exception(handle).unwrap();
    assert_eq!(
        next_value(&heap, &value).unwrap().get().unwrap(),
        Value::from("resumed")
    );
    let fake = class(
        &heap,
        "StopIteration",
        vec![heap.builtin_type(BuiltinType::Exception).unwrap()],
    );
    let fake = heap.exception_of(fake, vec![], None).unwrap();
    assert!(!heap.exception_matches(fake, stop).unwrap());
}

fn load_len(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let length = heap.load_global(env.unwrap(), "len")?.object().unwrap();
    let list = heap.list(vec![])?;
    let mut args = CallArgs::default();
    args.positional(Value::Object(list));
    heap.call(length, args)?.get()
}
fn ninety_nine(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(99i64))
}
fn seventy_seven(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(77i64))
}
#[test]
fn builtins_are_shared_and_functions_capture_mapping_at_definition_not_call() {
    let mut heap = Heap::new();
    let globals = heap.module("capture").unwrap();
    let canonical = heap.builtins().unwrap();
    heap.set_attr(globals, "__builtins__", Value::Object(canonical))
        .unwrap();
    assert_eq!(canonical, heap.builtins().unwrap());
    assert_eq!(
        heap.lookup_builtin("len").unwrap().unwrap().get().unwrap(),
        heap.load_global_with_builtins(globals, Value::Object(canonical), "len")
            .unwrap()
    );
    let old = function(&heap, load_len, Some(globals));
    let old = heap.root(Value::Object(old)).unwrap();
    let replacement = function(&heap, ninety_nine, None);
    let custom = heap.dict().unwrap();
    heap.dict_set(custom, Value::from("len"), Value::Object(replacement))
        .unwrap();
    heap.set_attr(globals, "__builtins__", Value::Object(custom))
        .unwrap();
    let new = function(&heap, load_len, Some(globals));
    let new = heap.root(Value::Object(new)).unwrap();
    heap.collect().unwrap();
    assert_eq!(
        int(heap
            .call(old.get().unwrap().object().unwrap(), CallArgs::default())
            .unwrap()
            .get()
            .unwrap()),
        0
    );
    assert_eq!(
        int(heap
            .call(new.get().unwrap().object().unwrap(), CallArgs::default())
            .unwrap()
            .get()
            .unwrap()),
        99
    );
    heap.set_attr(globals, "__builtins__", Value::None).unwrap();
    let replacement = function(&heap, seventy_seven, None);
    heap.dict_set(custom, Value::from("len"), Value::Object(replacement))
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(
        int(heap
            .call(new.get().unwrap().object().unwrap(), CallArgs::default())
            .unwrap()
            .get()
            .unwrap()),
        77
    );
    assert_eq!(
        int(heap
            .call(old.get().unwrap().object().unwrap(), CallArgs::default())
            .unwrap()
            .get()
            .unwrap()),
        0
    );
}

#[test]
fn canonical_object_type_and_exception_ancestry_survive_gc_and_keep_foreign_heaps_distinct() {
    let heap = Heap::new();
    let object = heap.builtin_type(BuiltinType::Object).unwrap();
    let typ = heap.builtin_type(BuiltinType::Type).unwrap();
    assert_eq!(heap.metaclass(object).unwrap(), Some(typ));
    assert_eq!(heap.metaclass(typ).unwrap(), Some(typ));
    assert!(heap.is_subclass(typ, object).unwrap());
    heap.collect().unwrap();
    assert_eq!(heap.builtin_type(BuiltinType::Object).unwrap(), object);
    let lookup = heap.builtin_type(BuiltinType::LookupError).unwrap();
    assert!(
        heap.error_matches(
            &RuntimeError::IndexError("x".into()),
            BuiltinType::LookupError
        )
        .unwrap()
    );
    let index = heap.builtin_type(BuiltinType::IndexError).unwrap();
    assert!(heap.is_subclass(index, lookup).unwrap());
    let other = Heap::new();
    assert_ne!(object, other.builtin_type(BuiltinType::Object).unwrap());
    assert!(matches!(
        other.exception_of(index, vec![], None),
        Err(RuntimeError::ForeignHeap { .. })
    ));
}

#[test]
fn source_class_defaults_and_native_builtin_layouts_are_preserved() {
    let mut heap = Heap::new();
    let namespace = heap.dict().unwrap();
    let created = heap
        .type_new("C".into(), "tests".into(), vec![], namespace, None, vec![])
        .unwrap();
    let class = created.get().unwrap().object().unwrap();
    let object = heap.builtin_type(BuiltinType::Object).unwrap();
    assert_eq!(heap.type_mro(class).unwrap(), vec![class, object]);
    assert_eq!(
        heap.metaclass(class).unwrap(),
        Some(heap.builtin_type(BuiltinType::Type).unwrap())
    );
    let list = heap.builtin_type(BuiltinType::List).unwrap();
    let list_class = heap
        .type_new(
            "NativeList".into(),
            "tests".into(),
            vec![list],
            heap.dict().unwrap(),
            None,
            vec![],
        )
        .unwrap();
    let list_class = list_class.get().unwrap().object().unwrap();
    let value = heap.call(list_class, CallArgs::default()).unwrap();
    let value = value.get().unwrap().object().unwrap();
    assert_eq!(heap.kind(value).unwrap(), ObjectKind::List);
    assert_eq!(heap.type_of(&Value::Object(value)).unwrap(), list_class);
    assert!(heap.list_items(value).unwrap().is_empty());
    let float = heap.builtin_type(BuiltinType::Float).unwrap();
    let float_class = heap.type_new(
        "NativeFloat".into(), "tests".into(), vec![float], namespace, None, vec![],
    ).unwrap();
    let float_class = float_class.get().unwrap().object().unwrap();
    let mut arguments = CallArgs::default();
    arguments.positional(Value::Float(1.5));
    let value = heap.call(float_class, arguments).unwrap().get().unwrap();
    assert_eq!(heap.type_of(&value).unwrap(), float_class);
    let stop = heap
        .builtin_exception(
            BuiltinType::StopIteration,
            vec![Value::from("original")],
            None,
        )
        .unwrap();
    heap.set_attribute(Value::Object(stop), "value", Value::from("changed"))
        .unwrap();
    assert_eq!(
        heap.get_attribute(Value::Object(stop), "value")
            .unwrap()
            .get()
            .unwrap(),
        Value::from("changed")
    );
}

fn json_value(value: Value) -> serde_json::Value {
    match value {
        Value::None => serde_json::Value::Null,
        Value::Bool(value) => serde_json::json!(value),
        Value::Int(value) => serde_json::json!(value.to_string()),
        Value::Unicode(value) => serde_json::json!(value.to_string()),
        _ => panic!("unexpected corpus value"),
    }
}
fn consume(heap: &Heap, value: Value) -> serde_json::Value {
    let iterator = get_iterator(heap, value).unwrap();
    let mut values = Vec::new();
    while let Some(value) = iterator_next(heap, &iterator.get().unwrap()).unwrap() {
        values.push(json_value(value.get().unwrap()));
    }
    serde_json::json!(values)
}
pub fn observations() -> serde_json::Value {
    use serde_json::json;
    let mut result = serde_json::Map::new();
    let mut heap = Heap::new();
    let list = heap.list(vec![Value::None, Value::from(1i64)]).unwrap();
    let iterator = get_iterator(&heap, Value::Object(list)).unwrap();
    let first = next_value(&heap, &iterator.get().unwrap())
        .unwrap()
        .get()
        .unwrap();
    heap.list_append(list, Value::from(2i64)).unwrap();
    let second = next_value(&heap, &iterator.get().unwrap())
        .unwrap()
        .get()
        .unwrap();
    let third = next_value(&heap, &iterator.get().unwrap())
        .unwrap()
        .get()
        .unwrap();
    result.insert(
        "live_list".into(),
        json!([json_value(first), json_value(second), json_value(third)]),
    );
    result.insert(
        "iterator_identity".into(),
        json!(
            get_iterator(&heap, iterator.get().unwrap())
                .unwrap()
                .get()
                .unwrap()
                == iterator.get().unwrap()
        ),
    );
    result.insert(
        "exhausted_default".into(),
        json_value(
            next_or_default(&heap, &iterator.get().unwrap(), &Value::from("done"))
                .unwrap()
                .get()
                .unwrap(),
        ),
    );
    result.insert("unicode".into(), consume(&heap, Value::from("A한😀")));
    result.insert(
        "bytes".into(),
        consume(&heap, Value::from(vec![0, 128, 255])),
    );
    let tuple = heap.tuple(vec![Value::Bool(true), Value::None]).unwrap();
    result.insert("tuple".into(), consume(&heap, Value::Object(tuple)));
    for mode in ["delete_seen", "delete_unseen", "size_failure"] {
        let dict = heap.dict().unwrap();
        heap.dict_set(dict, Value::from("a"), Value::None).unwrap();
        heap.dict_set(dict, Value::from("b"), Value::None).unwrap();
        let iterator = get_iterator(&heap, Value::Object(dict)).unwrap();
        let first = next_value(&heap, &iterator.get().unwrap())
            .unwrap()
            .get()
            .unwrap();
        if mode == "size_failure" {
            heap.dict_set(dict, Value::from("c"), Value::None).unwrap();
            let one = matches!(
                next_value(&heap, &iterator.get().unwrap()),
                Err(RuntimeError::RuntimeError(_))
            );
            heap.dict_remove(dict, &Value::from("c")).unwrap();
            let two = matches!(
                next_value(&heap, &iterator.get().unwrap()),
                Err(RuntimeError::RuntimeError(_))
            );
            result.insert(mode.into(), json!([one, two]));
        } else {
            heap.dict_remove(
                dict,
                &Value::from(if mode == "delete_seen" { "a" } else { "b" }),
            )
            .unwrap();
            heap.dict_set(dict, Value::from("c"), Value::None).unwrap();
            let second = next_value(&heap, &iterator.get().unwrap())
                .unwrap()
                .get()
                .unwrap();
            let error = matches!(
                iterator_next(&heap, &iterator.get().unwrap()),
                Err(RuntimeError::RuntimeError(_))
            );
            result.insert(
                mode.into(),
                json!({"values":[json_value(first),json_value(second)],"keys_error":error}),
            );
        }
    }
    let env = heap.module("seq").unwrap();
    let owner = class(&heap, "Sequence", vec![]);
    let method = function(&heap, sequence_getitem, Some(env));
    heap.set_attr(owner, "__getitem__", Value::Object(method))
        .unwrap();
    let source = Value::Object(heap.instance(owner).unwrap());
    let root = heap.root(source.clone()).unwrap();
    result.insert("sequence_fallback".into(), consume(&heap, source.clone()));
    heap.set_attr(owner, "__iter__", Value::None).unwrap();
    result.insert(
        "iter_none_blocks_sequence".into(),
        json!(matches!(
            get_iterator(&heap, root.get().unwrap()),
            Err(RuntimeError::TypeError(_))
        )),
    );
    let stop = heap.builtin_type(BuiltinType::StopIteration).unwrap();
    let subclass = class(&heap, "Done", vec![stop]);
    let error = heap
        .exception_of(subclass, vec![Value::from("payload")], None)
        .unwrap();
    let env = heap.module("resumable").unwrap();
    heap.set_attr(env, "count", Value::from(0i64)).unwrap();
    heap.set_attr(env, "error", Value::Object(error)).unwrap();
    let owner = class(&heap, "UserIterator", vec![]);
    let method = function(&heap, user_next, Some(env));
    let itermethod = function(&heap, return_self, None);
    heap.set_attr(owner, "__next__", Value::Object(method))
        .unwrap();
    heap.set_attr(owner, "__iter__", Value::Object(itermethod))
        .unwrap();
    let value = Value::Object(heap.instance(owner).unwrap());
    let root = heap.root(value.clone()).unwrap();
    let same =
        matches!(next_value(&heap,&value),Err(RuntimeError::Raised(caught)) if caught==error);
    heap.clear_exception(error).unwrap();
    let resumed = next_value(&heap, &root.get().unwrap())
        .unwrap()
        .get()
        .unwrap();
    let payload = heap
        .get_attribute(Value::Object(error), "value")
        .unwrap()
        .get()
        .unwrap();
    result.insert(
        "resumable_stop".into(),
        json!({"same":same,"payload":json_value(payload),"resumed":json_value(resumed)}),
    );
    result.insert(
        "stop_mro".into(),
        json!(
            heap.type_mro(subclass)
                .unwrap()
                .iter()
                .map(|class| heap.type_metadata(*class).unwrap().name)
                .collect::<Vec<_>>()
        ),
    );
    let fake = class(
        &heap,
        "StopIteration",
        vec![heap.builtin_type(BuiltinType::Exception).unwrap()],
    );
    let fake = heap.exception_of(fake, vec![], None).unwrap();
    result.insert(
        "name_lookalike".into(),
        json!(heap.exception_matches(fake, stop).unwrap()),
    );
    let globals = heap.module("capture").unwrap();
    let canonical = heap.builtins().unwrap();
    heap.set_attr(globals, "__builtins__", Value::Object(canonical))
        .unwrap();
    let old = function(&heap, load_len, Some(globals));
    let old = heap.root(Value::Object(old)).unwrap();
    let replacement = function(&heap, ninety_nine, None);
    let custom = heap.dict().unwrap();
    heap.dict_set(custom, Value::from("len"), Value::Object(replacement))
        .unwrap();
    heap.set_attr(globals, "__builtins__", Value::Object(custom))
        .unwrap();
    let new = function(&heap, load_len, Some(globals));
    let new = heap.root(Value::Object(new)).unwrap();
    let before = [
        int(heap
            .call(old.get().unwrap().object().unwrap(), CallArgs::default())
            .unwrap()
            .get()
            .unwrap()),
        int(heap
            .call(new.get().unwrap().object().unwrap(), CallArgs::default())
            .unwrap()
            .get()
            .unwrap()),
    ];
    let replacement = function(&heap, seventy_seven, None);
    heap.dict_set(custom, Value::from("len"), Value::Object(replacement))
        .unwrap();
    let after = [
        int(heap
            .call(old.get().unwrap().object().unwrap(), CallArgs::default())
            .unwrap()
            .get()
            .unwrap()),
        int(heap
            .call(new.get().unwrap().object().unwrap(), CallArgs::default())
            .unwrap()
            .get()
            .unwrap()),
    ];
    result.insert(
        "function_builtins_capture".into(),
        json!({"before":before,"after":after}),
    );
    result.insert("object_type_cycle".into(),json!({"type_type":heap.metaclass(heap.builtin_type(BuiltinType::Type).unwrap()).unwrap()==Some(heap.builtin_type(BuiltinType::Type).unwrap()),"object_type":heap.metaclass(heap.builtin_type(BuiltinType::Object).unwrap()).unwrap()==Some(heap.builtin_type(BuiltinType::Type).unwrap()),"bool_int":heap.is_subclass(heap.builtin_type(BuiltinType::Bool).unwrap(),heap.builtin_type(BuiltinType::Int).unwrap()).unwrap()}));
    serde_json::Value::Object(result)
}
