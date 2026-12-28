use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};

fn get(heap: &Heap, handle: ObjectHandle, name: &str) -> Value {
    heap.clone()
        .get_attribute(Value::Object(handle), name)
        .unwrap()
        .get()
        .unwrap()
}
fn args(values: impl IntoIterator<Item = Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn error(heap: &Heap, value: RuntimeError) -> Json {
    let (kind, message) = match value {
        RuntimeError::TypeError(message) => ("TypeError", message),
        RuntimeError::ValueError(message) => ("ValueError", message),
        RuntimeError::Raised(exception) => {
            let info = heap.exception_info(exception).unwrap();
            let name = heap.type_metadata(info.class.unwrap()).unwrap().name;
            let Value::Unicode(message) = &info.arguments[0] else {
                panic!()
            };
            let result = json!([name, message.as_ref()]);
            heap.clear_exception(exception).unwrap();
            return result;
        }
        other => panic!("unexpected {other:?}"),
    };
    json!([kind, message])
}
fn strings(heap: &Heap, template: ObjectHandle) -> Vec<String> {
    heap.tuple_items(get(heap, template, "strings").object().unwrap())
        .unwrap()
        .into_iter()
        .map(|value| match value {
            Value::Unicode(text) => text.to_string(),
            _ => panic!(),
        })
        .collect()
}
fn repr(heap: &Heap, value: Value) -> String {
    representation_value(heap, &value).unwrap()
}
fn iterated(heap: &Heap, handle: ObjectHandle) -> Vec<Value> {
    let iterator = get_iterator(heap, Value::Object(handle)).unwrap();
    let mut result = vec![];
    while let Some(value) = iterator_next(heap, &iterator.get().unwrap()).unwrap() {
        result.push(value.get().unwrap());
    }
    result
}

#[test]
fn constructor_merges_strings_preserves_padding_and_iteration_skips_only_empty_strings() {
    let heap = Heap::new();
    let interpolation = heap
        .interpolation(Value::from(12i64), "x", Some('r'), ">3")
        .unwrap();
    let template = heap
        .template(vec![
            Value::from("a"),
            Value::from("b"),
            Value::Object(interpolation),
            Value::Object(interpolation),
            Value::from("c"),
            Value::from("d"),
        ])
        .unwrap();
    assert_eq!(strings(&heap, template), vec!["ab", "", "cd"]);
    assert_eq!(
        iterated(&heap, template),
        vec![
            Value::from("ab"),
            Value::Object(interpolation),
            Value::Object(interpolation),
            Value::from("cd")
        ]
    );
    assert_eq!(
        repr(&heap, Value::Object(template)),
        "Template(strings=('ab', '', 'cd'), interpolations=(Interpolation(12, 'x', 'r', '>3'), Interpolation(12, 'x', 'r', '>3')))"
    );
    let empty = heap.template(vec![]).unwrap();
    assert_eq!(strings(&heap, empty), vec![""]);
    assert!(iterated(&heap, empty).is_empty());
    assert!(truthy(&heap, &Value::Object(empty)).unwrap());
    assert!(matches!(
        length(&heap, &Value::Object(empty)),
        Err(RuntimeError::TypeError(_))
    ));
    assert!(heap.template_literal(vec![], vec![]).is_err());
    assert!(
        heap.template_literal(vec!["".into(), "".into()], vec![empty])
            .is_err()
    );
}

#[test]
fn native_types_readonly_tuple_identity_values_freshness_and_finality_are_actual() {
    let mut heap = Heap::new();
    let list = heap.list(vec![Value::from(1i64)]).unwrap();
    let interpolation = heap
        .interpolation(Value::Object(list), " x ", None, "")
        .unwrap();
    let template = heap.template(vec![Value::Object(interpolation)]).unwrap();
    assert_eq!(heap.kind(template).unwrap(), ObjectKind::Template);
    assert_eq!(heap.kind(interpolation).unwrap(), ObjectKind::Interpolation);
    assert_eq!(
        heap.type_of(&Value::Object(template)).unwrap(),
        heap.builtin_type(BuiltinType::Template).unwrap()
    );
    assert_eq!(
        heap.type_metadata(heap.type_of(&Value::Object(template)).unwrap())
            .unwrap()
            .module,
        "string.templatelib"
    );
    assert_eq!(
        get(&heap, template, "strings"),
        get(&heap, template, "strings")
    );
    assert_eq!(
        get(&heap, template, "interpolations"),
        get(&heap, template, "interpolations")
    );
    let values = get(&heap, template, "values");
    assert_ne!(values, get(&heap, template, "values"));
    assert_eq!(
        heap.tuple_items(values.object().unwrap()).unwrap(),
        vec![Value::Object(list)]
    );
    for (handle, name) in [
        (template, "strings"),
        (template, "values"),
        (interpolation, "value"),
        (interpolation, "format_spec"),
    ] {
        let failure = heap
            .set_attribute(Value::Object(handle), name, Value::None)
            .unwrap_err();
        assert_eq!(
            error(&heap, failure),
            json!(["AttributeError", "readonly attribute"])
        );
    }
    let class = heap.builtin_type(BuiltinType::Template).unwrap();
    assert!(matches!(
        heap.instance(class),
        Err(RuntimeError::TypeError(_))
    ));
    assert!(matches!(
        heap.type_object(TypeMetadata {
            name: "Subclass".into(),
            module: "test".into(),
            bases: vec![class]
        }),
        Err(RuntimeError::TypeError(_))
    ));
    let namespace = heap.dict().unwrap();
    assert!(matches!(
        heap.type_new(
            "Subclass".into(),
            "test".into(),
            vec![class],
            namespace,
            None,
            vec![]
        ),
        Err(RuntimeError::TypeError(_))
    ));
}
#[cfg(test)]
fn callback(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let count = heap.get_attr(env, "count")?.unwrap();
    heap.set_attr(env, "count", add(heap, count, Value::from(1i64))?)?;
    heap.collect()?;
    Ok(Value::from("OBSERVED"))
}
#[test]
fn literal_creation_access_concat_and_iteration_never_convert_or_format_the_value() {
    let heap = Heap::new();
    let module = heap.module("fixture").unwrap();
    let root = heap.root(Value::Object(module)).unwrap();
    heap.set_attr(module, "count", Value::from(0i64)).unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "Observed".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    for name in ["__str__", "__repr__", "__format__"] {
        let function = heap
            .function(NativeFunction {
                code: callback,
                environment: Some(module),
                metadata: FunctionMetadata {
                    signature: Signature {
                        varargs: Some("values".into()),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            })
            .unwrap();
        heap.set_attr(class, name, Value::Object(function)).unwrap();
    }
    let object = heap.instance(class).unwrap();
    let interpolation = heap
        .interpolation(Value::Object(object), " observed ", Some('r'), "^10")
        .unwrap();
    let template = heap
        .template_literal(vec!["before".into(), "after".into()], vec![interpolation])
        .unwrap();
    let template_root = heap.root(Value::Object(template)).unwrap();
    let _values = get(&heap, template, "values");
    let _items = iterated(&heap, template);
    let joined = heap.template_concat(template, template).unwrap();
    let _joined = heap.root(Value::Object(joined)).unwrap();
    heap.collect().unwrap();
    assert_eq!(
        heap.get_attr(module, "count").unwrap(),
        Some(Value::from(0i64))
    );
    assert!(repr(&heap, Value::Object(interpolation)).contains("OBSERVED"));
    assert_eq!(
        heap.get_attr(module, "count").unwrap(),
        Some(Value::from(1i64))
    );
    assert_eq!(
        heap.interpolation_info(interpolation).unwrap().value,
        Value::Object(object)
    );
    drop(template_root);
    drop(root);
}

#[test]
fn gc_traces_template_tuples_interpolation_values_and_cycles_and_identity_keys_remain_distinct() {
    let heap = Heap::new();
    let empty = heap.template(vec![]).unwrap();
    let canonical = get(&heap, empty, "interpolations").object().unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.kind(canonical).unwrap(), ObjectKind::Tuple);
    let new_empty = heap.template(vec![]).unwrap();
    assert_eq!(get(&heap, new_empty, "values"), Value::Object(canonical));
    let list = heap.list(vec![]).unwrap();
    let interpolation = heap
        .interpolation(Value::Object(list), "a", None, "")
        .unwrap();
    let template = heap.template(vec![Value::Object(interpolation)]).unwrap();
    heap.list_append(list, Value::Object(template)).unwrap();
    let root = heap.root(Value::Object(template)).unwrap();
    heap.collect().unwrap();
    assert_eq!(
        repr(&heap, Value::Object(template)),
        "Template(strings=('', ''), interpolations=(Interpolation([Template(strings=('', ''), interpolations=(...))], 'a', None, ''),))"
    );
    let dict = heap.dict().unwrap();
    let dict_root = heap.root(Value::Object(dict)).unwrap();
    let other = heap.template(vec![Value::Object(interpolation)]).unwrap();
    heap.dict_set(dict, Value::Object(template), Value::from(1i64))
        .unwrap();
    heap.dict_set(dict, Value::Object(other), Value::from(2i64))
        .unwrap();
    heap.dict_set(dict, Value::Object(interpolation), Value::from(3i64))
        .unwrap();
    assert_eq!(heap.dict_items(dict).unwrap().len(), 3);
    assert_eq!(
        compare_values(
            &heap,
            Value::Object(template),
            Value::Object(other),
            Comparison::Equal
        )
        .unwrap(),
        Value::Bool(false)
    );
    drop(root);
    drop(dict_root);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(template),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(heap.kind(list), Err(RuntimeError::StaleHandle(_))));
}

#[test]
fn constructor_errors_and_metadata_match_pinned_cpython_observations() {
    let result = observations();
    assert_eq!(result["empty"]["strings"], json!([""]));
    assert_eq!(
        result["errors"]["template_int"],
        json!([
            "TypeError",
            "Template.__new__ *args need to be of type 'str' or 'Interpolation', got int"
        ])
    );
    assert_eq!(
        result["errors"]["expression_int"],
        json!([
            "TypeError",
            "Interpolation() argument 'expression' must be str, not int"
        ])
    );
    assert_eq!(
        result["errors"]["bad_conversion"],
        json!([
            "ValueError",
            "Interpolation() argument 'conversion' must be one of 's', 'a' or 'r'"
        ])
    );
    assert_eq!(result["identity"]["values_fresh"], true);
}

pub fn observations() -> Json {
    let mut heap = Heap::new();
    let interpolation = heap
        .interpolation(Value::from(12i64), "x", Some('r'), ">3")
        .unwrap();
    let template = heap
        .template(vec![
            Value::from("a"),
            Value::from("b"),
            Value::Object(interpolation),
            Value::Object(interpolation),
            Value::from("cd"),
        ])
        .unwrap();
    let empty = heap.template(vec![]).unwrap();
    let other_empty = heap.template(vec![]).unwrap();
    let joined = heap.template_concat(template, empty).unwrap();
    let tclass = heap.builtin_type(BuiltinType::Template).unwrap();
    let iclass = heap.builtin_type(BuiltinType::Interpolation).unwrap();
    let iterator = get_iterator(&heap, Value::Object(template)).unwrap();
    let iterator_class = heap.type_of(&iterator.get().unwrap()).unwrap();
    let values = get(&heap, template, "values");
    let other_values = get(&heap, template, "values");
    let mut errors = serde_json::Map::new();
    for (name, arguments, kind) in [
        ("template_int", args([Value::from(4i64)]), tclass),
        ("interpolation_missing", args([]), iclass),
        (
            "expression_int",
            args([Value::from(1i64), Value::from(2i64)]),
            iclass,
        ),
        (
            "expression_none",
            args([Value::from(1i64), Value::None]),
            iclass,
        ),
        (
            "conversion_int",
            args([Value::from(1i64), Value::from("x"), Value::from(2i64)]),
            iclass,
        ),
        (
            "bad_conversion",
            args([Value::from(1i64), Value::from("x"), Value::from("bad")]),
            iclass,
        ),
        (
            "format_int",
            args([
                Value::from(1i64),
                Value::from("x"),
                Value::None,
                Value::from(2i64),
            ]),
            iclass,
        ),
        (
            "too_many",
            args([
                Value::from(1i64),
                Value::from("x"),
                Value::None,
                Value::from(""),
                Value::from(9i64),
            ]),
            iclass,
        ),
    ] {
        let failure = heap.call(kind, arguments).err().unwrap();
        errors.insert(name.into(), error(&heap, failure));
    }
    let mut kw = CallArgs::default();
    kw.keyword("x", Value::from("a"));
    let failure = heap.call(tclass, kw).err().unwrap();
    errors.insert("template_keyword".into(), error(&heap, failure));
    let failure = heap
        .set_attribute(Value::Object(template), "strings", Value::None)
        .unwrap_err();
    errors.insert("readonly".into(), error(&heap, failure));
    let failure = heap
        .type_object(TypeMetadata {
            name: "Sub".into(),
            module: "test".into(),
            bases: vec![tclass],
        })
        .unwrap_err();
    errors.insert("subclass".into(), error(&heap, failure));
    let failure = length(&heap, &Value::Object(template)).unwrap_err();
    errors.insert("length".into(), error(&heap, failure));
    let failure = add(&heap, Value::Object(template), Value::from("x")).unwrap_err();
    errors.insert("concat_str".into(), error(&heap, failure));
    let failure = get_iterator(&heap, Value::Object(interpolation))
        .err()
        .unwrap();
    errors.insert("interpolation_iter".into(), error(&heap, failure));
    let failure = heap
        .call(iterator_class, CallArgs::default())
        .err()
        .unwrap();
    errors.insert("iterator_constructor".into(), error(&heap, failure));
    json!({
        "empty":{"strings":strings(&heap,empty),"iter":iterated(&heap,empty).len(),"truth":truthy(&heap,&Value::Object(empty)).unwrap()},
        "template":{"strings":strings(&heap,template),"repr":repr(&heap,Value::Object(template)),"iter":iterated(&heap,template).into_iter().map(|value|repr(&heap,value)).collect::<Vec<_>>()},
        "interpolation":{"value":12,"expression":repr(&heap,get(&heap,interpolation,"expression")),"conversion":repr(&heap,get(&heap,interpolation,"conversion")),"format_spec":repr(&heap,get(&heap,interpolation,"format_spec"))},
        "identity":{"strings_same":get(&heap,template,"strings")==get(&heap,template,"strings"),"interpolations_same":get(&heap,template,"interpolations")==get(&heap,template,"interpolations"),"values_fresh":values!=other_values,"empty_values_same":get(&heap,empty,"values")==get(&heap,empty,"values"),"empty_interpolations_shared":get(&heap,empty,"interpolations")==get(&heap,other_empty,"interpolations"),"empty_values_alias_interpolations":get(&heap,empty,"values")==get(&heap,empty,"interpolations"),"concat_new":joined!=template,"interpolation_alias":heap.tuple_items(get(&heap,joined,"interpolations").object().unwrap()).unwrap()[0]==Value::Object(interpolation)},
        "class":{"template_module":repr(&heap,get(&heap,tclass,"__module__")),"template_name":heap.type_metadata(tclass).unwrap().name,"interpolation_name":heap.type_metadata(iclass).unwrap().name,"iterator_name":heap.type_metadata(iterator_class).unwrap().name,"match_args":repr(&heap,get(&heap,iclass,"__match_args__"))},"errors":errors,
    })
}
