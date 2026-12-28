use pyrustc_web_compat_runtime::*;
use std::cell::RefCell;

fn function(heap: &Heap, code: NativeCode, env: Option<ObjectHandle>) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment: env,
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
fn get(heap: &mut Heap, exception: ObjectHandle, name: &str) -> Value {
    heap.get_attribute(Value::Object(exception), name)
        .unwrap()
        .get()
        .unwrap()
}
fn set(heap: &mut Heap, exception: ObjectHandle, name: &str, value: Value) -> RuntimeResult<()> {
    heap.set_attribute(Value::Object(exception), name, value)
}

#[test]
fn named_exception_slots_trace_values_and_release_cycles() {
    let mut heap = Heap::new();
    let base = heap.builtin_type(BuiltinType::ValueError).unwrap();
    let namespace = heap.dict().unwrap();
    let _namespace = heap.root(Value::Object(namespace)).unwrap();
    let names = heap.tuple(vec![Value::from("payload")]).unwrap();
    heap.dict_set(namespace, Value::from("__slots__"), Value::Object(names)).unwrap();
    let class = heap.type_new("SlottedError".into(), "tests".into(), vec![base], namespace, None, vec![]).unwrap();
    let class = class.get().unwrap();
    let kind = class.object().unwrap();
    let exception = heap.exception_of(kind, vec![Value::from("message")], None).unwrap();
    let _exception = heap.root(Value::Object(exception)).unwrap();

    let payload = heap.native_host_scope(|heap| {
        let payload = heap.list(Vec::new())?;
        heap.set_attribute(Value::Object(exception), "payload", Value::Object(payload))?;
        Ok(payload)
    }).unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.kind(payload).unwrap(), ObjectKind::List);
    assert_eq!(get(&mut heap, exception, "payload"), Value::Object(payload));
    heap.delete_attribute(Value::Object(exception), "payload").unwrap();
    heap.collect().unwrap();
    assert!(matches!(heap.kind(payload), Err(RuntimeError::StaleHandle(_))));
    assert_eq!(heap.exception_info(exception).unwrap().arguments, vec![Value::from("message")]);

    let (cycle, backlink) = heap.native_host_scope(|heap| {
        let cycle = heap.exception_of(kind, Vec::new(), None)?;
        let backlink = heap.list(vec![Value::Object(cycle)])?;
        heap.set_attribute(Value::Object(cycle), "payload", Value::Object(backlink))?;
        Ok((cycle, backlink))
    }).unwrap();
    heap.collect().unwrap();
    assert!(matches!(heap.kind(cycle), Err(RuntimeError::StaleHandle(_))));
    assert!(matches!(heap.kind(backlink), Err(RuntimeError::StaleHandle(_))));
}

fn add_note(heap: &mut Heap, exception: ObjectHandle, note: Value) -> RuntimeResult<Value> {
    let method = heap.get_attribute(Value::Object(exception), "add_note")?;
    let mut arguments = CallArgs::default();
    arguments.positional(note);
    heap.call_value(method.get()?, arguments)?.get()
}

#[test]
fn exception_notes_are_live_replaceable_and_rendered_without_changing_args() {
    let mut heap = Heap::new();
    let exception = heap
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("bad")], None)
        .unwrap();
    let _exception = heap.root(Value::Object(exception)).unwrap();
    assert!(heap.get_attr(exception, "__notes__").unwrap().is_none());
    assert_eq!(add_note(&mut heap, exception, Value::from("first")).unwrap(), Value::None);
    let old = heap.get_attribute(Value::Object(exception), "__notes__").unwrap();
    let old_list = old.get().unwrap().object().unwrap();
    heap.list_append(old_list, Value::from("second")).unwrap();
    add_note(&mut heap, exception, Value::from("third\nfourth")).unwrap();
    assert_eq!(get(&mut heap, exception, "__notes__"), old.get().unwrap());
    let dictionary = heap.instance_dictionary(exception).unwrap();
    assert_eq!(heap.dict_get(dictionary, &Value::from("__notes__")).unwrap(), Some(old.get().unwrap()));
    assert_eq!(heap.format_exception(&RuntimeError::Raised(exception)).unwrap(),
        "ValueError: bad\nfirst\nsecond\nthird\nfourth\n");

    let replacement = heap.list(vec![Value::from("replacement")]).unwrap();
    set(&mut heap, exception, "__notes__", Value::Object(replacement)).unwrap();
    add_note(&mut heap, exception, Value::from("last")).unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.list_items(old_list).unwrap().len(), 3);
    assert_eq!(heap.list_items(replacement).unwrap(), vec![Value::from("replacement"), Value::from("last")]);
    assert_eq!(heap.exception_info(exception).unwrap().arguments, vec![Value::from("bad")]);
    assert_eq!(heap.format_exception(&RuntimeError::Raised(exception)).unwrap(), "ValueError: bad\nreplacement\nlast\n");

    heap.delete_attribute(Value::Object(exception), "__notes__").unwrap();
    assert_eq!(heap.format_exception(&RuntimeError::Raised(exception)).unwrap(), "ValueError: bad\n");
    add_note(&mut heap, exception, Value::from("after deletion")).unwrap();
    assert_ne!(get(&mut heap, exception, "__notes__"), old.get().unwrap());
    heap.add_exception_note(exception, "host note").unwrap();
    assert_eq!(heap.format_exception(&RuntimeError::Raised(exception)).unwrap(), "ValueError: bad\nhost note\nafter deletion\n");
}

#[test]
fn exception_add_note_validates_before_lookup_and_retains_unicode_subtype() {
    let mut heap = Heap::new();
    let exception = heap.builtin_exception(BuiltinType::ValueError, vec![], None).unwrap();
    let _exception = heap.root(Value::Object(exception)).unwrap();
    set(&mut heap, exception, "__notes__", Value::None).unwrap();
    assert_eq!(add_note(&mut heap, exception, Value::from(1)), Err(RuntimeError::TypeError("add_note() argument must be str, not int".into())));
    assert_eq!(add_note(&mut heap, exception, Value::from("text")), Err(RuntimeError::TypeError("Cannot add note: __notes__ is not a list".into())));
    assert_eq!(get(&mut heap, exception, "__notes__"), Value::None);

    heap.delete_attribute(Value::Object(exception), "__notes__").unwrap();
    let base = heap.builtin_type(BuiltinType::Str).unwrap();
    let subtype = class(&heap, "NoteString", vec![base]);
    let mut arguments = CallArgs::default();
    arguments.positional(Value::from("retained"));
    let note = heap.call(subtype, arguments).unwrap();
    let value = note.get().unwrap();
    add_note(&mut heap, exception, value.clone()).unwrap();
    drop(note);
    heap.collect().unwrap();
    let notes = get(&mut heap, exception, "__notes__").object().unwrap();
    assert_eq!(heap.list_items(notes).unwrap(), vec![value.clone()]);
    assert_eq!(heap.kind(value.object().unwrap()).unwrap(), ObjectKind::UnicodeSubclass);
}

fn collecting_notes_getter(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    heap.collect()?;
    Ok(heap.tuple_items(env.unwrap())?[0].clone())
}

#[test]
fn exception_add_note_runs_real_descriptor_with_roots_across_collection() {
    let mut heap = Heap::new();
    let base = heap.builtin_type(BuiltinType::Exception).unwrap();
    let owner = class(&heap, "NotesProperty", vec![base]);
    let notes = heap.list(vec![]).unwrap();
    let environment = heap.tuple(vec![Value::Object(notes)]).unwrap();
    let getter = function(&heap, collecting_notes_getter, Some(environment));
    let property = heap.property(Value::Object(getter), Value::None, Value::None, Value::from("notes")).unwrap();
    heap.set_attr(owner, "__notes__", Value::Object(property)).unwrap();
    let exception = heap.exception_of(owner, vec![], None).unwrap();
    let _exception = heap.root(Value::Object(exception)).unwrap();
    add_note(&mut heap, exception, Value::from("through property")).unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.list_items(notes).unwrap(), vec![Value::from("through property")]);
    assert!(heap.get_attr(exception, "__notes__").unwrap().is_none());
}

#[test]
fn args_tuple_alias_is_stable_and_stop_value_is_independent() {
    let mut heap = Heap::new();
    let exception = heap
        .builtin_exception(
            BuiltinType::StopIteration,
            vec![Value::from("initial")],
            None,
        )
        .unwrap();
    let _root = heap.root(Value::Object(exception)).unwrap();
    let old = heap
        .get_attribute(Value::Object(exception), "args")
        .unwrap();
    assert_eq!(old.get().unwrap(), get(&mut heap, exception, "args"));
    let replacement = heap.tuple(vec![Value::from("new")]).unwrap();
    set(&mut heap, exception, "args", Value::Object(replacement)).unwrap();
    assert_eq!(
        get(&mut heap, exception, "args"),
        Value::Object(replacement)
    );
    assert_eq!(get(&mut heap, exception, "value"), Value::from("initial"));
    let list = heap.list(vec![Value::from("shared")]).unwrap();
    set(&mut heap, exception, "value", Value::Object(list)).unwrap();
    set(&mut heap, exception, "args", Value::from("AZ")).unwrap();
    heap.collect().unwrap();
    assert_eq!(get(&mut heap, exception, "value"), Value::Object(list));
    assert_eq!(heap.list_items(list).unwrap(), vec![Value::from("shared")]);
    let arguments = get(&mut heap, exception, "args").object().unwrap();
    assert_eq!(
        heap.tuple_items(arguments).unwrap(),
        vec![Value::from("A"), Value::from("Z")]
    );
    assert_eq!(
        heap.tuple_items(old.get().unwrap().object().unwrap())
            .unwrap(),
        vec![Value::from("initial")]
    );
}

thread_local! {static YIELDED:RefCell<Option<ObjectHandle>>=const{RefCell::new(None)};}
fn self_iter(_: &mut Heap, _: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    Ok(args.varargs[0].clone())
}
fn failing_next(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let Value::Int(count) = heap.get_attr(env, "count")?.unwrap() else {
        panic!()
    };
    if count == 0.into() {
        let list = heap.list(vec![Value::from("temporary")])?;
        YIELDED.with(|slot| *slot.borrow_mut() = Some(list));
        heap.set_attr(env, "count", Value::from(1i64))?;
        return Ok(Value::Object(list));
    }
    heap.collect()?;
    assert!(
        heap.kind(YIELDED.with(|slot| slot.borrow().unwrap()))
            .is_ok(),
        "previous yielded object needs a strong temporary root"
    );
    Err(heap.raise(heap.get_attr(env, "error")?.unwrap().object().unwrap())?)
}
#[test]
fn args_iterator_failure_is_atomic_preserves_error_identity_and_roots_prior_yields() {
    let mut heap = Heap::new();
    let exception = heap
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("old")], None)
        .unwrap();
    let _root = heap.root(Value::Object(exception)).unwrap();
    let original = get(&mut heap, exception, "args");
    let failure = heap
        .builtin_exception(
            BuiltinType::ValueError,
            vec![Value::from("iteration failed")],
            None,
        )
        .unwrap();
    let env = heap.module("iterator").unwrap();
    heap.set_attr(env, "error", Value::Object(failure)).unwrap();
    heap.set_attr(env, "count", Value::from(0i64)).unwrap();
    let iterator_type = class(&heap, "Failing", vec![]);
    let iter = function(&heap, self_iter, None);
    let next = function(&heap, failing_next, Some(env));
    heap.set_attr(iterator_type, "__iter__", Value::Object(iter))
        .unwrap();
    heap.set_attr(iterator_type, "__next__", Value::Object(next))
        .unwrap();
    let iterator = heap.instance(iterator_type).unwrap();
    assert_eq!(
        set(&mut heap, exception, "args", Value::Object(iterator)),
        Err(RuntimeError::Raised(failure))
    );
    assert_eq!(get(&mut heap, exception, "args"), original);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(YIELDED.with(|slot| slot.borrow().unwrap())),
        Err(RuntimeError::StaleHandle(_))
    ));
    heap.clear_exception(failure).unwrap();
    assert!(matches!(
        set(&mut heap, exception, "args", Value::None),
        Err(RuntimeError::TypeError(_))
    ));
    assert_eq!(get(&mut heap, exception, "args"), original);
}

#[test]
fn cause_context_and_strict_suppression_have_independent_rules_and_gc_edges() {
    let mut heap = Heap::new();
    let exception = heap
        .builtin_exception(BuiltinType::ValueError, vec![], None)
        .unwrap();
    let root = heap.root(Value::Object(exception)).unwrap();
    let cause = heap
        .builtin_exception(BuiltinType::TypeError, vec![], None)
        .unwrap();
    let context = heap
        .builtin_exception(BuiltinType::IndexError, vec![], None)
        .unwrap();
    set(&mut heap, exception, "__context__", Value::Object(context)).unwrap();
    assert_eq!(
        get(&mut heap, exception, "__suppress_context__"),
        Value::Bool(false)
    );
    set(&mut heap, exception, "__cause__", Value::Object(cause)).unwrap();
    assert_eq!(
        get(&mut heap, exception, "__suppress_context__"),
        Value::Bool(true)
    );
    set(&mut heap, exception, "__cause__", Value::None).unwrap();
    assert_eq!(
        get(&mut heap, exception, "__suppress_context__"),
        Value::Bool(true)
    );
    set(
        &mut heap,
        exception,
        "__suppress_context__",
        Value::Bool(false),
    )
    .unwrap();
    assert!(matches!(
        set(
            &mut heap,
            exception,
            "__suppress_context__",
            Value::from(1i64)
        ),
        Err(RuntimeError::TypeError(_))
    ));
    assert!(matches!(
        set(&mut heap, exception, "__cause__", Value::from(1i64)),
        Err(RuntimeError::TypeError(_))
    ));
    assert_eq!(
        get(&mut heap, exception, "__context__"),
        Value::Object(context)
    );
    assert_eq!(get(&mut heap, exception, "__cause__"), Value::None);
    assert_eq!(
        get(&mut heap, exception, "__suppress_context__"),
        Value::Bool(false)
    );
    set(&mut heap, exception, "__cause__", Value::Object(exception)).unwrap();
    set(
        &mut heap,
        exception,
        "__context__",
        Value::Object(exception),
    )
    .unwrap();
    heap.collect().unwrap();
    assert_eq!(
        get(&mut heap, exception, "__cause__"),
        Value::Object(exception)
    );
    drop(root);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(exception),
        Err(RuntimeError::StaleHandle(_))
    ));
}

fn descriptor_get(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    heap.collect()?;
    Ok(heap
        .get_attr(args.varargs[0].object().unwrap(), "payload")?
        .unwrap())
}
fn descriptor_set(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    heap.collect()?;
    heap.set_attr(
        args.varargs[0].object().unwrap(),
        "payload",
        args.varargs[2].clone(),
    )?;
    Ok(Value::None)
}
#[test]
fn user_exception_class_attrs_and_descriptors_override_builtin_payload_fields() {
    let mut heap = Heap::new();
    let base = heap.builtin_type(BuiltinType::Exception).unwrap();
    let owner = class(&heap, "Override", vec![base]);
    for name in ["args", "__cause__", "__context__", "__suppress_context__"] {
        heap.set_attr(owner, name, Value::from("class")).unwrap();
    }
    let exception = heap
        .exception_of(owner, vec![Value::from("original")], None)
        .unwrap();
    let _root = heap.root(Value::Object(exception)).unwrap();
    for name in ["args", "__cause__", "__context__", "__suppress_context__"] {
        assert_eq!(get(&mut heap, exception, name), Value::from("class"));
        set(&mut heap, exception, name, Value::from(42i64)).unwrap();
        assert_eq!(get(&mut heap, exception, name), Value::from(42i64));
    }
    let info = heap.exception_info(exception).unwrap();
    assert_eq!(info.arguments, vec![Value::from("original")]);
    assert_eq!(info.cause, None);
    assert_eq!(info.context, None);
    assert!(!info.suppress_context);
    let descriptor_type = class(&heap, "Descriptor", vec![]);
    let getter = function(&heap, descriptor_get, None);
    let setter = function(&heap, descriptor_set, None);
    heap.set_attr(descriptor_type, "__get__", Value::Object(getter))
        .unwrap();
    heap.set_attr(descriptor_type, "__set__", Value::Object(setter))
        .unwrap();
    let descriptor = heap.instance(descriptor_type).unwrap();
    heap.set_attr(descriptor, "payload", Value::from("data"))
        .unwrap();
    heap.set_attr(owner, "args", Value::Object(descriptor))
        .unwrap();
    assert_eq!(get(&mut heap, exception, "args"), Value::from("data"));
    set(
        &mut heap,
        exception,
        "args",
        Value::from("set through descriptor"),
    )
    .unwrap();
    assert_eq!(
        get(&mut heap, exception, "args"),
        Value::from("set through descriptor")
    );
    assert_eq!(
        heap.exception_info(exception).unwrap().arguments,
        vec![Value::from("original")]
    );
}

#[test]
fn traceback_payload_validates_types_and_class_mutation_stays_explicit() {
    let mut heap = Heap::new();
    let exception = heap
        .builtin_exception(BuiltinType::ValueError, vec![], None)
        .unwrap();
    let _root = heap.root(Value::Object(exception)).unwrap();
    assert_eq!(get(&mut heap, exception, "__traceback__"), Value::None);
    set(&mut heap, exception, "__traceback__", Value::None).unwrap();
    assert!(matches!(
        set(&mut heap, exception, "__traceback__", Value::from(1i64)),
        Err(RuntimeError::TypeError(_))
    ));
    let class = heap.builtin_type(BuiltinType::TypeError).unwrap();
    assert!(matches!(
        set(&mut heap, exception, "__class__", Value::Object(class)),
        Err(RuntimeError::Unsupported(_))
    ));
    set(&mut heap, exception, "value", Value::from("ordinary")).unwrap();
    assert_eq!(get(&mut heap, exception, "value"), Value::from("ordinary"));
}

fn arguments_json(heap: &mut Heap, exception: ObjectHandle) -> serde_json::Value {
    let tuple = get(heap, exception, "args").object().unwrap();
    serde_json::json!(
        heap.tuple_items(tuple)
            .unwrap()
            .into_iter()
            .map(|value| match value {
                Value::Unicode(value) => value.to_string(),
                Value::Int(value) => value.to_string(),
                _ => panic!("unexpected corpus arg"),
            })
            .collect::<Vec<_>>()
    )
}
pub fn observations() -> serde_json::Value {
    use serde_json::json;
    let mut results = serde_json::Map::new();
    let mut heap = Heap::new();
    let exception = heap
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("old")], None)
        .unwrap();
    let _root = heap.root(Value::Object(exception)).unwrap();
    let old = heap
        .get_attribute(Value::Object(exception), "args")
        .unwrap();
    results.insert("initial".into(),json!({"args":arguments_json(&mut heap,exception),"stable":old.get().unwrap()==get(&mut heap,exception,"args"),"cause_none":get(&mut heap,exception,"__cause__")==Value::None,"context_none":get(&mut heap,exception,"__context__")==Value::None,"suppress":get(&mut heap,exception,"__suppress_context__")==Value::Bool(true)}));
    let replacement = heap
        .tuple(vec![Value::from("new"), Value::from("pair")])
        .unwrap();
    set(&mut heap, exception, "args", Value::Object(replacement)).unwrap();
    results.insert("tuple_alias".into(),json!({"args":arguments_json(&mut heap,exception),"same":get(&mut heap,exception,"args")==Value::Object(replacement),"old":heap.tuple_items(old.get().unwrap().object().unwrap()).unwrap().iter().map(|value|match value{Value::Unicode(value)=>value.to_string(),_=>panic!()}).collect::<Vec<_>>()}));
    set(&mut heap, exception, "args", Value::from("AZ")).unwrap();
    results.insert(
        "iterable_chars".into(),
        arguments_json(&mut heap, exception),
    );
    let original = get(&mut heap, exception, "args");
    let error = matches!(
        set(&mut heap, exception, "args", Value::from(42i64)),
        Err(RuntimeError::TypeError(_))
    );
    results.insert(
        "noniterable_atomic".into(),
        json!({"error":error,"same":original==get(&mut heap,exception,"args")}),
    );
    let failure = heap
        .builtin_exception(
            BuiltinType::ValueError,
            vec![Value::from("iteration failed")],
            None,
        )
        .unwrap();
    let env = heap.module("failure").unwrap();
    heap.set_attr(env, "error", Value::Object(failure)).unwrap();
    heap.set_attr(env, "count", Value::from(0i64)).unwrap();
    let owner = class(&heap, "Failing", vec![]);
    let iter = function(&heap, self_iter, None);
    let next = function(&heap, failing_next, Some(env));
    heap.set_attr(owner, "__iter__", Value::Object(iter))
        .unwrap();
    heap.set_attr(owner, "__next__", Value::Object(next))
        .unwrap();
    let iterator = heap.instance(owner).unwrap();
    let same = matches!(set(&mut heap,exception,"args",Value::Object(iterator)),Err(RuntimeError::Raised(caught)) if caught==failure);
    heap.clear_exception(failure).unwrap();
    results.insert("iterator_atomic".into(),json!({"same_error":same,"same_args":original==get(&mut heap,exception,"args"),"args":arguments_json(&mut heap,exception)}));
    let stop = heap
        .builtin_exception(
            BuiltinType::StopIteration,
            vec![Value::from("initial")],
            None,
        )
        .unwrap();
    let _stop = heap.root(Value::Object(stop)).unwrap();
    let tuple = heap.tuple(vec![Value::from("new")]).unwrap();
    set(&mut heap, stop, "args", Value::Object(tuple)).unwrap();
    let initial = get(&mut heap, stop, "value") == Value::from("initial");
    set(&mut heap, stop, "value", Value::from("changed")).unwrap();
    let tuple = heap.tuple(vec![Value::from("later")]).unwrap();
    set(&mut heap, stop, "args", Value::Object(tuple)).unwrap();
    results.insert("stop_independent".into(),json!({"initial_preserved":initial,"args":arguments_json(&mut heap,stop),"value":match get(&mut heap,stop,"value"){Value::Unicode(value)=>value.to_string(),_=>panic!()}}));
    let context = heap
        .builtin_exception(BuiltinType::IndexError, vec![], None)
        .unwrap();
    set(&mut heap, exception, "__context__", Value::Object(context)).unwrap();
    results.insert("context_only".into(),json!({"same_context":get(&mut heap,exception,"__context__")==Value::Object(context),"suppress":get(&mut heap,exception,"__suppress_context__")==Value::Bool(true)}));
    set(&mut heap, exception, "__cause__", Value::None).unwrap();
    results.insert("cause_none_suppresses".into(),json!({"cause_none":get(&mut heap,exception,"__cause__")==Value::None,"same_context":get(&mut heap,exception,"__context__")==Value::Object(context),"suppress":get(&mut heap,exception,"__suppress_context__")==Value::Bool(true)}));
    let mut strict = Vec::new();
    for value in [
        Value::from(0i64),
        Value::from(1i64),
        Value::None,
        Value::from("yes"),
        Value::Bool(true),
        Value::Bool(false),
    ] {
        match set(&mut heap, exception, "__suppress_context__", value) {
            Ok(()) => strict.push(
                if get(&mut heap, exception, "__suppress_context__") == Value::Bool(true) {
                    "True"
                } else {
                    "False"
                },
            ),
            Err(RuntimeError::TypeError(_)) => strict.push("TypeError"),
            _ => panic!(),
        }
    }
    results.insert("strict_suppression".into(), json!(strict));
    let bad_cause = matches!(
        set(&mut heap, exception, "__cause__", Value::from(1i64)),
        Err(RuntimeError::TypeError(_))
    );
    let bad_context = matches!(
        set(&mut heap, exception, "__context__", Value::from(1i64)),
        Err(RuntimeError::TypeError(_))
    );
    results.insert("invalid_links".into(),json!({"cause_error":bad_cause,"context_error":bad_context,"context_kept":get(&mut heap,exception,"__context__")==Value::Object(context),"suppress":get(&mut heap,exception,"__suppress_context__")==Value::Bool(true)}));
    set(&mut heap, exception, "__cause__", Value::Object(exception)).unwrap();
    set(
        &mut heap,
        exception,
        "__context__",
        Value::Object(exception),
    )
    .unwrap();
    heap.collect().unwrap();
    results.insert("self_links".into(),json!({"cause":get(&mut heap,exception,"__cause__")==Value::Object(exception),"context":get(&mut heap,exception,"__context__")==Value::Object(exception),"suppress":get(&mut heap,exception,"__suppress_context__")==Value::Bool(true)}));
    let base = heap.builtin_type(BuiltinType::Exception).unwrap();
    let owner = class(&heap, "Override", vec![base]);
    for name in ["args", "__cause__", "__context__", "__suppress_context__"] {
        heap.set_attr(owner, name, Value::from("class")).unwrap();
    }
    let custom = heap
        .exception_of(owner, vec![Value::from("original")], None)
        .unwrap();
    let _custom = heap.root(Value::Object(custom)).unwrap();
    let mut before = Vec::new();
    let mut after = Vec::new();
    for name in ["args", "__cause__", "__context__", "__suppress_context__"] {
        let Value::Unicode(value) = get(&mut heap, custom, name) else {
            panic!()
        };
        before.push(value.to_string());
        set(&mut heap, custom, name, Value::from(42i64)).unwrap();
        let Value::Int(value) = get(&mut heap, custom, name) else {
            panic!()
        };
        after.push(value.to_string());
    }
    results.insert("class_overrides".into(),json!({"before":before,"after":after,"underlying_unchanged":heap.exception_info(custom).unwrap().arguments==vec![Value::from("original")]}));
    let descriptor_type = class(&heap, "Descriptor", vec![]);
    let getter = function(&heap, descriptor_get, None);
    let setter = function(&heap, descriptor_set, None);
    heap.set_attr(descriptor_type, "__get__", Value::Object(getter))
        .unwrap();
    heap.set_attr(descriptor_type, "__set__", Value::Object(setter))
        .unwrap();
    let descriptor = heap.instance(descriptor_type).unwrap();
    heap.set_attr(descriptor, "payload", Value::from("data"))
        .unwrap();
    heap.set_attr(owner, "args", Value::Object(descriptor))
        .unwrap();
    let before = get(&mut heap, custom, "args") == Value::from("data");
    set(&mut heap, custom, "args", Value::from("assigned")).unwrap();
    results.insert("data_descriptor".into(),json!({"before":before,"after":get(&mut heap,custom,"args")==Value::from("assigned"),"underlying_unchanged":heap.exception_info(custom).unwrap().arguments==vec![Value::from("original")]}));
    let str_type = heap.builtin_type(BuiltinType::Str).unwrap();
    let mut args = CallArgs::default();
    args.positional(Value::Object(stop));
    let text = heap.call(str_type, args).unwrap().get().unwrap();
    let Value::Unicode(text) = text else { panic!() };
    results.insert("stop_text_uses_args".into(), json!(text.to_string()));
    serde_json::Value::Object(results)
}
