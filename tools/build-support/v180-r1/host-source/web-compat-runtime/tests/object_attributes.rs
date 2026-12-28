use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};

#[test]
fn canonical_object_equality_aliases_keep_identity_keys_and_native_float_repr() -> RuntimeResult<()> {
    let mut heap = Heap::new();
    let object = heap.builtin_type(BuiltinType::Object)?;
    let equality = heap.get_attr(object, "__eq__")?.unwrap();
    let hashing = heap.get_attr(object, "__hash__")?.unwrap();
    let class = heap.type_object(TypeMetadata { name:"Connection".into(),module:"test".into(),bases:vec![object] })?;
    let _class = heap.root(Value::Object(class))?;
    heap.set_attr(class, "__eq__", equality.clone())?;
    heap.set_attr(class, "__hash__", hashing)?;
    let left = Value::Object(heap.instance(class)?);
    let right = Value::Object(heap.instance(class)?);
    let _roots = [heap.root(left.clone())?,heap.root(right.clone())?];
    assert_eq!(compare_values(&heap,left.clone(),left.clone(),Comparison::Equal)?,Value::Bool(true));
    assert_eq!(compare_values(&heap,left.clone(),right.clone(),Comparison::Equal)?,Value::Bool(false));
    let mut arguments = CallArgs::default();
    arguments.positional(left.clone());
    arguments.positional(right.clone());
    assert_eq!(heap.call_value(equality,arguments)?.get()?,Value::NotImplemented);
    let dictionary = heap.dict()?;
    let _dictionary = heap.root(Value::Object(dictionary))?;
    heap.dict_set(dictionary,left.clone(),Value::from("left"))?;
    heap.dict_set(dictionary,right.clone(),Value::from("right"))?;
    heap.collect()?;
    assert_eq!(heap.dict_get(dictionary,&left)?,Some(Value::from("left")));
    assert_eq!(heap.dict_get(dictionary,&right)?,Some(Value::from("right")));
    let floats = heap.builtin_type(BuiltinType::Float)?;
    let representation = heap.get_attribute(Value::Object(floats),"__repr__")?;
    for (number,expected) in [(-0.0,"-0.0"),(f64::INFINITY,"inf"),(f64::NAN,"nan")] {
        let mut arguments = CallArgs::default();
        arguments.positional(Value::Float(number));
        assert_eq!(heap.call_value(representation.get()?,arguments)?.get()?,Value::from(expected));
    }
    let dictionary_class = heap.builtin_type(BuiltinType::Dict)?;
    let missing = heap.get_attribute(Value::Object(dictionary_class),"__eq__").err().unwrap();
    assert!(heap.error_matches(&missing,BuiltinType::AttributeError)?);
    Ok(())
}

fn function(heap: &Heap, env: ObjectHandle, code: NativeCode) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment: Some(env),
        metadata: FunctionMetadata {
            signature: Signature {
                varargs: Some("args".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })
    .unwrap()
}
fn log(heap: &Heap, env: ObjectHandle, value: String) -> RuntimeResult<()> {
    let trace = heap.get_attr(env, "trace")?.unwrap().object().unwrap();
    heap.list_append(trace, Value::from(value))?;
    heap.collect()?;
    Ok(())
}
fn name(call: &BoundCall) -> String {
    let Value::Unicode(name) = &call.varargs[1] else {
        panic!()
    };
    name.to_string()
}
fn get_hook(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let name = name(&call);
    log(heap, env.unwrap(), format!("get:{name}"))?;
    if name == "custom" {
        return Ok(Value::from(7));
    }
    heap.object_getattribute(call.varargs[0].clone(), &name)?
        .get()
}
fn fallback(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    log(heap, env.unwrap(), format!("fallback:{}", name(&call)))?;
    Ok(Value::from("fallback"))
}
fn set_hook(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let name = name(&call);
    log(heap, env.unwrap(), format!("set:{name}"))?;
    heap.object_setattr(call.varargs[0].clone(), &name, call.varargs[2].clone())?;
    Ok(Value::from(42))
}
fn del_hook(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let name = name(&call);
    log(heap, env.unwrap(), format!("del:{name}"))?;
    heap.object_delattr(call.varargs[0].clone(), &name)?;
    Ok(Value::from(42))
}
fn meta_get(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let name = name(&call);
    log(heap, env.unwrap(), format!("meta_get:{name}"))?;
    if name == "custom" {
        return Ok(Value::from(11));
    }
    heap.type_getattribute(call.varargs[0].clone(), &name)?
        .get()
}
fn meta_fallback(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    log(heap, env.unwrap(), format!("meta_fallback:{}", name(&call)))?;
    Ok(Value::from("meta fallback"))
}
fn meta_set(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let name = name(&call);
    log(heap, env.unwrap(), format!("meta_set:{name}"))?;
    heap.type_setattr(call.varargs[0].clone(), &name, call.varargs[2].clone())?;
    Ok(Value::None)
}
fn meta_del(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let name = name(&call);
    log(heap, env.unwrap(), format!("meta_del:{name}"))?;
    heap.type_delattr(call.varargs[0].clone(), &name)?;
    Ok(Value::None)
}
fn missing(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let error = heap.builtin_exception(
        BuiltinType::AttributeError,
        vec![Value::from("getter body")],
        None,
    )?;
    Err(heap.raise(error)?)
}
fn broken(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let error = heap.builtin_exception(
        BuiltinType::ValueError,
        vec![Value::from("getter body")],
        None,
    )?;
    Err(heap.raise(error)?)
}
fn normalized(heap: Heap, value: Value) -> Json {
    match value {
        Value::None => Json::Null,
        Value::Bool(value) => json!(value),
        Value::Int(value) => json!(value.to_string().parse::<i64>().unwrap()),
        Value::Unicode(value) => json!(value.as_ref()),
        Value::Object(handle) if heap.kind(handle) == Ok(ObjectKind::List) => json!(
            heap.list_items(handle)
                .unwrap()
                .into_iter()
                .map(|value| normalized(heap.clone(), value))
                .collect::<Vec<_>>()
        ),
        other => panic!("{other:?}"),
    }
}
fn error_json(heap: &Heap, error: RuntimeError) -> Json {
    match error {
        RuntimeError::Raised(error) => {
            let info = heap.exception_info(error).unwrap();
            let kind = heap.type_metadata(info.class.unwrap()).unwrap().name;
            let message = string_value(heap, &Value::Object(error)).unwrap();
            heap.clear_exception(error).unwrap();
            json!([kind, message])
        }
        RuntimeError::TypeError(message) => json!(["TypeError", message]),
        other => panic!("{other:?}"),
    }
}
fn make_class(
    heap: &mut Heap,
    env: ObjectHandle,
    name: &str,
    rows: &[(&str, NativeCode)],
    bases: Vec<ObjectHandle>,
    metaclass: Option<ObjectHandle>,
) -> RootGuard {
    let namespace = heap.dict().unwrap();
    let _namespace = heap.root(Value::Object(namespace)).unwrap();
    for (name, code) in rows {
        heap.dict_set(
            namespace,
            Value::from(*name),
            Value::Object(function(heap, env, *code)),
        )
        .unwrap();
    }
    heap.type_new(
        name.into(),
        "__main__".into(),
        bases,
        namespace,
        metaclass,
        vec![],
    )
    .unwrap()
}
pub fn observations() -> Json {
    let mut heap = Heap::new();
    let env = heap.module("state").unwrap();
    let _env = heap.root(Value::Object(env)).unwrap();
    heap.set_attr(env, "trace", Value::Object(heap.list(vec![]).unwrap()))
        .unwrap();
    let owner = make_class(
        &mut heap,
        env,
        "Owner",
        &[
            ("__getattribute__", get_hook),
            ("__getattr__", fallback),
            ("__setattr__", set_hook),
            ("__delattr__", del_hook),
        ],
        vec![],
        None,
    );
    let class = owner.get().unwrap().object().unwrap();
    for (name, code) in [("missing", missing as NativeCode), ("broken", broken)] {
        let getter = function(&heap, env, code);
        let property = heap
            .property(Value::Object(getter), Value::None, Value::None, Value::None)
            .unwrap();
        heap.set_attr(class, name, Value::Object(property)).unwrap();
    }
    let instance = heap.instance(class).unwrap();
    let _instance = heap.root(Value::Object(instance)).unwrap();
    heap.set_attribute(Value::Object(instance), "value", Value::from(3))
        .unwrap();
    let mut values = Vec::new();
    for name in ["value", "custom", "absent", "missing"] {
        values.push(normalized(
            heap.clone(),
            heap.get_attribute(Value::Object(instance), name)
                .unwrap()
                .get()
                .unwrap(),
        ));
    }
    let error = heap
        .get_attribute(Value::Object(instance), "broken")
        .err()
        .unwrap();
    values.push(error_json(&heap, error));
    values.push(normalized(
        heap.clone(),
        heap.object_getattribute(Value::Object(instance), "value")
            .unwrap()
            .get()
            .unwrap(),
    ));
    heap.object_setattr(Value::Object(instance), "raw", Value::from(8))
        .unwrap();
    heap.object_delattr(Value::Object(instance), "raw").unwrap();
    heap.delete_attribute(Value::Object(instance), "value")
        .unwrap();
    let direct = match heap
        .object_getattribute(Value::Object(instance), "missing")
        .err()
        .unwrap()
    {
        RuntimeError::Raised(error) => {
            let info = heap.exception_info(error).unwrap();
            heap.clear_exception(error).unwrap();
            json!([
                normalized(heap.clone(), info.attribute_name.unwrap_or(Value::None)),
                info.attribute_obj == Some(Value::Object(instance))
            ])
        }
        other => panic!("{other:?}"),
    };
    let trace = normalized(heap.clone(), heap.get_attr(env, "trace").unwrap().unwrap());
    let hooks = json!({"values":values,"trace":trace,"direct_property_error":direct});
    let plain = make_class(&mut heap, env, "Plain", &[], vec![], None);
    let p = heap
        .instance(plain.get().unwrap().object().unwrap())
        .unwrap();
    let _p = heap.root(Value::Object(p)).unwrap();
    heap.set_attribute(Value::Object(p), "x", Value::from(1))
        .unwrap();
    let d = heap.get_attribute(Value::Object(p), "__dict__").unwrap();
    let dictionary = d.get().unwrap().object().unwrap();
    heap.dict_set(dictionary, Value::from("y"), Value::from(2))
        .unwrap();
    let mut storage = vec![
        normalized(
            heap.clone(),
            heap.get_attribute(Value::Object(p), "x")
                .unwrap()
                .get()
                .unwrap(),
        ),
        normalized(
            heap.clone(),
            heap.get_attribute(Value::Object(p), "y")
                .unwrap()
                .get()
                .unwrap(),
        ),
        json!(
            heap.get_attribute(Value::Object(p), "__dict__")
                .unwrap()
                .get()
                .unwrap()
                == d.get().unwrap()
        ),
    ];
    let next = heap.dict().unwrap();
    heap.dict_set(next, Value::from("z"), Value::from(3))
        .unwrap();
    heap.set_attribute(Value::Object(p), "__dict__", Value::Object(next))
        .unwrap();
    storage.extend([
        json!(heap.dict_items(dictionary).unwrap().len() == 2),
        normalized(
            heap.clone(),
            heap.get_attribute(Value::Object(p), "z")
                .unwrap()
                .get()
                .unwrap(),
        ),
        json!(
            heap.get_attribute(Value::Object(p), "__dict__")
                .unwrap()
                .get()
                .unwrap()
                == d.get().unwrap()
        ),
    ]);
    let old = heap.get_attribute(Value::Object(p), "__dict__").unwrap();
    heap.delete_attribute(Value::Object(p), "__dict__").unwrap();
    let current = heap.get_attribute(Value::Object(p), "__dict__").unwrap();
    storage.extend([
        json!(
            heap.dict_items(old.get().unwrap().object().unwrap())
                .unwrap()
                == vec![(Value::from("z"), Value::from(3))]
        ),
        json!(
            heap.dict_items(current.get().unwrap().object().unwrap())
                .unwrap()
                .is_empty()
        ),
        json!(current.get().unwrap() == old.get().unwrap()),
    ]);
    let e = heap
        .builtin_exception(BuiltinType::AttributeError, vec![Value::from("body")], None)
        .unwrap();
    let _e = heap.root(Value::Object(e)).unwrap();
    heap.set_attribute(Value::Object(e), "x", Value::from(1))
        .unwrap();
    let ed = heap.get_attribute(Value::Object(e), "__dict__").unwrap();
    let edict = ed.get().unwrap().object().unwrap();
    heap.dict_set(edict, Value::from("y"), Value::from(2))
        .unwrap();
    heap.dict_set(edict, Value::from("name"), Value::from("raw"))
        .unwrap();
    heap.set_attribute(Value::Object(e), "name", Value::from("slot"))
        .unwrap();
    storage.extend([
        normalized(
            heap.clone(),
            heap.get_attribute(Value::Object(e), "y")
                .unwrap()
                .get()
                .unwrap(),
        ),
        json!(
            heap.get_attribute(Value::Object(e), "__dict__")
                .unwrap()
                .get()
                .unwrap()
                == ed.get().unwrap()
        ),
        normalized(
            heap.clone(),
            heap.get_attribute(Value::Object(e), "name")
                .unwrap()
                .get()
                .unwrap(),
        ),
        normalized(
            heap.clone(),
            heap.dict_get(edict, &Value::from("name")).unwrap().unwrap(),
        ),
    ]);
    let error = heap
        .delete_attribute(Value::Object(e), "__dict__")
        .err()
        .unwrap();
    storage.push(error_json(&heap, error));
    let typ = heap.builtin_type(BuiltinType::Type).unwrap();
    let meta = make_class(
        &mut heap,
        env,
        "Meta",
        &[
            ("__getattribute__", meta_get),
            ("__getattr__", meta_fallback),
            ("__setattr__", meta_set),
            ("__delattr__", meta_del),
        ],
        vec![typ],
        None,
    );
    let target = make_class(
        &mut heap,
        env,
        "C",
        &[],
        vec![],
        Some(meta.get().unwrap().object().unwrap()),
    );
    let c = target.get().unwrap();
    heap.set_attr(env, "trace", Value::Object(heap.list(vec![]).unwrap()))
        .unwrap();
    heap.set_attribute(c.clone(), "x", Value::from(2)).unwrap();
    let mut meta_values = Vec::new();
    for name in ["x", "custom", "absent"] {
        meta_values.push(normalized(
            heap.clone(),
            heap.get_attribute(c.clone(), name).unwrap().get().unwrap(),
        ));
    }
    meta_values.push(normalized(
        heap.clone(),
        heap.type_getattribute(c.clone(), "x")
            .unwrap()
            .get()
            .unwrap(),
    ));
    heap.delete_attribute(c, "x").unwrap();
    let meta_trace = normalized(heap.clone(), heap.get_attr(env, "trace").unwrap().unwrap());
    let object = heap.builtin_type(BuiltinType::Object).unwrap();
    let descriptor = heap
        .get_attribute(Value::Object(object), "__getattribute__")
        .unwrap();
    let method = heap
        .get_attribute(Value::Object(p), "__getattribute__")
        .unwrap();
    let objdict = heap.type_dictionary(object).unwrap();
    let slots = json!([
        heap.type_metadata(heap.type_of(&descriptor.get().unwrap()).unwrap())
            .unwrap()
            .name,
        heap.type_metadata(heap.type_of(&method.get().unwrap()).unwrap())
            .unwrap()
            .name,
        heap.dict_get(objdict, &Value::from("__getattribute__"))
            .unwrap()
            == Some(descriptor.get().unwrap()),
        heap.get_attribute(method.get().unwrap(), "__self__")
            .unwrap()
            .get()
            .unwrap()
            == Value::Object(p)
    ]);
    json!({"hooks":hooks,"storage":storage,"metaclass":{"values":meta_values,"trace":meta_trace},"slots":slots})
}
#[test]
fn hooks_base_bypass_metaclass_and_actual_dict_storage_match_cpython314() {
    let reference: Json =
        serde_json::from_str(include_str!("fixtures/object_attributes_cpython314.json")).unwrap();
    assert_eq!(observations(), reference);
}
fn recursive_get(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let env = env.unwrap();
    heap.collect()?;
    let mode = heap.get_attr(env, "mode")?.unwrap();
    if mode == Value::from("infinite") {
        return heap.get_attribute(call.varargs[0].clone(), "again")?.get();
    }
    if mode == Value::from("conditional")
        && heap.get_attr(env, "nested")? != Some(Value::Bool(true))
    {
        heap.set_attr(env, "nested", Value::Bool(true))?;
        return heap.get_attribute(call.varargs[0].clone(), "again")?.get();
    }
    Ok(Value::from(42))
}
#[test]
fn recursive_hooks_allow_controlled_reentry_and_fail_safely_without_poisoning_later_access() {
    let mut heap = Heap::new();
    let state = heap.module("state").unwrap();
    let _state = heap.root(Value::Object(state)).unwrap();
    heap.set_attr(state, "mode", Value::from("conditional"))
        .unwrap();
    let class = make_class(
        &mut heap,
        state,
        "Recursive",
        &[("__getattribute__", recursive_get)],
        vec![],
        None,
    );
    let instance = heap
        .instance(class.get().unwrap().object().unwrap())
        .unwrap();
    let _instance = heap.root(Value::Object(instance)).unwrap();
    assert_eq!(
        heap.get_attribute(Value::Object(instance), "again")
            .unwrap()
            .get()
            .unwrap(),
        Value::from(42)
    );
    heap.set_attr(state, "mode", Value::from("infinite"))
        .unwrap();
    assert!(
        matches!(heap.get_attribute(Value::Object(instance),"again"),Err(RuntimeError::Unsupported(message)) if message.contains("recursion safety limit"))
    );
    heap.set_attr(state, "mode", Value::from("safe")).unwrap();
    assert_eq!(
        heap.get_attribute(Value::Object(instance), "again")
            .unwrap()
            .get()
            .unwrap(),
        Value::from(42)
    );
}
#[test]
fn actual_dict_and_saved_method_wrapper_trace_receiver_cycles_and_release_old_storage() {
    let mut heap = Heap::new();
    let state = heap.module("state").unwrap();
    let _state = heap.root(Value::Object(state)).unwrap();
    let class = make_class(&mut heap, state, "Plain", &[], vec![], None);
    let instance = heap
        .instance(class.get().unwrap().object().unwrap())
        .unwrap();
    let old = heap
        .get_attribute(Value::Object(instance), "__dict__")
        .unwrap();
    let old_handle = old.get().unwrap().object().unwrap();
    let child = heap.list(vec![]).unwrap();
    heap.dict_set(old_handle, Value::from("child"), Value::Object(child))
        .unwrap();
    heap.dict_set(old_handle, Value::from("self"), Value::Object(instance))
        .unwrap();
    let wrapper = heap
        .get_attribute(Value::Object(instance), "__getattribute__")
        .unwrap();
    assert_eq!(
        heap.kind(wrapper.get().unwrap().object().unwrap()).unwrap(),
        ObjectKind::MethodWrapper
    );
    heap.collect().unwrap();
    assert_eq!(heap.kind(instance).unwrap(), ObjectKind::Instance);
    let next = heap.dict().unwrap();
    heap.set_attribute(Value::Object(instance), "__dict__", Value::Object(next))
        .unwrap();
    drop(wrapper);
    heap.collect().unwrap();
    assert_eq!(heap.kind(instance).unwrap(), ObjectKind::Instance);
    assert_eq!(heap.kind(child).unwrap(), ObjectKind::List);
    drop(old);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(instance),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        heap.kind(child),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(
        heap.kind(old_handle),
        Err(RuntimeError::StaleHandle(_))
    ));
    let exception = heap
        .builtin_exception(BuiltinType::AttributeError, vec![], None)
        .unwrap();
    let _exception = heap.root(Value::Object(exception)).unwrap();
    let dictionary = heap
        .get_attribute(Value::Object(exception), "__dict__")
        .unwrap();
    let held = heap.list(vec![]).unwrap();
    heap.dict_set(
        dictionary.get().unwrap().object().unwrap(),
        Value::from("held"),
        Value::Object(held),
    )
    .unwrap();
    drop(dictionary);
    heap.collect().unwrap();
    assert_eq!(
        heap.get_attr(exception, "held").unwrap(),
        Some(Value::Object(held))
    );
    assert_eq!(heap.kind(held).unwrap(), ObjectKind::List);
}
fn raise_saved(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let error = heap
        .get_attr(env.unwrap(), "error")?
        .unwrap()
        .object()
        .unwrap();
    Err(heap.raise(error)?)
}
#[test]
fn only_attributeerror_subclasses_trigger_fallback_and_base_calls_preserve_error_identity() {
    let mut heap = Heap::new();
    let state = heap.module("state").unwrap();
    let _state = heap.root(Value::Object(state)).unwrap();
    heap.set_attr(state, "trace", Value::Object(heap.list(vec![]).unwrap()))
        .unwrap();
    let attribute = heap.builtin_type(BuiltinType::AttributeError).unwrap();
    let subclass = make_class(
        &mut heap,
        state,
        "MissingSubclass",
        &[],
        vec![attribute],
        None,
    );
    let error = heap
        .exception_of(
            subclass.get().unwrap().object().unwrap(),
            vec![Value::from("body")],
            None,
        )
        .unwrap();
    heap.set_attr(state, "error", Value::Object(error)).unwrap();
    let class = make_class(
        &mut heap,
        state,
        "Owner",
        &[("__getattribute__", raise_saved), ("__getattr__", fallback)],
        vec![],
        None,
    );
    let instance = heap
        .instance(class.get().unwrap().object().unwrap())
        .unwrap();
    let _instance = heap.root(Value::Object(instance)).unwrap();
    assert_eq!(
        heap.get_attribute(Value::Object(instance), "field")
            .unwrap()
            .get()
            .unwrap(),
        Value::from("fallback")
    );
    assert_eq!(heap.collect().unwrap().pending_errors, 0);
    assert!(heap.exception_info(error).unwrap().attribute_name.is_none());
    let value_error = heap
        .builtin_exception(BuiltinType::ValueError, vec![Value::from("body")], None)
        .unwrap();
    heap.set_attr(state, "error", Value::Object(value_error))
        .unwrap();
    assert!(
        matches!(heap.get_attribute(Value::Object(instance),"field"),Err(RuntimeError::Raised(actual)) if actual==value_error)
    );
    heap.clear_exception(value_error).unwrap();
    let object = heap.builtin_type(BuiltinType::Object).unwrap();
    let method = heap
        .get_attribute(Value::Object(object), "__getattribute__")
        .unwrap();
    let arguments = CallArgs {
        arguments: vec![
            Argument::Positional(Value::Object(instance)),
            Argument::Positional(Value::from("absent")),
        ],
    };
    assert!(
        matches!(heap.call(method.get().unwrap().object().unwrap(),arguments),Err(RuntimeError::AttributeMissing{name,..}) if name=="absent")
    );
}
#[test]
fn empty_slots_construct_a_real_layout_without_an_instance_dictionary() {
    let mut heap = Heap::new();
    let namespace = heap.dict().unwrap();
    heap.dict_set(
        namespace,
        Value::from("__slots__"),
        Value::Object(heap.tuple(vec![]).unwrap()),
    )
    .unwrap();
    let class=heap.type_new("Slotted".into(),"test".into(),vec![],namespace,None,vec![]).unwrap();
    let instance=heap.instance(class.get().unwrap().object().unwrap()).unwrap();
    assert!(matches!(heap.instance_dictionary(instance),Err(RuntimeError::AttributeMissing{..})));
    assert!(matches!(heap.set_attr(instance,"new",Value::None),Err(RuntimeError::AttributeMissing{..})));
    assert!(matches!(heap.weak_reference(instance),Err(RuntimeError::TypeError(_))));
}
