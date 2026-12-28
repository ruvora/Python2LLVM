use pyrustc_web_compat_runtime::*;
use std::path::PathBuf;
struct Files(PathBuf);
impl Files {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "pyrustc-platform-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("한글.txt"), b"native-content").unwrap();
        Self(path)
    }
    fn value(&self) -> Value {
        Value::from(self.0.to_str().unwrap())
    }
}
impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn get(heap: &Heap, value: Value, name: &str) -> Value {
    heap.clone()
        .get_attribute(value, name)
        .unwrap()
        .get()
        .unwrap()
}
fn fspath(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    heap.collect()?;
    if let Some(error) = heap.get_attr(env, "error")? {
        return Err(heap.raise(error.object().unwrap())?);
    }
    Ok(heap.get_attr(env, "path")?.unwrap())
}
#[test]
fn fspath_calls_only_class_slot_once_preserves_buffer_and_exception_identity_under_gc() {
    let heap = Heap::new();
    let files = Files::new();
    let env = heap.module("path_fixture").unwrap();
    let _env = heap.root(Value::Object(env)).unwrap();
    heap.set_attr(env, "path", files.value()).unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "Path".into(),
            module: "__main__".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
        })
        .unwrap();
    let f = heap
        .function(NativeFunction {
            code: fspath,
            environment: Some(env),
            metadata: FunctionMetadata {
                signature: Signature {
                    varargs: Some("args".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.set_attr(class, "__fspath__", Value::Object(f))
        .unwrap();
    let p = heap.instance(class).unwrap();
    let _p = heap.root(Value::Object(p)).unwrap();
    heap.set_attr(p, "__fspath__", Value::None).unwrap();
    assert_eq!(
        os_fspath(&heap, Value::Object(p)).unwrap().get().unwrap(),
        files.value()
    );
    let error = heap
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("original")], None)
        .unwrap();
    heap.set_attr(env, "error", Value::Object(error)).unwrap();
    assert!(matches!(os_stat(&heap,Value::Object(p),true),Err(RuntimeError::Raised(e))if e==error));
    heap.clear_exception(error).unwrap();
}
#[test]
fn real_file_stat_lstat_directory_listing_and_error_payload_keep_target_os_semantics() {
    let heap = Heap::new();
    let files = Files::new();
    let file = files.0.join("한글.txt");
    let path = Value::from(file.to_str().unwrap());
    let stat = os_stat(&heap, path.clone(), true).unwrap();
    let _stat = heap.root(Value::Object(stat)).unwrap();
    assert_eq!(heap.kind(stat).unwrap(), ObjectKind::StatResult);
    assert_eq!(length(&heap, &Value::Object(stat)).unwrap(), 10);
    assert_eq!(
        get(&heap, Value::Object(stat), "st_size"),
        Value::from(14i64)
    );
    let values = heap.tuple_items(stat).unwrap();
    assert_eq!(values[6], Value::from(14i64));
    assert!(
        heap.is_subclass(
            heap.type_of(&Value::Object(stat)).unwrap(),
            heap.builtin_type(BuiltinType::Tuple).unwrap()
        )
        .unwrap()
    );
    let iterator = get_iterator(&heap, Value::Object(stat)).unwrap();
    let mut observed = Vec::new();
    while let Some(v) = iterator_next(&heap, &iterator.get().unwrap()).unwrap() {
        observed.push(v.get().unwrap());
    }
    assert_eq!(observed, values);
    assert_eq!(
        heap.tuple_items(os_stat(&heap, path, false).unwrap())
            .unwrap(),
        values
    );
    let listing = os_listdir(&heap, files.value()).unwrap();
    assert_eq!(
        heap.list_items(listing).unwrap(),
        vec![Value::from("한글.txt")]
    );
    let missing = Value::from(files.0.join("missing").to_str().unwrap());
    let error = os_stat(&heap, missing.clone(), true).err().unwrap();
    let RuntimeError::Raised(e) = error else {
        panic!()
    };
    assert!(
        heap.exception_matches(
            e,
            heap.builtin_type(BuiltinType::FileNotFoundError).unwrap()
        )
        .unwrap()
    );
    assert_eq!(get(&heap, Value::Object(e), "filename"), missing);
    assert_eq!(get(&heap, Value::Object(e), "errno"), Value::from(2i64));
    heap.clear_exception(e).unwrap();
    assert!(
        heap.clone()
            .set_attribute(Value::Object(stat), "st_size", Value::from(99i64))
            .is_err()
    );
}
#[test]
fn native_backend_imports_actual_target_only_and_environment_is_actual_process_snapshot() {
    let mut heap = Heap::new();
    let backend = heap.import_module(native_os_backend()).unwrap();
    let name = get(&heap, backend.get().unwrap(), "__name__");
    assert_eq!(name, Value::from(native_os_backend()));
    let again = heap.import_module(native_os_backend()).unwrap();
    assert_eq!(backend.get().unwrap(), again.get().unwrap());
    let sys = heap.ensure_sys_module().unwrap();
    let names = get(&heap, sys.get().unwrap(), "builtin_module_names");
    assert!(
        heap.tuple_items(names.object().unwrap())
            .unwrap()
            .contains(&Value::from(native_os_backend()))
    );
    let environ = get(&heap, backend.get().unwrap(), "environ");
    let pairs = heap.dict_items(environ.object().unwrap()).unwrap();
    for (k, v) in pairs {
        assert!(if cfg!(windows) {
            matches!((k, v), (Value::Unicode(_), Value::Unicode(_)))
        } else {
            matches!((k, v), (Value::Bytes(_), Value::Bytes(_)))
        });
    }
    let exported = get(&heap, backend.get().unwrap(), "__all__");
    assert!(
        heap
            .list_items(exported.object().unwrap())
            .unwrap()
            .contains(&Value::from("open"))
    );
    let open = get(&heap, backend.get().unwrap(), "open");
    assert!(heap.function_is_builtin(open.object().unwrap()).unwrap());
}
pub fn observations(path: &std::path::Path) -> serde_json::Value {
    use serde_json::{Map, json};
    let mut rows = Map::new();
    let heap = Heap::new();
    let filename = path.join("한글.txt");
    let file = Value::from(filename.to_str().unwrap());
    let stat = os_stat(&heap, file.clone(), true).unwrap();
    let _stat = heap.root(Value::Object(stat)).unwrap();
    rows.insert(
        "sequence".into(),
        json!(
            heap.tuple_items(stat)
                .unwrap()
                .iter()
                .map(|v| representation_value(&heap, v).unwrap())
                .collect::<Vec<_>>()
        ),
    );
    let fields = if cfg!(windows) {
        vec![
            "st_atime",
            "st_mtime",
            "st_ctime",
            "st_atime_ns",
            "st_mtime_ns",
            "st_ctime_ns",
            "st_birthtime",
            "st_birthtime_ns",
            "st_file_attributes",
            "st_reparse_tag",
        ]
    } else {
        vec![
            "st_atime",
            "st_mtime",
            "st_ctime",
            "st_atime_ns",
            "st_mtime_ns",
            "st_ctime_ns",
            "st_blksize",
            "st_blocks",
            "st_rdev",
        ]
    };
    let mut attrs = Map::new();
    for name in fields {
        attrs.insert(
            name.into(),
            json!(representation_value(&heap, &get(&heap, Value::Object(stat), name)).unwrap()),
        );
    }
    rows.insert("attributes".into(), json!(attrs));
    rows.insert(
        "repr".into(),
        json!(representation_value(&heap, &Value::Object(stat)).unwrap()),
    );
    let listing = os_listdir(&heap, Value::from(path.to_str().unwrap())).unwrap();
    let mut names = heap
        .list_items(listing)
        .unwrap()
        .iter()
        .map(|v| {
            let Value::Unicode(v) = v else { panic!() };
            v.to_string()
        })
        .collect::<Vec<_>>();
    names.sort();
    rows.insert("listing".into(), json!(names));
    let missing = Value::from(path.join("missing").to_str().unwrap());
    let RuntimeError::Raised(e) = os_stat(&heap, missing.clone(), true).err().unwrap() else {
        panic!()
    };
    rows.insert("missing".into(),json!({"class":heap.exception_info(e).unwrap().type_name,"errno":representation_value(&heap,&get(&heap,Value::Object(e),"errno")).unwrap(),"filename":representation_value(&heap,&get(&heap,Value::Object(e),"filename")).unwrap(),"str":string_value(&heap,&Value::Object(e)).unwrap()}));
    heap.clear_exception(e).unwrap();
    rows.insert("backend".into(), json!(native_os_backend()));
    let mut backend_heap = heap.clone();
    let backend = backend_heap
        .import_module(native_os_backend())
        .unwrap()
        .get()
        .unwrap();
    let mut errors = Map::new();
    for name in ["stat", "lstat", "listdir", "chdir"] {
        let f = get(&heap, backend.clone(), name).object().unwrap();
        let mut messages = Vec::new();
        for path in [
            Value::from("nul\0path"),
            Value::Bytes(b"nul\0path".to_vec().into()),
        ] {
            let error = heap
                .clone()
                .call(
                    f,
                    CallArgs {
                        arguments: vec![Argument::Positional(path)],
                    },
                )
                .err()
                .unwrap();
            let RuntimeError::Raised(e) = heap.prepare_error(error).unwrap() else {
                panic!()
            };
            messages.push(string_value(&heap, &Value::Object(e)).unwrap());
            heap.clear_exception(e).unwrap();
        }
        errors.insert(name.into(), json!(messages));
    }
    rows.insert("nul_errors".into(), json!(errors));
    json!(rows)
}
