//! The native registry used by the original codecs and encodings modules.
use crate::modules::RegisteredModule;
use crate::*;
use std::rc::Rc;

mod conversion;
mod errors;
mod unicode_escape;

const MODULE: &str = "_codecs";

pub(crate) fn unicode_escape_bytes(text: &str) -> Vec<u8> {
    unicode_escape::encode_scalars(text)
}

pub(crate) fn definition() -> RegisteredModule {
    RegisteredModule::Native {
        spec: ModuleSpec {
            name: MODULE.into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize,
        provenance: ModuleProvenance::default(),
    }
}

#[derive(Clone, Copy)]
struct Registry {
    searches: ObjectHandle,
    cache: ObjectHandle,
    errors: ObjectHandle,
    omitted: ObjectHandle,
}

impl Registry {
    fn from_environment(heap: &Heap, environment: Option<ObjectHandle>) -> RuntimeResult<Self> {
        let environment = environment.expect("codec registry function environment");
        let values = heap.tuple_items(environment)?;
        Ok(Self {
            searches: values[0].object().expect("codec search list"),
            cache: values[1].object().expect("codec cache"),
            errors: values[2].object().expect("codec error registry"),
            omitted: values[3].object().expect("codec optional argument sentinel"),
        })
    }

    fn lookup(self, heap: &mut Heap, encoding: &str) -> RuntimeResult<RootGuard> {
        ensure_standard_search(heap)?;
        let name = Value::from(crate::text_codecs::normalize_encoding(encoding, '_'));
        if let Some(entry) = heap.dict_get(self.cache, &name)? {
            return heap.root(entry);
        }
        let searches = heap.list_items(self.searches)?;
        let searches = searches
            .into_iter()
            .map(|value| heap.root(value))
            .collect::<RuntimeResult<Vec<_>>>()?;
        for search in searches {
            let result = invoke(heap, search.get()?, [name.clone()])?;
            let entry = result.get()?;
            if entry == Value::None {
                continue;
            }
            checked_tuple(heap, &entry, 4, "codec search functions must return 4-tuples")?;
            heap.dict_set(self.cache, name, entry)?;
            return Ok(result);
        }
        Err(lookup_error(heap, format!("unknown encoding: {encoding}"))?)
    }

    fn error_handler(self, heap: &Heap, name: &str) -> RuntimeResult<Value> {
        match heap.dict_get(self.errors, &Value::from(name))? {
            Some(handler) => Ok(handler),
            None => Err(lookup_error(
                heap,
                format!("unknown error handler name '{name}'"),
            )?),
        }
    }
}

fn ensure_standard_search(heap: &mut Heap) -> RuntimeResult<()> {
    // The original encodings initializer reenters register() through codecs.
    // The import cache returns that partially initialized package to this call.
    if heap.module_child_provider("encodings")? {
        heap.import_module("encodings")?;
    }
    Ok(())
}

fn initialize(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment.expect("native _codecs module initializer");
    let searches = heap.root(Value::Object(heap.list(Vec::new())?))?;
    let cache = heap.root(Value::Object(heap.dict()?))?;
    let handlers = heap.root(Value::Object(heap.dict()?))?;
    let omitted = heap.root(Value::Object(heap.tuple(Vec::new())?))?;
    let state = heap.root(Value::Object(heap.tuple(vec![
        searches.get()?, cache.get()?, handlers.get()?, omitted.get()?,
    ])?))?;
    let state_handle = state.get()?.object().expect("codec registry tuple");

    let positional = ParameterKind::PositionalOnly;
    let required = |name| vec![Parameter::required(name, positional)];
    let contract = || -> RuntimeResult<Vec<Parameter>> {
        let named = ParameterKind::PositionalOrKeyword;
        Ok(vec![
            Parameter::required("obj", named),
            Parameter::defaulted("encoding", named, omitted.get()?),
            Parameter::defaulted("errors", named, omitted.get()?),
        ])
    };
    for (name, code, parameters) in [
        ("register", register as NativeCode, required("search_function")),
        ("unregister", unregister, required("search_function")),
        ("lookup", lookup, required("encoding")),
        ("encode", encode, contract()?),
        ("decode", decode, contract()?),
        (
            "register_error",
            register_error,
            vec![
                Parameter::required("errors", positional),
                Parameter::required("handler", positional),
            ],
        ),
        ("lookup_error", get_error, required("name")),
    ] {
        let function = function(heap, name, Some(state_handle), code, parameters)?;
        heap.set_attr(module, name, function)?;
    }
    errors::initialize(heap, Registry::from_environment(heap, Some(state_handle))?)?;
    conversion::initialize(heap, module, state_handle)?;
    unicode_escape::initialize(heap, module, state_handle)?;
    Ok(Value::None)
}

fn function(
    heap: &Heap,
    name: &str,
    environment: Option<ObjectHandle>,
    code: NativeCode,
    parameters: Vec<Parameter>,
) -> RuntimeResult<Value> {
    let handle = heap.builtin_function(NativeFunction {
        code,
        environment,
        metadata: FunctionMetadata {
            name: name.into(),
            qualname: name.into(),
            module: MODULE.into(),
            signature: Signature {
                parameters,
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    Ok(Value::Object(handle))
}

fn argument(call: &BoundCall, name: &str) -> Value {
    call.get(name).expect("bound codec argument").clone()
}

fn name_arg(heap: &Heap, value: &Value, argument: &str) -> RuntimeResult<Rc<str>> {
    let text = heap.native_unicode(value)?.ok_or_else(|| {
        RuntimeError::TypeError(format!("codec {argument} must be str"))
    })?;
    if text.contains('\0') {
        return Err(RuntimeError::ValueError("embedded null character".into()));
    }
    Ok(text)
}

fn lookup_error(heap: &Heap, message: String) -> RuntimeResult<RuntimeError> {
    let error = heap.builtin_exception(BuiltinType::LookupError, vec![Value::from(message)], None)?;
    heap.raise(error)
}

fn checked_tuple(
    heap: &Heap,
    value: &Value,
    length: usize,
    message: &str,
) -> RuntimeResult<Vec<Value>> {
    if let Some(handle) = value.object() {
        let class = heap.type_of(value)?;
        if heap.is_subclass(class, heap.builtin_type(BuiltinType::Tuple)?)? {
            let items = heap.tuple_items(handle)?;
            if items.len() == length {
                return Ok(items);
            }
        }
    }
    Err(RuntimeError::TypeError(message.into()))
}

fn invoke(
    heap: &mut Heap,
    function: Value,
    arguments: impl IntoIterator<Item = Value>,
) -> RuntimeResult<RootGuard> {
    heap.call_value(
        function,
        CallArgs {
            arguments: arguments.into_iter().map(Argument::Positional).collect(),
        },
    )
}

pub(crate) fn encode_single_byte(
    heap: &mut Heap,
    value: Value,
    text: &str,
    encoding: &str,
    errors: Rc<str>,
) -> RuntimeResult<Option<Value>> {
    let (codec, export) = match encoding {
        "ascii" | "us-ascii" | "646" | "ansi-x3.4-1968" | "ansi-x3-4-1968"
        | "ansi-x3.4-1986" | "cp367" | "csascii" | "ibm367" | "iso646-us"
        | "iso-646.irv-1991" | "iso-ir-6" | "us" => {
            (conversion::Encoding::Ascii, "ascii_encode")
        }
        "latin-1" | "latin1" | "iso-8859-1" | "iso8859-1" | "8859" | "cp819"
        | "csisolatin1" | "ibm819" | "iso8859" | "iso-8859-1-1987" | "iso-ir-100"
        | "l1" | "latin" => (conversion::Encoding::Latin1, "latin_1_encode"),
        _ => return Ok(None),
    };
    if let Some(bytes) = codec.representable_bytes(text) {
        return Ok(Some(Value::Bytes(bytes)));
    }

    // Use the same Unicode error construction, registered error handlers, and
    // character offsets as the corresponding native codec conversion.
    let _value = heap.root(value.clone())?;
    let module = heap.import_module(MODULE)?;
    let handle = module.get()?.object().expect("native codec module");
    let encoder = heap.get_attr(handle, export)?.ok_or_else(|| {
        RuntimeError::ImportError(format!("native codec export '{export}' is unavailable"))
    })?;
    let result = invoke(heap, encoder, [value, Value::Unicode(errors)])?;
    let mut fields = checked_tuple(
        heap, &result.get()?, 2, "encoder must return a tuple (object, integer)",
    )?.into_iter();
    let data = fields.next().expect("checked encoder result length");
    if !matches!(data, Value::Bytes(_)) {
        let name = heap.type_metadata(heap.type_of(&data)?)?.name;
        return Err(RuntimeError::TypeError(format!(
            "'{encoding}' encoder returned '{name}' instead of 'bytes'; use codecs.encode() to encode to arbitrary types"
        )));
    }
    Ok(Some(data))
}

pub(crate) fn decode_text(
    heap: &mut Heap,
    value: &Value,
    encoding: &str,
    errors: Rc<str>,
) -> RuntimeResult<Value> {
    if heap.native_unicode(value)?.is_some() {
        return Err(RuntimeError::TypeError("decoding str is not supported".into()));
    }
    let bytes = match conversion::bytes(heap, value) {
        Ok(bytes) => bytes,
        Err(RuntimeError::TypeError(_) | RuntimeError::BufferError(_)) => {
            let name = heap.type_metadata(heap.type_of(value)?)?.name;
            return Err(RuntimeError::TypeError(format!(
                "decoding to str: need a bytes-like object, {name} found"
            )));
        }
        Err(error) => return Err(error),
    };
    if bytes.is_empty() {
        return Ok(Value::from(""));
    }

    let module = heap.import_module(MODULE)?;
    let module = module.get()?.object().expect("native codec module");
    let export = |name: &str| {
        heap.get_attr(module, name)?.ok_or_else(|| {
            RuntimeError::ImportError(format!("native codec export '{name}' is unavailable"))
        })
    };
    let normalized = crate::text_codecs::normalize_encoding(encoding, '-');
    let codec = match normalized.as_str() {
        "unicode-escape" => Some(("unicode_escape_decode", true)),
        "utf-8" | "utf8" | "utf" | "u8" | "utf8-ucs2" | "utf8-ucs4" | "cp65001" | "utf-8-sig" => {
            Some(("utf_8_decode", true))
        }
        "ascii" | "us-ascii" | "646" => Some(("ascii_decode", false)),
        "latin1" | "latin-1" | "iso-8859-1" | "iso8859-1" => Some(("latin_1_decode", false)),
        _ => None,
    };
    let data = if normalized == "utf-8-sig" && bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        Value::Bytes(Rc::from(&bytes[3..]))
    } else {
        Value::Bytes(bytes)
    };
    let mut args = vec![data, Value::Unicode(errors)];
    let decoder = if let Some((name, final_chunk)) = codec {
        if final_chunk {
            args.push(Value::Bool(true));
        }
        export(name)?
    } else {
        let lookup = export("lookup")?;
        let info = invoke(heap, lookup, [Value::from(encoding)])?;
        let info = info.get()?;
        let info_fields = checked_tuple(heap, &info, 4, "expected codec information")?;
        if let Some(is_text) = heap.get_attr(info.object().unwrap(), "_is_text_encoding")?
            && !truthy(heap, &is_text)?
        {
            return Err(lookup_error(heap, format!(
                "'{encoding}' is not a text encoding; use codecs.decode() to handle arbitrary codecs"
            ))?);
        }
        info_fields[1].clone()
    };
    let result = invoke(heap, decoder, args)?;
    let fields = checked_tuple(
        heap,
        &result.get()?,
        2,
        "decoder must return a tuple (object, integer)",
    )?;
    if heap.native_unicode(&fields[0])?.is_none() {
        let name = heap.type_metadata(heap.type_of(&fields[0])?)?.name;
        return Err(RuntimeError::TypeError(format!(
            "'{encoding}' decoder returned '{name}' instead of 'str'; use codecs.decode() to decode to arbitrary types"
        )));
    }
    Ok(fields[0].clone())
}

fn register(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let search = argument(&call, "search_function");
    if !heap.annotation_callable(&search)? {
        return Err(RuntimeError::TypeError("argument must be callable".into()));
    }
    ensure_standard_search(heap)?;
    heap.list_append(Registry::from_environment(heap, env)?.searches, search)?;
    Ok(Value::None)
}

fn unregister(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    ensure_standard_search(heap)?;
    let registry = Registry::from_environment(heap, env)?;
    let search = argument(&call, "search_function");
    let mut callbacks = heap.list_items(registry.searches)?;
    if let Some(index) = callbacks.iter().position(|callback| callback == &search) {
        callbacks.remove(index);
        heap.list_replace(registry.searches, callbacks)?;
        for (key, _) in heap.dict_items(registry.cache)? {
            heap.dict_remove(registry.cache, &key)?;
        }
    }
    Ok(Value::None)
}

fn lookup(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let encoding = name_arg(heap, &argument(&call, "encoding"), "encoding")?;
    Registry::from_environment(heap, env)?.lookup(heap, &encoding)?.get()
}

fn encode(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    transform(heap, env, call, 0)
}

fn decode(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    transform(heap, env, call, 1)
}

fn transform(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    index: usize,
) -> RuntimeResult<Value> {
    let registry = Registry::from_environment(heap, env)?;
    let omitted = Value::Object(registry.omitted);
    let encoding = argument(&call, "encoding");
    let encoding = if encoding == omitted {
        Rc::from("utf-8")
    } else {
        name_arg(heap, &encoding, "encoding")?
    };
    let mut arguments = vec![argument(&call, "obj")];
    let errors = argument(&call, "errors");
    if errors != omitted {
        arguments.push(Value::Unicode(name_arg(heap, &errors, "errors")?));
    }
    let entry = registry.lookup(heap, &encoding)?;
    let entry = checked_tuple(heap, &entry.get()?, 4, "expected codec information")?;
    let result = invoke(heap, entry[index].clone(), arguments)?;
    let description = if index == 0 { "encoder" } else { "decoder" };
    let result = checked_tuple(
        heap,
        &result.get()?,
        2,
        &format!("{description} must return a tuple (object, integer)"),
    )?;
    Ok(result[0].clone())
}

fn register_error(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let name = name_arg(heap, &argument(&call, "errors"), "errors")?;
    let handler = argument(&call, "handler");
    if !heap.annotation_callable(&handler)? {
        return Err(RuntimeError::TypeError("handler must be callable".into()));
    }
    heap.dict_set(Registry::from_environment(heap, env)?.errors, Value::Unicode(name), handler)?;
    Ok(Value::None)
}

fn get_error(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let name = name_arg(heap, &argument(&call, "name"), "name")?;
    Registry::from_environment(heap, env)?.error_handler(heap, &name)
}

fn consumed(heap: &Heap, result: Value, count: usize) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.tuple(vec![result, Value::from(count as i64)])?))
}
