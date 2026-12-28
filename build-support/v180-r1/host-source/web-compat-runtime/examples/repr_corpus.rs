use pyrustc_web_compat_runtime::*;

fn emit(heap: &Heap, values: &[Value]) {
    print_values(heap, values).unwrap();
}
fn emit_object(heap: &Heap, handle: ObjectHandle) {
    emit(heap, &[Value::Object(handle)]);
}
fn main() {
    let heap = Heap::new();
    println!(
        "{}",
        serde_json::json!({"abi_fingerprint": ABI_FINGERPRINT})
    );
    emit(
        &heap,
        &[
            Value::from("'top' raw"),
            Value::None,
            Value::Bool(true),
            Value::from(vec![255]),
        ],
    );
    emit_object(
        &heap,
        heap.list(vec![
            Value::from(1i64),
            Value::from("two"),
            Value::from(vec![255]),
        ])
        .unwrap(),
    );
    emit_object(
        &heap,
        heap.tuple(vec![Value::Bool(true), Value::None]).unwrap(),
    );
    let dict = heap.dict().unwrap();
    heap.dict_set(dict, Value::Bool(true), Value::from("first"))
        .unwrap();
    heap.dict_set(dict, Value::Float(1.0), Value::from("last"))
        .unwrap();
    emit_object(&heap, dict);
    let args = heap
        .tuple(vec![Value::from(2i64), Value::from("three")])
        .unwrap();
    let kwargs = heap.dict().unwrap();
    heap.dict_set(kwargs, Value::from("flag"), Value::Bool(true))
        .unwrap();
    emit_object(
        &heap,
        heap.tuple(vec![Value::Object(args), Value::Object(kwargs)])
            .unwrap(),
    );
    emit_object(
        &heap,
        heap.list(vec![
            Value::from("'"),
            Value::from("\""),
            Value::from("'\""),
            Value::from("\\\n\r\t\0\u{7f}\u{85}\u{a0}\u{200b}\u{e000}\u{0378}\u{10ffff}"),
            Value::from("한글 e\u{301} 😀"),
            Value::from("\u{1c89}"),
        ])
        .unwrap(),
    );
    emit_object(
        &heap,
        heap.list(vec![Value::from((0u8..=255).collect::<Vec<_>>())])
            .unwrap(),
    );
    emit_object(
        &heap,
        heap.list(
            [
                1e-7,
                1e20,
                1e16,
                1e15,
                1e-4,
                -0.0,
                f64::NAN,
                f64::INFINITY,
                f64::NEG_INFINITY,
            ]
            .into_iter()
            .map(Value::Float)
            .collect(),
        )
        .unwrap(),
    );
    emit_object(&heap, heap.tuple(vec![]).unwrap());
    emit_object(&heap, heap.tuple(vec![Value::from("one")]).unwrap());
    emit_object(&heap, heap.list(vec![]).unwrap());
    emit_object(&heap, heap.dict().unwrap());
    let recursive = heap.list(vec![]).unwrap();
    heap.list_append(recursive, Value::Object(recursive))
        .unwrap();
    emit_object(&heap, recursive);
    let recursive_dict = heap.dict().unwrap();
    heap.dict_set(
        recursive_dict,
        Value::from("self"),
        Value::Object(recursive_dict),
    )
    .unwrap();
    emit_object(&heap, recursive_dict);
    let list = heap.list(vec![]).unwrap();
    let tuple = heap.tuple(vec![Value::Object(list)]).unwrap();
    heap.list_append(list, Value::Object(tuple)).unwrap();
    emit_object(&heap, tuple);
    emit_object(&heap, list);
    let dict = heap.dict().unwrap();
    let list = heap.list(vec![Value::Object(dict)]).unwrap();
    heap.dict_set(dict, Value::from("loop"), Value::Object(list))
        .unwrap();
    emit_object(&heap, dict);
    let child = heap.list(vec![Value::from("alias")]).unwrap();
    emit_object(
        &heap,
        heap.list(vec![Value::Object(child), Value::Object(child)])
            .unwrap(),
    );
    let dict = heap.dict().unwrap();
    heap.dict_set(dict, Value::from("first"), Value::Object(child))
        .unwrap();
    heap.dict_set(dict, Value::None, Value::Float(-0.0))
        .unwrap();
    heap.dict_set(dict, Value::from("last"), Value::Object(child))
        .unwrap();
    emit_object(&heap, dict);
    // Deterministic UCD sample includes supplementary, private and unassigned scalars.
    let unicode = (0..=0x10ffff)
        .step_by(257)
        .filter_map(char::from_u32)
        .map(|c| Value::from(c.to_string()))
        .collect();
    emit_object(&heap, heap.list(unicode).unwrap());
}
