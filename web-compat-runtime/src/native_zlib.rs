//! Native Linux zlib codecs and streaming resources used by stock gzip/Django.
use crate::modules::RegisteredModule;
use crate::*;
use num_traits::ToPrimitive;
use std::rc::Rc;

mod engine;
mod streams;
pub(crate) use streams::StreamObject;

const MODULE: &str = "zlib";
const ERROR_CLASS: &str = "zlib.error";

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

fn error_class(heap: &Heap) -> RuntimeResult<ObjectHandle> {
    if let Some(class) = heap.cached_native_class(ERROR_CLASS)? {
        return Ok(class);
    }
    let class = heap.type_object(TypeMetadata {
        name: "error".into(),
        module: MODULE.into(),
        bases: vec![heap.builtin_type(BuiltinType::Exception)?],
    })?;
    let _class = heap.root(Value::Object(class))?;
    heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type)?))?;
    heap.set_attr(class, "__module__", Value::from(MODULE))?;
    heap.set_attr(class, "__doc__", Value::None)?;
    heap.cache_native_class(ERROR_CLASS, class)?;
    Ok(class)
}

fn initialize(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = env.ok_or(RuntimeError::Unsupported("missing native zlib module"))?;
    let api = engine::api().map_err(RuntimeError::ImportError)?;
    let error = error_class(heap)?;
    heap.set_attr(module, "error", Value::Object(error))?;
    heap.set_attr(module, "ZLIB_RUNTIME_VERSION", Value::from(api.version()))?;
    heap.set_attr(module, "MAX_WBITS", Value::from(engine::MAX_WBITS))?;
    heap.set_attr(module, "DEF_BUF_SIZE", Value::from(engine::BUFFER_SIZE as i64))?;
    heap.set_attr(module, "Z_DEFAULT_COMPRESSION", Value::from(engine::DEFAULT_LEVEL))?;
    for (name,value) in [("DEFLATED",8),("DEF_MEM_LEVEL",8),("Z_NO_FLUSH",0),("Z_PARTIAL_FLUSH",1),("Z_SYNC_FLUSH",2),("Z_FULL_FLUSH",3),("Z_FINISH",4),("Z_BLOCK",5),("Z_TREES",6),("Z_DEFAULT_STRATEGY",0),("Z_FILTERED",1),("Z_HUFFMAN_ONLY",2),("Z_RLE",3),("Z_FIXED",4),("Z_BEST_SPEED",1),("Z_BEST_COMPRESSION",9)]{
        heap.set_attr(module,name,Value::from(value))?;
    }
    heap.set_attr(module, "__doc__", Value::from("Native compression, decompression and checksums using libz."))?;

    let position = ParameterKind::PositionalOnly;
    let optional = ParameterKind::PositionalOrKeyword;
    let data = || Parameter::required("data", position);
    for (name, code, parameters, signature, doc) in [
        (
            "compress",
            compress as NativeCode,
            vec![
                data(),
                Parameter::defaulted("level", optional, Value::from(engine::DEFAULT_LEVEL)),
                Parameter::defaulted("wbits", optional, Value::from(engine::MAX_WBITS)),
            ],
            "($module, data, /, level=-1, wbits=15)",
            "Compress bytes using zlib.",
        ),
        (
            "decompress",
            decompress,
            vec![
                data(),
                Parameter::defaulted("wbits", optional, Value::from(engine::MAX_WBITS)),
                Parameter::defaulted("bufsize", optional, Value::from(engine::BUFFER_SIZE as i64)),
            ],
            "($module, data, /, wbits=15, bufsize=16384)",
            "Decompress a complete stream using zlib.",
        ),
        (
            "crc32",
            crc32,
            vec![data(), Parameter::defaulted("value", position, Value::from(0))],
            "($module, data, value=0, /)",
            "Compute a CRC-32 checksum.",
        ),
        (
            "adler32",
            adler32,
            vec![data(), Parameter::defaulted("value", position, Value::from(1))],
            "($module, data, value=1, /)",
            "Compute an Adler-32 checksum.",
        ),
    ] {
        let function = heap.builtin_function(NativeFunction {
            code,
            environment: Some(error),
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: name.into(),
                module: MODULE.into(),
                signature: Signature { parameters, ..Default::default() },
                ..Default::default()
            },
        })?;
        let _function = heap.root(Value::Object(function))?;
        heap.bind_builtin_receiver(function, Value::Object(module))?;
        heap.store_native_method_text_signature(function, Some(signature.into()))?;
        heap.store_native_method_doc(function, Some(doc.into()))?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    streams::initialize(heap,module)?;
    Ok(Value::None)
}

enum Buffer {
    Bytes(Rc<[u8]>),
    ByteArray {
        handle: ObjectHandle,
        _export: Rc<crate::heap::ByteArrayExport>,
        _root: RootGuard,
    },
    View {
        view: crate::memory_views::MemoryView,
        _root: RootGuard,
        _owner: RootGuard,
    },
}

impl Buffer {
    fn acquire(heap: &Heap, value: &Value) -> RuntimeResult<Self> {
        if let Some(bytes)=heap.native_bytes(value)?{return Ok(Self::Bytes(bytes));}
        match value {
            Value::Bytes(bytes) => Ok(Self::Bytes(bytes.clone())),
            Value::Object(handle) if heap.kind(*handle)? == ObjectKind::ByteArray => {
                let root = heap.root(value.clone())?;
                let (_, export) = heap.export_bytearray(*handle)?;
                Ok(Self::ByteArray { handle: *handle, _export: export, _root: root })
            }
            Value::Object(handle) if heap.kind(*handle)? == ObjectKind::MemoryView => {
                let view = heap.memory_view(*handle)?;
                if view.length != 0 && !view.contiguous() {
                    return Err(RuntimeError::BufferError(
                        "memoryview: underlying buffer is not C-contiguous".into(),
                    ));
                }
                let root = heap.root(value.clone())?;
                let owner = heap.root(view.owner.clone())?;
                Ok(Self::View { view, _root: root, _owner: owner })
            }
            _ => {
                let class = heap.type_of(value)?;
                if value.object().is_some() && heap.lookup_type_attr(class, "__buffer__")?.is_some() {
                    return Err(RuntimeError::Unsupported("zlib custom buffer exporters are not implemented"));
                }
                Err(RuntimeError::TypeError(format!(
                    "a bytes-like object is required, not '{}'",
                    heap.type_metadata(class)?.name,
                )))
            }
        }
    }

    // These callbacks perform native compression only. They do not reenter the heap.
    fn read<T>(&self, heap: &Heap, action: impl FnOnce(&[u8]) -> T) -> RuntimeResult<T> {
        match self {
            Self::Bytes(bytes) => Ok(action(bytes)),
            Self::ByteArray { handle, .. } => heap.bytearray_data(*handle, action),
            Self::View { view, .. } => Ok(action(&view.bytes(heap)?)),
        }
    }
}

fn integer(heap: &Heap, value: &Value) -> RuntimeResult<num_bigint::BigInt> {
    let Value::Int(value) = native_operator_index(heap, value)? else { unreachable!() };
    Ok(value)
}

fn c_int(heap: &Heap, value: &Value) -> RuntimeResult<i32> {
    let value = integer(heap, value)?;
    if value.to_isize().is_none() {
        return Err(RuntimeError::OverflowError("Python int too large to convert to C long".into()));
    }
    value.to_i32().ok_or_else(|| RuntimeError::OverflowError("Python int too large to convert to C int".into()))
}

fn outcome(heap: &Heap, env: Option<ObjectHandle>, result: Result<Vec<u8>, engine::Error>) -> RuntimeResult<Value> {
    match result {
        Ok(bytes) => Ok(Value::from(bytes)),
        Err(engine::Error::Memory(message)) => {
            let args = message.into_iter().map(Value::from).collect();
            let error = heap.builtin_exception(BuiltinType::MemoryError, args, None)?;
            Err(heap.raise(error)?)
        }
        Err(engine::Error::Zlib(message)) => {
            let class = env.ok_or(RuntimeError::Unsupported("missing zlib.error class"))?;
            let error = heap.exception_of(class, vec![Value::from(message)], None)?;
            Err(heap.raise(error)?)
        }
        Err(engine::Error::Value(message))=>Err(RuntimeError::ValueError(message.into())),
    }
}

fn parse_stream_arguments(call:&BoundCall,name:&str,labels:&[&str],minimum:usize)->RuntimeResult<Vec<Option<Value>>>{
    if call.varargs.len()>labels.len(){return Err(RuntimeError::TypeError(format!("{name}() takes at most {} arguments ({} given)",labels.len(),call.varargs.len())));}
    let mut values=vec![None;labels.len()];
    for (slot,value) in values.iter_mut().zip(&call.varargs){*slot=Some(value.clone());}
    for (name,value) in &call.varkw{
        let Some(index)=labels.iter().position(|label|label==name)else{return Err(RuntimeError::TypeError(format!("'{name}' is an invalid keyword argument")));};
        if values[index].is_some(){return Err(RuntimeError::TypeError(format!("argument for {name} given by name and position")));}
        values[index]=Some(value.clone());
    }
    if values.iter().take(minimum).any(Option::is_none){return Err(RuntimeError::TypeError(format!("{name}() takes at least {minimum} argument (0 given)")));}
    Ok(values)
}

fn compress(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let input = Buffer::acquire(heap, call.get("data").expect("bound data"))?;
    let level = c_int(heap, call.get("level").expect("bound level"))?;
    let wbits = c_int(heap, call.get("wbits").expect("bound wbits"))?;
    let api = engine::api().map_err(RuntimeError::ImportError)?;
    outcome(heap, env, input.read(heap, |bytes| api.compress(bytes, level, wbits))?)
}

fn decompress(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let input = Buffer::acquire(heap, call.get("data").expect("bound data"))?;
    let wbits = c_int(heap, call.get("wbits").expect("bound wbits"))?;
    let size = integer(heap, call.get("bufsize").expect("bound bufsize"))?
        .to_isize()
        .ok_or_else(|| RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into()))?;
    let size = usize::try_from(size)
        .map_err(|_| RuntimeError::ValueError("bufsize must be non-negative".into()))?;
    let api = engine::api().map_err(RuntimeError::ImportError)?;
    outcome(heap, env, input.read(heap, |bytes| api.decompress(bytes, wbits, size))?)
}

fn checksum(heap: &Heap, call: BoundCall, function: fn(&engine::Api, &[u8], u32) -> u32) -> RuntimeResult<Value> {
    let input = Buffer::acquire(heap, call.get("data").expect("bound data"))?;
    let value = integer(heap, call.get("value").expect("bound value"))?;
    let low_word = (value & num_bigint::BigInt::from(u32::MAX)).to_u32().expect("masked checksum seed");
    let api = engine::api().map_err(RuntimeError::ImportError)?;
    Ok(Value::from(i64::from(input.read(heap, |bytes| function(api, bytes, low_word))?)))
}

fn crc32(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    checksum(heap, call, engine::Api::crc32)
}

fn adler32(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    checksum(heap, call, engine::Api::adler32)
}
