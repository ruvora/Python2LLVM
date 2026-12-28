use pyrustc_web_compat_runtime::*;
fn h(root: &RootGuard) -> ObjectHandle {
    root.get().unwrap().object().unwrap()
}
fn root(heap: &Heap, h: ObjectHandle) -> RootGuard {
    heap.root(Value::Object(h)).unwrap()
}
fn val(heap: &Heap, it: ObjectHandle) -> Value {
    heap.itertools_next(it).unwrap().get().unwrap()
}
fn stopped(heap: &Heap, it: ObjectHandle) {
    let error = heap.itertools_next(it).err().unwrap();
    assert!(
        heap.error_matches(&error, BuiltinType::StopIteration)
            .unwrap()
    );
    if let RuntimeError::Raised(e) = error {
        heap.clear_exception(e).unwrap();
    }
}
fn args(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn function(heap: &Heap, code: NativeCode, env: Option<ObjectHandle>) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment: env,
        metadata: FunctionMetadata {
            signature: Signature {
                parameters: vec![Parameter::required("self", ParameterKind::PositionalOnly)],
                ..Default::default()
            },
            ..Default::default()
        },
    })
    .unwrap()
}
fn class(heap: &Heap, name: &str) -> ObjectHandle {
    let c = heap
        .type_object(TypeMetadata {
            name: name.into(),
            module: "fixture".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object).unwrap()],
        })
        .unwrap();
    heap.set_metaclass(c, Some(heap.builtin_type(BuiltinType::Type).unwrap()))
        .unwrap();
    c
}
fn self_iter(_: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    Ok(call.get("self").unwrap().clone())
}
fn stop(heap: &Heap) -> RuntimeResult<Value> {
    let e = heap.builtin_exception(BuiltinType::StopIteration, vec![], None)?;
    Err(heap.raise(e)?)
}

fn zip_list_value(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let receiver = call.get("self").unwrap().object().unwrap();
    if heap.get_attr(receiver, "started")?.is_some() {
        return stop(heap);
    }
    heap.set_attr(receiver, "started", Value::Bool(true))?;
    Ok(Value::Object(heap.list(vec![Value::from(4)])?))
}

fn zip_collecting_next(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let receiver = call.get("self").unwrap().object().unwrap();
    let stage = heap.get_attr(receiver, "stage")?;
    if stage == Some(Value::from(2)) {
        return stop(heap);
    }
    let step = if stage.is_none() { 1 } else { 2 };
    heap.set_attr(receiver, "stage", Value::from(step))?;
    heap.collect()?;
    Ok(Value::from(step))
}

#[test]
fn zip_longest_traces_partial_rows_and_shared_fill_during_user_iteration() {
    let mut heap = Heap::new();
    let left = class(&heap, "Left");
    let _left_class = root(&heap, left);
    let right = class(&heap, "Right");
    let _right_class = root(&heap, right);
    for (class, next) in [(left, zip_list_value as NativeCode), (right, zip_collecting_next)] {
        heap.set_attr(class, "__iter__", Value::Object(function(&heap, self_iter, None))).unwrap();
        heap.set_attr(class, "__next__", Value::Object(function(&heap, next, None))).unwrap();
    }
    let left = root(&heap, heap.instance(left).unwrap());
    let right = root(&heap, heap.instance(right).unwrap());
    let fill = heap.list(vec![Value::from("fill")]).unwrap();
    let fill_root = root(&heap, fill);
    let module = heap.import_module("itertools").unwrap();
    let zip = heap.get_attribute(module.get().unwrap(), "zip_longest").unwrap();
    let mut call = args(vec![left.get().unwrap(), right.get().unwrap()]);
    call.keyword("fillvalue", Value::Object(fill));
    let zip = heap.call_value(zip.get().unwrap(), call).unwrap();
    drop(fill_root);
    let first = heap.itertools_next(h(&zip)).unwrap();
    let first = heap.tuple_items(h(&first)).unwrap();
    assert_eq!(heap.list_items(first[0].object().unwrap()).unwrap(), [Value::from(4)]);
    assert_eq!(first[1], Value::from(1));
    let second = heap.itertools_next(h(&zip)).unwrap();
    assert_eq!(heap.tuple_items(h(&second)).unwrap(), [Value::Object(fill), Value::from(2)]);
    stopped(&heap, h(&zip));
}

#[test]
fn permutations_constructor_snapshots_and_traces_values_in_positional_order() {
    let mut heap = Heap::new();
    let fixtures = class(&heap, "Fixture");
    let _fixtures = root(&heap, fixtures);
    let item = heap.instance(fixtures).unwrap();
    let owned_item = root(&heap, item);
    let a = Value::Object(item);
    let b = Value::from("b");
    let items = heap.list(vec![a.clone(), b.clone(), a.clone()]).unwrap();
    let original = root(&heap, items);
    let module = heap.import_module("itertools").unwrap();
    let constructor = heap.get_attribute(module.get().unwrap(), "permutations").unwrap();
    let mut call = CallArgs::default();
    call.keyword("iterable", original.get().unwrap());
    call.keyword("r", Value::from(2));
    let iter = heap.call_value(constructor.get().unwrap(), call).unwrap();
    assert_eq!(heap.type_of(&iter.get().unwrap()).unwrap(), h(&constructor));
    assert_eq!(get_iterator(&heap, iter.get().unwrap()).unwrap().get().unwrap(), iter.get().unwrap());

    heap.list_replace(items, vec![Value::from("changed")]).unwrap();
    drop(original);
    drop(owned_item);
    heap.collect().unwrap();
    assert_eq!(heap.kind(item).unwrap(), ObjectKind::Instance);
    for expected in [
        [a.clone(), b.clone()],
        [a.clone(), a.clone()],
        [b.clone(), a.clone()],
        [b.clone(), a.clone()],
        [a.clone(), a.clone()],
        [a, b],
    ] {
        let result = heap.itertools_next(h(&iter)).unwrap();
        assert_eq!(heap.tuple_items(h(&result)).unwrap(), expected);
    }
    stopped(&heap, h(&iter));
    stopped(&heap, h(&iter));
}

#[test]
fn permutations_consumes_before_r_checks_and_handles_empty_and_large_lengths() {
    let heap = Heap::new();
    let iterable = class(&heap, "Input");
    let _iterable = root(&heap, iterable);
    heap.set_attr(iterable, "__iter__", Value::Object(function(&heap, self_iter, None))).unwrap();
    heap.set_attr(iterable, "__next__", Value::Object(function(&heap, active_next, None))).unwrap();
    let source = heap.instance(iterable).unwrap();
    let source = root(&heap, source);
    let index = class(&heap, "Index");
    let _index = root(&heap, index);
    heap.set_attr(index, "__index__", Value::Object(function(&heap, active_next, None))).unwrap();
    let index = heap.instance(index).unwrap();
    let index = root(&heap, index);

    assert_eq!(
        heap.itertools_permutations(source.get().unwrap(), index.get().unwrap()).unwrap_err(),
        RuntimeError::TypeError("Expected int as r".into()),
    );
    assert_eq!(heap.get_attr(h(&source), "used").unwrap(), Some(Value::Bool(true)));
    assert_eq!(heap.get_attr(h(&index), "used").unwrap(), None);

    for (input, r) in [("", Value::None), ("abc", Value::Bool(false))] {
        let iter = root(&heap, heap.itertools_permutations(Value::from(input), r).unwrap());
        let empty = heap.itertools_next(h(&iter)).unwrap();
        assert!(heap.tuple_items(h(&empty)).unwrap().is_empty());
        stopped(&heap, h(&iter));
    }
    let iter = root(&heap, heap.itertools_permutations(Value::from("abc"), Value::from(4)).unwrap());
    stopped(&heap, h(&iter));
    let too_large = Value::from(isize::MAX as i64);
    let error = heap.itertools_permutations(Value::from("abc"), too_large).unwrap_err();
    assert!(heap.error_matches(&error, BuiltinType::MemoryError).unwrap());
    if let RuntimeError::Raised(exception) = error {
        heap.clear_exception(exception).unwrap();
    }
    assert!(matches!(
        heap.itertools_permutations(Value::from("abc"), Value::from(-1)),
        Err(RuntimeError::ValueError(_)),
    ));
    let huge = Value::Int("1267650600228229401496703205376".parse().unwrap());
    assert!(matches!(
        heap.itertools_permutations(Value::from("abc"), huge),
        Err(RuntimeError::OverflowError(_)),
    ));
}

#[test]
fn product_repeats_snapshots_and_advances_rightmost_pool_first() {
    let mut heap = Heap::new();
    let fixture = class(&heap, "Entry");
    let _fixture = root(&heap, fixture);
    let entry = heap.instance(fixture).unwrap();
    let entry_root = root(&heap, entry);
    let left = [Value::Object(entry), Value::from(2)];
    let right = [Value::from("x"), Value::from("y")];
    let source = heap.list(left.to_vec()).unwrap();
    let source_root = root(&heap, source);
    let module = heap.import_module("itertools").unwrap();
    let constructor = heap.get_attribute(module.get().unwrap(), "product").unwrap();
    let mut call = args(vec![source_root.get().unwrap(), Value::from("xy")]);
    call.keyword("repeat", Value::from(2));
    let product = heap.call_value(constructor.get().unwrap(), call).unwrap();
    assert_eq!(heap.type_of(&product.get().unwrap()).unwrap(), h(&constructor));
    heap.list_replace(source, vec![]).unwrap();
    drop(source_root);
    drop(entry_root);
    heap.collect().unwrap();
    assert_eq!(heap.kind(entry).unwrap(), ObjectKind::Instance);

    for first in &left {
        for second in &right {
            for third in &left {
                for fourth in &right {
                    let result = heap.itertools_next(h(&product)).unwrap();
                    assert_eq!(
                        heap.tuple_items(h(&result)).unwrap(),
                        [first.clone(), second.clone(), third.clone(), fourth.clone()],
                    );
                }
            }
        }
    }
    stopped(&heap, h(&product));
    stopped(&heap, h(&product));
}

fn tracked_pool_iter(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let source = call.get("self").unwrap().object().unwrap();
    let log = heap.get_attr(source, "log")?.unwrap().object().unwrap();
    heap.list_append(log, heap.get_attr(source, "label")?.unwrap())?;
    get_iterator(heap, heap.get_attr(source, "items")?.unwrap())?.get()
}

fn tracked_product_repeat(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let source = call.get("self").unwrap().object().unwrap();
    let log = heap.get_attr(source, "log")?.unwrap().object().unwrap();
    heap.list_append(log, Value::from("repeat"))?;
    Ok(Value::from(2))
}

#[test]
fn product_validates_repeat_before_reading_each_original_pool_once() {
    let heap = Heap::new();
    let log = heap.list(vec![]).unwrap();
    let _log = root(&heap, log);
    let pool_class = class(&heap, "TrackedPool");
    let _pool_class = root(&heap, pool_class);
    heap.set_attr(pool_class, "__iter__", Value::Object(function(&heap, tracked_pool_iter, None))).unwrap();
    let repeat_class = class(&heap, "TrackedRepeat");
    let _repeat_class = root(&heap, repeat_class);
    heap.set_attr(repeat_class, "__index__", Value::Object(function(&heap, tracked_product_repeat, None))).unwrap();
    let repeat = heap.instance(repeat_class).unwrap();
    let repeat = root(&heap, repeat);
    heap.set_attr(h(&repeat), "log", Value::Object(log)).unwrap();

    let mut pools = Vec::new();
    for (label, items) in [("first", ""), ("second", "abc")] {
        let pool = heap.instance(pool_class).unwrap();
        let guard = root(&heap, pool);
        heap.set_attr(pool, "log", Value::Object(log)).unwrap();
        heap.set_attr(pool, "label", Value::from(label)).unwrap();
        heap.set_attr(pool, "items", Value::from(items)).unwrap();
        pools.push(guard);
    }
    let pools = || pools.iter().map(|pool| pool.get().unwrap()).collect::<Vec<_>>();

    let zero = root(&heap, heap.itertools_product(pools(), Value::from(0)).unwrap());
    let no_inputs = root(&heap, heap.itertools_product(vec![], Value::from(isize::MAX as i64)).unwrap());
    for iter in [zero, no_inputs] {
        let result = heap.itertools_next(h(&iter)).unwrap();
        assert!(heap.tuple_items(h(&result)).unwrap().is_empty());
        stopped(&heap, h(&iter));
    }
    assert!(matches!(
        heap.itertools_product(pools(), Value::from(isize::MAX as i64)),
        Err(RuntimeError::OverflowError(message)) if message == "repeat argument too large",
    ));
    assert!(matches!(
        heap.itertools_product(pools(), Value::from(-1)),
        Err(RuntimeError::ValueError(message)) if message == "repeat argument cannot be negative",
    ));
    assert!(heap.list_items(log).unwrap().is_empty());

    let empty = root(&heap, heap.itertools_product(pools(), repeat.get().unwrap()).unwrap());
    assert_eq!(
        heap.list_items(log).unwrap(),
        [Value::from("repeat"), Value::from("first"), Value::from("second")],
    );
    stopped(&heap, h(&empty));
    assert_eq!(heap.list_items(log).unwrap().len(), 3);
}

#[test]
fn accumulate_accepts_keyword_initial_and_advances_the_source_only_on_demand() {
    let mut heap = Heap::new();
    let source_class = class(&heap, "Source");
    let _source_class = root(&heap, source_class);
    heap.set_attr(source_class, "__iter__", Value::Object(function(&heap, self_iter, None)))
        .unwrap();
    heap.set_attr(source_class, "__next__", Value::Object(function(&heap, active_next, None)))
        .unwrap();
    let source = root(&heap, heap.instance(source_class).unwrap());
    let module = heap.import_module("itertools").unwrap();
    let constructor = heap.get_attribute(module.get().unwrap(), "accumulate").unwrap();
    let mut call = CallArgs::default();
    call.keyword("iterable", source.get().unwrap());
    call.keyword("initial", Value::from(10));
    let iter = heap.call_value(constructor.get().unwrap(), call).unwrap();
    assert_eq!(heap.type_of(&iter.get().unwrap()).unwrap(), h(&constructor));
    assert_eq!(heap.get_attr(h(&source), "used").unwrap(), None);
    assert_eq!(val(&heap, h(&iter)), Value::from(10));
    assert_eq!(heap.get_attr(h(&source), "used").unwrap(), None);
    assert_eq!(val(&heap, h(&iter)), Value::from(27));
    stopped(&heap, h(&iter));

    let text = root(&heap, heap.itertools_accumulate(Value::from("abc"), Value::None, Value::None).unwrap());
    for expected in ["a", "ab", "abc"] {
        assert_eq!(val(&heap, h(&text)), Value::from(expected));
    }
    stopped(&heap, h(&text));
    assert!(matches!(
        heap.call_value(constructor.get().unwrap(), args(vec![Value::from("ab"), Value::None, Value::from(1)])),
        Err(RuntimeError::TypeError(message)) if message == "accumulate() takes at most 2 positional arguments (3 given)",
    ));
}

fn tracked_accumulate_reducer(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let environment = environment.unwrap();
    let mut values = call.varargs.into_iter();
    let total = values.next().unwrap();
    let item = values.next().unwrap();
    heap.collect()?;
    if item == Value::from(2) {
        if let Some(error) = heap.dict_get(environment, &Value::from("error"))? {
            return Err(heap.raise(error.object().unwrap())?);
        }
        let iterator = heap.dict_get(environment, &Value::from("iterator"))?.unwrap();
        let nested = heap.itertools_next(iterator.object().unwrap())?;
        return binary_operation(heap, nested.get()?, Value::from(10), BinaryOperator::Multiply);
    }
    let total = if total == Value::None { Value::from(0) } else { total };
    binary_operation(heap, total, item, BinaryOperator::Add)
}

#[test]
fn accumulate_preserves_real_none_totals_and_callback_errors_and_allows_reentry() {
    let heap = Heap::new();
    let environment = root(&heap, heap.dict().unwrap());
    let error = heap.builtin_exception(
        BuiltinType::ValueError,
        vec![Value::from("consumer failure")],
        None,
    ).unwrap();
    heap.dict_set(h(&environment), Value::from("error"), Value::Object(error)).unwrap();
    let function = heap.function(NativeFunction {
        code: tracked_accumulate_reducer,
        environment: Some(h(&environment)),
        metadata: FunctionMetadata {
            signature: Signature { varargs: Some("args".into()), ..Default::default() },
            ..Default::default()
        },
    }).unwrap();
    let function = root(&heap, function);
    let values = heap.tuple(vec![Value::None, Value::from(2), Value::from(3), Value::from(4)]).unwrap();
    let failed = root(&heap, heap.itertools_accumulate(Value::Object(values), function.get().unwrap(), Value::None).unwrap());
    assert_eq!(val(&heap, h(&failed)), Value::None);
    assert_eq!(heap.itertools_next(h(&failed)).err().unwrap(), RuntimeError::Raised(error));
    heap.clear_exception(error).unwrap();
    assert_eq!(val(&heap, h(&failed)), Value::from(3));
    assert_eq!(val(&heap, h(&failed)), Value::from(7));
    stopped(&heap, h(&failed));

    heap.dict_remove(h(&environment), &Value::from("error")).unwrap();
    let values = heap.tuple((1_i64..=4).map(Value::from).collect()).unwrap();
    let reentrant = root(&heap, heap.itertools_accumulate(Value::Object(values), function.get().unwrap(), Value::None).unwrap());
    heap.dict_set(h(&environment), Value::from("iterator"), reentrant.get().unwrap()).unwrap();
    for expected in [1_i64, 40, 44] {
        assert_eq!(val(&heap, h(&reentrant)), Value::from(expected));
    }
    stopped(&heap, h(&reentrant));
}

#[test]
fn integer_and_float_count_repeat_alias_and_finite_state_match_python() {
    let heap = Heap::new();
    let counter = heap
        .itertools_count(Value::Bool(true), Value::from(1))
        .unwrap();
    let _counter = root(&heap, counter);
    assert!(matches!(val(&heap, counter), Value::Int(_)));
    assert_eq!(val(&heap, counter), Value::from(2));
    let slow = heap
        .itertools_count(Value::Bool(true), Value::from(2))
        .unwrap();
    let _slow = root(&heap, slow);
    assert_eq!(val(&heap, slow), Value::Bool(true));
    assert_eq!(val(&heap, slow), Value::from(3));
    let big = Value::Int("99999999999999999999999999999999".parse().unwrap());
    let c = heap.itertools_count(big.clone(), Value::from(2)).unwrap();
    let _c = root(&heap, c);
    assert_eq!(val(&heap, c), big);
    let float = heap
        .itertools_count(Value::Float(1.25), Value::Float(0.5))
        .unwrap();
    let _float = root(&heap, float);
    assert_eq!(val(&heap, float), Value::Float(1.25));
    assert_eq!(val(&heap, float), Value::Float(1.75));
    assert!(matches!(
        heap.itertools_count(Value::from("x"), Value::from(1)),
        Err(RuntimeError::TypeError(_))
    ));
    let object = heap.list(vec![]).unwrap();
    let repeat = heap
        .itertools_repeat(Value::Object(object), Some(Value::from(2)))
        .unwrap();
    let _repeat = root(&heap, repeat);
    heap.list_append(object, Value::from(3)).unwrap();
    assert_eq!(val(&heap, repeat), Value::Object(object));
    assert_eq!(val(&heap, repeat), Value::Object(object));
    stopped(&heap, repeat);
    heap.collect().unwrap();
    assert_eq!(heap.list_items(object).unwrap(), vec![Value::from(3)]);
}
#[test]
fn islice_consumes_skipped_positions_and_preserves_exact_step_boundaries() {
    let heap = Heap::new();
    let counter = heap
        .itertools_count(Value::from(0), Value::from(1))
        .unwrap();
    let _counter = root(&heap, counter);
    let slice = heap
        .itertools_islice(
            Value::Object(counter),
            Value::from(3),
            Value::from(8),
            Value::from(2),
        )
        .unwrap();
    let _slice = root(&heap, slice);
    assert_eq!(
        [val(&heap, slice), val(&heap, slice), val(&heap, slice)],
        [Value::from(3), Value::from(5), Value::from(7)]
    );
    stopped(&heap, slice);
    assert_eq!(val(&heap, counter), Value::from(8));
    let slice = heap
        .itertools_islice(
            Value::Object(counter),
            Value::from(5),
            Value::from(2),
            Value::None,
        )
        .unwrap();
    let _slice = root(&heap, slice);
    stopped(&heap, slice);
    assert_eq!(val(&heap, counter), Value::from(14));
    assert!(matches!(
        heap.itertools_islice(
            Value::Object(counter),
            Value::None,
            Value::from(-1),
            Value::None
        ),
        Err(RuntimeError::ValueError(_))
    ));
}

fn active_next(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let this = call.get("self").unwrap().object().unwrap();
    if heap.get_attr(this, "used")?.is_none() {
        heap.set_attr(this, "used", Value::Bool(true))?;
        Ok(Value::from(17))
    } else {
        stop(heap)
    }
}
fn outer_next(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let phase = heap
        .dict_get(env, &Value::from("phase"))?
        .unwrap_or(Value::from(0));
    if phase == Value::from(0) {
        heap.dict_set(env, Value::from("phase"), Value::from(1))?;
        let class = heap
            .dict_get(env, &Value::from("active_class"))?
            .unwrap()
            .object()
            .unwrap();
        let active = heap.instance(class)?;
        let weak = heap.weak_reference(active)?;
        heap.dict_set(env, Value::from("weak"), weak.get()?)?;
        return Ok(Value::Object(active));
    }
    if phase == Value::from(1) {
        heap.collect()?;
        let weak = heap
            .dict_get(env, &Value::from("weak"))?
            .unwrap()
            .object()
            .unwrap();
        assert_eq!(
            heap.weak_reference_target(weak)?.get()?,
            Value::None,
            "exhausted active iterator must be released before another outer callback runs"
        );
        heap.dict_set(env, Value::from("released"), Value::Bool(true))?;
        heap.dict_set(env, Value::from("phase"), Value::from(2))?;
        return Ok(Value::Object(heap.tuple(vec![Value::from(23)])?));
    }
    stop(heap)
}
#[test]
fn chain_releases_exhausted_active_before_outer_callback_gc_and_retains_lazy_inputs() {
    let heap = Heap::new();
    let active = class(&heap, "Active");
    let _active = root(&heap, active);
    heap.set_attr(
        active,
        "__iter__",
        Value::Object(function(&heap, self_iter, None)),
    )
    .unwrap();
    heap.set_attr(
        active,
        "__next__",
        Value::Object(function(&heap, active_next, None)),
    )
    .unwrap();
    let env = heap.dict().unwrap();
    let _env = root(&heap, env);
    heap.dict_set(env, Value::from("active_class"), Value::Object(active))
        .unwrap();
    let outer = class(&heap, "Outer");
    let _outer = root(&heap, outer);
    heap.set_attr(
        outer,
        "__iter__",
        Value::Object(function(&heap, self_iter, None)),
    )
    .unwrap();
    heap.set_attr(
        outer,
        "__next__",
        Value::Object(function(&heap, outer_next, Some(env))),
    )
    .unwrap();
    let source = heap.instance(outer).unwrap();
    let chained = heap
        .itertools_chain_from_iterable(Value::Object(source))
        .unwrap();
    let chained = root(&heap, chained);
    assert_eq!(heap.dict_get(env, &Value::from("phase")).unwrap(), None);
    assert_eq!(val(&heap, h(&chained)), Value::from(17));
    assert_eq!(val(&heap, h(&chained)), Value::from(23));
    assert_eq!(
        heap.dict_get(env, &Value::from("released")).unwrap(),
        Some(Value::Bool(true))
    );
    stopped(&heap, h(&chained));
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(source),
        Err(RuntimeError::StaleHandle(_))
    ));
}
fn fault(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let this = call.get("self").unwrap().object().unwrap();
    let phase = heap.get_attr(this, "phase")?.unwrap_or(Value::from(0));
    if phase == Value::from(0) {
        heap.set_attr(this, "phase", Value::from(1))?;
        return Ok(Value::from(1));
    }
    if phase == Value::from(1) {
        heap.set_attr(this, "phase", Value::from(2))?;
        return Err(heap.raise(env.unwrap())?);
    }
    if phase == Value::from(2) {
        heap.set_attr(this, "phase", Value::from(3))?;
        return Ok(Value::from(2));
    }
    stop(heap)
}
fn faulty(heap: &Heap, error: ObjectHandle) -> ObjectHandle {
    let c = class(heap, "Fault");
    let _c = root(heap, c);
    heap.set_attr(
        c,
        "__iter__",
        Value::Object(function(heap, self_iter, None)),
    )
    .unwrap();
    heap.set_attr(
        c,
        "__next__",
        Value::Object(function(heap, fault, Some(error))),
    )
    .unwrap();
    heap.instance(c).unwrap()
}
#[test]
fn chain_inner_error_can_resume_but_islice_error_is_sticky_and_original_identity_survives() {
    let heap = Heap::new();
    let error = heap
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("fault")], None)
        .unwrap();
    let _error = root(&heap, error);
    let source = faulty(&heap, error);
    let chain = heap.itertools_chain(vec![Value::Object(source)]).unwrap();
    let _chain = root(&heap, chain);
    assert_eq!(val(&heap, chain), Value::from(1));
    assert_eq!(
        heap.itertools_next(chain).err().unwrap(),
        RuntimeError::Raised(error)
    );
    heap.clear_exception(error).unwrap();
    assert_eq!(val(&heap, chain), Value::from(2));
    stopped(&heap, chain);
    let source = faulty(&heap, error);
    let weak = heap.weak_reference(source).unwrap();
    let slice = heap
        .itertools_islice(
            Value::Object(source),
            Value::None,
            Value::from(3),
            Value::None,
        )
        .unwrap();
    let _slice = root(&heap, slice);
    assert_eq!(val(&heap, slice), Value::from(1));
    assert_eq!(
        heap.itertools_next(slice).err().unwrap(),
        RuntimeError::Raised(error)
    );
    heap.clear_exception(error).unwrap();
    stopped(&heap, slice);
    heap.collect().unwrap();
    assert_eq!(
        heap.weak_reference_target(h(&weak)).unwrap().get().unwrap(),
        Value::None
    );
}
#[test]
fn actual_native_types_bound_next_and_collected_repeat_cycles_are_real() {
    let mut heap = Heap::new();
    let module = heap.import_module("itertools").unwrap();
    let module = h(&module);
    let _module = root(&heap, module);
    let count = heap
        .get_attr(module, "count")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    let iterator = heap.call(count, args(vec![Value::from(1)])).unwrap();
    assert_eq!(heap.type_of(&iterator.get().unwrap()).unwrap(), count);
    let bound = heap
        .get_attribute(iterator.get().unwrap(), "__next__")
        .unwrap();
    assert_eq!(
        heap.call(h(&bound), CallArgs::default())
            .unwrap()
            .get()
            .unwrap(),
        Value::from(1)
    );
    assert_eq!(
        heap.call(h(&bound), CallArgs::default())
            .unwrap()
            .get()
            .unwrap(),
        Value::from(2)
    );
    let values = heap.list(vec![]).unwrap();
    let repeat = heap.itertools_repeat(Value::Object(values), None).unwrap();
    heap.list_append(values, Value::Object(repeat)).unwrap();
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(repeat),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        heap.kind(values),
        Err(RuntimeError::StaleHandle(_))
    ));
}

fn number_index(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(0))
}
fn number_add(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let env = env.unwrap();
    let calls = heap
        .dict_get(env, &Value::from("calls"))?
        .unwrap_or(Value::from(0));
    heap.dict_set(
        env,
        Value::from("calls"),
        if calls == Value::from(0) {
            Value::from(1)
        } else {
            Value::from(2)
        },
    )?;
    heap.collect()?;
    if calls == Value::from(0) {
        return Err(heap.raise(
            heap.dict_get(env, &Value::from("error"))?
                .unwrap()
                .object()
                .unwrap(),
        )?);
    }
    let this = call.get("self").unwrap().object().unwrap();
    let next = heap.instance(heap.instance_class(this)?)?;
    heap.set_attr(next, "value", Value::from(1))?;
    Ok(Value::Object(next))
}
#[test]
fn custom_numeric_count_runs_real_add_lazily_and_failed_add_does_not_commit_state() {
    let heap = Heap::new();
    let error = heap
        .builtin_exception(
            BuiltinType::ValueError,
            vec![Value::from("add error")],
            None,
        )
        .unwrap();
    let _error = root(&heap, error);
    let env = heap.dict().unwrap();
    let _env = root(&heap, env);
    heap.dict_set(env, Value::from("error"), Value::Object(error))
        .unwrap();
    let numeric = class(&heap, "Number");
    let _numeric = root(&heap, numeric);
    heap.set_attr(
        numeric,
        "__index__",
        Value::Object(function(&heap, number_index, None)),
    )
    .unwrap();
    let add = heap
        .function(NativeFunction {
            code: number_add,
            environment: Some(env),
            metadata: FunctionMetadata {
                signature: Signature {
                    parameters: vec![
                        Parameter::required("self", ParameterKind::PositionalOnly),
                        Parameter::required("other", ParameterKind::PositionalOnly),
                    ],
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.set_attr(numeric, "__add__", Value::Object(add))
        .unwrap();
    let value = heap.instance(numeric).unwrap();
    let weak = heap.weak_reference(value).unwrap();
    let counter = heap
        .itertools_count(Value::Object(value), Value::from(1))
        .unwrap();
    let _counter = root(&heap, counter);
    assert_eq!(heap.dict_get(env, &Value::from("calls")).unwrap(), None);
    assert_eq!(
        heap.itertools_next(counter).err().unwrap(),
        RuntimeError::Raised(error)
    );
    heap.clear_exception(error).unwrap();
    let item = heap.itertools_next(counter).unwrap();
    assert_eq!(item.get().unwrap(), Value::Object(value));
    drop(item);
    heap.collect().unwrap();
    assert_eq!(
        heap.weak_reference_target(h(&weak)).unwrap().get().unwrap(),
        Value::None
    );
}
