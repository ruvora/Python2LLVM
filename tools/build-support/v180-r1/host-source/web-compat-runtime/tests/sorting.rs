use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};
use std::rc::Rc;

fn decode(value: &Json) -> Value {
    match value[0].as_str().unwrap() {
        "bool" => Value::Bool(value[1].as_bool().unwrap()),
        "int" => Value::Int(value[1].as_str().unwrap().parse().unwrap()),
        "float" => Value::Float(f64::from_bits(
            u64::from_str_radix(value[1].as_str().unwrap(), 16).unwrap(),
        )),
        "str" => Value::from(value[1].as_str().unwrap()),
        "bytes" => {
            let text = value[1].as_str().unwrap();
            Value::Bytes(Rc::from(
                (0..text.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
                    .collect::<Vec<_>>(),
            ))
        }
        _ => panic!("unknown primitive"),
    }
}
fn encode(value: &Value) -> Json {
    match value {
        Value::Bool(v) => json!(["bool", v]),
        Value::Int(v) => json!(["int", v.to_string()]),
        Value::Float(v) => json!(["float", format!("{:016x}", v.to_bits())]),
        Value::Unicode(v) => json!(["str", v.as_ref()]),
        Value::Bytes(v) => json!([
            "bytes",
            v.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ]),
        _ => panic!("unexpected primitive"),
    }
}
fn sorted(heap: &Heap) -> ObjectHandle {
    heap.dict_get(heap.builtins().unwrap(), &Value::from("sorted"))
        .unwrap()
        .unwrap()
        .object()
        .unwrap()
}
fn call(values: Vec<Value>, keywords: Vec<(&str, Value)>) -> CallArgs {
    CallArgs {
        arguments: values
            .into_iter()
            .map(Argument::Positional)
            .chain(
                keywords
                    .into_iter()
                    .map(|(k, v)| Argument::Keyword(k.into(), v)),
            )
            .collect(),
    }
}

#[test]
fn exact_primitive_keys_match_cpython_for_large_integers_floats_text_bytes_and_reverse_stability() {
    let reference: Json =
        serde_json::from_str(include_str!("fixtures/sorting_cpython314.json")).unwrap();
    let heap = Heap::new();
    let function = sorted(&heap);
    for (index, row) in reference["cases"].as_array().unwrap().iter().enumerate() {
        heap.native_host_scope(|heap| {
            let source = heap.list(
                row["values"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(decode)
                    .collect(),
            )?;
            let original = heap.list_items(source)?;
            let result = heap.clone().call(
                function,
                call(
                    vec![Value::Object(source)],
                    vec![("reverse", Value::Bool(row["reverse"].as_bool().unwrap()))],
                ),
            )?;
            let target = result.get()?.object().unwrap();
            assert_ne!(source, target);
            assert_eq!(heap.kind(target)?, ObjectKind::List);
            assert_eq!(
                heap.list_items(source)?
                    .iter()
                    .map(encode)
                    .collect::<Vec<_>>(),
                original.iter().map(encode).collect::<Vec<_>>()
            );
            assert_eq!(
                heap.list_items(target)?
                    .iter()
                    .map(encode)
                    .collect::<Vec<_>>(),
                *row["expected"].as_array().unwrap(),
                "row {index}"
            );
            Ok(())
        })
        .unwrap();
    }
}

fn key(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let state = environment.unwrap();
    let value = call.varargs[0].object().unwrap();
    let log = heap.get_attr(state, "log")?.unwrap().object().unwrap();
    heap.list_append(log, heap.get_attr(value, "name")?.unwrap())?;
    heap.collect()?;
    if heap.get_attr(value, "fail")? == Some(Value::Bool(true)) {
        return Err(heap.raise(heap.get_attr(state, "error")?.unwrap().object().unwrap())?);
    }
    Ok(heap.get_attr(value, "score")?.unwrap())
}

#[test]
fn key_callbacks_run_once_in_input_order_keep_values_alive_and_preserve_failure_identity() {
    let heap = Heap::new();
    let (result, values, log, key_handle, error) = heap
        .native_host_scope(|heap| {
            let state = heap.module("sort_state")?;
            let log = heap.list(vec![])?;
            heap.set_attr(state, "log", Value::Object(log))?;
            let error = heap.builtin_exception(
                BuiltinType::ValueError,
                vec![Value::from("key failure")],
                None,
            )?;
            heap.set_attr(state, "error", Value::Object(error))?;
            let key = heap.function(NativeFunction {
                code: key,
                environment: Some(state),
                metadata: FunctionMetadata {
                    signature: Signature {
                        varargs: Some("args".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })?;
            let class = heap.type_object(TypeMetadata {
                name: "Item".into(),
                module: "test".into(),
                bases: vec![],
            })?;
            let mut values = Vec::new();
            for (name, score) in [("a", 2), ("b", 1), ("c", 2), ("d", 1)] {
                let item = heap.instance(class)?;
                heap.set_attr(item, "name", Value::from(name))?;
                heap.set_attr(item, "score", Value::from(score))?;
                values.push(item);
            }
            let source = heap.list(values.iter().copied().map(Value::Object).collect())?;
            let result = heap.clone().call(
                sorted(heap),
                call(
                    vec![Value::Object(source)],
                    vec![("key", Value::Object(key)), ("reverse", Value::Bool(true))],
                ),
            )?;
            Ok((
                result,
                values,
                heap.root(Value::Object(log))?,
                heap.root(Value::Object(key))?,
                heap.root(Value::Object(error))?,
            ))
        })
        .unwrap();
    heap.collect().unwrap();
    heap.native_host_scope(|heap| {
        assert_eq!(
            heap.list_items(result.get()?.object().unwrap())?,
            vec![
                Value::Object(values[0]),
                Value::Object(values[2]),
                Value::Object(values[1]),
                Value::Object(values[3])
            ]
        );
        assert_eq!(
            heap.list_items(log.get()?.object().unwrap())?,
            ["a", "b", "c", "d"]
                .into_iter()
                .map(Value::from)
                .collect::<Vec<_>>()
        );
        heap.set_attr(values[1], "fail", Value::Bool(true))?;
        let source = heap.list(values.iter().copied().map(Value::Object).collect())?;
        let _source = heap.root(Value::Object(source))?;
        let failure = heap
            .clone()
            .call(
                sorted(heap),
                call(
                    vec![Value::Object(source)],
                    vec![("key", key_handle.get().unwrap())],
                ),
            )
            .err()
            .unwrap();
        assert!(matches!(failure,RuntimeError::Raised(h) if Some(h)==error.get()?.object()));
        heap.clear_exception(error.get()?.object().unwrap())?;
        Ok(())
    })
    .unwrap();
    drop(result);
    drop(log);
    drop(key_handle);
    drop(error);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(values[0]),
        Err(RuntimeError::StaleHandle(_))
    ));
}

#[test]
fn unsupported_comparison_domains_are_explicit_but_empty_and_singleton_inputs_never_compare() {
    let mut heap = Heap::new();
    let function = sorted(&heap);
    let object = heap.module("value").unwrap();
    let _object = heap.root(Value::Object(object)).unwrap();
    for values in [
        vec![Value::Float(f64::NAN), Value::from(1)],
        vec![Value::Object(object), Value::Object(object)],
        vec![Value::from(1), Value::from("a")],
    ] {
        let source = heap.list(values).unwrap();
        assert!(matches!(
            heap.call(function, call(vec![Value::Object(source)], vec![])),
            Err(RuntimeError::Unsupported(_))
        ));
    }
    let source = heap.list(vec![Value::Object(object)]).unwrap();
    let result = heap
        .call(function, call(vec![Value::Object(source)], vec![]))
        .unwrap();
    assert_eq!(
        heap.list_items(result.get().unwrap().object().unwrap())
            .unwrap(),
        vec![Value::Object(object)]
    );
    let source = heap.list(vec![]).unwrap();
    assert!(
        heap.call(
            function,
            call(vec![Value::Object(source)], vec![("key", Value::from(17))])
        )
        .is_ok()
    );
}

fn exact_tuple(heap: &Heap, fields: Vec<Value>) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.tuple(fields)?))
}

fn bounded_source_lt(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let state = environment.unwrap();
    let left = call.get("self").unwrap().object().unwrap();
    let right = call.get("other").unwrap().object().unwrap();
    let log = heap.get_attr(state, "log")?.unwrap().object().unwrap();
    let pair = heap.tuple(vec![heap.get_attr(left, "name")?.unwrap(), heap.get_attr(right, "name")?.unwrap()])?;
    heap.list_append(log, Value::Object(pair))?;
    heap.collect()?;
    if heap.get_attr(state, "fail")? == Some(Value::Bool(true)) {
        return Err(heap.raise(heap.get_attr(state, "error")?.unwrap().object().unwrap())?);
    }
    compare_values(heap, heap.get_attr(left, "score")?.unwrap(), heap.get_attr(right, "score")?.unwrap(), Comparison::Less)
}

#[test]
fn bounded_heterogeneous_sorted_matches_cpython_schedule_roots_callbacks_and_keeps_list_sort_scope() {
    let heap = Heap::new();
    heap.native_host_scope(|heap| {
        let state = heap.module("bounded_sort_state")?;
        let log = heap.list(Vec::new())?;
        heap.set_attr(state, "log", Value::Object(log))?;
        let error = heap.builtin_exception(BuiltinType::ValueError, vec![Value::from("comparison failure")], None)?;
        heap.set_attr(state, "error", Value::Object(error))?;
        let base = heap.type_object(TypeMetadata { name: "SortBase".into(), module: "test".into(), bases: Vec::new() })?;
        let comparison = heap.function(NativeFunction {
            code: bounded_source_lt,
            environment: Some(state),
            metadata: FunctionMetadata {
                name: "__lt__".into(), qualname: "SortBase.__lt__".into(), module: "test".into(),
                signature: Signature { parameters: vec![
                    Parameter::required("self", ParameterKind::PositionalOnly),
                    Parameter::required("other", ParameterKind::PositionalOnly),
                ], ..Default::default() }, ..Default::default()
            },
        })?;
        heap.set_attr(base, "__lt__", Value::Object(comparison))?;
        let alpha = heap.type_object(TypeMetadata { name: "Alpha".into(), module: "test".into(), bases: vec![base] })?;
        let beta = heap.type_object(TypeMetadata { name: "Beta".into(), module: "test".into(), bases: vec![base] })?;
        let mut values = Vec::new();
        for (class, name, score) in [(alpha, "a", 3), (beta, "b", 1), (alpha, "c", 2)] {
            let item = heap.instance(class)?;
            heap.set_attr(item, "name", Value::from(name))?;
            heap.set_attr(item, "score", Value::from(score))?;
            values.push(Value::Object(item));
        }
        let source = heap.list(values.clone())?;
        let _source = heap.root(Value::Object(source))?;
        let output = heap.clone().call(sorted(heap), call(vec![Value::Object(source)], Vec::new()))?;
        assert_eq!(heap.list_items(output.get()?.object().unwrap())?, [1,2,0].into_iter().map(|i| values[i].clone()).collect::<Vec<_>>());
        let trace = heap.list_items(log)?.into_iter().map(|pair| heap.tuple_items(pair.object().unwrap())).collect::<RuntimeResult<Vec<_>>>()?;
        // CPython 3.14.8 safe-object count_run then binary insertion for 3,1,2.
        let expected = [("b","a"),("c","b"),("b","c"),("c","a"),("c","a"),("c","b")];
        assert_eq!(trace, expected.into_iter().map(|(a,b)| vec![Value::from(a),Value::from(b)]).collect::<Vec<_>>());
        assert_eq!(heap.list_items(source)?, values);
        heap.set_attr(state, "fail", Value::Bool(true))?;
        let failure = heap.clone().call(sorted(heap), call(vec![Value::Object(source)], Vec::new())).err().unwrap();
        assert!(matches!(failure, RuntimeError::Raised(handle) if handle==error));
        heap.clear_exception(error)?;
        let mut facade = heap.clone();
        let method = facade.get_attribute(Value::Object(source), "sort")?;
        assert!(matches!(facade.call_value(method.get()?, CallArgs::default()), Err(RuntimeError::Unsupported(_))));
        assert_eq!(heap.list_items(source)?, values);
        let same_class = heap.list(vec![values[0].clone(),values[2].clone()])?;
        assert!(matches!(heap.clone().call(sorted(heap), call(vec![Value::Object(same_class)], Vec::new())), Err(RuntimeError::Unsupported(_))));
        let large = heap.list((0..64).map(|i| values[i%2].clone()).collect())?;
        assert!(matches!(heap.clone().call(sorted(heap), call(vec![Value::Object(large)], Vec::new())), Err(RuntimeError::Unsupported(_))));
        Ok(())
    }).unwrap();
}

#[test]
fn exact_tuple_keys_merge_field_families_and_preserve_stable_recursive_prefix_order() {
    let heap = Heap::new();
    heap.native_host_scope(|heap| {
        let function = sorted(heap);
        let a = exact_tuple(heap, vec![Value::from("a")])?;
        let a_tie = exact_tuple(heap, vec![Value::from("a")])?;
        let values = vec![
            exact_tuple(heap, vec![])?,
            exact_tuple(heap, vec![Value::from(1)])?,
            exact_tuple(heap, vec![Value::Float(1.0), exact_tuple(heap, vec![Value::from("b")])?])?,
            exact_tuple(heap, vec![Value::from(1), exact_tuple(heap, vec![Value::from("a"), Value::Bytes(Rc::from(&b"b"[..]))])?])?,
            exact_tuple(heap, vec![Value::from(1), a])?,
            exact_tuple(heap, vec![Value::Bool(false)])?,
            exact_tuple(heap, vec![Value::Float(0.0)])?,
            exact_tuple(heap, vec![Value::from(1), a_tie])?,
            exact_tuple(heap, vec![Value::Bool(true)])?,
        ];
        let source = heap.list(values.clone())?;
        // Independently observed on CPython 3.14.8. Equal tuple keys retain
        // the original boxed tuple identity in both directions.
        for (reverse, expected) in [
            (false, vec![0, 5, 6, 1, 8, 4, 7, 3, 2]),
            (true, vec![2, 3, 4, 7, 1, 8, 5, 6, 0]),
        ] {
            let result = heap.clone().call(function, call(vec![Value::Object(source)], vec![("reverse", Value::Bool(reverse))]))?;
            assert_eq!(heap.list_items(result.get()?.object().unwrap())?, expected.into_iter().map(|i| values[i].clone()).collect::<Vec<_>>());
            assert_eq!(heap.list_items(source)?, values);
        }
        // This is the unchanged locale.py algorithm's supported domain.
        let pairs = [("utf_8", "UTF-8"), ("ascii", "ISO8859-1"), ("437", "C"), ("88591", "ISO8859-1")];
        let values = pairs.into_iter().map(|(key, value)| exact_tuple(heap, vec![Value::from(key), Value::from(value)])).collect::<RuntimeResult<Vec<_>>>()?;
        let source = heap.list(values.clone())?;
        let result = heap.clone().call(function, call(vec![Value::Object(source)], vec![]))?;
        assert_eq!(heap.list_items(result.get()?.object().unwrap())?, [2, 3, 1, 0].into_iter().map(|i| values[i].clone()).collect::<Vec<_>>());
        Ok(())
    }).unwrap();
}

#[test]
fn tuple_key_callbacks_are_once_per_item_and_all_fields_survive_callback_collection() {
    let heap = Heap::new();
    heap.native_host_scope(|heap| {
        let state = heap.module("tuple_sort_keys")?;
        let log = heap.list(vec![])?;
        heap.set_attr(state, "log", Value::Object(log))?;
        let key = heap.function(NativeFunction {
            code: key,
            environment: Some(state),
            metadata: FunctionMetadata { signature: Signature { varargs: Some("args".into()), ..Default::default() }, ..Default::default() },
        })?;
        let mut values = Vec::new();
        for (name, number, suffix) in [("first", 1, "b"), ("second", 0, "z"), ("third", 1, "a")] {
            let value = heap.module(name)?;
            heap.set_attr(value, "name", Value::from(name))?;
            heap.set_attr(value, "score", exact_tuple(heap, vec![Value::from(number), Value::from(suffix)])?)?;
            values.push(Value::Object(value));
        }
        let source = heap.list(values.clone())?;
        let result = heap.clone().call(sorted(heap), call(vec![Value::Object(source)], vec![("key", Value::Object(key))]))?;
        assert_eq!(heap.list_items(log)?, ["first", "second", "third"].into_iter().map(Value::from).collect::<Vec<_>>());
        assert_eq!(heap.list_items(result.get()?.object().unwrap())?, [1, 2, 0].into_iter().map(|i| values[i].clone()).collect::<Vec<_>>());
        Ok(())
    }).unwrap();
}

#[test]
fn tuple_keys_reject_custom_layouts_incompatible_shared_fields_nan_and_excessive_depth() {
    let heap = Heap::new();
    heap.native_host_scope(|heap| {
        let function = sorted(heap);
        let subclass = heap.type_object(TypeMetadata {name:"CustomTuple".into(),module:"fixture".into(),bases:vec![heap.builtin_type(BuiltinType::Tuple)?]})?;
        let custom = Value::Object(heap.tuple_subtype(subclass, vec![Value::from(1)])?);
        let mut too_deep = Value::from(0);
        for _ in 0..33 {too_deep = exact_tuple(heap, vec![too_deep])?;}
        for values in [
            vec![custom.clone(), custom],
            vec![exact_tuple(heap, vec![Value::from(1)])?, exact_tuple(heap, vec![Value::from("a")])?],
            vec![exact_tuple(heap, vec![exact_tuple(heap, vec![])?, Value::from(0)])?, exact_tuple(heap, vec![Value::from(1)])?],
            vec![exact_tuple(heap, vec![Value::Float(f64::NAN)])?, exact_tuple(heap, vec![Value::Float(0.0)])?],
            vec![too_deep.clone(), too_deep],
        ] {
            let source = heap.list(values)?;
            assert!(matches!(heap.clone().call(function, call(vec![Value::Object(source)], vec![])), Err(RuntimeError::Unsupported(_))));
        }
        Ok(())
    }).unwrap();
}

fn call_list_method(
    heap: &mut Heap,
    list: ObjectHandle,
    name: &str,
    arguments: CallArgs,
) -> RuntimeResult<Value> {
    let method = heap.get_attribute(Value::Object(list), name)?;
    heap.call_value(method.get()?, arguments)?.get()
}

#[test]
fn list_sort_descriptor_keeps_reverse_tuple_ties_stable_on_a_subtype() {
    let heap = Heap::new();
    heap.native_host_scope(|heap| {
        let mut heap = heap.clone();
        let class = heap.type_object(TypeMetadata {
            name: "OrderedItems".into(),
            module: "test".into(),
            bases: vec![heap.builtin_type(BuiltinType::List)?],
        })?;
        let values = [(1, "a"), (2, "b"), (2, "a"), (2, "b")]
            .into_iter()
            .map(|(number, text)| exact_tuple(&heap, vec![Value::from(number), Value::from(text)]))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let list = heap.list_subtype(class, values.clone())?;
        let result = call_list_method(
            &mut heap,
            list,
            "sort",
            call(vec![], vec![("reverse", Value::Bool(true))]),
        )?;
        assert_eq!(result, Value::None);
        assert_eq!(heap.list_native_class(list)?, Some(class));
        assert_eq!(
            heap.list_items(list)?,
            [1, 3, 2, 0]
                .into_iter()
                .map(|index| values[index].clone())
                .collect::<Vec<_>>(),
        );
        Ok(())
    })
    .unwrap();
}

fn mutating_sort_key(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    let state = heap.tuple_items(environment.unwrap())?;
    let list = state[0].object().unwrap();
    assert!(heap.list_items(list)?.is_empty());
    heap.collect()?;
    call_list_method(heap, list, "append", call(vec![Value::from(100)], vec![]))?;
    call_list_method(heap, list, "clear", CallArgs::default())?;
    if let Some(error) = state[1].object() {
        return Err(heap.raise(error)?);
    }
    Ok(arguments.varargs[0].clone())
}

#[test]
fn list_sort_detects_transient_mutation_and_restores_original_on_key_error() {
    let heap = Heap::new();
    heap.native_host_scope(|heap| {
        let mut heap = heap.clone();
        let original = [3, 1, 2]
            .into_iter()
            .map(|number| exact_tuple(&heap, vec![Value::from(number)]))
            .collect::<RuntimeResult<Vec<_>>>()?;
        let list = heap.list(original.clone())?;
        let failure = heap.builtin_exception(
            BuiltinType::TypeError,
            vec![Value::from("key failed after changing the list")],
            None,
        )?;
        for error in [Value::None, Value::Object(failure)] {
            heap.list_replace(list, original.clone())?;
            let state = heap.tuple(vec![Value::Object(list), error.clone()])?;
            let key = heap.function(NativeFunction {
                code: mutating_sort_key,
                environment: Some(state),
                metadata: FunctionMetadata {
                    signature: Signature {
                        varargs: Some("args".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })?;
            let result = call_list_method(
                &mut heap,
                list,
                "sort",
                call(vec![], vec![("key", Value::Object(key))]),
            );
            if error == Value::None {
                assert_eq!(
                    result,
                    Err(RuntimeError::ValueError("list modified during sort".into())),
                );
                assert_eq!(
                    heap.list_items(list)?,
                    [1, 2, 0]
                        .into_iter()
                        .map(|index| original[index].clone())
                        .collect::<Vec<_>>(),
                );
            } else {
                assert_eq!(result, Err(RuntimeError::Raised(failure)));
                assert_eq!(heap.list_items(list)?, original);
            }
        }
        Ok(())
    })
    .unwrap();
}
