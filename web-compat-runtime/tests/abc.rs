use pyrustc_web_compat_runtime::*;
fn signature(names: &[&str]) -> Signature {
    Signature {
        parameters: names
            .iter()
            .map(|name| Parameter::required(name, ParameterKind::PositionalOnly))
            .collect(),
        ..Default::default()
    }
}
fn method(heap: &Heap, code: NativeCode, names: &[&str]) -> ObjectHandle {
    heap.function(NativeFunction {
        code,
        environment: None,
        metadata: FunctionMetadata {
            name: "abc_method".into(),
            signature: signature(names),
            ..Default::default()
        },
    })
    .unwrap()
}
fn subclass(heap: &mut Heap, _: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Bool(heap.abc_subclasscheck(
        args.get("cls").unwrap().object().unwrap(),
        args.get("subject").unwrap().clone(),
    )?))
}
fn instance(heap: &mut Heap, _: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    heap.abc_instancecheck(
        args.get("cls").unwrap().object().unwrap(),
        args.get("subject").unwrap().clone(),
    )
}
fn no_op(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::None)
}
fn collecting_hook(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let cell = environment.unwrap();
    let Value::Int(count) = heap.cell_get(cell)?.unwrap() else {
        unreachable!()
    };
    heap.cell_set(cell, Some(Value::Int(count + 1)))?;
    heap.collect()?;
    Ok(Value::Bool(true))
}
fn raising_hook(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let error = environment.unwrap();
    heap.collect()?;
    Err(heap.raise(error)?)
}
fn collecting_subclass_check(heap:&mut Heap,environment:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value> {
    let env=environment.unwrap();let watched=heap.dict_get(env,&Value::from("subject"))?.unwrap();
    if call.get("subject")==Some(&watched) {
        let holder=heap.dict_get(env,&Value::from("holder"))?.unwrap().object().unwrap();heap.cell_set(holder,None)?;heap.collect()?;
    }
    Ok(Value::Bool(false))
}
fn class(
    heap: &Heap,
    name: &str,
    bases: Vec<ObjectHandle>,
    meta: Option<ObjectHandle>,
) -> ObjectHandle {
    let class = heap
        .type_object(TypeMetadata {
            name: name.into(),
            module: "abc_test".into(),
            bases,
        })
        .unwrap();
    heap.set_metaclass(class, meta).unwrap();
    class
}
fn setup(heap: &mut Heap) -> (RootGuard, ObjectHandle) {
    let typ = heap.builtin_type(BuiltinType::Type).unwrap();
    let meta = class(heap, "Meta", vec![typ], Some(typ));
    let root = heap.root(Value::Object(meta)).unwrap();
    heap.set_attr(
        meta,
        "__subclasscheck__",
        Value::Object(method(heap, subclass, &["cls", "subject"])),
    )
    .unwrap();
    heap.set_attr(
        meta,
        "__instancecheck__",
        Value::Object(method(heap, instance, &["cls", "subject"])),
    )
    .unwrap();
    (root, meta)
}
#[test]
fn actual_abstract_method_set_controls_only_the_ordinary_allocator() {
    let mut heap = Heap::new();
    let (_meta, meta) = setup(&mut heap);
    let object = heap.builtin_type(BuiltinType::Object).unwrap();
    let base = class(&heap, "Abstract", vec![object], Some(meta));
    let _base = heap.root(Value::Object(base)).unwrap();
    let abstract_method = method(&heap, no_op, &["self"]);
    heap.set_attribute(
        Value::Object(abstract_method),
        "__isabstractmethod__",
        Value::Bool(true),
    )
    .unwrap();
    heap.set_attr(base, "required", Value::Object(abstract_method))
        .unwrap();
    heap.abc_initialize(base).unwrap();
    let error = heap.call(base, CallArgs::default()).err().unwrap();
    assert!(heap.render_error(&error).contains("Can't instantiate abstract class Abstract without an implementation for abstract method 'required'"));
    if let RuntimeError::Raised(e) = error {
        heap.clear_exception(e).unwrap();
    }
    let concrete = class(&heap, "Concrete", vec![base], Some(meta));
    let _concrete = heap.root(Value::Object(concrete)).unwrap();
    heap.set_attr(
        concrete,
        "required",
        Value::Object(method(&heap, no_op, &["self"])),
    )
    .unwrap();
    heap.abc_initialize(concrete).unwrap();
    let created = heap.call(concrete, CallArgs::default()).unwrap();
    assert_eq!(
        heap.kind(created.get().unwrap().object().unwrap()).unwrap(),
        ObjectKind::Instance
    );
    heap.delete_attribute(Value::Object(base), "__abstractmethods__")
        .unwrap();
    assert!(heap.call(base, CallArgs::default()).is_ok());
}
#[test]
fn virtual_registration_invalidates_negative_cache_and_reset_preserves_positive_until_clear() {
    let mut heap = Heap::new();
    let (_meta, meta) = setup(&mut heap);
    let object = heap.builtin_type(BuiltinType::Object).unwrap();
    let base = class(&heap, "Base", vec![object], Some(meta));
    let _base = heap.root(Value::Object(base)).unwrap();
    heap.abc_initialize(base).unwrap();
    let other = class(&heap, "Other", vec![object], None);
    let _other = heap.root(Value::Object(other)).unwrap();
    assert!(!heap.abc_subclasscheck(base, Value::Object(other)).unwrap());
    let before = heap.abc_cache_token().unwrap();
    assert_eq!(
        heap.abc_register(base, Value::Object(other)).unwrap(),
        Value::Object(other)
    );
    assert_eq!(heap.abc_cache_token().unwrap(), before + 1);
    assert!(heap.abc_subclasscheck(base, Value::Object(other)).unwrap());
    heap.abc_register(base, Value::Object(other)).unwrap();
    assert_eq!(heap.abc_cache_token().unwrap(), before + 1);
    let child = class(&heap, "Child", vec![other], None);
    let _child = heap.root(Value::Object(child)).unwrap();
    assert!(heap.abc_subclasscheck(base, Value::Object(child)).unwrap());
    heap.abc_reset_registry(base).unwrap();
    assert!(!heap.abc_subclasscheck(base, Value::Object(other)).unwrap());
    assert!(heap.abc_subclasscheck(base, Value::Object(child)).unwrap());
    heap.abc_reset_caches(base).unwrap();
    assert!(!heap.abc_subclasscheck(base, Value::Object(child)).unwrap());
    assert!(
        heap.abc_register(base, Value::Object(object))
            .err()
            .unwrap()
            .to_string()
            .contains("inheritance cycle")
    );
}
#[test]
fn all_registry_and_cache_handles_are_weak_and_generation_checked() {
    let mut heap = Heap::new();
    let (_meta, meta) = setup(&mut heap);
    let object = heap.builtin_type(BuiltinType::Object).unwrap();
    let base = class(&heap, "Base", vec![object], Some(meta));
    let base_root = heap.root(Value::Object(base)).unwrap();
    heap.abc_initialize(base).unwrap();
    let registered = class(&heap, "Registered", vec![object], None);
    let registered_root = heap.root(Value::Object(registered)).unwrap();
    heap.abc_register(base, Value::Object(registered)).unwrap();
    assert!(
        heap.abc_subclasscheck(base, Value::Object(registered))
            .unwrap()
    );
    let rejected = class(&heap, "Rejected", vec![object], None);
    let rejected_root = heap.root(Value::Object(rejected)).unwrap();
    assert!(
        !heap
            .abc_subclasscheck(base, Value::Object(rejected))
            .unwrap()
    );
    drop(registered_root);
    drop(rejected_root);
    heap.collect().unwrap();
    assert!(heap.kind(registered).is_err());
    assert!(heap.kind(rejected).is_err());
    let recycled = class(&heap, "Recycled", vec![object], None);
    let _recycled = heap.root(Value::Object(recycled)).unwrap();
    assert!(
        !heap
            .abc_subclasscheck(base, Value::Object(recycled))
            .unwrap()
    );
    drop(base_root);
    heap.collect().unwrap();
    assert!(
        heap.kind(base).is_err(),
        "ABC bookkeeping retained its owner"
    );
}
#[test]
fn dump_holds_real_reference_objects_while_referents_and_abc_owners_remain_weak() {
    let mut heap = Heap::new();
    let (_meta, meta) = setup(&mut heap);
    let object = heap.builtin_type(BuiltinType::Object).unwrap();
    let base = class(&heap, "Base", vec![object], Some(meta));
    let _base = heap.root(Value::Object(base)).unwrap();
    heap.abc_initialize(base).unwrap();
    let other = class(&heap, "Other", vec![object], None);
    let other_root = heap.root(Value::Object(other)).unwrap();
    heap.abc_register(base, Value::Object(other)).unwrap();
    let module = heap.import_module("_abc").unwrap();
    let module = module.get().unwrap().object().unwrap();
    let dump = heap
        .get_attribute(Value::Object(module), "_get_dump")
        .unwrap();
    let dump = dump.get().unwrap().object().unwrap();
    let call = || CallArgs {
        arguments: vec![Argument::Positional(Value::Object(base))],
    };
    let snapshot = heap.call(dump, call()).unwrap();
    let tuple = heap
        .tuple_items(snapshot.get().unwrap().object().unwrap())
        .unwrap();
    let set = tuple[0].object().unwrap();
    let references = heap.set_items(set).unwrap();
    assert_eq!(references.len(), 1);
    let reference = references[0].object().unwrap();
    assert_eq!(heap.kind(reference).unwrap(), ObjectKind::WeakReference);
    assert_eq!(
        heap.weak_reference_target(reference)
            .unwrap()
            .get()
            .unwrap(),
        Value::Object(other)
    );
    drop(other_root);
    heap.collect().unwrap();
    assert!(heap.kind(other).is_err());
    assert_eq!(
        heap.weak_reference_target(reference)
            .unwrap()
            .get()
            .unwrap(),
        Value::None
    );
    let fresh = heap.abc_dump_snapshot(base).unwrap();
    let fresh = heap
        .tuple_items(fresh.get().unwrap().object().unwrap())
        .unwrap();
    assert_eq!(heap.set_len(fresh[0].object().unwrap()).unwrap(), 0);
    assert_eq!(heap.set_len(set).unwrap(), 1);
    drop(snapshot);
    heap.collect().unwrap();
    assert!(heap.kind(reference).is_err());
}
#[test]
fn hook_callbacks_can_collect_and_errors_keep_identity_without_cache_mutation() {
    let mut heap = Heap::new();
    let (_meta, meta) = setup(&mut heap);
    let object = heap.builtin_type(BuiltinType::Object).unwrap();
    let base = class(&heap, "Hook", vec![object], Some(meta));
    let _base = heap.root(Value::Object(base)).unwrap();
    let counter = heap.cell(Some(Value::from(0))).unwrap();
    let _counter = heap.root(Value::Object(counter)).unwrap();
    let callback = heap
        .function(NativeFunction {
            code: collecting_hook,
            environment: Some(counter),
            metadata: FunctionMetadata {
                name: "hook".into(),
                signature: signature(&["cls", "subject"]),
                ..Default::default()
            },
        })
        .unwrap();
    let callback = heap.class_method(callback).unwrap();
    heap.set_attr(base, "__subclasshook__", Value::Object(callback))
        .unwrap();
    heap.abc_initialize(base).unwrap();
    let subject = class(&heap, "Subject", vec![object], None);
    let _subject = heap.root(Value::Object(subject)).unwrap();
    assert!(
        heap.abc_subclasscheck(base, Value::Object(subject))
            .unwrap()
    );
    assert!(
        heap.abc_subclasscheck(base, Value::Object(subject))
            .unwrap()
    );
    assert_eq!(heap.cell_get(counter).unwrap(), Some(Value::from(1)));
    heap.abc_reset_caches(base).unwrap();
    assert!(
        heap.abc_subclasscheck(base, Value::Object(subject))
            .unwrap()
    );
    assert_eq!(heap.cell_get(counter).unwrap(), Some(Value::from(2)));
    let error = heap
        .builtin_exception(
            BuiltinType::ValueError,
            vec![Value::from("same error")],
            None,
        )
        .unwrap();
    let _error = heap.root(Value::Object(error)).unwrap();
    let callback = heap
        .function(NativeFunction {
            code: raising_hook,
            environment: Some(error),
            metadata: FunctionMetadata {
                name: "raising".into(),
                signature: signature(&["cls", "subject"]),
                ..Default::default()
            },
        })
        .unwrap();
    let callback = heap.class_method(callback).unwrap();
    heap.set_attr(base, "__subclasshook__", Value::Object(callback))
        .unwrap();
    heap.abc_reset_caches(base).unwrap();
    for _ in 0..2 {
        assert_eq!(
            heap.abc_subclasscheck(base, Value::Object(subject)),
            Err(RuntimeError::Raised(error))
        );
        heap.clear_exception(error).unwrap();
    }
}
#[test]
fn retained_callback_and_dump_do_not_keep_their_abc_or_original_cache_set_alive() {
    let mut heap=Heap::new();let(_meta,meta)=setup(&mut heap);let object=heap.builtin_type(BuiltinType::Object).unwrap();
    let base=class(&heap,"Base",vec![object],Some(meta));let base_root=heap.root(Value::Object(base)).unwrap();heap.abc_initialize(base).unwrap();
    let other=class(&heap,"Other",vec![object],None);let _other=heap.root(Value::Object(other)).unwrap();heap.abc_register(base,Value::Object(other)).unwrap();
    let snapshot=heap.abc_dump_snapshot(base).unwrap();let info=heap.tuple_items(snapshot.get().unwrap().object().unwrap()).unwrap();let reference=heap.set_items(info[0].object().unwrap()).unwrap()[0].clone();
    let callback=heap.get_attribute(reference,"__callback__").unwrap();let callback_handle=callback.get().unwrap().object().unwrap();let owner=heap.get_attribute(callback.get().unwrap(),"__self__").unwrap();let owner=owner.get().unwrap().object().unwrap();assert!(heap.weak_reference_target(owner).unwrap().get().unwrap().object().is_some());
    drop(base_root);heap.collect().unwrap();assert!(heap.kind(base).is_err());assert_eq!(heap.weak_reference_target(owner).unwrap().get().unwrap(),Value::None);
    let unhashable=heap.list(vec![]).unwrap();assert_eq!(heap.call(callback_handle,CallArgs{arguments:vec![Argument::Positional(Value::Object(unhashable))]}).unwrap().get().unwrap(),Value::None);
}
#[test]
fn registry_iteration_roots_references_but_not_unvisited_referents_during_callbacks() {
    let mut heap=Heap::new();let(_meta,meta)=setup(&mut heap);let object=heap.builtin_type(BuiltinType::Object).unwrap();let typ=heap.builtin_type(BuiltinType::Type).unwrap();
    let base=class(&heap,"Base",vec![object],Some(meta));let _base=heap.root(Value::Object(base)).unwrap();heap.abc_initialize(base).unwrap();let subject=class(&heap,"Subject",vec![object],None);let _subject=heap.root(Value::Object(subject)).unwrap();
    let holder=heap.cell(None).unwrap();let _holder=heap.root(Value::Object(holder)).unwrap();let env=heap.dict().unwrap();let _env=heap.root(Value::Object(env)).unwrap();heap.dict_set(env,Value::from("holder"),Value::Object(holder)).unwrap();heap.dict_set(env,Value::from("subject"),Value::Object(subject)).unwrap();
    let checker_meta=class(&heap,"CheckingMeta",vec![typ],Some(typ));let _checker_meta=heap.root(Value::Object(checker_meta)).unwrap();let checker=heap.function(NativeFunction{code:collecting_subclass_check,environment:Some(env),metadata:FunctionMetadata{name:"checking".into(),signature:signature(&["cls","subject"]),..Default::default()}}).unwrap();heap.set_attr(checker_meta,"__subclasscheck__",Value::Object(checker)).unwrap();
    let first=class(&heap,"First",vec![object],Some(checker_meta));let _first=heap.root(Value::Object(first)).unwrap();heap.abc_register(base,Value::Object(first)).unwrap();let second=class(&heap,"Second",vec![object],None);let second_root=heap.root(Value::Object(second)).unwrap();heap.abc_register(base,Value::Object(second)).unwrap();heap.cell_set(holder,Some(Value::Object(second))).unwrap();drop(second_root);
    assert!(!heap.abc_subclasscheck(base,Value::Object(subject)).unwrap());assert!(heap.kind(second).is_err(),"snapshot made all registered classes strong before visiting them");
}
