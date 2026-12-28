use pyrustc_web_compat_runtime::*;
fn construct(heap: &Heap, class: BuiltinType, args: Vec<Value>) -> RuntimeResult<ObjectHandle> {
    let root = heap.clone().call(
        heap.builtin_type(class)?,
        CallArgs {
            arguments: args.into_iter().map(Argument::Positional).collect(),
        },
    )?;
    Ok(root.get()?.object().unwrap())
}
fn attr(heap: &Heap, e: ObjectHandle, name: &str) -> Value {
    heap.clone()
        .get_attribute(Value::Object(e), name)
        .unwrap()
        .get()
        .unwrap()
}
#[test]
fn exact_os_error_selects_canonical_subclass_and_filename_slots_are_independent_from_args() {
    let heap = Heap::new();
    let e = construct(
        &heap,
        BuiltinType::OSError,
        vec![
            Value::from(2i64),
            Value::from("missing"),
            Value::from("one"),
        ],
    )
    .unwrap();
    let _e = heap.root(Value::Object(e)).unwrap();
    assert_eq!(
        heap.type_of(&Value::Object(e)).unwrap(),
        heap.builtin_type(BuiltinType::FileNotFoundError).unwrap()
    );
    assert_eq!(
        heap.exception_info(e).unwrap().arguments,
        vec![Value::from(2i64), Value::from("missing")]
    );
    assert_eq!(
        string_value(&heap, &Value::Object(e)).unwrap(),
        "[Errno 2] missing: 'one'"
    );
    let tuple = heap.tuple(vec![Value::from("changed")]).unwrap();
    heap.clone()
        .set_attribute(Value::Object(e), "args", Value::Object(tuple))
        .unwrap();
    assert_eq!(attr(&heap, e, "filename"), Value::from("one"));
    assert_eq!(
        string_value(&heap, &Value::Object(e)).unwrap(),
        "[Errno 2] missing: 'one'"
    );
    assert_eq!(
        representation_value(&heap, &Value::Object(e)).unwrap(),
        "FileNotFoundError('changed')"
    );
    assert!(
        heap.exception_matches(e, heap.builtin_type(BuiltinType::Exception).unwrap())
            .unwrap()
    );
}
#[test]
fn os_error_slots_trace_cycles_preserve_identity_and_obey_user_attribute_override() {
    let heap = Heap::new();
    let e = construct(&heap, BuiltinType::OSError, vec![]).unwrap();
    let eroot = heap.root(Value::Object(e)).unwrap();
    let list = heap.list(vec![Value::Object(e)]).unwrap();
    heap.clone()
        .set_attribute(Value::Object(e), "filename", Value::Object(list))
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(attr(&heap, e, "filename"), Value::Object(list));
    let dict = heap.instance_dictionary(e).unwrap();
    heap.dict_set(dict, Value::from("filename"), Value::from("shadow"))
        .unwrap();
    assert_eq!(attr(&heap, e, "filename"), Value::Object(list));
    let class = heap
        .type_object(TypeMetadata {
            name: "Sub".into(),
            module: "__main__".into(),
            bases: vec![heap.builtin_type(BuiltinType::OSError).unwrap()],
        })
        .unwrap();
    heap.set_attr(class, "filename", Value::from("class"))
        .unwrap();
    let sub = heap.create_os_error(class, vec![], None, true).unwrap();
    assert_eq!(attr(&heap, sub, "filename"), Value::from("class"));
    drop(eroot);
    heap.collect().unwrap();
    assert!(matches!(heap.kind(e), Err(RuntimeError::StaleHandle(_))));
    assert!(matches!(heap.kind(list), Err(RuntimeError::StaleHandle(_))));
}
#[test]
fn io_error_mapping_preserves_actual_platform_codes_and_filename_aliases() {
    let heap = Heap::new();
    let path = Value::from("does-not-exist");
    let raw = if cfg!(windows) { 3 } else { 2 };
    let e = heap
        .os_error_from_io(
            std::io::Error::from_raw_os_error(raw),
            Some(path.clone()),
            None,
        )
        .unwrap();
    let _e = heap.root(Value::Object(e)).unwrap();
    assert!(
        heap.exception_matches(
            e,
            heap.builtin_type(BuiltinType::FileNotFoundError).unwrap()
        )
        .unwrap()
    );
    assert_eq!(attr(&heap, e, "errno"), Value::from(2i64));
    assert_eq!(attr(&heap, e, "filename"), path);
    if cfg!(windows) {
        assert_eq!(attr(&heap, e, "winerror"), Value::from(raw as i64));
    } else {
        assert!(
            heap.clone()
                .get_attribute(Value::Object(e), "winerror")
                .is_err()
        );
    }
    let builtins = heap.builtins().unwrap();
    assert_eq!(
        heap.dict_get(builtins, &Value::from("IOError")).unwrap(),
        heap.dict_get(builtins, &Value::from("OSError")).unwrap()
    );
}
fn json_value(heap: &Heap, e: ObjectHandle) -> serde_json::Value {
    use serde_json::{Map, json};
    let mut map = Map::new();
    map.insert(
        "type".into(),
        json!(heap.exception_info(e).unwrap().type_name),
    );
    map.insert(
        "args".into(),
        json!(representation_value(heap, &attr(heap, e, "args")).unwrap()),
    );
    map.insert(
        "str".into(),
        json!(string_value(heap, &Value::Object(e)).unwrap()),
    );
    map.insert(
        "repr".into(),
        json!(representation_value(heap, &Value::Object(e)).unwrap()),
    );
    for name in [
        "errno",
        "strerror",
        "filename",
        "filename2",
        "winerror",
        "characters_written",
    ] {
        let value = match heap.clone().get_attribute(Value::Object(e), name) {
            Ok(v) => json!(representation_value(heap, &v.get().unwrap()).unwrap()),
            Err(error) => {
                let RuntimeError::Raised(e) = heap.prepare_error(error).unwrap() else {
                    panic!()
                };
                let result = json!(format!(
                    "{}:{}",
                    heap.exception_info(e).unwrap().type_name,
                    string_value(heap, &Value::Object(e)).unwrap()
                ));
                heap.clear_exception(e).unwrap();
                result
            }
        };
        map.insert(name.into(), value);
    }
    json!(map)
}
pub fn observations() -> serde_json::Value {
    use serde_json::{Map, json};
    let mut rows = Map::new();
    let heap = Heap::new();
    let cases = vec![
        vec![],
        vec![Value::from("x")],
        vec![Value::from(2i64), Value::from("missing")],
        vec![
            Value::from(2i64),
            Value::from("missing"),
            Value::from("one"),
        ],
        vec![
            Value::from(2i64),
            Value::from("missing"),
            Value::from("one"),
            Value::from(5i64),
        ],
        vec![
            Value::from(2i64),
            Value::from("missing"),
            Value::from("one"),
            Value::from(5i64),
            Value::from("two"),
        ],
        vec![
            Value::from(2i64),
            Value::from("missing"),
            Value::from("one"),
            Value::None,
            Value::from("two"),
        ],
        vec![Value::from(2i64), Value::from("missing"), Value::None],
        vec![Value::Bool(true), Value::from("x")],
        vec![Value::None, Value::from("x")],
        vec![Value::from("2"), Value::from("x")],
        vec![Value::from(11i64), Value::from("x"), Value::from(5i64)],
        vec![Value::from(11i64), Value::from("x"), Value::Float(1.5)],
    ];
    for (i, args) in cases.into_iter().enumerate() {
        let row = match construct(&heap, BuiltinType::OSError, args) {
            Ok(e) => json_value(&heap, e),
            Err(error) => {
                let RuntimeError::Raised(e) = heap.prepare_error(error).unwrap() else {
                    panic!()
                };
                let row = json!({"error":heap.exception_info(e).unwrap().type_name,"message":string_value(&heap,&Value::Object(e)).unwrap()});
                heap.clear_exception(e).unwrap();
                row
            }
        };
        rows.insert(format!("constructor{i}"), row);
    }
    for n in [
        1, 2, 3, 4, 10, 11, 13, 17, 20, 21, 32, 103, 104, 108, 110, 111, 114, 115, 10035, 10036,
        10037, 10053, 10054, 10058, 10060, 10061,
    ] {
        let e = construct(
            &heap,
            BuiltinType::OSError,
            vec![Value::from(n), Value::from("message")],
        )
        .unwrap();
        rows.insert(
            format!("errno{n}"),
            json!(heap.exception_info(e).unwrap().type_name),
        );
    }
    let e = construct(
        &heap,
        BuiltinType::OSError,
        vec![
            Value::from(2i64),
            Value::from("missing"),
            Value::from("one"),
        ],
    )
    .unwrap();
    let _e = heap.root(Value::Object(e)).unwrap();
    heap.clone()
        .set_attribute(
            Value::Object(e),
            "args",
            Value::Object(heap.tuple(vec![Value::from("changed")]).unwrap()),
        )
        .unwrap();
    rows.insert("mutate_args".into(), json_value(&heap, e));
    for (name, value) in [
        ("errno", Value::Object(heap.list(vec![]).unwrap())),
        ("strerror", Value::from(17i64)),
        ("filename", Value::Object(heap.dict().unwrap())),
    ] {
        heap.clone()
            .set_attribute(Value::Object(e), name, value)
            .unwrap();
    }
    rows.insert("mutate_fields".into(), json_value(&heap, e));
    for name in ["errno", "strerror", "filename", "filename2", "winerror"] {
        if !cfg!(windows) && name == "winerror" {
            continue;
        }
        heap.clone()
            .delete_attribute(Value::Object(e), name)
            .unwrap();
        rows.insert(format!("delete_{name}"), json_value(&heap, e));
    }
    json!(rows)
}
