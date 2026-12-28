//! dir() over actual namespaces and native/source __dir__ descriptors.
//! This does not manufacture the unimplemented members of CPython builtin types.
use crate::*;

impl Heap {
    /// Object/Type are installed by bootstrap; Module is installed after caching.
    pub(crate) fn initialize_native_dir_type(&self, kind: BuiltinType, class: ObjectHandle) -> RuntimeResult<()> {
        let (code, doc) = match kind {
            BuiltinType::Object => (object_dir as NativeCode, "Default dir() implementation."),
            BuiltinType::Type => (type_dir as NativeCode, "Specialized __dir__ implementation for types."),
            BuiltinType::Module => (module_dir as NativeCode, "__dir__() -> list\nspecialized dir() implementation"),
            _ => return Ok(()),
        };
        let descriptor = self.method_descriptor(class, "__dir__", Some(doc), code)?;
        self.set_attr(class, "__dir__", Value::Object(descriptor))
    }
}

pub(crate) fn builtin_dir(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError("dir() takes no keyword arguments".into()));
    }
    if call.varargs.len() > 1 {
        return Err(RuntimeError::TypeError(format!("dir expected at most 1 argument, got {}", call.varargs.len())));
    }
    let result = match call.varargs.first() {
        None => {
            let locals = crate::frame_builtins::current_locals(heap)?;
            mapping_keys(heap, locals.get()?)?
        }
        Some(receiver) => {
            let _receiver = heap.root(receiver.clone())?;
            // Special lookup bypasses an instance __dir__ shadow and ordinary
            // __getattribute__. The chosen descriptor still binds normally.
            let class = heap.type_of(receiver)?;
            let method = heap.lookup_type_attr(class, "__dir__")?
                .ok_or_else(|| RuntimeError::TypeError("object does not provide __dir__".into()))?;
            let method = heap.descriptor_get(method, Some(receiver.clone()), class)?;
            heap.call_value(method.get()?, CallArgs::default())?
        }
    };
    // A fresh list is required even when a custom hook returns its own list.
    // Do not deduplicate custom hook results; CPython preserves duplicates.
    crate::sorting::builtin_sorted(heap, None, BoundCall {
        varargs: vec![result.get()?], ..Default::default()
    })
}

fn mapping_keys(heap: &mut Heap, mapping: Value) -> RuntimeResult<RootGuard> {
    let _mapping = heap.root(mapping.clone())?;
    if let Some(dictionary) = mapping.object().filter(|h| heap.kind(*h) == Ok(ObjectKind::Dict)) {
        if heap.dictionary_native_class(dictionary)?.is_none() {
            return heap.root(Value::Object(heap.list(heap.dict_items(dictionary)?.into_iter().map(|(key, _)| key).collect())?));
        }
    }
    let method = heap.get_attribute(mapping, "keys")?;
    heap.call_value(method.get()?, CallArgs::default())
}
fn optional_attr(heap: &mut Heap, value: Value, name: &str) -> RuntimeResult<Option<RootGuard>> {
    if value.object().is_none() {
        // The actual unboxed primitive layouts have neither dictionary nor
        // bases. Their class is the same canonical identity used by type().
        return match name {
            "__dict__" | "__bases__" => Ok(None),
            "__class__" => heap.root(Value::Object(heap.type_of(&value)?)).map(Some),
            _ => Err(RuntimeError::Unsupported("this primitive dir lookup is not implemented")),
        };
    }
    match heap.get_attribute(value, name) {
        Ok(value) => Ok(Some(value)),
        Err(error) if heap.import_attribute_missing(&error)? => Ok(None),
        Err(error) => Err(error),
    }
}
fn receiver(heap: &Heap, environment: Option<ObjectHandle>, call: &BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {return Err(RuntimeError::TypeError("__dir__() takes no keyword arguments".into()));}
    if !call.varargs.is_empty() {return Err(RuntimeError::TypeError(format!("__dir__() takes no arguments ({} given)", call.varargs.len())));}
    heap.native_method_receiver(environment)
}
fn dictionary_keys(heap: &Heap, dictionary: ObjectHandle) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.list(heap.dict_items(dictionary)?.into_iter().map(|(key, _)| key).collect())?))
}
fn object_dir(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = receiver(heap, environment, &call)?;
    let _value = heap.root(value.clone())?;
    let names = heap.dict()?;
    let _names = heap.root(Value::Object(names))?;
    // CP copies a genuine dict but ignores a non-dict __dict__ value. The
    // values stay in this temporary dict as well as keys, preserving lifetime
    // during later __class__/metaclass callbacks and collection.
    if let Some(dictionary) = optional_attr(heap, value.clone(), "__dict__")? {
        if let Some(dictionary) = dictionary.get()?.object().filter(|h| heap.kind(*h) == Ok(ObjectKind::Dict)) {
            for (key, value) in heap.dict_items(dictionary)? {heap.dict_set(names, key, value)?;}
        }
    }
    if let Some(class) = optional_attr(heap, value, "__class__")? {
        merge_class_names(heap, names, class)?;
    }
    dictionary_keys(heap, names)
}
fn type_dir(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = receiver(heap, environment, &call)?;
    if !value.object().is_some_and(|h| heap.kind(h) == Ok(ObjectKind::Type)) {
        return Err(RuntimeError::TypeError("type.__dir__ requires a type object".into()));
    }
    let class = heap.root(value)?;
    let names = heap.dict()?;
    let _names = heap.root(Value::Object(names))?;
    // Exclude metaclass dictionaries, just as type.__dir__ does.
    merge_class_names(heap, names, class)?;
    dictionary_keys(heap, names)
}
fn module_dir(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = receiver(heap, environment, &call)?;
    let _value = heap.root(value.clone())?;
    let dictionary = heap.get_attribute(value, "__dict__")?;
    let dictionary = dictionary.get()?.object().filter(|h| heap.kind(*h) == Ok(ObjectKind::Dict))
        .ok_or_else(|| RuntimeError::TypeError("<module>.__dict__ is not a dictionary".into()))?;
    let _dictionary = heap.root(Value::Object(dictionary))?;
    if let Some(function) = heap.dict_get(dictionary, &Value::from("__dir__"))? {
        // A module-global hook is called with no bound module argument.
        return heap.call_value(function, CallArgs::default())?.get();
    }
    dictionary_keys(heap, dictionary)
}

enum ClassWork {
    Visit { class: RootGuard, depth: usize },
    Bases { _class: RootGuard, sequence: RootGuard, index: usize, length: usize, depth: usize },
    Exit(ObjectHandle),
}
fn merge_class_names(heap: &mut Heap, names: ObjectHandle, class: RootGuard) -> RuntimeResult<()> {
    let mut work = vec![ClassWork::Visit {class, depth: 0}];
    let mut active = std::collections::HashSet::new();
    while let Some(task) = work.pop() {
        match task {
            ClassWork::Exit(handle) => {active.remove(&handle);}
            ClassWork::Visit {class, depth} => {
                if let Some(handle) = class.get()?.object() {
                    if !active.insert(handle) {
                        return Err(RuntimeError::Unsupported("dir encountered a cyclic custom class hierarchy"));
                    }
                    work.push(ClassWork::Exit(handle));
                }
                // Physical native type bases are acyclic and this traversal
                // uses no Rust recursion, so ordinary deep classes have no cap.
                // Only user-produced namespace/base graphs need a resource guard.
                let depth = depth + usize::from(dynamic_class_namespace(heap, &class.get()?)?);
                if depth > 32 {
                    return Err(RuntimeError::Unsupported("dir custom class namespace traversal exceeds the native resource boundary"));
                }
                if let Some(dictionary) = optional_attr(heap, class.get()?, "__dict__")? {
                    merge_mapping(heap, names, dictionary.get()?)?;
                }
                if let Some(sequence) = optional_attr(heap, class.get()?, "__bases__")? {
                    let length = crate::length(heap, &sequence.get()?)?;
                    work.push(ClassWork::Bases {_class: class, sequence, index: 0, length, depth});
                }
            }
            ClassWork::Bases {_class, sequence, index, length, depth} => {
                if index < length {
                    let base = get_item(heap, sequence.get()?, Value::Int(index.into()))?;
                    let class = heap.root(base)?;
                    // Fetch each base only when its recursive turn begins; a
                    // custom __bases__ sequence can observe the access order.
                    work.push(ClassWork::Bases {_class, sequence, index: index + 1, length, depth});
                    work.push(ClassWork::Visit {class, depth});
                }
            }
        }
    }
    Ok(())
}
fn dynamic_class_namespace(heap: &Heap, value: &Value) -> RuntimeResult<bool> {
    let Some(handle) = value.object().filter(|h| heap.kind(*h) == Ok(ObjectKind::Type)) else {return Ok(true);};
    let _class = heap.root(Value::Object(handle))?;
    let meta = heap.type_of(value)?;
    let canonical = heap.builtin_type(BuiltinType::Type)?;
    for name in ["__getattribute__", "__dict__", "__bases__"] {
        if heap.lookup_type_attr(meta, name)? != heap.get_attr(canonical, name)? {
            return Ok(true);
        }
    }
    Ok(false)
}
fn merge_mapping(heap: &mut Heap, names: ObjectHandle, mapping: Value) -> RuntimeResult<()> {
    let _mapping = heap.root(mapping.clone())?;
    if let Some(handle) = mapping.object() {
        let dictionary = match heap.kind(handle)? {
            ObjectKind::Dict => {
                // PyDict_Update keeps the fast path only while a dict subtype
                // retains the canonical iterator. Otherwise keys/getitem are
                // observable user operations and must run below.
                let canonical = heap.builtin_type(BuiltinType::Dict)?;
                let native = heap.dictionary_native_class(handle)?;
                if native.is_none() || heap.lookup_type_attr(native.unwrap(), "__iter__")? == heap.get_attr(canonical, "__iter__")? {
                    Some(handle)
                } else {None}
            }
            ObjectKind::MappingProxy => Some(heap.mapping_proxy_dictionary(handle)?),
            _ => None,
        };
        if let Some(dictionary) = dictionary {
            for (key, value) in heap.dict_items(dictionary)? {heap.dict_set(names, key, value)?;}
            return Ok(());
        }
    }
    let keys = mapping_keys(heap, mapping.clone())?;
    let iterator = get_iterator(heap, keys.get()?)?;
    while let Some(key) = iterator_next(heap, &iterator.get()?)? {
        let key = key.get()?;
        let _key = heap.root(key.clone())?;
        let value = get_item(heap, mapping.clone(), key.clone())?;
        heap.dict_set(names, key, value)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(heap: &mut Heap, value: Value) -> RuntimeResult<Vec<Value>> {
        let result = builtin_dir(heap, None, BoundCall {varargs: vec![value], ..Default::default()})?;
        heap.list_items(result.object().unwrap())
    }
    fn hook(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
        Ok(Value::Object(heap.list(vec![Value::from("z"), Value::from("a"), Value::from("a")])?))
    }
    fn none(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {Ok(Value::None)}
    #[test]
    fn namespaces_are_live_and_type_dir_excludes_the_metaclass() {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            let object = heap.builtin_type(BuiltinType::Object)?;
            let base = heap.type_object(TypeMetadata {name:"Base".into(),module:"fixture".into(),bases:vec![object]})?;
            heap.set_attr(base,"inherited",Value::from(1))?;
            let child = heap.type_object(TypeMetadata {name:"Child".into(),module:"fixture".into(),bases:vec![base]})?;
            heap.set_attr(child,"declared",Value::from(2))?;
            let meta = heap.type_object(TypeMetadata {name:"Meta".into(),module:"fixture".into(),bases:vec![heap.builtin_type(BuiltinType::Type)?]})?;
            heap.set_attr(meta,"metaclass_only",Value::from(3))?;
            heap.set_metaclass(child,Some(meta))?;
            let instance = heap.instance(child)?;
            heap.set_attr(instance,"dynamic",Value::from(4))?;
            // An instance shadow is a dictionary key, not the special method.
            heap.set_attr(instance,"__dir__",Value::from(17))?;
            let names=run(heap,Value::Object(instance))?;
            for name in ["inherited","declared","dynamic"] {assert!(names.contains(&Value::from(name)));}
            let names=run(heap,Value::Object(child))?;
            assert!(names.contains(&Value::from("inherited")));
            assert!(!names.contains(&Value::from("metaclass_only")));
            heap.set_attr(base,"later",Value::None)?;
            assert!(run(heap,Value::Object(instance))?.contains(&Value::from("later")));
            let mut deep = base;
            for index in 0..40 {
                deep = heap.type_object(TypeMetadata {name:format!("Deep{index}"),module:"fixture".into(),bases:vec![deep]})?;
            }
            assert!(run(heap,Value::Object(deep))?.contains(&Value::from("later")));
            Ok(())
        }).unwrap();
    }
    #[test]
    fn module_hook_preserves_duplicates_sorts_fresh_values_and_reports_invalid_results() {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            let module = heap.module("dir_module")?;
            heap.set_attr(module,"field",Value::from(1))?;
            assert!(run(heap,Value::Object(module))?.contains(&Value::from("field")));
            let function = heap.function(NativeFunction {code:hook,environment:None,metadata:FunctionMetadata::default()})?;
            heap.set_attr(module,"__dir__",Value::Object(function))?;
            assert_eq!(run(heap,Value::Object(module))?,vec![Value::from("a"),Value::from("a"),Value::from("z")]);
            let function = heap.function(NativeFunction {code:none,environment:None,metadata:FunctionMetadata::default()})?;
            heap.set_attr(module,"__dir__",Value::Object(function))?;
            assert!(matches!(run(heap,Value::Object(module)),Err(RuntimeError::TypeError(_))));
            assert!(matches!(builtin_dir(heap,None,BoundCall {varargs:vec![Value::None,Value::None],..Default::default()}),Err(RuntimeError::TypeError(_))));
            assert!(matches!(builtin_dir(heap,None,BoundCall {varkw:vec![("obj".into(),Value::None)],..Default::default()}),Err(RuntimeError::TypeError(_))));
            Ok(())
        }).unwrap();
    }
}
