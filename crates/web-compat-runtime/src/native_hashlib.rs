//! Digest extensions used by the stock `hashlib` fallback.
use crate::{heap::slots::NativeSlotLayout, modules::RegisteredModule, *};
use num_traits::{Signed, ToPrimitive};
use std::{borrow::Cow, cell::RefCell, fmt, rc::Rc};

mod state;
use state::{BlakeParameters, DigestState};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Algorithm {
    Md5,
    Sha1,
    Sha224,
    Sha256,
    Sha384,
    Sha512,
    Sha3_224,
    Sha3_256,
    Sha3_384,
    Sha3_512,
    Shake128,
    Shake256,
    Blake2b,
    Blake2s,
}

struct HashSpec {
    algorithm: Algorithm,
    module: &'static str,
    name: &'static str,
    class_name: &'static str,
    cache_key: &'static str,
    exported_type_name: Option<&'static str>,
    digest_size: usize,
    block_size: usize,
}

impl HashSpec {
    fn is_xof(&self) -> bool {
        matches!(self.algorithm, Algorithm::Shake128 | Algorithm::Shake256)
    }
    fn is_sha3(&self) -> bool {
        self.module == "_sha3"
    }
    fn is_blake2(&self) -> bool {
        self.module == "_blake2"
    }
    fn salt_size(&self) -> usize {
        self.digest_size / 4
    }
}

macro_rules! hash_spec {
    ($algorithm:ident, $module:literal, $name:literal, $class:literal, $alias:expr, $digest:literal, $block:literal) => {
        HashSpec {
            algorithm: Algorithm::$algorithm,
            module: $module,
            name: $name,
            class_name: $class,
            cache_key: concat!($module, ".", $class),
            exported_type_name: $alias,
            digest_size: $digest,
            block_size: $block,
        }
    };
}

static HASHES: [HashSpec; 14] = [
    hash_spec!(Md5, "_md5", "md5", "md5", Some("MD5Type"), 16, 64),
    hash_spec!(Sha1, "_sha1", "sha1", "sha1", Some("SHA1Type"), 20, 64),
    hash_spec!(
        Sha224,
        "_sha2",
        "sha224",
        "SHA224Type",
        Some("SHA224Type"),
        28,
        64
    ),
    hash_spec!(
        Sha256,
        "_sha2",
        "sha256",
        "SHA256Type",
        Some("SHA256Type"),
        32,
        64
    ),
    hash_spec!(
        Sha384,
        "_sha2",
        "sha384",
        "SHA384Type",
        Some("SHA384Type"),
        48,
        128
    ),
    hash_spec!(
        Sha512,
        "_sha2",
        "sha512",
        "SHA512Type",
        Some("SHA512Type"),
        64,
        128
    ),
    hash_spec!(Sha3_224, "_sha3", "sha3_224", "sha3_224", None, 28, 144),
    hash_spec!(Sha3_256, "_sha3", "sha3_256", "sha3_256", None, 32, 136),
    hash_spec!(Sha3_384, "_sha3", "sha3_384", "sha3_384", None, 48, 104),
    hash_spec!(Sha3_512, "_sha3", "sha3_512", "sha3_512", None, 64, 72),
    hash_spec!(Shake128, "_sha3", "shake_128", "shake_128", None, 0, 168),
    hash_spec!(Shake256, "_sha3", "shake_256", "shake_256", None, 0, 136),
    hash_spec!(Blake2b, "_blake2", "blake2b", "blake2b", None, 64, 128),
    hash_spec!(Blake2s, "_blake2", "blake2s", "blake2s", None, 32, 64),
];

pub(crate) struct HashObject {
    spec: &'static HashSpec,
    output: usize,
    state: RefCell<DigestState>,
}

impl fmt::Debug for HashObject {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HashObject")
            .field("algorithm", &self.spec.name)
            .finish_non_exhaustive()
    }
}

pub(crate) fn definition(name: &'static str) -> RegisteredModule {
    RegisteredModule::Native {
        spec: ModuleSpec {
            name: name.into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize,
        provenance: ModuleProvenance::default(),
    }
}

fn initialize(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = environment.expect("native digest module initializer");
    let module_name = heap.module_name(module)?;
    for (index, spec) in HASHES
        .iter()
        .enumerate()
        .filter(|(_, spec)| spec.module == module_name)
    {
        let class = hash_class(heap, index, spec)?;
        if let Some(alias) = spec.exported_type_name {
            heap.set_attr(module, alias, Value::Object(class))?;
            let constructor = constructor(heap, index, spec, class, false)?;
            let _constructor = heap.root(Value::Object(constructor))?;
            heap.bind_builtin_receiver(constructor, Value::Object(module))?;
            heap.store_native_method_text_signature(
                constructor,
                Some("($module, /, data=b'', *, usedforsecurity=True, string=None)".into()),
            )?;
            heap.set_attr(module, spec.name, Value::Object(constructor))?;
        } else {
            heap.set_attr(module, spec.name, Value::Object(class))?;
        }
        if spec.is_blake2() {
            let prefix = spec.name.to_ascii_uppercase();
            for (name, size) in blake_sizes(spec) {
                heap.set_attr(module, &format!("{prefix}_{name}"), size_value(size))?;
            }
        }
    }
    if module_name == "_sha3" {
        heap.set_attr(module, "implementation", Value::from("RustCrypto"))?;
    }
    Ok(Value::None)
}

fn hash_class(heap: &Heap, index: usize, spec: &'static HashSpec) -> RuntimeResult<ObjectHandle> {
    if let Some(class) = heap.cached_native_class(spec.cache_key)? {
        return Ok(class);
    }
    let class = heap.type_object(TypeMetadata {
        name: spec.class_name.into(),
        module: spec.module.into(),
        bases: vec![heap.builtin_type(BuiltinType::Object)?],
    })?;
    let _class = heap.root(Value::Object(class))?;
    heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type)?))?;
    heap.store_type_slot_layout(
        class,
        NativeSlotLayout {
            dictionary: false,
            weakrefs: false,
            entries: Vec::new(),
            solid_base: Some(class),
        },
    )?;
    heap.set_attr(class, "__module__", Value::from(spec.module))?;
    for (name, code) in [
        ("copy", copy as NativeCode),
        ("digest", digest),
        ("hexdigest", hexdigest),
        ("update", update),
    ] {
        let method = heap.method_descriptor(class, name, None, code)?;
        heap.set_attr(class, name, Value::Object(method))?;
    }
    for (name, getter) in [
        ("name", hash_name as NativeCode),
        ("block_size", block_size),
        ("digest_size", digest_size),
    ] {
        let descriptor = heap.getset_descriptor(class, name, None, Some(getter), None)?;
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    if spec.is_sha3() {
        for (name, getter) in [
            ("_capacity_bits", capacity_bits as NativeCode),
            ("_rate_bits", rate_bits),
            ("_suffix", suffix),
        ] {
            let descriptor = heap.getset_descriptor(class, name, None, Some(getter), None)?;
            heap.set_attr(class, name, Value::Object(descriptor))?;
        }
    }
    if spec.is_blake2() {
        for (name, size) in blake_sizes(spec) {
            heap.set_attr(class, name, size_value(size))?;
        }
    }
    let new = if spec.exported_type_name.is_some() {
        unsupported_class_function(heap, spec, class, "__new__", cannot_construct)?
    } else {
        constructor(heap, index, spec, class, true)?
    };
    let _new = heap.root(Value::Object(new))?;
    heap.set_attr(class, "__new__", Value::Object(heap.static_method(new)?))?;
    let subclass =
        unsupported_class_function(heap, spec, class, "__init_subclass__", cannot_subclass)?;
    let _subclass = heap.root(Value::Object(subclass))?;
    heap.set_attr(
        class,
        "__init_subclass__",
        Value::Object(heap.static_method(subclass)?),
    )?;
    heap.cache_native_class(spec.cache_key, class)?;
    Ok(class)
}

fn unsupported_class_function(
    heap: &Heap,
    spec: &HashSpec,
    class: ObjectHandle,
    name: &str,
    code: NativeCode,
) -> RuntimeResult<ObjectHandle> {
    heap.builtin_function(NativeFunction {
        code,
        environment: Some(class),
        metadata: FunctionMetadata {
            name: name.into(),
            qualname: format!("{}.{name}", spec.class_name),
            module: spec.module.into(),
            signature: Signature {
                varargs: Some("args".into()),
                varkw: Some("kwargs".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })
}

fn cannot_construct(
    heap: &mut Heap,
    class: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let info = heap.type_metadata(class.expect("hash class"))?;
    Err(RuntimeError::TypeError(format!(
        "cannot create '{}.{}' instances",
        info.module, info.name
    )))
}

fn cannot_subclass(
    heap: &mut Heap,
    class: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let info = heap.type_metadata(class.expect("hash class"))?;
    Err(RuntimeError::TypeError(format!(
        "type '{}.{}' is not an acceptable base type",
        info.module, info.name
    )))
}

fn blake_sizes(spec: &HashSpec) -> [(&'static str, usize); 4] {
    [
        ("SALT_SIZE", spec.salt_size()),
        ("PERSON_SIZE", spec.salt_size()),
        ("MAX_KEY_SIZE", spec.digest_size),
        ("MAX_DIGEST_SIZE", spec.digest_size),
    ]
}

fn size_value(value: usize) -> Value {
    Value::Int(value.into())
}

fn constructor(
    heap: &Heap,
    index: usize,
    spec: &HashSpec,
    class: ObjectHandle,
    new: bool,
) -> RuntimeResult<ObjectHandle> {
    let omitted = Value::Object(heap.list(Vec::new())?);
    let _omitted = heap.root(omitted.clone())?;
    let environment = heap.tuple(vec![
        size_value(index),
        Value::Object(class),
        omitted.clone(),
    ])?;
    let _environment = heap.root(Value::Object(environment))?;
    use ParameterKind::{KeywordOnly, PositionalOnly, PositionalOrKeyword};
    let kw = |name, value| Parameter::defaulted(name, KeywordOnly, value);
    let mut parameters = Vec::new();
    if new {
        parameters.push(Parameter::required("cls", PositionalOnly));
    }
    parameters.push(Parameter::defaulted(
        "data",
        PositionalOrKeyword,
        omitted.clone(),
    ));
    if spec.is_blake2() {
        parameters.extend([
            kw("digest_size", size_value(spec.digest_size)),
            kw("key", Value::from(Vec::<u8>::new())),
            kw("salt", Value::from(Vec::<u8>::new())),
            kw("person", Value::from(Vec::<u8>::new())),
            kw("fanout", Value::from(1)),
            kw("depth", Value::from(1)),
            kw("leaf_size", Value::from(0)),
            kw("node_offset", Value::from(0)),
            kw("node_depth", Value::from(0)),
            kw("inner_size", Value::from(0)),
            kw("last_node", Value::Bool(false)),
        ]);
    }
    parameters.extend([
        kw("usedforsecurity", Value::Bool(true)),
        kw("string", omitted),
    ]);
    heap.builtin_function(NativeFunction {
        code: construct,
        environment: Some(environment),
        metadata: FunctionMetadata {
            name: if new { "__new__" } else { spec.name }.into(),
            qualname: if new {
                format!("{}.__new__", spec.class_name)
            } else {
                spec.name.into()
            },
            module: spec.module.into(),
            signature: Signature {
                parameters,
                ..Default::default()
            },
            ..Default::default()
        },
    })
}

fn construct(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let environment = heap.tuple_items(environment.expect("digest constructor environment"))?;
    let [Value::Int(index), Value::Object(class), omitted] = environment.as_slice() else {
        unreachable!("digest constructor environment shape")
    };
    let spec = &HASHES[index.to_usize().expect("digest constructor index")];
    if let Some(receiver) = call.get("cls") {
        if receiver.object() != Some(*class) {
            return cannot_subclass(heap, Some(*class), call);
        }
    }
    // The named policy flag is an observable bool conversion, as with the
    // stock non-OpenSSL constructors.
    crate::truthy(heap, arg(&call, "usedforsecurity"))?;
    let data = arg(&call, "data");
    let alias = arg(&call, "string");
    let data = if alias != omitted {
        if data != omitted {
            return Err(RuntimeError::TypeError("'data' and 'string' are mutually exclusive and support for 'string' keyword parameter is slated for removal in a future version.".into()));
        }
        alias
    } else {
        data
    };
    let data = if data == omitted {
        Cow::Borrowed(&[][..])
    } else {
        buffer(heap, data)?
    };
    let (mut state, output) = if spec.is_blake2() {
        blake_state(heap, spec, &call)?
    } else {
        (DigestState::basic(spec.algorithm), spec.digest_size)
    };
    state.update(&data);
    instance(heap, *class, spec, state, output)
}

fn arg<'a>(call: &'a BoundCall, name: &str) -> &'a Value {
    call.get(name).expect("bound digest constructor argument")
}

fn instance(
    heap: &Heap,
    class: ObjectHandle,
    spec: &'static HashSpec,
    state: DigestState,
    output: usize,
) -> RuntimeResult<Value> {
    let object = HashObject {
        spec,
        output,
        state: RefCell::new(state),
    };
    Ok(Value::Object(heap.allocate_instance_payload(
        class,
        Some(NativeInstancePayload::Digest(Rc::new(object))),
    )?))
}

fn buffer<'a>(heap: &Heap, value: &'a Value) -> RuntimeResult<Cow<'a, [u8]>> {
    match value {
        Value::Bytes(bytes) => Ok(Cow::Borrowed(bytes)),
        Value::Object(handle) if heap.kind(*handle)? == ObjectKind::ByteArray => {
            heap.bytearray_data(*handle, |bytes| Cow::Owned(bytes.to_vec()))
        }
        Value::Object(handle) if heap.kind(*handle)? == ObjectKind::MemoryView => {
            let view = heap.memory_view(*handle)?;
            if !view.contiguous() {
                return Err(RuntimeError::BufferError(
                    "memoryview: underlying buffer is not C-contiguous".into(),
                ));
            }
            view.bytes(heap).map(Cow::Owned)
        }
        _ if heap.native_unicode(value)?.is_some() => Err(RuntimeError::TypeError(
            "Strings must be encoded before hashing".into(),
        )),
        _ => Err(RuntimeError::TypeError(
            "object supporting the buffer API required".into(),
        )),
    }
}

fn blake_state(
    heap: &Heap,
    spec: &HashSpec,
    call: &BoundCall,
) -> RuntimeResult<(DigestState, usize)> {
    let output = signed_parameter(heap, call, "digest_size")?;
    let max = spec.digest_size;
    if output < 1 || output as usize > max {
        let algorithm = if spec.algorithm == Algorithm::Blake2b {
            "Blake2b"
        } else {
            "Blake2s"
        };
        return Err(RuntimeError::ValueError(format!(
            "digest_size for {algorithm} must be between 1 and {max} bytes, here it is {output}"
        )));
    }
    let output = output as usize;
    let key = bounded_buffer(heap, call, "key", max)?;
    let salt = bounded_buffer(heap, call, "salt", spec.salt_size())?;
    let person = bounded_buffer(heap, call, "person", spec.salt_size())?;
    let fanout = bounded_parameter(heap, call, "fanout", 0, 255)? as u8;
    let depth = bounded_parameter(heap, call, "depth", 1, 255)? as u8;
    let leaf_size = unsigned_parameter(
        heap,
        arg(call, "leaf_size"),
        u32::MAX.into(),
        "leaf_size is too large",
    )? as u32;
    let offset_limit = if spec.algorithm == Algorithm::Blake2s {
        (1 << 48) - 1
    } else {
        u64::MAX
    };
    let node_offset = unsigned_parameter(
        heap,
        arg(call, "node_offset"),
        offset_limit,
        "node_offset is too large",
    )?;
    let node_depth = bounded_parameter(heap, call, "node_depth", 0, 255)? as u8;
    let inner_size = signed_parameter(heap, call, "inner_size")?;
    if inner_size < 0 || inner_size as usize > max {
        return Err(RuntimeError::ValueError(format!(
            "inner_size must be between 0 and is {max}"
        )));
    }
    let parameters = BlakeParameters {
        output,
        key: &key,
        salt: &salt,
        person: &person,
        fanout,
        depth,
        leaf_size,
        node_offset,
        node_depth,
        inner_size: inner_size as usize,
        last_node: crate::truthy(heap, arg(call, "last_node"))?,
    };
    Ok((parameters.state(spec.algorithm), output))
}

fn bounded_buffer<'a>(
    heap: &Heap,
    call: &'a BoundCall,
    name: &str,
    maximum: usize,
) -> RuntimeResult<Cow<'a, [u8]>> {
    let value = buffer(heap, arg(call, name))?;
    if value.len() > maximum {
        return Err(RuntimeError::ValueError(format!(
            "maximum {name} length is {maximum} bytes"
        )));
    }
    Ok(value)
}

fn signed_parameter(heap: &Heap, call: &BoundCall, name: &str) -> RuntimeResult<i32> {
    let Value::Int(value) = native_operator_index(heap, arg(call, name))? else {
        unreachable!("index must produce an integer")
    };
    value.to_i32().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C int".into())
    })
}

fn bounded_parameter(
    heap: &Heap,
    call: &BoundCall,
    name: &str,
    low: i32,
    high: i32,
) -> RuntimeResult<i32> {
    let value = signed_parameter(heap, call, name)?;
    if !(low..=high).contains(&value) {
        return Err(RuntimeError::ValueError(format!(
            "{name} must be between {low} and {high}"
        )));
    }
    Ok(value)
}

fn unsigned_parameter(
    heap: &Heap,
    value: &Value,
    maximum: u64,
    message: &str,
) -> RuntimeResult<u64> {
    let Value::Int(value) = native_operator_index(heap, value)? else {
        unreachable!("index must produce an integer")
    };
    if value.is_negative() {
        return Err(RuntimeError::ValueError(
            "Cannot convert negative int".into(),
        ));
    }
    value
        .to_u64()
        .filter(|value| *value <= maximum)
        .ok_or_else(|| RuntimeError::OverflowError(message.into()))
}

fn receiver(
    heap: &Heap,
    environment: Option<ObjectHandle>,
) -> RuntimeResult<(ObjectHandle, Rc<HashObject>)> {
    let handle = heap
        .native_method_receiver(environment)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected digest object".into()))?;
    match heap.native_instance_payload(handle)? {
        Some(NativeInstancePayload::Digest(object)) => Ok((handle, object)),
        _ => Err(RuntimeError::TypeError("expected digest object".into())),
    }
}

fn require_arguments(
    spec: &HashSpec,
    name: &str,
    call: &BoundCall,
    expected: usize,
) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{}.{name}() takes no keyword arguments",
            spec.class_name
        )));
    }
    let given = call.varargs.len();
    if given != expected {
        let expected = if expected == 0 {
            "no arguments"
        } else {
            "exactly one argument"
        };
        return Err(RuntimeError::TypeError(format!(
            "{}.{name}() takes {expected} ({given} given)",
            spec.class_name
        )));
    }
    Ok(())
}

fn update(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let (_, object) = receiver(heap, environment)?;
    require_arguments(object.spec, "update", &call, 1)?;
    let data = buffer(heap, &call.varargs[0])?;
    object
        .state
        .try_borrow_mut()
        .map_err(|_| RuntimeError::BorrowConflict)?
        .update(&data);
    Ok(Value::None)
}

fn copy(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let (handle, object) = receiver(heap, environment)?;
    require_arguments(object.spec, "copy", &call, 0)?;
    let state = object
        .state
        .try_borrow()
        .map_err(|_| RuntimeError::BorrowConflict)?
        .clone();
    instance(
        heap,
        heap.instance_class(handle)?,
        object.spec,
        state,
        object.output,
    )
}

fn output_bytes(
    heap: &Heap,
    environment: Option<ObjectHandle>,
    call: &BoundCall,
    method: &str,
) -> RuntimeResult<Vec<u8>> {
    let (_, object) = receiver(heap, environment)?;
    let length = if object.spec.is_xof() {
        require_arguments(object.spec, method, call, 1)?;
        let length = unsigned_parameter(
            heap,
            &call.varargs[0],
            std::ffi::c_ulong::MAX as u64,
            "Python int too large for C unsigned long",
        )?;
        if length >= 1 << 29 {
            return Err(RuntimeError::ValueError("length is too large".into()));
        }
        length as usize
    } else {
        require_arguments(object.spec, method, call, 0)?;
        object.output
    };
    let state = object
        .state
        .try_borrow()
        .map_err(|_| RuntimeError::BorrowConflict)?;
    state.digest(heap, length)
}

fn memory_error(heap: &Heap) -> RuntimeResult<RuntimeError> {
    heap.raise(heap.builtin_exception(BuiltinType::MemoryError, vec![], None)?)
}

fn digest(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::from(output_bytes(
        heap,
        environment,
        &call,
        "digest",
    )?))
}

fn hexdigest(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let bytes = output_bytes(heap, environment, &call, "hexdigest")?;
    let mut text = String::new();
    let Some(length) = bytes.len().checked_mul(2) else {
        return Err(memory_error(heap)?);
    };
    if text.try_reserve_exact(length).is_err() {
        return Err(memory_error(heap)?);
    }
    let hex = b"0123456789abcdef";
    for byte in bytes {
        text.push(char::from(hex[usize::from(byte >> 4)]));
        text.push(char::from(hex[usize::from(byte & 15)]));
    }
    Ok(Value::from(text))
}

fn hash_name(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::from(receiver(heap, environment)?.1.spec.name))
}
fn block_size(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(size_value(receiver(heap, environment)?.1.spec.block_size))
}
fn digest_size(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(size_value(receiver(heap, environment)?.1.output))
}
fn rate_bits(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(size_value(
        receiver(heap, environment)?.1.spec.block_size * 8,
    ))
}
fn capacity_bits(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(size_value(
        1600 - receiver(heap, environment)?.1.spec.block_size * 8,
    ))
}
fn suffix(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::from(vec![
        if receiver(heap, environment)?.1.spec.is_xof() {
            0x1f_u8
        } else {
            0x06_u8
        },
    ]))
}
