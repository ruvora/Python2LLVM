use pyrustc_web_compat_runtime::*;
use serde_json::{Value as Json, json};
fn args(values: impl IntoIterator<Item = Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}
fn get(heap: &mut Heap, value: Value, name: &str) -> Value {
    heap.get_attribute(value, name).unwrap().get().unwrap()
}
fn error(heap: &Heap, error: RuntimeError) -> Json {
    match error {
        RuntimeError::Raised(handle) => {
            let info = heap.exception_info(handle).unwrap();
            let name = heap.type_metadata(info.class.unwrap()).unwrap().name;
            let message = match &info.arguments[0] {
                Value::Unicode(text) => text.to_string(),
                _ => panic!(),
            };
            heap.clear_exception(handle).unwrap();
            json!([name, message])
        }
        RuntimeError::TypeError(message) => json!(["TypeError", message]),
        other => panic!("{other:?}"),
    }
}
fn trace(heap: &Heap, environment: Option<ObjectHandle>, name: &str) -> RuntimeResult<()> {
    let values = heap
        .get_attr(environment.unwrap(), "trace")?
        .unwrap()
        .object()
        .unwrap();
    heap.list_append(values, Value::from(name))?;
    heap.collect()?;
    Ok(())
}
fn getter(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    trace(heap, environment, "get")?;
    heap.get_attribute(call.varargs[0].clone(), "stored")?.get()
}
fn second(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    trace(heap, environment, "second")?;
    Ok(Value::from(42i64))
}
fn setter(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    trace(heap, environment, "set")?;
    heap.set_attribute(call.varargs[0].clone(), "stored", call.varargs[1].clone())?;
    Ok(Value::from(999i64))
}
fn deleter(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    trace(heap, environment, "delete")?;
    heap.delete_attribute(call.varargs[0].clone(), "stored")?;
    Ok(Value::from(999i64))
}
fn function(
    heap: &mut Heap,
    env: ObjectHandle,
    name: &str,
    doc: Value,
    code: NativeCode,
) -> ObjectHandle {
    let handle = heap
        .function(NativeFunction {
            code,
            environment: Some(env),
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: name.into(),
                signature: Signature {
                    varargs: Some("arguments".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    heap.set_attribute(Value::Object(handle), "__doc__", doc)
        .unwrap();
    handle
}
fn setup() -> (Heap, ObjectHandle) {
    let heap = Heap::new();
    let env = heap.module("properties").unwrap();
    let list = heap.list(vec![]).unwrap();
    heap.set_attr(env, "trace", Value::Object(list)).unwrap();
    (heap, env)
}

#[test]
fn real_property_data_descriptor_wins_over_instance_storage_and_runs_get_set_delete_in_order() {
    let (mut heap, env) = setup();
    let env_root = heap.root(Value::Object(env)).unwrap();
    let fget = function(&mut heap, env, "getter", Value::from("F"), getter);
    let fset = function(&mut heap, env, "setter", Value::None, setter);
    let fdel = function(&mut heap, env, "deleter", Value::None, deleter);
    let property = heap
        .property(
            Value::Object(fget),
            Value::Object(fset),
            Value::Object(fdel),
            Value::None,
        )
        .unwrap();
    let namespace = heap.dict().unwrap();
    heap.dict_set(namespace, Value::from("x"), Value::Object(property))
        .unwrap();
    let class = heap
        .type_new("C".into(), "test".into(), vec![], namespace, None, vec![])
        .unwrap();
    let class = class.get().unwrap().object().unwrap();
    let instance = heap.instance(class).unwrap();
    let root = heap.root(Value::Object(instance)).unwrap();
    heap.set_attr(instance, "stored", Value::from(1i64))
        .unwrap();
    heap.set_attr(instance, "x", Value::from(777i64)).unwrap();
    assert_eq!(
        get(&mut heap, Value::Object(class), "x"),
        Value::Object(property)
    );
    assert_eq!(
        get(&mut heap, Value::Object(property), "__name__"),
        Value::from("x")
    );
    assert_eq!(
        get(&mut heap, Value::Object(instance), "x"),
        Value::from(1i64)
    );
    heap.set_attribute(Value::Object(instance), "x", Value::from(5i64))
        .unwrap();
    assert_eq!(
        get(&mut heap, Value::Object(instance), "x"),
        Value::from(5i64)
    );
    heap.delete_attribute(Value::Object(instance), "x").unwrap();
    assert!(heap.get_attr(instance, "stored").unwrap().is_none());
    assert_eq!(
        heap.get_attr(instance, "x").unwrap(),
        Some(Value::from(777i64))
    );
    let calls = heap
        .get_attr(env, "trace")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(
        heap.list_items(calls).unwrap(),
        vec![
            Value::from("get"),
            Value::from("set"),
            Value::from("get"),
            Value::from("delete")
        ]
    );
    drop(root);
    drop(env_root);
}

#[test]
fn copies_preserve_functions_name_and_getter_doc_policy_while_name_and_doc_are_mutable() {
    let (mut heap, env) = setup();
    let root = heap.root(Value::Object(env)).unwrap();
    let f = function(&mut heap, env, "f", Value::from("F"), getter);
    let g = function(&mut heap, env, "g", Value::from("G"), second);
    let p = heap
        .property(Value::Object(f), Value::None, Value::None, Value::None)
        .unwrap();
    let p_root = heap.root(Value::Object(p)).unwrap();
    assert_eq!(
        get(&mut heap, Value::Object(p), "__doc__"),
        Value::from("F")
    );
    heap.set_attribute(Value::Object(f), "__name__", Value::from("renamed"))
        .unwrap();
    assert_eq!(
        get(&mut heap, Value::Object(p), "__name__"),
        Value::from("renamed")
    );
    heap.set_attribute(Value::Object(p), "__doc__", Value::from("manual"))
        .unwrap();
    heap.set_attribute(Value::Object(p), "__name__", Value::from("chosen"))
        .unwrap();
    let q = heap
        .property_copy(p, Some(Value::Object(g)), None, None)
        .unwrap();
    assert_ne!(p, q);
    assert_eq!(
        get(&mut heap, Value::Object(q), "__doc__"),
        Value::from("G")
    );
    assert_eq!(
        get(&mut heap, Value::Object(q), "__name__"),
        Value::from("chosen")
    );
    let same = heap
        .property_copy(p, Some(Value::None), Some(Value::None), Some(Value::None))
        .unwrap();
    assert_eq!(
        get(&mut heap, Value::Object(same), "fget"),
        Value::Object(f)
    );
    assert_eq!(
        get(&mut heap, Value::Object(same), "__doc__"),
        Value::from("F")
    );
    let explicit = heap
        .property(
            Value::Object(f),
            Value::None,
            Value::None,
            Value::from("explicit"),
        )
        .unwrap();
    let explicit = heap
        .property_copy(explicit, Some(Value::Object(g)), None, None)
        .unwrap();
    assert_eq!(
        get(&mut heap, Value::Object(explicit), "__doc__"),
        Value::from("explicit")
    );
    heap.delete_attribute(Value::Object(p), "__name__").unwrap();
    assert_eq!(
        get(&mut heap, Value::Object(p), "__name__"),
        Value::from("renamed")
    );
    heap.delete_attribute(Value::Object(p), "__doc__").unwrap();
    assert_eq!(get(&mut heap, Value::Object(p), "__doc__"), Value::None);
    drop(p_root);
    drop(root);
}

#[test]
fn missing_accessors_readonly_members_and_dynamic_abstract_flags_have_real_errors() {
    let (mut heap, env) = setup();
    let root = heap.root(Value::Object(env)).unwrap();
    let p = heap
        .property(Value::None, Value::None, Value::None, Value::None)
        .unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "C".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let object = heap.instance(class).unwrap();
    heap.property_set_name(p, Value::Object(class), Value::from("x"))
        .unwrap();
    let failure = heap
        .property_get(p, Some(Value::Object(object)), class)
        .err()
        .unwrap();
    assert_eq!(
        error(&heap, failure),
        json!(["AttributeError", "property 'x' of 'C' object has no getter"])
    );
    let failure = heap
        .property_set(p, Value::Object(object), Some(Value::None))
        .unwrap_err();
    assert_eq!(
        error(&heap, failure),
        json!(["AttributeError", "property 'x' of 'C' object has no setter"])
    );
    let failure = heap
        .property_set(p, Value::Object(object), None)
        .unwrap_err();
    assert_eq!(
        error(&heap, failure),
        json!([
            "AttributeError",
            "property 'x' of 'C' object has no deleter"
        ])
    );
    let failure = heap
        .set_attribute(Value::Object(p), "fget", Value::None)
        .unwrap_err();
    assert_eq!(
        error(&heap, failure),
        json!(["AttributeError", "readonly attribute"])
    );
    let f = function(&mut heap, env, "f", Value::None, getter);
    let p = heap
        .property(Value::Object(f), Value::None, Value::None, Value::None)
        .unwrap();
    assert_eq!(
        get(&mut heap, Value::Object(p), "__isabstractmethod__"),
        Value::Bool(false)
    );
    heap.set_attribute(Value::Object(f), "__isabstractmethod__", Value::Bool(true))
        .unwrap();
    assert_eq!(
        get(&mut heap, Value::Object(p), "__isabstractmethod__"),
        Value::Bool(true)
    );
    drop(root);
}

#[test]
fn builtin_constructor_methods_and_gc_keep_actual_property_identity_and_release_cycles() {
    let (mut heap, env) = setup();
    let f = function(&mut heap, env, "f", Value::from("F"), getter);
    let class = heap.builtin_type(BuiltinType::Property).unwrap();
    let p = heap.call(class, args([Value::Object(f)])).unwrap();
    let handle = p.get().unwrap().object().unwrap();
    assert_eq!(heap.kind(handle).unwrap(), ObjectKind::Property);
    assert_eq!(heap.type_of(&p.get().unwrap()).unwrap(), class);
    assert_eq!(
        heap.dict_get(heap.builtins().unwrap(), &Value::from("property"))
            .unwrap(),
        Some(Value::Object(class))
    );
    let method = get(&mut heap, p.get().unwrap(), "getter").object().unwrap();
    assert_eq!(
        get(&mut heap, Value::Object(method), "__self__"),
        Value::Object(handle)
    );
    let q = heap.call(method, args([Value::None])).unwrap();
    assert_ne!(q.get().unwrap(), p.get().unwrap());
    assert_eq!(get(&mut heap, q.get().unwrap(), "fget"), Value::Object(f));
    heap.set_attr(env, "descriptor", p.get().unwrap()).unwrap();
    heap.set_attribute(p.get().unwrap(), "__doc__", Value::Object(env))
        .unwrap();
    heap.set_attribute(p.get().unwrap(), "__name__", p.get().unwrap())
        .unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.kind(env).unwrap(), ObjectKind::Module);
    drop(q);
    drop(p);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(handle),
        Err(RuntimeError::StaleHandle(_))
    ));
    assert!(matches!(heap.kind(env), Err(RuntimeError::StaleHandle(_))));
}

#[cfg(test)]
fn dynamic_attribute(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let object = call.varargs[0].object().unwrap();
    let env = environment.unwrap();
    let trace = heap.get_attr(env, "trace")?.unwrap().object().unwrap();
    let tag = heap.get_attr(object, "tag")?.unwrap();
    heap.list_append(trace, tag)?;
    if let Some(property) = heap
        .get_attr(object, "mutate_name")?
        .and_then(|value| value.object())
    {
        heap.delete_attribute(Value::Object(property), "__name__")?;
    }
    heap.collect()?;
    if let Some(exception) = heap
        .get_attr(object, "error")?
        .and_then(|value| value.object())
    {
        return Err(heap.raise(exception)?);
    }
    Ok(heap.get_attr(object, "value")?.unwrap_or(Value::None))
}
#[test]
fn abstract_checks_short_circuit_and_doc_callbacks_preserve_errors_and_copy_name_roots() {
    let (mut heap, env) = setup();
    let _env = heap.root(Value::Object(env)).unwrap();
    let dynamic_function = function(&mut heap, env, "dynamic", Value::None, dynamic_attribute);
    let descriptor = heap
        .property(
            Value::Object(dynamic_function),
            Value::None,
            Value::None,
            Value::None,
        )
        .unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "Flag".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    heap.set_attr(class, "__isabstractmethod__", Value::Object(descriptor))
        .unwrap();
    let mut receivers = vec![];
    for (tag, value) in [("get", false), ("set", true), ("delete", true)] {
        let receiver = heap.instance(class).unwrap();
        heap.set_attr(receiver, "tag", Value::from(tag)).unwrap();
        heap.set_attr(receiver, "value", Value::Bool(value))
            .unwrap();
        receivers.push(receiver);
    }
    let property = heap
        .property(
            Value::Object(receivers[0]),
            Value::Object(receivers[1]),
            Value::Object(receivers[2]),
            Value::None,
        )
        .unwrap();
    let _property = heap.root(Value::Object(property)).unwrap();
    assert_eq!(
        get(&mut heap, Value::Object(property), "__isabstractmethod__"),
        Value::Bool(true)
    );
    let trace = heap
        .get_attr(env, "trace")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    assert_eq!(
        heap.list_items(trace).unwrap(),
        vec![Value::from("get"), Value::from("set")]
    );
    let marker = heap
        .builtin_exception(
            BuiltinType::ValueError,
            vec![Value::from("flag failed")],
            None,
        )
        .unwrap();
    heap.set_attr(receivers[0], "error", Value::Object(marker))
        .unwrap();
    let failure = heap
        .get_attribute(Value::Object(property), "__isabstractmethod__")
        .err()
        .unwrap();
    assert_eq!(failure, RuntimeError::Raised(marker));
    heap.clear_exception(marker).unwrap();
    let docclass = heap
        .type_object(TypeMetadata {
            name: "Doc".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    heap.set_attr(docclass, "__doc__", Value::Object(descriptor))
        .unwrap();
    let replacement = heap.instance(docclass).unwrap();
    heap.set_attr(replacement, "tag", Value::from("doc"))
        .unwrap();
    heap.set_attr(replacement, "error", Value::Object(marker))
        .unwrap();
    let failure = heap
        .property(
            Value::Object(replacement),
            Value::None,
            Value::None,
            Value::None,
        )
        .unwrap_err();
    assert_eq!(failure, RuntimeError::Raised(marker));
    heap.clear_exception(marker).unwrap();
    heap.delete_attribute(Value::Object(replacement), "error")
        .unwrap();
    let f = function(&mut heap, env, "old", Value::from("F"), getter);
    let old = heap
        .property(Value::Object(f), Value::None, Value::None, Value::None)
        .unwrap();
    let name = heap.list(vec![Value::from("kept")]).unwrap();
    heap.set_attribute(Value::Object(old), "__name__", Value::Object(name))
        .unwrap();
    heap.set_attr(replacement, "mutate_name", Value::Object(old))
        .unwrap();
    let copied = heap
        .property_copy(old, Some(Value::Object(replacement)), None, None)
        .unwrap();
    assert_eq!(
        get(&mut heap, Value::Object(copied), "__name__"),
        Value::Object(name)
    );
}

#[test]
fn property_attribute_errors_gain_context_only_for_attribute_syntax_and_preserve_explicit_none() {
    let mut heap = Heap::new();
    let property = heap
        .property(Value::None, Value::None, Value::None, Value::None)
        .unwrap();
    let namespace = heap.dict().unwrap();
    heap.dict_set(namespace, Value::from("x"), Value::Object(property))
        .unwrap();
    let class = heap
        .type_new("C".into(), "test".into(), vec![], namespace, None, vec![])
        .unwrap()
        .get()
        .unwrap()
        .object()
        .unwrap();
    let object = heap.instance(class).unwrap();
    let RuntimeError::Raised(direct) = heap
        .property_get(property, Some(Value::Object(object)), class)
        .err()
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(get(&mut heap, Value::Object(direct), "name"), Value::None);
    assert_eq!(get(&mut heap, Value::Object(direct), "obj"), Value::None);
    heap.clear_exception(direct).unwrap();
    let RuntimeError::Raised(attribute) = heap
        .get_attribute(Value::Object(object), "x")
        .err()
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(
        get(&mut heap, Value::Object(attribute), "name"),
        Value::from("x")
    );
    assert_eq!(
        get(&mut heap, Value::Object(attribute), "obj"),
        Value::Object(object)
    );
    heap.clear_exception(attribute).unwrap();
    let explicit = heap
        .builtin_exception(
            BuiltinType::AttributeError,
            vec![Value::from("explicit")],
            None,
        )
        .unwrap();
    heap.set_attribute(Value::Object(explicit), "name", Value::None)
        .unwrap();
    heap.set_attribute(Value::Object(explicit), "obj", Value::None)
        .unwrap();
    let getter = heap
        .function(NativeFunction {
            code: raise_property_error,
            environment: Some(explicit),
            metadata: FunctionMetadata {
                signature: Signature {
                    varargs: Some("arguments".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    let property = heap
        .property(Value::Object(getter), Value::None, Value::None, Value::None)
        .unwrap();
    heap.set_attr(class, "x", Value::Object(property)).unwrap();
    let failure = heap
        .get_attribute(Value::Object(object), "x")
        .err()
        .unwrap();
    assert_eq!(failure, RuntimeError::Raised(explicit));
    assert_eq!(get(&mut heap, Value::Object(explicit), "name"), Value::None);
    assert_eq!(get(&mut heap, Value::Object(explicit), "obj"), Value::None);
    heap.clear_exception(explicit).unwrap();
}
#[cfg(test)]
fn raise_property_error(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Err(heap.raise(environment.unwrap())?)
}

#[test]
fn attributeerror_native_slots_do_not_mask_class_attributes_user_dictionary_or_descriptors() {
    let mut heap = Heap::new();
    let base = heap.builtin_type(BuiltinType::AttributeError).unwrap();
    let subclass = heap
        .type_object(TypeMetadata {
            name: "CustomAttributeError".into(),
            module: "test".into(),
            bases: vec![base],
        })
        .unwrap();
    heap.set_attr(subclass, "name", Value::from("class-name"))
        .unwrap();
    let exception = heap
        .exception_of(subclass, vec![Value::from("missing")], None)
        .unwrap();
    let getter = heap
        .function(NativeFunction {
            code: raise_property_error,
            environment: Some(exception),
            metadata: FunctionMetadata {
                signature: Signature {
                    varargs: Some("arguments".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })
        .unwrap();
    let property = heap
        .property(Value::Object(getter), Value::None, Value::None, Value::None)
        .unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "C".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    heap.set_attr(class, "x", Value::Object(property)).unwrap();
    let object = heap.instance(class).unwrap();
    let _object = heap.root(Value::Object(object)).unwrap();
    assert_eq!(
        heap.get_attribute(Value::Object(object), "x")
            .err()
            .unwrap(),
        RuntimeError::Raised(exception)
    );
    assert_eq!(
        get(&mut heap, Value::Object(exception), "name"),
        Value::from("class-name")
    );
    assert_eq!(
        get(&mut heap, Value::Object(exception), "obj"),
        Value::Object(object)
    );
    heap.clear_exception(exception).unwrap();
    heap.set_attribute(Value::Object(exception), "name", Value::from("user-name"))
        .unwrap();
    assert_eq!(
        get(&mut heap, Value::Object(exception), "name"),
        Value::from("user-name")
    );
    heap.delete_attribute(Value::Object(subclass), "name")
        .unwrap();
    assert_eq!(
        get(&mut heap, Value::Object(exception), "name"),
        Value::from("x")
    );
    heap.set_attribute(Value::Object(exception), "name", Value::None)
        .unwrap();
    assert_eq!(
        get(&mut heap, Value::Object(exception), "name"),
        Value::None
    );
    heap.delete_attribute(Value::Object(exception), "name")
        .unwrap();
    assert_eq!(
        get(&mut heap, Value::Object(exception), "name"),
        Value::None
    );
    let env = heap.module("descriptor_fixture").unwrap();
    let trace = heap.list(vec![]).unwrap();
    heap.set_attr(env, "trace", Value::Object(trace)).unwrap();
    let function = function(&mut heap, env, "descriptor", Value::None, second);
    let descriptor = heap
        .property(
            Value::Object(function),
            Value::None,
            Value::None,
            Value::None,
        )
        .unwrap();
    heap.set_attr(subclass, "name", Value::Object(descriptor))
        .unwrap();
    assert_eq!(
        get(&mut heap, Value::Object(exception), "name"),
        Value::from(42i64)
    );
}

#[test]
fn unbound_property_methods_use_real_receivers_and_subclasses_keep_the_native_property_layout() {
    let (mut heap, env) = setup();
    let _env = heap.root(Value::Object(env)).unwrap();
    let function = function(&mut heap, env, "getter", Value::None, getter);
    let class = heap.builtin_type(BuiltinType::Property).unwrap();
    let property = heap
        .property(
            Value::Object(function),
            Value::None,
            Value::None,
            Value::None,
        )
        .unwrap();
    let method = get(&mut heap, Value::Object(class), "getter")
        .object()
        .unwrap();
    let copied = heap
        .call(method, args([Value::Object(property), Value::None]))
        .unwrap();
    assert_ne!(copied.get().unwrap(), Value::Object(property));
    assert_eq!(
        get(&mut heap, copied.get().unwrap(), "fget"),
        Value::Object(function)
    );
    let failure = heap
        .call(method, args([Value::from(1i64), Value::None]))
        .err()
        .unwrap();
    assert_eq!(
        error(&heap, failure),
        json!([
            "TypeError",
            "descriptor 'getter' for 'property' objects doesn't apply to a 'int' object"
        ])
    );
    let subclass=heap.type_object(TypeMetadata {
            name: "SubProperty".into(),
            module: "test".into(),
            bases: vec![class]
        }).unwrap();
    let actual=heap.call(subclass,args([Value::Object(function)])).unwrap();
    assert_eq!(heap.kind(actual.get().unwrap().object().unwrap()).unwrap(),ObjectKind::Property);
    assert_eq!(heap.type_of(&actual.get().unwrap()).unwrap(),subclass);
    assert!(heap.instance(subclass).is_err());
    assert!(matches!(
        heap.property(Value::from(42i64), Value::None, Value::None, Value::None),
        Err(RuntimeError::Unsupported(_))
    ));
    let bad = heap
        .property(
            Value::from(42i64),
            Value::None,
            Value::None,
            Value::from("explicit"),
        )
        .unwrap();
    let instance = heap.module("receiver").unwrap();
    let owner = heap.builtin_type(BuiltinType::Module).unwrap();
    let failure = heap
        .property_get(bad, Some(Value::Object(instance)), owner)
        .err()
        .unwrap();
    assert_eq!(
        error(&heap, failure),
        json!(["TypeError", "'int' object is not callable"])
    );
}

#[test]
fn attributeerror_slot_references_are_traced_after_pending_error_acknowledgement() {
    let mut heap = Heap::new();
    let property = heap
        .property(Value::None, Value::None, Value::None, Value::None)
        .unwrap();
    let class = heap
        .type_object(TypeMetadata {
            name: "C".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    heap.set_attr(class, "x", Value::Object(property)).unwrap();
    let object = heap.instance(class).unwrap();
    let RuntimeError::Raised(exception) = heap
        .get_attribute(Value::Object(object), "x")
        .err()
        .unwrap()
    else {
        panic!()
    };
    let root = heap.root(Value::Object(exception)).unwrap();
    heap.clear_exception(exception).unwrap();
    heap.collect().unwrap();
    assert_eq!(heap.kind(object).unwrap(), ObjectKind::Instance);
    assert_eq!(
        get(&mut heap, Value::Object(exception), "obj"),
        Value::Object(object)
    );
    drop(root);
    heap.collect().unwrap();
    assert!(matches!(
        heap.kind(object),
        Err(RuntimeError::StaleHandle(_))
    ));
}

pub fn observations() -> Json {
    let (mut heap, env) = setup();
    let _root = heap.root(Value::Object(env)).unwrap();
    let f = function(&mut heap, env, "f", Value::from("F"), getter);
    let g = function(&mut heap, env, "g", Value::from("G"), second);
    let p = heap
        .property(Value::Object(f), Value::None, Value::None, Value::None)
        .unwrap();
    let _p = heap.root(Value::Object(p)).unwrap();
    let mut result = serde_json::Map::new();
    result.insert(
        "doc".into(),
        json!(match get(&mut heap, Value::Object(p), "__doc__") {
            Value::Unicode(text) => text.to_string(),
            _ => panic!(),
        }),
    );
    result.insert(
        "name".into(),
        json!(match get(&mut heap, Value::Object(p), "__name__") {
            Value::Unicode(text) => text.to_string(),
            _ => panic!(),
        }),
    );
    heap.set_attribute(Value::Object(p), "__doc__", Value::from("manual"))
        .unwrap();
    heap.set_attribute(Value::Object(p), "__name__", Value::from("chosen"))
        .unwrap();
    let q = heap
        .property_copy(p, Some(Value::Object(g)), None, None)
        .unwrap();
    let r = heap
        .property_copy(p, None, Some(Value::None), None)
        .unwrap();
    let qdoc = get(&mut heap, Value::Object(q), "__doc__");
    let qname = get(&mut heap, Value::Object(q), "__name__");
    let rdoc = get(&mut heap, Value::Object(r), "__doc__");
    result.insert("copies".into(),json!({"getter_new":p!=q,"getter_doc":representation_value(&heap,&qdoc).unwrap(),"getter_name":representation_value(&heap,&qname).unwrap(),"setter_none_keeps_getter":get(&mut heap,Value::Object(r),"fget")==Value::Object(f),"setter_doc":representation_value(&heap,&rdoc).unwrap()}));
    let class = heap
        .type_object(TypeMetadata {
            name: "C".into(),
            module: "test".into(),
            bases: vec![],
        })
        .unwrap();
    let instance = heap.instance(class).unwrap();
    let _instance = heap.root(Value::Object(instance)).unwrap();
    let empty = heap
        .property(Value::None, Value::None, Value::None, Value::None)
        .unwrap();
    let _empty = heap.root(Value::Object(empty)).unwrap();
    heap.property_set_name(empty, Value::Object(class), Value::from("x"))
        .unwrap();
    let mut errors = serde_json::Map::new();
    let failure = heap
        .property_get(empty, Some(Value::Object(instance)), class)
        .err()
        .unwrap();
    errors.insert("get".into(), error(&heap, failure));
    let failure = heap
        .property_set(empty, Value::Object(instance), Some(Value::from(1i64)))
        .unwrap_err();
    errors.insert("set".into(), error(&heap, failure));
    let failure = heap
        .property_set(empty, Value::Object(instance), None)
        .unwrap_err();
    errors.insert("delete".into(), error(&heap, failure));
    let failure = heap
        .set_attribute(Value::Object(p), "fget", Value::None)
        .unwrap_err();
    errors.insert("readonly".into(), error(&heap, failure));
    result.insert("errors".into(), Json::Object(errors));
    result.insert("identity".into(),json!({"kind":heap.kind(p).unwrap()==ObjectKind::Property,"class":heap.type_metadata(heap.type_of(&Value::Object(p)).unwrap()).unwrap().name,"class_get":heap.property_get(p,None,class).unwrap().get().unwrap()==Value::Object(p)}));
    result.insert(
        "abstract".into(),
        json!(get(&mut heap, Value::Object(p), "__isabstractmethod__") == Value::Bool(false)),
    );
    let set = function(&mut heap, env, "set", Value::None, setter);
    let del = function(&mut heap, env, "del", Value::None, deleter);
    let full = heap
        .property(
            Value::Object(f),
            Value::Object(set),
            Value::Object(del),
            Value::None,
        )
        .unwrap();
    heap.property_set_name(full, Value::Object(class), Value::from("x"))
        .unwrap();
    heap.set_attr(class, "x", Value::Object(full)).unwrap();
    heap.set_attr(instance, "stored", Value::from(1i64))
        .unwrap();
    let before = get(&mut heap, Value::Object(instance), "x") == Value::from(1i64);
    heap.set_attribute(Value::Object(instance), "x", Value::from(2i64))
        .unwrap();
    let set = get(&mut heap, Value::Object(full), "__set__")
        .object()
        .unwrap();
    let ignored_set = heap
        .call(set, args([Value::Object(instance), Value::from(3i64)]))
        .unwrap()
        .get()
        .unwrap()
        == Value::None;
    let after = get(&mut heap, Value::Object(instance), "x") == Value::from(3i64);
    let del = get(&mut heap, Value::Object(full), "__delete__")
        .object()
        .unwrap();
    let ignored_delete = heap
        .call(del, args([Value::Object(instance)]))
        .unwrap()
        .get()
        .unwrap()
        == Value::None;
    let trace = heap
        .get_attr(env, "trace")
        .unwrap()
        .unwrap()
        .object()
        .unwrap();
    let calls = heap
        .list_items(trace)
        .unwrap()
        .into_iter()
        .map(|value| match value {
            Value::Unicode(name) => name.to_string(),
            _ => panic!(),
        })
        .collect::<Vec<_>>();
    result.insert("access".into(),json!({"before":before,"after":after,"setter_result_ignored":ignored_set,"deleter_result_ignored":ignored_delete,"deleted":heap.get_attr(instance,"stored").unwrap().is_none(),"trace":calls}));
    let RuntimeError::Raised(direct) = heap
        .property_get(empty, Some(Value::Object(instance)), class)
        .err()
        .unwrap()
    else {
        panic!()
    };
    let direct_name = get(&mut heap, Value::Object(direct), "name") == Value::None;
    let direct_obj = get(&mut heap, Value::Object(direct), "obj") == Value::None;
    heap.clear_exception(direct).unwrap();
    heap.set_attr(class, "empty", Value::Object(empty)).unwrap();
    let RuntimeError::Raised(attribute) = heap
        .get_attribute(Value::Object(instance), "empty")
        .err()
        .unwrap()
    else {
        panic!()
    };
    let attribute_name = get(&mut heap, Value::Object(attribute), "name") == Value::from("empty");
    let attribute_obj = get(&mut heap, Value::Object(attribute), "obj") == Value::Object(instance);
    heap.clear_exception(attribute).unwrap();
    result.insert("error_context".into(),json!({"direct_name_none":direct_name,"direct_obj_none":direct_obj,"attribute_name":attribute_name,"attribute_obj":attribute_obj}));
    Json::Object(result)
}
