use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};

fn args(values: Vec<Value>, keywords: Vec<(&str, Value)>) -> CallArgs {
    CallArgs {
        arguments: values
            .into_iter()
            .map(Argument::Positional)
            .chain(
                keywords
                    .into_iter()
                    .map(|(n, v)| Argument::Keyword(n.into(), v)),
            )
            .collect(),
    }
}
fn error(heap: &Heap, error: RuntimeError) -> Json {
    let (name, message) = match error {
        RuntimeError::TypeError(message) => ("TypeError".to_string(), message),
        RuntimeError::ValueError(message) => ("ValueError".to_string(), message),
        RuntimeError::Raised(handle) => {
            let name = heap
                .type_metadata(heap.type_of(&Value::Object(handle)).unwrap())
                .unwrap()
                .name;
            let message = string_value(heap, &Value::Object(handle)).unwrap();
            heap.clear_exception(handle).unwrap();
            (name, message)
        }
        other => panic!("unexpected {other:?}"),
    };
    json!({"error":name,"message":message})
}
#[test]
fn dynamic_type_and_explicit_new_argument_failures_match_pinned_cpython() {
    let reference: Json =
        serde_json::from_str(include_str!("fixtures/type_construction_cpython314.json")).unwrap();
    let heap = Heap::new();
    for row in reference["cases"].as_array().unwrap() {
        heap.native_host_scope(|heap| {
            let typ = heap.builtin_type(BuiltinType::Type)?;
            let object = heap.builtin_type(BuiltinType::Object)?;
            let new = heap.get_attr(typ, "__new__")?.unwrap().object().unwrap();
            let empty = Value::Object(heap.tuple(vec![])?);
            let namespace = Value::Object(heap.dict()?);
            let normal = vec![Value::from("C"), empty.clone(), namespace.clone()];
            let (function, values, keywords) = match row["name"].as_str().unwrap() {
                "type.0" => (typ, vec![], vec![]),
                "type.1kw" => (typ, vec![Value::from(17)], vec![("x", Value::from(1))]),
                "type.2" => (typ, normal[..2].to_vec(), vec![]),
                "type.4" => (
                    typ,
                    vec![
                        normal[0].clone(),
                        empty.clone(),
                        namespace.clone(),
                        Value::from(0),
                    ],
                    vec![],
                ),
                "type.allkw" => (
                    typ,
                    vec![],
                    vec![
                        ("name", Value::from("C")),
                        ("bases", empty.clone()),
                        ("dict", namespace.clone()),
                    ],
                ),
                "type.badname" => (
                    typ,
                    vec![Value::from(17), empty.clone(), namespace.clone()],
                    vec![],
                ),
                "type.nul" => (
                    typ,
                    vec![Value::from("C\0x"), empty.clone(), namespace.clone()],
                    vec![],
                ),
                "type.badbases" => (
                    typ,
                    vec![
                        Value::from("C"),
                        Value::Object(heap.list(vec![])?),
                        namespace.clone(),
                    ],
                    vec![],
                ),
                "type.baddict" => (
                    typ,
                    vec![
                        Value::from("C"),
                        empty.clone(),
                        Value::Object(heap.list(vec![])?),
                    ],
                    vec![],
                ),
                "type.badbase.int" => (
                    typ,
                    vec![
                        Value::from("C"),
                        Value::Object(heap.tuple(vec![Value::from(17)])?),
                        namespace.clone(),
                    ],
                    vec![],
                ),
                "type.badbase.object" => (
                    typ,
                    vec![
                        Value::from("C"),
                        Value::Object(heap.tuple(vec![Value::Object(heap.instance(object)?)])?),
                        namespace.clone(),
                    ],
                    vec![],
                ),
                "type.kw" => (typ, normal, vec![("flag", Value::from(1))]),
                "new.0" => (new, vec![], vec![]),
                "new.1" => (new, vec![Value::Object(typ)], vec![]),
                "new.badmeta" => (
                    new,
                    vec![
                        Value::from(17),
                        Value::from("C"),
                        empty.clone(),
                        namespace.clone(),
                    ],
                    vec![],
                ),
                "new.badmetaclass" => (
                    new,
                    vec![
                        Value::Object(object),
                        Value::from("C"),
                        empty.clone(),
                        namespace.clone(),
                    ],
                    vec![],
                ),
                "new.5" => (
                    new,
                    vec![
                        Value::Object(typ),
                        Value::from("C"),
                        empty.clone(),
                        namespace.clone(),
                        Value::from(17),
                    ],
                    vec![],
                ),
                "new.badname" => (
                    new,
                    vec![
                        Value::Object(typ),
                        Value::from(17),
                        empty.clone(),
                        namespace.clone(),
                    ],
                    vec![],
                ),
                _ => panic!("unknown {row}"),
            };
            let failure = heap
                .clone()
                .call(function, args(values, keywords))
                .err()
                .unwrap();
            assert_eq!(
                error(heap, failure),
                json!({"error":row["error"],"message":row["message"]}),
                "{row}"
            );
            Ok(())
        })
        .unwrap();
    }
}
fn record(heap: &Heap, state: ObjectHandle, label: &str) -> RuntimeResult<()> {
    heap.list_append(
        heap.get_attr(state, "log")?.unwrap().object().unwrap(),
        Value::from(label),
    )
}
fn new(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let state = env.unwrap();
    record(heap, state, "new")?;
    heap.collect()?;
    assert_eq!(call.varargs.len(), 4);
    assert_eq!(call.varkw, vec![("token".into(), Value::from(7))]);
    if heap.get_attr(state, "return_sentinel")? == Some(Value::Bool(true)) {
        return Ok(heap.get_attr(state, "sentinel")?.unwrap());
    }
    let canonical = heap
        .get_attr(heap.builtin_type(BuiltinType::Type)?, "__new__")?
        .unwrap()
        .object()
        .unwrap();
    heap.call(canonical, args(call.varargs, vec![]))?.get()
}
fn init(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let state = env.unwrap();
    record(heap, state, "init")?;
    heap.collect()?;
    assert_eq!(call.varargs.len(), 4);
    assert_eq!(call.varkw, vec![("token".into(), Value::from(7))]);
    assert_eq!(call.varargs[3], heap.get_attr(state, "namespace")?.unwrap());
    heap.dict_set(
        call.varargs[3].object().unwrap(),
        Value::from("late"),
        Value::from(99),
    )?;
    if heap.get_attr(state, "bad_init")? == Some(Value::Bool(true)) {
        return Ok(Value::from(17));
    }
    Ok(Value::None)
}
fn native(heap: &Heap, state: ObjectHandle, code: NativeCode) -> RuntimeResult<ObjectHandle> {
    heap.function(NativeFunction {
        code,
        environment: Some(state),
        metadata: FunctionMetadata {
            signature: Signature {
                varargs: Some("args".into()),
                varkw: Some("kwargs".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })
}
fn setup(heap: &Heap) -> RuntimeResult<(ObjectHandle, ObjectHandle, ObjectHandle, ObjectHandle)> {
    let typ = heap.builtin_type(BuiltinType::Type)?;
    let state = heap.module("type_state")?;
    let log = heap.list(vec![])?;
    heap.set_attr(state, "log", Value::Object(log))?;
    heap.set_attr(
        state,
        "sentinel",
        Value::Object(heap.list(vec![Value::from("sentinel")])?),
    )?;
    let ns = heap.dict()?;
    heap.dict_set(
        ns,
        Value::from("__new__"),
        Value::Object(native(heap, state, new)?),
    )?;
    heap.dict_set(
        ns,
        Value::from("__init__"),
        Value::Object(native(heap, state, init)?),
    )?;
    let meta = heap
        .clone()
        .type_new("Meta".into(), "test".into(), vec![typ], ns, None, vec![])?
        .get()?
        .object()
        .unwrap();
    let base = heap
        .clone()
        .type_new(
            "Base".into(),
            "test".into(),
            vec![],
            heap.dict()?,
            Some(meta),
            vec![],
        )?
        .get()?
        .object()
        .unwrap();
    let namespace = heap.dict()?;
    heap.dict_set(
        namespace,
        Value::from("x"),
        Value::Object(heap.list(vec![Value::from(1)])?),
    )?;
    heap.set_attr(state, "namespace", Value::Object(namespace))?;
    let bases = heap.tuple(vec![Value::Object(base)])?;
    Ok((meta, state, bases, namespace))
}
#[test]
fn winning_metaclass_receives_original_namespace_and_initializes_once_across_collection() {
    let heap = Heap::new();
    let (created, meta, state) = heap
        .native_host_scope(|heap| {
            let (meta, state, bases, namespace) = setup(heap)?;
            let typ = heap.builtin_type(BuiltinType::Type)?;
            let created = heap.clone().call(
                typ,
                args(
                    vec![
                        Value::from("Child"),
                        Value::Object(bases),
                        Value::Object(namespace),
                    ],
                    vec![("token", Value::from(7))],
                ),
            )?;
            let class = created.get()?.object().unwrap();
            assert_eq!(heap.metaclass(class)?, Some(meta));
            assert_eq!(heap.get_attr(class, "late")?, None);
            assert_eq!(
                heap.dict_get(namespace, &Value::from("late"))?,
                Some(Value::from(99))
            );
            let call = heap.get_attr(typ, "__call__")?.unwrap().object().unwrap();
            assert_eq!(heap.kind(call)?, ObjectKind::WrapperDescriptor);
            assert_eq!(
                heap.clone()
                    .get_attribute(
                        Value::Object(heap.get_attr(typ, "__new__")?.unwrap().object().unwrap()),
                        "__self__"
                    )?
                    .get()?,
                Value::Object(typ)
            );
            Ok((created, meta, heap.root(Value::Object(state))?))
        })
        .unwrap();
    heap.collect().unwrap();
    heap.native_host_scope(|heap| {
        let class = created.get()?.object().unwrap();
        assert_eq!(heap.metaclass(class)?, Some(meta));
        let state = state.get()?.object().unwrap();
        assert_eq!(
            heap.list_items(heap.get_attr(state, "log")?.unwrap().object().unwrap())?,
            vec![Value::from("new"), Value::from("init")]
        );
        Ok(())
    })
    .unwrap();
    drop(created);
    drop(state);
    heap.collect().unwrap();
    assert!(matches!(heap.kind(meta), Err(RuntimeError::StaleHandle(_))));
}
#[test]
fn non_type_new_result_skips_init_and_init_error_retains_cpython_message() {
    let heap = Heap::new();
    heap.native_host_scope(|heap| {
        let (_, state, bases, namespace) = setup(heap)?;
        let typ = heap.builtin_type(BuiltinType::Type)?;
        heap.set_attr(state, "return_sentinel", Value::Bool(true))?;
        let result = heap.clone().call(
            typ,
            args(
                vec![
                    Value::from("Child"),
                    Value::Object(bases),
                    Value::Object(namespace),
                ],
                vec![("token", Value::from(7))],
            ),
        )?;
        assert_eq!(result.get()?, heap.get_attr(state, "sentinel")?.unwrap());
        assert_eq!(
            heap.list_items(heap.get_attr(state, "log")?.unwrap().object().unwrap())?,
            vec![Value::from("new")]
        );
        heap.set_attr(state, "return_sentinel", Value::Bool(false))?;
        heap.set_attr(state, "bad_init", Value::Bool(true))?;
        let failure = heap
            .clone()
            .call(
                typ,
                args(
                    vec![
                        Value::from("Child"),
                        Value::Object(bases),
                        Value::Object(namespace),
                    ],
                    vec![("token", Value::from(7))],
                ),
            )
            .err()
            .unwrap();
        assert_eq!(
            error(heap, failure),
            json!({"error":"TypeError","message":"__init__() should return None, not 'int'"})
        );
        Ok(())
    })
    .unwrap();
}
