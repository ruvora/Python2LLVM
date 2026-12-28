use pyrustc_web_compat_runtime::*;
use serde_json::json;

fn attr(heap: &Heap, object: ObjectHandle, name: &str) -> RuntimeResult<RootGuard> {
    heap.clone().get_attribute(Value::Object(object), name)
}
fn call(
    heap: &Heap,
    object: ObjectHandle,
    name: &str,
    values: Vec<Value>,
) -> RuntimeResult<RootGuard> {
    let method = attr(heap, object, name)?;
    heap.clone().call(
        method.get()?.object().unwrap(),
        CallArgs {
            arguments: values.into_iter().map(Argument::Positional).collect(),
        },
    )
}
fn group_pattern(heap: &Heap) -> RuntimeResult<(ObjectHandle, ObjectHandle, ObjectHandle)> {
    let names = heap.dict()?;
    heap.dict_set(names, Value::from("name"), Value::from(1i64))?;
    let indices = heap.tuple(vec![Value::None, Value::from("name")])?;
    let pattern = heap.regex_compile(
        Value::from("(?P<name>a)"),
        32,
        &[17, 0, 16, 97, 17, 1, 1],
        1,
        names,
        indices,
    )?;
    Ok((pattern, names, indices))
}

#[test]
fn original_compiler_instruction_plans_match_all_28636_cpython_reference_queries() {
    let corpus: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/sre-cpython314.json")).unwrap();
    let mut checked = 0;
    for entry in corpus["plans"].as_array().unwrap() {
        let code = entry["code"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_u64().unwrap() as u32)
            .collect::<Vec<_>>();
        let plan = RegexPlan::compile(
            &code,
            entry["flags"].as_u64().unwrap() as u32,
            entry["groups"].as_u64().unwrap() as usize,
        )
        .unwrap();
        for query in entry["queries"].as_array().unwrap() {
            let text = query["text"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n.as_u64().unwrap() as u32)
                .collect::<Vec<_>>();
            let mode = match query["mode"].as_str().unwrap() {
                "search" => RegexMode::Search,
                "match" => RegexMode::Match,
                "fullmatch" => RegexMode::FullMatch,
                _ => panic!(),
            };
            let found = plan
                .execute(
                    &text,
                    query["pos"].as_u64().unwrap() as usize,
                    query["endpos"].as_u64().unwrap() as usize,
                    mode,
                )
                .unwrap();
            let actual = found
                .map(|m| json!({"span":m.span,"marks":m.marks,"lastindex":m.lastindex}))
                .unwrap_or(serde_json::Value::Null);
            assert_eq!(
                actual, query["expected"],
                "oracle query {checked}: {code:?}, {query}"
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 28636);
}

#[test]
fn actual_pattern_match_storage_aliases_and_gc_keep_only_live_owners() {
    let heap = Heap::new();
    let (matched, weak, pattern, names, indices) = heap
        .native_host_scope(|heap| {
            let (pattern, names, indices) = group_pattern(heap)?;
            let weak = heap.weak_reference(pattern)?;
            let subject=Value::from("a");
            let matched = heap.regex_execute(
                pattern,
                subject.clone(),
                0,
                isize::MAX,
                RegexMode::FullMatch,
            )?;
            let Value::Unicode(original)=subject else{unreachable!()};
            let Value::Unicode(stored)=heap.regex_match_info(matched.get()?.object().unwrap())?.string else{unreachable!()};
            assert!(std::rc::Rc::ptr_eq(&original,&stored));
            Ok((matched, weak, pattern, names, indices))
        })
        .unwrap();
    let object = matched.get().unwrap().object().unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.kind(pattern).unwrap(), ObjectKind::RegexPattern);
    assert_eq!(heap.kind(object).unwrap(), ObjectKind::RegexMatch);
    assert_eq!(
        heap.type_of(&Value::Object(pattern)).unwrap(),
        heap.builtin_type(BuiltinType::RegexPattern).unwrap()
    );
    let regs = heap
        .native_host_scope(|heap| {
            heap.dict_set(names, Value::from("other"), Value::from(1i64))?;
            assert_eq!(
                call(heap, object, "group", vec![Value::from("other")])?.get()?,
                Value::from("a")
            );
            let proxy = attr(heap, pattern, "groupindex")?.get()?.object().unwrap();
            assert_eq!(heap.mapping_proxy_dictionary(proxy)?, names);
            let first = attr(heap, object, "regs")?;
            assert_eq!(first.get()?, attr(heap, object, "regs")?.get()?);
            assert_eq!(attr(heap, object, "re")?.get()?, Value::Object(pattern));
            Ok(first)
        })
        .unwrap();
    assert_eq!(heap.kind(indices).unwrap(), ObjectKind::Tuple);
    drop(matched);
    heap.collect().unwrap();
    for handle in [object, pattern, names, indices] {
        assert!(matches!(
            heap.kind(handle),
            Err(RuntimeError::StaleHandle(_))
        ));
    }
    assert_eq!(
        heap.weak_reference_target(weak.get().unwrap().object().unwrap())
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
    assert_eq!(
        heap.kind(regs.get().unwrap().object().unwrap()).unwrap(),
        ObjectKind::Tuple
    );
}

fn index_collect(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let environment = environment.unwrap();
    heap.collect()?;
    if let Some(Value::Object(exception)) = heap.get_attr(environment, "error")? {
        return Err(heap.raise(exception)?);
    }
    Ok(Value::from(0i64))
}
#[test]
fn position_and_group_index_callbacks_collect_safely_and_preserve_exception_identity() {
    let heap = Heap::new();
    let state = heap.module("test").unwrap();
    let _state = heap.root(Value::Object(state)).unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "Index".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let _class = heap.root(Value::Object(class)).unwrap();
    let function = heap
        .function(NativeFunction {
            code: index_collect,
            environment: Some(state),
            metadata: FunctionMetadata {
                name: "__index__".into(),
                qualname: "Index.__index__".into(),
                module: "test".into(),
                signature: Signature {
                    parameters: vec![Parameter::required("self", ParameterKind::PositionalOnly)],
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.set_attr(class, "__index__", Value::Object(function))
        .unwrap();
    let index = heap.instance(class).unwrap();
    let _index = heap.root(Value::Object(index)).unwrap();
    let (pattern, _, _) = group_pattern(&heap).unwrap();
    let _pattern = heap.root(Value::Object(pattern)).unwrap();
    let matched = call(
        &heap,
        pattern,
        "match",
        vec![Value::from("a"), Value::Object(index)],
    )
    .unwrap();
    let object = matched.get().unwrap().object().unwrap();
    assert_eq!(
        call(&heap, object, "group", vec![Value::Object(index)])
            .unwrap()
            .get()
            .unwrap(),
        Value::from("a")
    );
    let error = heap
        .builtin_exception(
            BuiltinType::ValueError,
            vec![Value::from("index body")],
            None,
        )
        .unwrap();
    heap.set_attr(state, "error", Value::Object(error)).unwrap();
    let failure = call(
        &heap,
        pattern,
        "match",
        vec![Value::from("a"), Value::Object(index)],
    )
    .err()
    .unwrap();
    assert!(matches!(failure,RuntimeError::Raised(actual)if actual==error));
    heap.clear_exception(error).unwrap();
}

#[test]
fn actual_sre_provider_and_unsupported_opcodes_do_not_masquerade_as_matches() {
    let mut heap = Heap::new();
    let module = heap.import_module("_sre").unwrap();
    let object = module.get().unwrap().object().unwrap();
    assert_eq!(
        attr(&heap, object, "MAGIC").unwrap().get().unwrap(),
        Value::from(20230612i64)
    );
    assert_eq!(
        heap.import_module("_sre").unwrap().get().unwrap(),
        module.get().unwrap()
    );
    for code in [&[11, 0, 1][..], &[27, 2, 1, 1][..]] {
        let names = heap.dict().unwrap();
        let indices = heap.tuple(vec![]).unwrap();
        assert!(matches!(
            heap.regex_compile(Value::None, 32, code, 1, names, indices),
            Err(RuntimeError::Unsupported(_))
        ));
    }
    let (pattern, _, _) = group_pattern(&heap).unwrap();
    let _pattern = heap.root(Value::Object(pattern)).unwrap();
    assert!(matches!(
        call(
            &heap,
            pattern,
            "sub",
            vec![Value::from("x"), Value::from("a")]
        ),
        Err(RuntimeError::Unsupported(_))
    ));
    let names = heap.dict().unwrap();
    let indices = heap.tuple(vec![]).unwrap();
    assert!(
        matches!(heap.regex_compile(Value::None,32,&[],0,names,indices),Err(RuntimeError::RuntimeError(ref message))if message=="invalid SRE code")
    );
}
