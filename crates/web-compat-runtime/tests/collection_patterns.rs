use num_traits::ToPrimitive;
use pyrustc_web_compat_runtime::*;
fn class(heap: &mut Heap, name: &str, flags: i64) -> ObjectHandle {
    let class = heap
        .type_object(TypeMetadata {
            name: name.into(),
            module: "pattern_gc".into(),
            bases: vec![],
        })
        .unwrap();
    heap.set_attr(class, "__abc_tpflags__", Value::from(flags))
        .unwrap();
    heap.abc_initialize(class).unwrap();
    class
}
fn method(heap: &Heap, class: ObjectHandle, name: &str, code: NativeCode, names: &[&str]) {
    let function = heap
        .function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: format!("Fixture.{name}"),
                signature: Signature {
                    parameters: names
                        .iter()
                        .map(|name| Parameter::required(name, ParameterKind::PositionalOnly))
                        .collect(),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.set_attr(class, name, Value::Object(function)).unwrap();
}
fn receiver(call: &BoundCall) -> ObjectHandle {
    call.get("self").unwrap().object().unwrap()
}
fn values(heap: &mut Heap, call: &BoundCall) -> RuntimeResult<RootGuard> {
    heap.get_attribute(Value::Object(receiver(call)), "values")
}
fn len(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let values = values(heap, &call)?;
    heap.collect()?;
    Ok(Value::from(
        heap.list_items(values.get()?.object().unwrap())?.len() as i64,
    ))
}
fn iter(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    heap.collect()?;
    Ok(Value::Object(receiver(&call)))
}
fn next(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let owner = receiver(&call);
    let values = values(heap, &call)?;
    let index = heap.get_attribute(Value::Object(owner), "index")?;
    let Value::Int(index) = index.get()? else {
        unreachable!()
    };
    let index = index.to_usize().unwrap();
    heap.collect()?;
    let values = heap.list_items(values.get()?.object().unwrap())?;
    if index == values.len() {
        let exception = heap.builtin_exception(BuiltinType::StopIteration, vec![], None)?;
        return Err(heap.raise(exception)?);
    }
    heap.set_attribute(
        Value::Object(owner),
        "index",
        Value::from((index + 1) as i64),
    )?;
    Ok(values[index].clone())
}
fn mapping_len(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let values = values(heap, &call)?;
    heap.collect()?;
    Ok(Value::from(
        heap.dict_items(values.get()?.object().unwrap())?.len() as i64,
    ))
}
fn get(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let values = values(heap, &call)?;
    heap.collect()?;
    Ok(heap
        .dict_get(values.get()?.object().unwrap(), call.get("key").unwrap())?
        .unwrap_or_else(|| call.get("default").unwrap().clone()))
}
fn keys(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let values = values(heap, &call)?;
    heap.collect()?;
    let keys = heap
        .dict_items(values.get()?.object().unwrap())?
        .into_iter()
        .map(|(key, _)| key)
        .collect();
    Ok(Value::Object(heap.list(keys)?))
}
fn item(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let values = values(heap, &call)?;
    heap.collect()?;
    heap.dict_get(values.get()?.object().unwrap(), call.get("key").unwrap())?
        .ok_or_else(|| RuntimeError::KeyError("fixture key".into()))
}
fn stale(heap: &Heap, handle: ObjectHandle) {
    assert!(matches!(heap.kind(handle),Err(RuntimeError::StaleHandle(actual))if actual==handle));
}
#[test]
fn sequence_extraction_roots_payloads_through_collecting_iterators_without_retaining_source() {
    let mut heap = Heap::new();
    let class = class(&mut heap, "Sequence", 32);
    let class_root = heap.root(Value::Object(class)).unwrap();
    method(&heap, class, "__len__", len, &["self"]);
    method(&heap, class, "__iter__", iter, &["self"]);
    method(&heap, class, "__next__", next, &["self"]);
    let first = heap.list(vec![Value::from("first")]).unwrap();
    let second = heap.list(vec![Value::from("second")]).unwrap();
    let items = heap
        .list(vec![Value::Object(first), Value::Object(second)])
        .unwrap();
    let source = heap.instance(class).unwrap();
    let root = heap.root(Value::Object(source)).unwrap();
    heap.set_attr(source, "values", Value::Object(items))
        .unwrap();
    heap.set_attr(source, "index", Value::from(0)).unwrap();
    let extracted = match_sequence_values(&heap, Value::Object(source), 2, None, false, false)
        .unwrap()
        .unwrap();
    drop(root);
    heap.collect().unwrap();
    stale(&heap, source);
    stale(&heap, items);
    assert_eq!(extracted.value(&heap, 0).unwrap(), Value::Object(first));
    assert_eq!(
        heap.list_items(second).unwrap(),
        vec![Value::from("second")]
    );
    drop(extracted);
    drop(class_root);
    heap.collect().unwrap();
    stale(&heap, first);
    stale(&heap, second);
}
#[test]
fn mapping_values_and_rest_remain_live_through_collecting_get_keys_and_getitem() {
    let mut heap = Heap::new();
    let class = class(&mut heap, "Mapping", 64);
    let _class = heap.root(Value::Object(class)).unwrap();
    method(&heap, class, "__len__", mapping_len, &["self"]);
    method(&heap, class, "get", get, &["self", "key", "default"]);
    method(&heap, class, "keys", keys, &["self"]);
    method(&heap, class, "__getitem__", item, &["self", "key"]);
    let first = heap.list(vec![Value::from(1)]).unwrap();
    let second = heap.list(vec![Value::from(2)]).unwrap();
    let data = heap.dict().unwrap();
    heap.dict_set(data, Value::from("a"), Value::Object(first))
        .unwrap();
    heap.dict_set(data, Value::from("b"), Value::Object(second))
        .unwrap();
    let owner = heap.instance(class).unwrap();
    let root = heap.root(Value::Object(owner)).unwrap();
    heap.set_attr(owner, "values", Value::Object(data)).unwrap();
    let plan = match_mapping_start(&heap, Value::Object(owner), 1)
        .unwrap()
        .unwrap();
    let extracted = plan
        .extract(&heap, vec![Value::from("a")])
        .unwrap()
        .unwrap();
    drop(root);
    drop(plan);
    heap.collect().unwrap();
    assert_eq!(extracted.value(0).unwrap(), Value::Object(first));
    let rest = extracted.rest(&heap).unwrap();
    let dictionary = rest.get().unwrap().object().unwrap();
    assert_eq!(
        heap.dict_items(dictionary).unwrap(),
        vec![(Value::from("b"), Value::Object(second))]
    );
    drop(extracted);
    heap.collect().unwrap();
    stale(&heap, owner);
    stale(&heap, data);
    stale(&heap, first);
    heap.list_items(second).unwrap();
    drop(rest);
    heap.collect().unwrap();
    stale(&heap, second);
}
