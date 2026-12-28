//! The actual private _thread exception hook and its immutable tuple payload.
//! The class is a mutable, final heap type, matching CPython's struct sequence.
//! No source evaluation, spawned Python thread, or replacement traceback VM.
use crate::*;
use crate::member_descriptors::{MemberDescriptorInfo, MemberStorage};

const CLASS_KEY: &str = "_thread._ExceptHookArgs";
const FIELDS: [&str; 4] = ["exc_type", "exc_value", "exc_traceback", "thread"];
const TYPE_DOC: &str = "ExceptHookArgs\n\nType used to pass arguments to threading.excepthook.";

pub(super) fn install(heap: &mut Heap, module: ObjectHandle) -> RuntimeResult<()> {
    let class = args_class(heap)?;
    heap.set_attr(module, "_ExceptHookArgs", Value::Object(class))?;
    // Capture the actual sys module rather than resolving a later replacement
    // of sys.modules['sys']. __self__ remains the real _thread module.
    let sys = heap.ensure_sys_module()?;
    let sys = sys.get()?.object().filter(|h| heap.kind(*h) == Ok(ObjectKind::Module))
        .ok_or(RuntimeError::Unsupported("native _thread exception hook requires the actual sys module"))?;
    let hook = heap.builtin_function(NativeFunction {
        code: excepthook,
        environment: Some(sys),
        metadata: FunctionMetadata {
            name: "_excepthook".into(), qualname: "_excepthook".into(), module: "_thread".into(),
            signature: Signature { varargs: Some("args".into()), varkw: Some("kwargs".into()), ..Default::default() },
            ..Default::default()
        },
    })?;
    let _hook = heap.root(Value::Object(hook))?;
    heap.bind_builtin_receiver(hook, Value::Object(module))?;
    heap.store_native_method_doc(hook, Some("Handle uncaught Thread.run() exception.".into()))?;
    heap.store_native_method_text_signature(hook, Some("($module, args, /)".into()))?;
    heap.set_attr(module, "_excepthook", Value::Object(hook))
}

fn args_class(heap: &mut Heap) -> RuntimeResult<ObjectHandle> {
    if let Some(class) = heap.cached_native_class(CLASS_KEY)? { return Ok(class); }
    let class = heap.type_object(TypeMetadata {
        name: "_ExceptHookArgs".into(), module: "_thread".into(),
        bases: vec![heap.builtin_type(BuiltinType::Tuple)?],
    })?;
    let _class = heap.root(Value::Object(class))?;
    heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type)?))?;
    let namespace = heap.dict()?;
    let _namespace = heap.root(Value::Object(namespace))?;
    heap.dict_set(namespace, Value::from("__slots__"), Value::Object(heap.tuple(vec![])?))?;
    heap.configure_type_slots(class, namespace)?;
    heap.cache_native_class(CLASS_KEY, class)?;
    heap.set_attr(class, "__module__", Value::from("_thread"))?;
    heap.set_attr(class, "__doc__", Value::from(TYPE_DOC))?;
    for (name, count) in [("n_fields", 4), ("n_sequence_fields", 4), ("n_unnamed_fields", 0)] {
        heap.set_attr(class, name, Value::from(count))?;
    }
    heap.set_attr(class, "__match_args__", Value::Object(heap.tuple(FIELDS.into_iter().map(Value::from).collect())?))?;
    let descriptions = ["Exception type", "Exception value", "Exception traceback", "Thread"];
    for (index, (field, description)) in FIELDS.into_iter().zip(descriptions).enumerate() {
        let descriptor = heap.allocate_member_descriptor(MemberDescriptorInfo {
            owner: class, name: field.into(), name_value: Value::from(field),
            storage: MemberStorage::TupleItem(index, description), qualname: None,
        })?;
        heap.set_attr(class, field, Value::Object(descriptor))?;
    }
    let new = heap.builtin_function(NativeFunction {
        code: construct, environment: Some(class),
        metadata: FunctionMetadata {
            name: "__new__".into(), qualname: "_ExceptHookArgs.__new__".into(), module: "_thread".into(),
            signature: Signature { varargs: Some("args".into()), varkw: Some("kwargs".into()), ..Default::default() },
            ..Default::default()
        },
    })?;
    let _new = heap.root(Value::Object(new))?;
    heap.bind_builtin_receiver(new, Value::Object(class))?;
    heap.set_attribute(Value::Object(new), "__module__", Value::None)?;
    heap.store_native_method_doc(new, Some("Create and return a new object.  See help(type) for accurate signature.".into()))?;
    heap.store_native_method_text_signature(new, Some("($type, *args, **kwargs)".into()))?;
    heap.set_attr(class, "__new__", Value::Object(new))?;
    for (name, code) in [("__repr__", representation as NativeCode), ("__reduce__", reduce), ("__replace__", replace)] {
        let descriptor = if name == "__repr__" { heap.slot_wrapper_descriptor(class, name, Some("Return repr(self)."), code)? }
            else { heap.method_descriptor(class, name, if name == "__replace__" {Some("Return a copy of the structure with new values for the specified fields.")} else {None}, code)? };
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    Ok(class)
}

fn construct(heap: &mut Heap, environment: Option<ObjectHandle>, mut call: BoundCall) -> RuntimeResult<Value> {
    let owner = environment.expect("native struct-sequence constructor owner");
    let value = call.varargs.first().ok_or_else(|| RuntimeError::TypeError(
        "_thread._ExceptHookArgs.__new__(): not enough arguments".into()))?;
    let class = match value.object().filter(|h| heap.kind(*h) == Ok(ObjectKind::Type)) {
        Some(class) => class,
        None => {
            let name = heap.type_metadata(heap.type_of(value)?)?.name;
            return Err(RuntimeError::TypeError(format!("_thread._ExceptHookArgs.__new__(X): X is not a type object ({name})")));
        }
    };
    if class != owner {
        let name = heap.type_metadata(class)?.name;
        return Err(RuntimeError::TypeError(format!("_thread._ExceptHookArgs.__new__({name}): {name} is not a subtype of _thread._ExceptHookArgs")));
    }
    call.varargs.remove(0);
    let arguments = CallArgs { arguments: call.varargs.into_iter().map(Argument::Positional)
        .chain(call.varkw.into_iter().map(|(name, value)| Argument::Keyword(name, value))).collect() };
    let call = Signature {
        parameters: vec![Parameter::required("sequence", ParameterKind::PositionalOrKeyword), Parameter::defaulted("dict", ParameterKind::PositionalOrKeyword, Value::None)],
        ..Default::default()
    }.bind(&arguments).map_err(|error| RuntimeError::TypeError(match error {
        BindError::MissingRequired(_) => "structseq() missing required argument 'sequence' (pos 1)".into(),
        BindError::TooManyPositional { supplied, .. } => format!("structseq() takes at most 2 arguments ({supplied} given)"),
        BindError::UnexpectedKeyword(name) => format!("structseq() got an unexpected keyword argument '{name}'"),
        BindError::MultipleValues(name) => format!("argument for structseq() given by name ('{name}') and position ({})", if name == "sequence" {1} else {2}),
        other => format!("{other:?}"),
    }))?;
    let sequence = call.get("sequence").unwrap().clone();
    let _sequence = heap.root(sequence.clone())?;
    let dictionary = call.get("dict").unwrap().clone();
    let _dictionary = heap.root(dictionary.clone())?;
    let dictionary_given = arguments.arguments.iter().filter(|a| matches!(a, Argument::Positional(_))).count() > 1
        || arguments.arguments.iter().any(|a| matches!(a, Argument::Keyword(name, _) if name == "dict"));
    if dictionary_given && !dictionary.object().is_some_and(|h| heap.kind(h) == Ok(ObjectKind::Dict)) {
        return Err(RuntimeError::TypeError("_thread._ExceptHookArgs() takes a dict as second arg, if any".into()));
    }
    let values = sequence_values(heap, sequence)?;
    if values.len() != 4 {
        return Err(RuntimeError::TypeError(format!("_thread._ExceptHookArgs() takes a 4-sequence ({}-sequence given)", values.len())));
    }
    if let Some(dictionary) = dictionary.object() {
        if !heap.dict_items(dictionary)?.is_empty() {
            return Err(RuntimeError::TypeError("_thread._ExceptHookArgs() got duplicate or unexpected field name(s)".into()));
        }
    }
    Ok(Value::Object(heap.tuple_subtype(class, values)?))
}

fn sequence_values(heap: &Heap, sequence: Value) -> RuntimeResult<Vec<Value>> {
    if let Some(handle) = sequence.object() {
        match heap.kind(handle)? {
            ObjectKind::Tuple if heap.tuple_native_class(handle)?.is_none() => return heap.tuple_items(handle),
            ObjectKind::List if heap.list_native_class(handle)?.is_none() => return heap.list_items(handle),
            _ => {}
        }
    }
    // PySequence_Fast obtains an iterator, then list(iterator). Only the first
    // iterator acquisition replaces a TypeError with the constructor message.
    let first = match get_iterator(heap, sequence) {
        Ok(iterator) => iterator,
        Err(error) if heap.error_matches(&error, BuiltinType::TypeError)? => {
            if let RuntimeError::Raised(exception) = error { heap.clear_exception(exception)?; }
            return Err(RuntimeError::TypeError("constructor requires a sequence".into()));
        }
        Err(error) => return Err(error),
    };
    let iterator = get_iterator(heap, first.get()?)?;
    iterable_length_hint(heap, &first.get()?)?;
    let mut roots = Vec::new();
    let mut values = Vec::new();
    while let Some(value) = iterator_next(heap, &iterator.get()?)? {
        values.push(value.get()?); roots.push(value);
    }
    Ok(values)
}

fn receiver(heap: &Heap, environment: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    let value = heap.native_method_receiver(environment)?;
    let class = heap.cached_native_class(CLASS_KEY)?.ok_or(RuntimeError::Unsupported("native thread argument class is not installed"))?;
    value.object().filter(|h| heap.kind(*h) == Ok(ObjectKind::Tuple) && heap.type_of(&value) == Ok(class))
        .ok_or_else(|| RuntimeError::TypeError("expected _thread._ExceptHookArgs instance".into()))
}
fn no_arguments(call: &BoundCall, name: &str) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {return Err(RuntimeError::TypeError(format!("_ExceptHookArgs.{name}() takes no keyword arguments")));}
    if !call.varargs.is_empty() {return Err(RuntimeError::TypeError(format!("_ExceptHookArgs.{name}() takes no arguments ({} given)", call.varargs.len())));}
    Ok(())
}
fn representation(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(&call, "__repr__")?;
    let handle = receiver(heap, environment)?;
    let values = heap.tuple_items(handle)?;
    let roots = values.iter().map(|v| heap.root(v.clone())).collect::<RuntimeResult<Vec<_>>>()?;
    let fields = FIELDS.into_iter().zip(roots).map(|(name, root)| Ok(format!("{name}={}", representation_value(heap, &root.get()?)?))).collect::<RuntimeResult<Vec<_>>>()?;
    Ok(Value::from(format!("_thread._ExceptHookArgs({})", fields.join(", "))))
}
fn reduce(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments(&call, "__reduce__")?;
    let handle = receiver(heap, environment)?;
    let class = heap.type_of(&Value::Object(handle))?;
    let fields = heap.root(Value::Object(heap.tuple(heap.tuple_items(handle)?)?))?;
    let dictionary = heap.root(Value::Object(heap.dict()?))?;
    let args = heap.root(Value::Object(heap.tuple(vec![fields.get()?, dictionary.get()?])?))?;
    Ok(Value::Object(heap.tuple(vec![Value::Object(class), args.get()?])?))
}
fn replace(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varargs.is_empty() {return Err(RuntimeError::TypeError("__replace__() takes no positional arguments".into()));}
    let handle = receiver(heap, environment)?;
    let mut values = heap.tuple_items(handle)?;
    let mut roots = values.iter().map(|v| heap.root(v.clone())).collect::<RuntimeResult<Vec<_>>>()?;
    let unknown = call.varkw.iter().filter(|(name, _)| !FIELDS.contains(&name.as_str()))
        .map(|(name, _)| Value::from(name.as_str())).collect::<Vec<_>>();
    if !unknown.is_empty() {
        let names = heap.root(Value::Object(heap.list(unknown)?))?;
        return Err(RuntimeError::TypeError(format!("Got unexpected field name(s): {}", representation_value(heap, &names.get()?)?)));
    }
    for (name, value) in call.varkw {
        let index = FIELDS.iter().position(|field| *field == name).expect("validated field");
        roots.push(heap.root(value.clone())?); values[index] = value;
    }
    Ok(Value::Object(heap.tuple_subtype(heap.type_of(&Value::Object(handle))?, values)?))
}

fn write_raw(heap: &mut Heap, stream: Value, value: Value) -> RuntimeResult<()> {
    // PyFile_WriteObject acquires write before calling an object's __str__.
    let _stream = heap.root(stream.clone())?;
    let _value = heap.root(value.clone())?;
    let method = heap.get_attribute(stream, "write")?;
    let text = string_value(heap, &value)?;
    let mut args = CallArgs::default(); args.positional(Value::from(text));
    heap.call_value(method.get()?, args)?;
    Ok(())
}
fn excepthook(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {return Err(RuntimeError::TypeError("_thread._excepthook() takes no keyword arguments".into()));}
    if call.varargs.len() != 1 {return Err(RuntimeError::TypeError(format!("_thread._excepthook() takes exactly one argument ({} given)", call.varargs.len())));}
    let argument = call.varargs[0].clone();
    let class = heap.cached_native_class(CLASS_KEY)?.ok_or(RuntimeError::Unsupported("native thread argument class is absent"))?;
    let handle = argument.object().filter(|h| heap.kind(*h) == Ok(ObjectKind::Tuple) && heap.type_of(&argument) == Ok(class))
        .ok_or_else(|| RuntimeError::TypeError("_thread.excepthook argument type must be ExceptHookArgs".into()))?;
    let _argument = heap.root(argument)?;
    let fields = heap.tuple_items(handle)?;
    let [exc_type, exc_value, traceback, thread] = fields.as_slice() else {
        return Err(RuntimeError::Unsupported("thread exception arguments have an invalid native tuple layout"));
    };
    let _roots = fields.iter().map(|v| heap.root(v.clone())).collect::<RuntimeResult<Vec<_>>>()?;
    if *exc_type == Value::Object(heap.builtin_type(BuiltinType::SystemExit)?) {return Ok(Value::None);}
    let sys = environment.expect("_thread hook captured sys module");
    let mut stream = heap.get_attr(sys, "stderr")?.unwrap_or(Value::None);
    if stream == Value::None {
        if *thread == Value::None {return Ok(Value::None);}
        stream = heap.get_attribute(thread.clone(), "_stderr")?.get()?;
        if stream == Value::None {return Ok(Value::None);}
    }
    let _stream = heap.root(stream.clone())?;
    write_raw(heap, stream.clone(), Value::from("Exception in thread "))?;
    let name = if *thread == Value::None {None} else {
        match heap.get_attribute(thread.clone(), "name") {
            Ok(value) => Some(value),
            Err(error) if heap.import_attribute_missing(&error)? => None,
            Err(error) => return Err(error),
        }
    };
    let name = match name {Some(name) => name.get()?, None => Value::from(super::native_thread_ident().to_string())};
    write_raw(heap, stream.clone(), name)?;
    write_raw(heap, stream.clone(), Value::from(":\n"))?;
    if *exc_value == Value::None {
        write_raw(heap, stream.clone(), Value::from("NoneType: None\n"))?;
        write_raw(heap, stream.clone(), Value::from(""))?;
        crate::native_sys_stdio::flush_stream(heap, stream)?;
    } else if exc_value.object().is_some_and(|h| heap.kind(h) == Ok(ObjectKind::Exception)) {
        if *traceback != Value::None && !traceback.object().is_some_and(|h| heap.is_traceback(h) == Ok(true)) {
            return Err(RuntimeError::Unsupported("thread exception display requires an actual native traceback or None"));
        }
        crate::native_sys_stdio::write_exception(heap, stream, exc_value.clone(), traceback.clone(), "")?;
    } else {
        write_raw(heap, stream.clone(), Value::from("TypeError: print_exception(): Exception expected for value, "))?;
        let name = heap.type_metadata(heap.type_of(exc_value)?)?.name;
        write_raw(heap, stream.clone(), Value::from(name))?;
        write_raw(heap, stream.clone(), Value::from(" found\n"))?;
        crate::native_sys_stdio::flush_stream(heap, stream.clone())?;
        crate::native_sys_stdio::flush_stream(heap, stream)?;
    }
    Ok(Value::None)
}
