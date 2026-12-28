//! Actual zlib compressor/decompressor objects over owned libz stream state.
use super::*;
use std::cell::RefCell;

const COMPRESS: &str = "zlib.Compress";
const DECOMPRESS: &str = "zlib.Decompress";
const INCREMENTAL: &str = "zlib._ZlibDecompressor";

#[derive(Debug)]
pub(crate) enum StreamObject {
    Compress(engine::Compressor),
    Decompress(Decompression),
}
#[derive(Debug)]
pub(crate) struct Decompression {
    stream: engine::Inflater,
    incremental: bool,
    pending: Vec<u8>,
    tail: Vec<u8>,
    unused: Vec<u8>,
    needs_input: bool,
}

pub(super) fn initialize(heap: &Heap, module: ObjectHandle) -> RuntimeResult<()> {
    let omitted = heap.tuple(Vec::new())?;
    let _omitted = heap.root(Value::Object(omitted))?;
    let optional = ParameterKind::PositionalOrKeyword;
    for (name, code, parameters, text) in [
        (
            "compressobj",
            compressobj as NativeCode,
            vec![
                Parameter::defaulted("level", optional, Value::from(-1)),
                Parameter::defaulted("method", optional, Value::from(8)),
                Parameter::defaulted("wbits", optional, Value::from(15)),
                Parameter::defaulted("memLevel", optional, Value::from(8)),
                Parameter::defaulted("strategy", optional, Value::from(0)),
                Parameter::defaulted("zdict", optional, Value::Object(omitted)),
            ],
            "($module, /, level=Z_DEFAULT_COMPRESSION, method=DEFLATED,\n            wbits=MAX_WBITS, memLevel=DEF_MEM_LEVEL,\n            strategy=Z_DEFAULT_STRATEGY, zdict=<unrepresentable>)",
        ),
        (
            "decompressobj",
            decompressobj,
            vec![
                Parameter::defaulted("wbits", optional, Value::from(15)),
                Parameter::defaulted("zdict", optional, Value::Object(omitted)),
            ],
            "($module, /, wbits=MAX_WBITS, zdict=b'')",
        ),
    ] {
        let function = heap.builtin_function(NativeFunction {
            code,
            environment: Some(omitted),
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
        heap.bind_builtin_receiver(function, Value::Object(module))?;
        heap.store_native_method_text_signature(function, Some(text.into()))?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    make_class(heap, COMPRESS, omitted)?;
    make_class(heap, DECOMPRESS, omitted)?;
    let class = make_class(heap, INCREMENTAL, omitted)?;
    heap.set_attr(module, "_ZlibDecompressor", Value::Object(class))?;
    Ok(())
}

fn make_class(
    heap: &Heap,
    key: &'static str,
    omitted: ObjectHandle,
) -> RuntimeResult<ObjectHandle> {
    if let Some(class) = heap.cached_native_class(key)? {
        return Ok(class);
    }
    let name = key.strip_prefix("zlib.").expect("zlib class name");
    let class = heap.type_object(TypeMetadata {
        name: name.into(),
        module: MODULE.into(),
        bases: vec![heap.builtin_type(BuiltinType::Object)?],
    })?;
    let _class = heap.root(Value::Object(class))?;
    let mut layout = heap.type_slot_layout(class)?;
    layout.dictionary = false;
    layout.weakrefs = false;
    layout.solid_base = Some(class);
    heap.store_type_slot_layout(class, layout)?;
    heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type)?))?;
    heap.set_attr(class, "__doc__", Value::None)?;
    let incremental = key == INCREMENTAL;
    let code = if incremental {
        incremental_new as NativeCode
    } else {
        cannot_construct
    };
    let parameters = if incremental {
        vec![
            Parameter::required("cls", ParameterKind::PositionalOnly),
            Parameter::defaulted("wbits", ParameterKind::PositionalOrKeyword, Value::from(15)),
            Parameter::defaulted(
                "zdict",
                ParameterKind::PositionalOrKeyword,
                Value::Object(omitted),
            ),
        ]
    } else {
        Vec::new()
    };
    let new = heap.builtin_function(NativeFunction {
        code,
        environment: Some(omitted),
        metadata: FunctionMetadata {
            name: "__new__".into(),
            qualname: format!("{name}.__new__"),
            module: MODULE.into(),
            signature: Signature {
                parameters,
                varargs: (!incremental).then(|| "args".into()),
                varkw: (!incremental).then(|| "kwargs".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    heap.set_attr(class, "__new__", Value::Object(heap.static_method(new)?))?;
    let no_subclass = heap.builtin_function(NativeFunction {
        code: cannot_subclass,
        environment: Some(class),
        metadata: FunctionMetadata {
            name: "__init_subclass__".into(),
            qualname: format!("{name}.__init_subclass__"),
            module: MODULE.into(),
            signature: Signature {
                varargs: Some("args".into()),
                varkw: Some("kwargs".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    heap.set_attr(
        class,
        "__init_subclass__",
        Value::Object(heap.static_method(no_subclass)?),
    )?;
    let operations: Vec<(&str, NativeCode)> = if key == COMPRESS {
        vec![
            ("compress", compress),
            ("flush", compress_flush),
            ("copy", copy_stream),
        ]
    } else if incremental {
        vec![("decompress", decompress)]
    } else {
        vec![
            ("decompress", decompress),
            ("flush", decompress_flush),
            ("copy", copy_stream),
        ]
    };
    for (name, code) in operations {
        let descriptor = heap.method_descriptor(class, name, None, code)?;
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    if key != COMPRESS {
        for (name, getter) in [("eof", eof as NativeCode), ("unused_data", unused_data)] {
            let descriptor = heap.getset_descriptor(class, name, None, Some(getter), None)?;
            heap.set_attr(class, name, Value::Object(descriptor))?;
        }
        let (name, getter) = if incremental {
            ("needs_input", needs_input as NativeCode)
        } else {
            ("unconsumed_tail", unconsumed_tail as NativeCode)
        };
        let descriptor = heap.getset_descriptor(class, name, None, Some(getter), None)?;
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    heap.cache_native_class(key, class)?;
    Ok(class)
}

fn receiver(
    heap: &Heap,
    env: Option<ObjectHandle>,
) -> RuntimeResult<(Value, Rc<RefCell<StreamObject>>)> {
    let receiver = heap.native_method_receiver(env)?;
    let object = receiver
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected zlib stream".into()))?;
    match heap.native_instance_payload(object)? {
        Some(NativeInstancePayload::Zlib(state)) => Ok((receiver, state)),
        _ => Err(RuntimeError::TypeError("expected zlib stream".into())),
    }
}
fn allocate(heap: &Heap, key: &'static str, state: StreamObject) -> RuntimeResult<Value> {
    let class = heap
        .cached_native_class(key)?
        .expect("initialized zlib class");
    Ok(Value::Object(heap.allocate_instance_payload(
        class,
        Some(NativeInstancePayload::Zlib(Rc::new(RefCell::new(state)))),
    )?))
}
fn failure(heap: &Heap, error: engine::Error) -> RuntimeResult<Value> {
    outcome(heap, Some(error_class(heap)?), Err(error))
}
fn arguments(
    call: &BoundCall,
    name: &str,
    labels: &[&str],
    minimum: usize,
) -> RuntimeResult<Vec<Option<Value>>> {
    if name == "compress" && call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "compress() takes exactly 1 positional argument ({} given)",
            call.varargs.len()
        )));
    }
    if name == "flush"
        && let Some((key, _)) = call.varkw.first()
    {
        return Err(RuntimeError::TypeError(format!(
            "flush() got an unexpected keyword argument '{key}'"
        )));
    }
    if name != "decompress" && !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{name}() takes no keyword arguments"
        )));
    }
    crate::native_zlib::parse_stream_arguments(call, name, labels, minimum)
}
fn ssize(heap: &Heap, value: &Value) -> RuntimeResult<isize> {
    integer(heap, value)?.to_isize().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into())
    })
}
fn dictionary(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: &BoundCall,
) -> RuntimeResult<Option<Vec<u8>>> {
    let value = call.get("zdict").expect("bound zdict");
    if value.object() == env {
        return Ok(None);
    }
    let buffer = Buffer::acquire(heap, value)?;
    let result = buffer.read(heap, |bytes| {
        if bytes.len() > u32::MAX as usize {
            return Err(true);
        }
        let mut copy = Vec::new();
        copy.try_reserve_exact(bytes.len()).map_err(|_| false)?;
        copy.extend_from_slice(bytes);
        Ok(copy)
    })?;
    match result {
        Ok(bytes) => Ok(Some(bytes)),
        Err(true) => Err(RuntimeError::OverflowError(
            "zdict length does not fit in an unsigned int".into(),
        )),
        Err(false) => {
            let error = heap.builtin_exception(BuiltinType::MemoryError, Vec::new(), None)?;
            Err(heap.raise(error)?)
        }
    }
}

fn compressobj(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let mut options = [0; 5];
    for (slot, name) in options
        .iter_mut()
        .zip(["level", "method", "wbits", "memLevel", "strategy"])
    {
        *slot = c_int(heap, call.get(name).expect("bound compression option"))?;
    }
    let dictionary = dictionary(heap, env, &call)?;
    let api = engine::api().map_err(RuntimeError::ImportError)?;
    match engine::Compressor::new(
        api,
        options[0],
        options[1],
        options[2],
        options[3],
        options[4],
        dictionary.as_deref(),
    ) {
        Ok(state) => allocate(heap, COMPRESS, StreamObject::Compress(state)),
        Err(error) => failure(heap, error),
    }
}
fn new_decompressor(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: &BoundCall,
    incremental: bool,
) -> RuntimeResult<Value> {
    let wbits = c_int(heap, call.get("wbits").expect("bound wbits"))?;
    let dictionary = dictionary(heap, env, call)?;
    let api = engine::api().map_err(RuntimeError::ImportError)?;
    match engine::Inflater::new(api, wbits, dictionary) {
        Ok(stream) => allocate(
            heap,
            if incremental { INCREMENTAL } else { DECOMPRESS },
            StreamObject::Decompress(Decompression {
                stream,
                incremental,
                pending: Vec::new(),
                tail: Vec::new(),
                unused: Vec::new(),
                needs_input: true,
            }),
        ),
        Err(error) => failure(heap, error),
    }
}
fn decompressobj(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    new_decompressor(heap, env, &call, false)
}
fn incremental_new(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let class = call.get("cls").expect("bound class").object();
    if class != heap.cached_native_class(INCREMENTAL)? {
        return Err(RuntimeError::TypeError(
            "_ZlibDecompressor is not an acceptable base type".into(),
        ));
    }
    new_decompressor(heap, env, &call, true)
}
fn cannot_construct(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let name = call
        .varargs
        .first()
        .and_then(Value::object)
        .map(|class| heap.type_metadata(class).map(|metadata| metadata.name))
        .transpose()?
        .unwrap_or_else(|| "zlib stream".into());
    Err(RuntimeError::TypeError(format!(
        "cannot create 'zlib.{name}' instances"
    )))
}
fn cannot_subclass(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let name = heap.type_metadata(env.expect("native zlib class"))?.name;
    Err(RuntimeError::TypeError(format!(
        "type 'zlib.{name}' is not an acceptable base type"
    )))
}

fn compress(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (_owner, state) = receiver(heap, env)?;
    let args = arguments(&call, "compress", &["data"], 1)?;
    let input = Buffer::acquire(heap, args[0].as_ref().unwrap())?;
    let result = input.read(heap, |bytes| {
        let mut state = state
            .try_borrow_mut()
            .map_err(|_| engine::Error::Zlib("zlib stream is already in use".into()))?;
        let StreamObject::Compress(stream) = &mut *state else {
            return Err(engine::Error::Zlib("expected compression stream".into()));
        };
        stream.compress(bytes)
    })?;
    outcome(heap, Some(error_class(heap)?), result)
}
fn compress_flush(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let (_owner, state) = receiver(heap, env)?;
    let args = arguments(&call, "flush", &["mode"], 0)?;
    let mode = args[0]
        .as_ref()
        .map(|value| c_int(heap, value))
        .transpose()?
        .unwrap_or(4);
    let result = {
        let mut state = state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let StreamObject::Compress(stream) = &mut *state else {
            return Err(RuntimeError::TypeError(
                "expected compression stream".into(),
            ));
        };
        stream.flush(mode)
    };
    outcome(heap, Some(error_class(heap)?), result)
}

impl Decompression {
    fn run(&mut self, input: &[u8], maximum: isize) -> Result<Vec<u8>, engine::Error> {
        if !self.stream.is_open() {
            return Err(engine::Error::Zlib(
                "Error -2 while decompressing data: inconsistent stream state".into(),
            ));
        }
        if self.stream.eof {
            self.unused
                .try_reserve(input.len())
                .map_err(|_| engine::Error::Memory(None))?;
            self.unused.extend_from_slice(input);
            return Ok(Vec::new());
        }
        let limit = if self.incremental {
            (maximum >= 0).then_some(maximum as usize)
        } else {
            (maximum != 0).then_some(maximum as usize)
        };
        let mut combined = Vec::new();
        let data = if self.incremental {
            combined
                .try_reserve_exact(
                    self.pending
                        .len()
                        .checked_add(input.len())
                        .ok_or(engine::Error::Memory(None))?,
                )
                .map_err(|_| engine::Error::Memory(None))?;
            combined.extend_from_slice(&self.pending);
            combined.extend_from_slice(input);
            combined.as_slice()
        } else {
            input
        };
        let result = self.stream.decompress(data, limit)?;
        let remainder = &data[result.consumed..];
        if self.stream.eof {
            self.unused
                .try_reserve(remainder.len())
                .map_err(|_| engine::Error::Memory(None))?;
            self.unused.extend_from_slice(remainder);
            self.tail.clear();
            self.pending.clear();
            self.needs_input = false;
        } else if self.incremental {
            self.pending.clear();
            self.pending
                .try_reserve(remainder.len())
                .map_err(|_| engine::Error::Memory(None))?;
            self.pending.extend_from_slice(remainder);
            self.needs_input =
                self.pending.is_empty() && !limit.is_some_and(|limit| result.output.len() == limit);
        } else {
            self.tail.clear();
            self.tail
                .try_reserve(remainder.len())
                .map_err(|_| engine::Error::Memory(None))?;
            self.tail.extend_from_slice(remainder);
        }
        Ok(result.output)
    }
}
fn decompress(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (_owner, state) = receiver(heap, env)?;
    let incremental = matches!(&*state.try_borrow().map_err(|_|RuntimeError::BorrowConflict)?,StreamObject::Decompress(state) if state.incremental);
    if !incremental && call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(
            "decompress() takes at least 1 positional argument (0 given)".into(),
        ));
    }
    if !incremental && call.varkw.iter().any(|(key, _)| key == "data") {
        return Err(RuntimeError::TypeError(
            "'data' is an invalid keyword argument for decompress()".into(),
        ));
    }
    let args = arguments(&call, "decompress", &["data", "max_length"], 1)?;
    let input = Buffer::acquire(heap, args[0].as_ref().unwrap())?;
    let maximum = args[1]
        .as_ref()
        .map(|value| ssize(heap, value))
        .transpose()?
        .unwrap_or(if incremental { -1 } else { 0 });
    if !incremental && maximum < 0 {
        return Err(RuntimeError::ValueError(
            "max_length must be non-negative".into(),
        ));
    }
    if incremental
        && matches!(&*state.try_borrow().map_err(|_|RuntimeError::BorrowConflict)?,StreamObject::Decompress(state) if state.stream.eof)
    {
        let error = heap.builtin_exception(
            BuiltinType::EOFError,
            vec![Value::from("End of stream already reached")],
            None,
        )?;
        return Err(heap.raise(error)?);
    }
    let result = input.read(heap, |bytes| {
        let mut state = state
            .try_borrow_mut()
            .map_err(|_| engine::Error::Zlib("zlib stream is already in use".into()))?;
        let StreamObject::Decompress(state) = &mut *state else {
            return Err(engine::Error::Zlib("expected decompression stream".into()));
        };
        state.run(bytes, maximum)
    })?;
    outcome(heap, Some(error_class(heap)?), result)
}
fn decompress_flush(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let (_owner, state) = receiver(heap, env)?;
    let args = arguments(&call, "flush", &["length"], 0)?;
    let length = args[0]
        .as_ref()
        .map(|value| ssize(heap, value))
        .transpose()?
        .unwrap_or(engine::BUFFER_SIZE as isize);
    if length <= 0 {
        return Err(RuntimeError::ValueError(
            "length must be greater than zero".into(),
        ));
    }
    let result = {
        let mut state = state
            .try_borrow_mut()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        let StreamObject::Decompress(state) = &mut *state else {
            return Err(RuntimeError::TypeError(
                "expected decompression stream".into(),
            ));
        };
        match state.stream.flush(&state.tail) {
            Ok(result) => {
                if state.stream.eof {
                    state
                        .unused
                        .extend_from_slice(&state.tail[result.consumed..]);
                }
                state.tail.clear();
                Ok(result.output)
            }
            Err(error) => Err(error),
        }
    };
    outcome(heap, Some(error_class(heap)?), result)
}
fn copy_stream(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    arguments(&call, "copy", &[], 0)?;
    let (_owner, state) = receiver(heap, env)?;
    let result = {
        let state = state
            .try_borrow()
            .map_err(|_| RuntimeError::BorrowConflict)?;
        match &*state {
            StreamObject::Compress(stream) => stream
                .copy()
                .map(|stream| (COMPRESS, StreamObject::Compress(stream))),
            StreamObject::Decompress(state) => state.stream.copy().map(|stream| {
                (
                    DECOMPRESS,
                    StreamObject::Decompress(Decompression {
                        stream,
                        incremental: false,
                        pending: state.pending.clone(),
                        tail: state.tail.clone(),
                        unused: state.unused.clone(),
                        needs_input: state.needs_input,
                    }),
                )
            }),
        }
    };
    match result {
        Ok((key, state)) => allocate(heap, key, state),
        Err(error) => failure(heap, error),
    }
}

fn property(heap: &Heap, env: Option<ObjectHandle>, which: &str) -> RuntimeResult<Value> {
    let (_owner, state) = receiver(heap, env)?;
    let state = state
        .try_borrow()
        .map_err(|_| RuntimeError::BorrowConflict)?;
    let StreamObject::Decompress(state) = &*state else {
        return Err(RuntimeError::TypeError(
            "expected decompression stream".into(),
        ));
    };
    Ok(match which {
        "eof" => Value::Bool(state.stream.eof),
        "needs_input" => Value::Bool(state.needs_input),
        "unused_data" => Value::from(state.unused.clone()),
        "unconsumed_tail" => Value::from(state.tail.clone()),
        _ => unreachable!(),
    })
}
fn eof(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    property(heap, env, "eof")
}
fn needs_input(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    property(heap, env, "needs_input")
}
fn unused_data(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    property(heap, env, "unused_data")
}
fn unconsumed_tail(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    property(heap, env, "unconsumed_tail")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn invoke(
        heap: &mut Heap,
        owner: Value,
        name: &str,
        values: Vec<Value>,
    ) -> RuntimeResult<RootGuard> {
        let function = heap.get_attribute(owner, name)?;
        let mut args = CallArgs::default();
        for value in values {
            args.positional(value);
        }
        heap.call_value(function.get()?, args)
    }

    #[test]
    fn native_incremental_stream_survives_collection_with_pending_native_bytes() -> RuntimeResult<()>
    {
        let mut heap = Heap::new();
        let module = heap.import_module("zlib")?;
        let encoded = invoke(
            &mut heap,
            module.get()?,
            "compress",
            vec![Value::from(b"alphabeta".to_vec())],
        )?;
        let class = heap.get_attribute(module.get()?, "_ZlibDecompressor")?;
        let decoder = heap.call_value(class.get()?, CallArgs::default())?;
        let empty = invoke(
            &mut heap,
            decoder.get()?,
            "decompress",
            vec![encoded.get()?, Value::from(0)],
        )?;
        assert_eq!(empty.get()?, Value::from(Vec::<u8>::new()));
        heap.collect()?;
        assert_eq!(
            heap.get_attribute(decoder.get()?, "needs_input")?.get()?,
            Value::Bool(false)
        );
        assert_eq!(
            invoke(
                &mut heap,
                decoder.get()?,
                "decompress",
                vec![Value::from(Vec::<u8>::new()), Value::from(2)]
            )?
            .get()?,
            Value::from(b"al".to_vec())
        );
        assert_eq!(
            invoke(
                &mut heap,
                decoder.get()?,
                "decompress",
                vec![Value::from(Vec::<u8>::new())]
            )?
            .get()?,
            Value::from(b"phabeta".to_vec())
        );
        assert_eq!(
            heap.get_attribute(decoder.get()?, "eof")?.get()?,
            Value::Bool(true)
        );
        assert_eq!(
            heap.type_has_instance_dictionary(heap.type_of(&decoder.get()?)?)?,
            false
        );
        assert_eq!(
            heap.type_has_weakrefs(heap.type_of(&decoder.get()?)?)?,
            false
        );
        Ok(())
    }
}
