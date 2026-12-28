use pyrustc_web_compat_runtime::*;

fn args(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn dictionary(heap: &Heap, values: &[(&str, i64)]) -> RuntimeResult<Value> {
    let result = heap.dict()?;
    for (key, value) in values {
        heap.dict_set(result, Value::from(*key), Value::from(*value))?;
    }
    Ok(Value::Object(result))
}
fn method(
    heap: &mut Heap,
    receiver: Value,
    name: &str,
    values: Vec<Value>,
) -> RuntimeResult<Value> {
    let method = heap.get_attribute(receiver, name)?;
    heap.call_value(method.get()?, args(values))?.get()
}
fn function(
    heap: &Heap,
    code: NativeCode,
    environment: Option<ObjectHandle>,
) -> RuntimeResult<ObjectHandle> {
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
}

#[test]
fn large_dictionary_text_lookup_survives_deletion_and_popitem_serial_reuse() {
    Heap::new()
        .native_host_scope(|heap| {
            let dictionary = heap.dict()?;
            let receiver = Value::Object(dictionary);
            let _root = heap.root(receiver.clone())?;
            for index in 0i64..24 {
                heap.dict_set(
                    dictionary,
                    Value::from(format!("key-{index}")),
                    Value::from(index),
                )?;
                heap.dict_set(dictionary, Value::from(index), Value::from(-index))?;
            }

            assert_eq!(
                heap.dict_remove(dictionary, &Value::from("key-1"))?,
                Some(Value::from(1))
            );
            assert_eq!(
                heap.dict_remove(dictionary, &Value::from(4))?,
                Some(Value::from(-4))
            );
            assert_eq!(heap.dict_get(dictionary, &Value::from("key-1"))?, None);
            assert_eq!(
                heap.dict_get(dictionary, &Value::from("key-19"))?,
                Some(Value::from(19))
            );

            let namespace = heap.dict()?;
            let class = heap.type_new(
                "Key".into(),
                "fixture".into(),
                vec![heap.builtin_type(BuiltinType::Str)?],
                namespace,
                None,
                vec![],
            )?;
            let alias = heap.call_value(class.get()?, args(vec![Value::from("key-19")]))?;
            heap.dict_set(dictionary, alias.get()?, Value::from(100))?;
            assert_eq!(
                heap.dict_get(dictionary, &Value::from("key-19"))?,
                Some(Value::from(100))
            );
            assert_eq!(
                heap.dict_items(dictionary)?
                    .into_iter()
                    .find(|(_, value)| *value == Value::from(100)),
                Some((Value::from("key-19"), Value::from(100)))
            );

            for expected in [
                vec![Value::from(23), Value::from(-23)],
                vec![Value::from("key-23"), Value::from(23)],
            ] {
                let pair = method(heap, receiver.clone(), "popitem", vec![])?;
                assert_eq!(heap.tuple_items(pair.object().unwrap())?, expected);
            }
            heap.dict_set(dictionary, Value::from("tail"), Value::from(24))?;
            assert_eq!(heap.dict_get(dictionary, &Value::from("key-23"))?, None);
            assert_eq!(
                heap.dict_items(dictionary)?.last(),
                Some(&(Value::from("tail"), Value::from(24)))
            );

            method(heap, receiver, "clear", vec![])?;
            assert!(heap.dict_items(dictionary)?.is_empty());
            heap.dict_set(dictionary, Value::from("key-19"), Value::from(101))?;
            assert_eq!(
                heap.dict_get(dictionary, &Value::from("key-19"))?,
                Some(Value::from(101))
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn dictionary_union_preserves_order_overwrites_and_allocates_an_exact_dictionary() {
    Heap::new()
        .native_host_scope(|heap| {
            let left = dictionary(heap, &[("first", 1), ("shared", 2)])?;
            let right = dictionary(heap, &[("shared", 3), ("last", 4)])?;
            let result =
                binary_operation(heap, left.clone(), right.clone(), BinaryOperator::BitOr)?;
            let result = heap.root(result)?;
            assert_ne!(result.get()?, left);
            assert_ne!(result.get()?, right);
            assert_eq!(
                heap.type_of(&result.get()?)?,
                heap.builtin_type(BuiltinType::Dict)?
            );
            assert_eq!(
                heap.dict_items(result.get()?.object().unwrap())?,
                vec![
                    (Value::from("first"), Value::from(1)),
                    (Value::from("shared"), Value::from(3)),
                    (Value::from("last"), Value::from(4))
                ]
            );
            assert_eq!(
                heap.dict_get(left.object().unwrap(), &Value::from("shared"))?,
                Some(Value::from(2))
            );
            let reverse = method(heap, left.clone(), "__ror__", vec![right.clone()])?;
            assert_eq!(
                heap.dict_items(reverse.object().unwrap())?,
                vec![
                    (Value::from("shared"), Value::from(2)),
                    (Value::from("last"), Value::from(4)),
                    (Value::from("first"), Value::from(1))
                ]
            );
            assert_eq!(
                method(heap, left.clone(), "__or__", vec![Value::None])?,
                Value::NotImplemented
            );
            assert_eq!(
                method(heap, left, "__ror__", vec![Value::None])?,
                Value::NotImplemented
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn dictionary_inplace_union_accepts_pairs_keeps_identity_and_preserves_partial_changes() {
    Heap::new()
        .native_host_scope(|heap| {
            let left = dictionary(heap, &[("first", 1)])?;
            let pair = heap.tuple(vec![Value::from("later"), Value::from(2)])?;
            let source = heap.list(vec![Value::Object(pair)])?;
            assert_eq!(
                inplace_operation(
                    heap,
                    left.clone(),
                    Value::Object(source),
                    BinaryOperator::BitOr
                )?,
                left
            );
            let pair = heap.tuple(vec![Value::from("written"), Value::from(3)])?;
            let malformed = heap.tuple(vec![Value::from("bad")])?;
            let source = heap.list(vec![Value::Object(pair), Value::Object(malformed)])?;
            let error = inplace_operation(
                heap,
                left.clone(),
                Value::Object(source),
                BinaryOperator::BitOr,
            )
            .err()
            .unwrap();
            assert!(heap.error_matches(&error, BuiltinType::ValueError)?);
            assert_eq!(
                heap.dict_get(left.object().unwrap(), &Value::from("written"))?,
                Some(Value::from(3))
            );
            assert_eq!(
                heap.dict_get(left.object().unwrap(), &Value::from("bad"))?,
                None
            );
            Ok(())
        })
        .unwrap();
}

fn reflected(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from("reflected"))
}
#[test]
fn dictionary_union_honors_subclass_reflected_priority_and_inherited_exact_result() {
    Heap::new()
        .native_host_scope(|heap| {
            let base = heap.builtin_type(BuiltinType::Dict)?;
            let class = heap.type_object(TypeMetadata {
                name: "Child".into(),
                module: "fixture".into(),
                bases: vec![base],
            })?;
            let child = heap.call(class, CallArgs::default())?;
            let left = dictionary(heap, &[("left", 1)])?;
            let plain = binary_operation(heap, left.clone(), child.get()?, BinaryOperator::BitOr)?;
            assert_eq!(heap.type_of(&plain)?, base);
            heap.set_attr(
                class,
                "__ror__",
                Value::Object(function(heap, reflected, None)?),
            )?;
            assert_eq!(
                binary_operation(heap, left, child.get()?, BinaryOperator::BitOr)?,
                Value::from("reflected")
            );
            Ok(())
        })
        .unwrap();
}

fn trace(heap: &Heap, env: ObjectHandle, label: &str) -> RuntimeResult<()> {
    let trace = heap.get_attr(env, "trace")?.unwrap().object().unwrap();
    heap.list_append(trace, Value::from(label))?;
    heap.collect()?;
    Ok(())
}
fn keys(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    trace(heap, env.unwrap(), "keys")?;
    Ok(Value::Object(heap.list(vec![Value::from("virtual")])?))
}
fn get(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    trace(heap, env.unwrap(), "get")?;
    heap.get_attr(env.unwrap(), "payload")?
        .ok_or(RuntimeError::RuntimeError("missing payload".into()))
}
fn iter_must_not_run(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Err(RuntimeError::ValueError(
        "merge must not call __iter__".into(),
    ))
}
#[test]
fn dictionary_subclass_mapping_protocol_is_selected_by_its_iterator_slot_and_roots_callbacks() {
    Heap::new()
        .native_host_scope(|heap| {
            let base = heap.builtin_type(BuiltinType::Dict)?;
            let class = heap.type_object(TypeMetadata {
                name: "Child".into(),
                module: "fixture".into(),
                bases: vec![base],
            })?;
            let env = heap.module("dict_union_fixture")?;
            let log = heap.list(vec![])?;
            heap.set_attr(env, "trace", Value::Object(log))?;
            let payload = heap.list(vec![Value::from("alive")])?;
            heap.set_attr(env, "payload", Value::Object(payload))?;
            heap.set_attr(
                class,
                "keys",
                Value::Object(function(heap, keys, Some(env))?),
            )?;
            heap.set_attr(
                class,
                "__getitem__",
                Value::Object(function(heap, get, Some(env))?),
            )?;
            let child = heap.call(class, CallArgs::default())?;
            heap.dict_set(
                child.get()?.object().unwrap(),
                Value::from("real"),
                Value::from(1),
            )?;
            let right = dictionary(heap, &[("last", 2)])?;
            let result =
                binary_operation(heap, child.get()?, right.clone(), BinaryOperator::BitOr)?;
            assert_eq!(
                heap.dict_get(result.object().unwrap(), &Value::from("real"))?,
                Some(Value::from(1))
            );
            assert!(heap.list_items(log)?.is_empty());
            heap.set_attr(
                class,
                "__iter__",
                Value::Object(function(heap, iter_must_not_run, None)?),
            )?;
            let result = binary_operation(heap, child.get()?, right, BinaryOperator::BitOr)?;
            let result = heap.root(result)?;
            assert_eq!(
                heap.dict_get(result.get()?.object().unwrap(), &Value::from("real"))?,
                None
            );
            assert_eq!(
                heap.dict_get(result.get()?.object().unwrap(), &Value::from("virtual"))?,
                Some(Value::Object(payload))
            );
            assert_eq!(
                heap.list_items(log)?,
                vec![Value::from("keys"), Value::from("get")]
            );
            heap.collect()?;
            heap.validate(&Value::Object(payload))?;
            Ok(())
        })
        .unwrap();
}
