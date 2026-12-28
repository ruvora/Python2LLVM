//! Native in-memory byte and text streams.
use crate::*;
use std::{cell::RefCell, rc::Rc};

pub(crate) mod buffered;
mod base;
pub(crate) mod text;

const MODULE: &str = "_io";
const UNSUPPORTED: &str = "_io.UnsupportedOperation";

#[derive(Debug)]
enum Data {
    Bytes(Vec<u8>),
    Text(Vec<char>, Option<String>),
}

#[derive(Debug)]
pub(crate) struct IoStream {
    data: Option<Data>,
    position: usize,
}

fn receiver(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
    heap.native_method_receiver(env)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("invalid I/O receiver".into()))
}

fn state(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<Rc<RefCell<IoStream>>> {
    match heap.native_instance_payload(receiver(heap, env)?)? {
        Some(NativeInstancePayload::Io(state)) => Ok(state),
        _ => Err(RuntimeError::ValueError(
            "I/O operation on uninitialized object".into(),
        )),
    }
}

fn attach(heap: &Heap, env: Option<ObjectHandle>, data: Data) -> RuntimeResult<Value> {
    let stream = IoStream {
        data: Some(data),
        position: 0,
    };
    heap.set_native_instance_payload(
        receiver(heap, env)?,
        NativeInstancePayload::Io(Rc::new(RefCell::new(stream))),
    )?;
    Ok(Value::None)
}

fn bind(call: BoundCall, parameters: Vec<Parameter>) -> RuntimeResult<BoundCall> {
    let arguments = call
        .varargs
        .into_iter()
        .map(Argument::Positional)
        .chain(
            call.varkw
                .into_iter()
                .map(|(name, value)| Argument::Keyword(name, value)),
        )
        .collect();
    Ok(Signature {
        parameters,
        ..Default::default()
    }
    .bind(&CallArgs { arguments })?)
}

fn positional(name: &str) -> Parameter {
    Parameter::required(name, ParameterKind::PositionalOnly)
}

fn optional(name: &str, default: Value) -> Parameter {
    Parameter::defaulted(name, ParameterKind::PositionalOnly, default)
}

fn closed() -> RuntimeError {
    RuntimeError::ValueError("I/O operation on closed file.".into())
}

pub(crate) fn unsupported(heap: &Heap, operation: &str) -> RuntimeResult<RuntimeError> {
    let class = heap
        .cached_native_class(UNSUPPORTED)?
        .ok_or_else(|| RuntimeError::RuntimeError("uninitialized native I/O error class".into()))?;
    let error = heap.exception_of(class, vec![Value::from(operation)], None)?;
    heap.raise(error)
}

fn init_base(_: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    Ok(Value::None)
}

fn bytes_like(heap: &Heap, value: &Value) -> RuntimeResult<Vec<u8>> {
    match value {
        Value::Bytes(bytes) => Ok(bytes.to_vec()),
        Value::Object(handle) if heap.kind(*handle)? == ObjectKind::ByteArray => {
            heap.bytearray_data(*handle, |bytes| bytes.to_vec())
        }
        Value::Object(handle) if heap.kind(*handle)? == ObjectKind::MemoryView => {
            let view = heap.memory_view(*handle)?;
            if !view.contiguous() {
                return Err(RuntimeError::BufferError(
                    "memoryview: underlying buffer is not C-contiguous".into(),
                ));
            }
            view.bytes(heap)
        }
        _ => Err(RuntimeError::TypeError(format!(
            "a bytes-like object is required, not '{}'",
            heap.type_metadata(heap.type_of(value)?)?.name,
        ))),
    }
}

fn init_bytes(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let call = bind(
        call,
        vec![Parameter::defaulted(
            "initial_bytes",
            ParameterKind::PositionalOrKeyword,
            Value::None,
        )],
    )?;
    let input = call.get("initial_bytes").unwrap();
    let data = if *input == Value::None {
        vec![]
    } else {
        bytes_like(heap, input)?
    };
    attach(heap, env, Data::Bytes(data))
}

fn normalize_newlines(text: &str, newline: Option<&str>) -> Vec<char> {
    match newline {
        None => text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .chars()
            .collect(),
        Some("\r") => text.replace('\n', "\r").chars().collect(),
        Some("\r\n") => text.replace('\n', "\r\n").chars().collect(),
        _ => text.chars().collect(),
    }
}

fn init_text(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let call = bind(
        call,
        vec![
            Parameter::defaulted(
                "initial_value",
                ParameterKind::PositionalOrKeyword,
                Value::None,
            ),
            Parameter::defaulted(
                "newline",
                ParameterKind::PositionalOrKeyword,
                Value::from("\n"),
            ),
        ],
    )?;
    let newline = match call.get("newline").unwrap() {
        Value::None => None,
        Value::Unicode(text) if matches!(text.as_ref(), "" | "\n" | "\r" | "\r\n") => {
            Some(text.to_string())
        }
        Value::Unicode(_) => return Err(RuntimeError::ValueError("illegal newline value".into())),
        _ => {
            return Err(RuntimeError::TypeError(
                "newline must be str or None".into(),
            ));
        }
    };
    let input = call.get("initial_value").unwrap();
    let data = if *input == Value::None {
        vec![]
    } else {
        let text = heap
            .native_unicode(input)?
            .ok_or_else(|| RuntimeError::TypeError("initial_value must be str or None".into()))?;
        normalize_newlines(&text, newline.as_deref())
    };
    attach(heap, env, Data::Text(data, newline))
}

fn is_closed(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Bool(state(heap, env)?.borrow().data.is_none()))
}

fn close(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    state(heap, env)?.borrow_mut().data = None;
    Ok(Value::None)
}

fn open_receiver(heap: &mut Heap, env: Option<ObjectHandle>) -> RuntimeResult<Value> {
    let object = heap.native_method_receiver(env)?;
    // Query the actual stream's descriptor, including native raw subclasses.
    let check = heap.get_attribute(object.clone(), "closed")?.get()?;
    if crate::truthy(heap, &check)? {
        return Err(closed());
    }
    Ok(object)
}

fn capability(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    match &state(heap, env)?.borrow().data {
        Some(_) => Ok(Value::Bool(true)),
        None => Err(closed()),
    }
}

fn line_length(text: &[char], newline: Option<&str>) -> usize {
    match newline {
        Some("\r\n") => text
            .windows(2)
            .position(|pair| pair == ['\r', '\n'])
            .map_or(text.len(), |index| index + 2),
        Some("\r") => text
            .iter()
            .position(|item| *item == '\r')
            .map_or(text.len(), |index| index + 1),
        Some("") => text
            .iter()
            .position(|item| matches!(*item, '\r' | '\n'))
            .map_or(text.len(), |index| {
                let crlf = text.get(index..index + 2) == Some(&['\r', '\n']);
                index + if crlf { 2 } else { 1 }
            }),
        _ => text
            .iter()
            .position(|item| *item == '\n')
            .map_or(text.len(), |index| index + 1),
    }
}

fn size_arg(heap: &Heap, call: BoundCall) -> RuntimeResult<Option<usize>> {
    let call = bind(call, vec![optional("size", Value::None)])?;
    let size = call.get("size").unwrap();
    if *size == Value::None {
        return Ok(None);
    }
    Ok(usize::try_from(crate::os_errors::os_index(heap, size, false)?).ok())
}

fn read_at(
    heap: &Heap,
    env: Option<ObjectHandle>,
    limit: Option<usize>,
    line: bool,
) -> RuntimeResult<Value> {
    let stream = state(heap, env)?;
    let mut stream = stream.borrow_mut();
    let position = stream.position;
    let (value, consumed) = match stream.data.as_ref().ok_or_else(closed)? {
        Data::Bytes(data) => {
            let rest = data.get(position..).unwrap_or_default();
            let rest = &rest[..limit.unwrap_or(rest.len()).min(rest.len())];
            let used = if line {
                rest.iter()
                    .position(|byte| *byte == b'\n')
                    .map_or(rest.len(), |index| index + 1)
            } else {
                rest.len()
            };
            (Value::from(rest[..used].to_vec()), used)
        }
        Data::Text(data, newline) => {
            let rest = data.get(position..).unwrap_or_default();
            let rest = &rest[..limit.unwrap_or(rest.len()).min(rest.len())];
            let used = if line {
                line_length(rest, newline.as_deref())
            } else {
                rest.len()
            };
            (Value::from(rest[..used].iter().collect::<String>()), used)
        }
    };
    stream.position += consumed;
    Ok(value)
}

fn read(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    read_at(heap, env, size_arg(heap, call)?, false)
}

fn readline(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    read_at(heap, env, size_arg(heap, call)?, true)
}

fn replace_at<T: Copy + Default>(
    data: &mut Vec<T>,
    position: usize,
    new: &[T],
) -> RuntimeResult<usize> {
    if new.is_empty() {
        return Ok(position);
    }
    let end = position
        .checked_add(new.len())
        .ok_or_else(|| RuntimeError::OverflowError("I/O stream position is out of range".into()))?;
    if end > data.len() {
        data.try_reserve(end - data.len()).map_err(|_| {
            RuntimeError::OverflowError("I/O buffer exceeds native capacity".into())
        })?;
        data.resize(end, T::default());
    }
    data[position..end].copy_from_slice(new);
    Ok(end)
}

fn write(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let call = bind(call, vec![positional("data")])?;
    let input = call.get("data").unwrap();
    let stream = state(heap, env)?;
    let mut stream = stream.borrow_mut();
    let position = stream.position;
    let (end, written) = match stream.data.as_mut().ok_or_else(closed)? {
        Data::Bytes(data) => {
            let bytes = bytes_like(heap, input)?;
            (replace_at(data, position, &bytes)?, bytes.len())
        }
        Data::Text(data, newline) => {
            let text = heap
                .native_unicode(input)?
                .ok_or_else(|| RuntimeError::TypeError("string argument expected".into()))?;
            let translated = normalize_newlines(&text, newline.as_deref());
            (
                replace_at(data, position, &translated)?,
                text.chars().count(),
            )
        }
    };
    stream.position = end;
    Ok(Value::Int(written.into()))
}

fn open_length(data: &Data) -> Option<usize> {
    match data {
        Data::Bytes(data) => Some(data.len()),
        Data::Text(data, _) => Some(data.len()),
    }
}

fn tell(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let stream = state(heap, env)?;
    let stream = stream.borrow();
    if open_length(stream.data.as_ref().ok_or_else(closed)?).is_none() {
        return Err(unsupported(heap, "seek")?);
    }
    Ok(Value::Int(stream.position.into()))
}

fn seek(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let call = bind(
        call,
        vec![positional("pos"), optional("whence", Value::from(0))],
    )?;
    let offset = crate::os_errors::os_index(heap, call.get("pos").unwrap(), false)? as i128;
    let whence = crate::os_errors::os_index(heap, call.get("whence").unwrap(), false)?;
    let stream = state(heap, env)?;
    let mut stream = stream.borrow_mut();
    let data = stream.data.as_ref().ok_or_else(closed)?;
    let Some(length) = open_length(data) else {
        return Err(unsupported(heap, "seek")?);
    };
    let position = match whence {
        0 if offset >= 0 => offset,
        0 => {
            return Err(RuntimeError::ValueError(format!(
                "negative seek value {offset}"
            )));
        }
        1 | 2 => {
            if matches!(data, Data::Text(..)) && offset != 0 {
                let reference = if whence == 1 { "cur" } else { "end" };
                let error = heap.builtin_exception(
                    BuiltinType::OSError,
                    vec![Value::from(format!(
                        "Can't do nonzero {reference}-relative seeks"
                    ))],
                    None,
                )?;
                return Err(heap.raise(error)?);
            }
            let base = if whence == 1 { stream.position } else { length };
            (base as i128 + offset).max(0)
        }
        _ => {
            return Err(RuntimeError::ValueError(format!(
                "invalid whence ({whence}, should be 0, 1 or 2)"
            )));
        }
    };
    stream.position = usize::try_from(position)
        .map_err(|_| RuntimeError::OverflowError("new position too large".into()))?;
    Ok(Value::Int(stream.position.into()))
}

fn truncate(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let call = bind(call, vec![optional("size", Value::None)])?;
    let size = call.get("size").unwrap();
    let stream = state(heap, env)?;
    let requested = if *size == Value::None {
        stream.borrow().position
    } else {
        let signed = crate::os_errors::os_index(heap, size, false)?;
        usize::try_from(signed)
            .map_err(|_| RuntimeError::ValueError(format!("negative size value {signed}")))?
    };
    let mut stream = stream.borrow_mut();
    match stream.data.as_mut().ok_or_else(closed)? {
        Data::Bytes(data) => data.truncate(requested),
        Data::Text(data, _) => data.truncate(requested),
    }
    Ok(Value::Int(requested.into()))
}

fn getvalue(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let stream = state(heap, env)?;
    let stream = stream.borrow();
    match stream.data.as_ref().ok_or_else(closed)? {
        Data::Bytes(data) => Ok(Value::from(data.clone())),
        Data::Text(data, _) => Ok(Value::from(data.iter().collect::<String>())),
    }
}

fn enter(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    open_receiver(heap, env)
}

fn flush(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    enter(heap, env, call)?;
    Ok(Value::None)
}

fn exit(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(
        call,
        vec![
            positional("type"),
            positional("value"),
            positional("traceback"),
        ],
    )?;
    let stream = heap.native_method_receiver(env)?;
    let close = heap.get_attribute(stream, "close")?;
    heap.call_value(close.get()?, CallArgs::default())?.get()
}

fn next(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let stream = open_receiver(heap, env)?;
    let readline = heap.get_attribute(stream, "readline")?;
    let line = heap
        .call_value(readline.get()?, CallArgs::default())?
        .get()?;
    if !crate::truthy(heap, &line)? {
        let exception = heap.builtin_exception(BuiltinType::StopIteration, vec![], None)?;
        return Err(heap.raise(exception)?);
    }
    Ok(line)
}

fn make_class(
    heap: &Heap,
    module: ObjectHandle,
    key: &'static str,
    bases: Vec<ObjectHandle>,
) -> RuntimeResult<ObjectHandle> {
    let name = key.strip_prefix("_io.").expect("qualified I/O type");
    let class = if let Some(class) = heap.cached_native_class(key)? {
        class
    } else {
        let class = heap.type_object(TypeMetadata {
            name: name.into(),
            module: MODULE.into(),
            bases,
        })?;
        heap.set_attr(class, "__doc__", Value::None)?;
        heap.cache_native_class(key, class)?;
        class
    };
    heap.set_attr(module, name, Value::Object(class))?;
    Ok(class)
}

fn install_method(
    heap: &Heap,
    class: ObjectHandle,
    name: &str,
    code: NativeCode,
) -> RuntimeResult<()> {
    let method = heap.method_descriptor(class, name, None, code)?;
    heap.set_attr(class, name, Value::Object(method))
}

pub fn initialize_io(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let module = env.ok_or(RuntimeError::Unsupported(
        "native I/O initializer requires its module",
    ))?;
    let os_error = heap.builtin_type(BuiltinType::OSError)?;
    let value_error = heap.builtin_type(BuiltinType::ValueError)?;
    make_class(heap, module, UNSUPPORTED, vec![os_error, value_error])?;
    let blocking = heap.builtin_type(BuiltinType::BlockingIOError)?;
    heap.set_attr(module, "BlockingIOError", Value::Object(blocking))?;
    heap.set_attr(module, "DEFAULT_BUFFER_SIZE", Value::from(128 * 1024))?;
    let object = heap.builtin_type(BuiltinType::Object)?;
    let base = make_class(heap, module, "_io._IOBase", vec![object])?;
    let raw = make_class(heap, module, "_io._RawIOBase", vec![base])?;
    let binary = make_class(heap, module, "_io._BufferedIOBase", vec![base])?;
    let text = make_class(heap, module, "_io._TextIOBase", vec![base])?;
    let bytes_io = make_class(heap, module, "_io.BytesIO", vec![binary])?;
    let string_io = make_class(heap, module, "_io.StringIO", vec![text])?;
    let closed = heap.getset_descriptor(base, "closed", None, Some(base::is_closed), None)?;
    heap.set_attr(base, "closed", Value::Object(closed))?;
    for (name, code) in [
        ("__init__", init_base as NativeCode),
        ("close", base::close),
        ("flush", base::flush),
        ("readable", base::capability),
        ("writable", base::capability),
        ("seekable", base::capability),
        ("seek", seek),
        ("tell", tell),
        ("truncate", truncate),
        ("__enter__", enter),
        ("__exit__", exit),
        ("__iter__", enter),
        ("__next__", next),
    ] {
        install_method(heap, base, name, code)?;
    }
    for (class, init) in [(bytes_io, init_bytes as NativeCode), (string_io, init_text)] {
        for (name, code) in [
            ("__init__", init),
            ("getvalue", getvalue),
            ("read", read),
            ("write", write),
            ("readline", readline),
            ("close", close),
            ("flush", flush),
            ("readable", capability),
            ("writable", capability),
            ("seekable", capability),
        ] {
            install_method(heap, class, name, code)?;
        }
        let closed = heap.getset_descriptor(class, "closed", None, Some(is_closed), None)?;
        heap.set_attr(class, "closed", Value::Object(closed))?;
    }
    buffered::install(heap, module, binary)?;
    text::install(heap, module, text)?;
    #[cfg(any(windows, target_os = "linux"))]
    if let Some(file_io) = heap.cached_native_class("_io.FileIO")? {
        heap.set_attr(module, "FileIO", Value::Object(file_io))?;
    } else {
        let file_io = crate::native_file_io::install_fileio(heap, module, raw)?;
        heap.cache_native_class("_io.FileIO", file_io)?;
    }
    let open = export_function(heap, module, "open", open_file)?;
    export_function(heap, module, "open_code", open_code)?;
    export_function(heap, module, "text_encoding", text_encoding)?;
    let builtins = heap.builtins()?;
    if heap.dict_get(builtins, &Value::from("open"))?.is_none() {
        heap.dict_set(builtins, Value::from("open"), Value::Object(open))?;
    }
    Ok(Value::None)
}

fn class_value(heap: &Heap, name: &'static str) -> RuntimeResult<Value> {
    heap.cached_native_class(name)?
        .map(Value::Object)
        .ok_or_else(|| RuntimeError::RuntimeError(format!("uninitialized I/O type {name}")))
}

pub(crate) fn builtin_open(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if heap.cached_native_class("_io.FileIO")?.is_none() {
        let module = heap.module(MODULE)?;
        let _root = heap.root(Value::Object(module))?;
        initialize_io(heap, Some(module), BoundCall::default())?;
    }
    open_file(heap, None, call)
}

fn positional_call(values: Vec<Value>) -> CallArgs {
    CallArgs {
        arguments: values.into_iter().map(Argument::Positional).collect(),
    }
}

fn open_file(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let keyword = ParameterKind::PositionalOrKeyword;
    let args = bind(
        call,
        vec![
            Parameter::required("file", keyword),
            Parameter::defaulted("mode", keyword, Value::from("r")),
            Parameter::defaulted("buffering", keyword, Value::from(-1)),
            Parameter::defaulted("encoding", keyword, Value::None),
            Parameter::defaulted("errors", keyword, Value::None),
            Parameter::defaulted("newline", keyword, Value::None),
            Parameter::defaulted("closefd", keyword, Value::Bool(true)),
            Parameter::defaulted("opener", keyword, Value::None),
        ],
    )?;
    let mode = heap
        .native_unicode(args.get("mode").unwrap())?
        .ok_or_else(|| RuntimeError::TypeError("mode must be str".into()))?;
    if mode.bytes().any(|flag| !b"rwaxbt+".contains(&flag))
        || mode
            .bytes()
            .enumerate()
            .any(|(index, flag)| mode.as_bytes()[..index].contains(&flag))
        || mode.contains('b') && mode.contains('t')
    {
        return Err(RuntimeError::ValueError(format!("invalid mode: {mode:?}")));
    }
    let binary = mode.contains('b');
    if binary {
        for argument in ["encoding", "errors", "newline"] {
            if *args.get(argument).unwrap() != Value::None {
                return Err(RuntimeError::ValueError(format!(
                    "binary mode doesn't take an {argument} argument"
                )));
            }
        }
    }
    let buffering = crate::os_errors::os_index(heap, args.get("buffering").unwrap(), false)?;
    if buffering == 0 && !binary {
        return Err(RuntimeError::ValueError(
            "can't have unbuffered text I/O".into(),
        ));
    }
    let raw_class = class_value(heap, "_io.FileIO")?;
    let raw = heap.call_value(
        raw_class,
        positional_call(vec![
            args.get("file").unwrap().clone(),
            Value::from(mode.replace('t', "")),
            args.get("closefd").unwrap().clone(),
            args.get("opener").unwrap().clone(),
        ]),
    )?;
    if buffering == 0 {
        return raw.get();
    }
    let selected = if mode.contains('+') {
        "_io.BufferedRandom"
    } else if mode.contains('r') {
        "_io.BufferedReader"
    } else {
        "_io.BufferedWriter"
    };
    let buffered_class = class_value(heap, selected)?;
    let capacity = if buffering <= 1 {
        128 * 1024
    } else {
        buffering
    };
    let stream = heap.call_value(
        buffered_class,
        positional_call(vec![raw.get()?, Value::Int(capacity.into())]),
    )?;
    if binary {
        return stream.get();
    }
    let text_class = class_value(heap, "_io.TextIOWrapper")?;
    heap.call_value(
        text_class,
        positional_call(vec![
            stream.get()?,
            args.get("encoding").unwrap().clone(),
            args.get("errors").unwrap().clone(),
            args.get("newline").unwrap().clone(),
            Value::Bool(buffering == 1),
        ]),
    )?
    .get()
}

fn open_code(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let args = bind(call, vec![positional("path")])?;
    let path = args.get("path").unwrap().clone();
    if heap.native_unicode(&path)?.is_none() {
        return Err(RuntimeError::TypeError(
            "open_code() path must be a string".into(),
        ));
    }
    open_file(
        heap,
        None,
        BoundCall {
            varargs: vec![path, Value::from("rb")],
            ..Default::default()
        },
    )
}

fn text_encoding(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let args = bind(
        call,
        vec![
            positional("encoding"),
            optional("stacklevel", Value::from(2)),
        ],
    )?;
    crate::os_errors::os_index(heap, args.get("stacklevel").unwrap(), false)?;
    let encoding = args.get("encoding").unwrap().clone();
    if encoding != Value::None {
        return Ok(encoding);
    }
    let sys = heap.ensure_sys_module()?.get()?;
    let flags = heap.get_attribute(sys, "flags")?.get()?;
    let utf8_mode = heap.get_attribute(flags, "utf8_mode")?.get()?;
    Ok(Value::from(if crate::truthy(heap, &utf8_mode)? {
        "utf-8"
    } else {
        "locale"
    }))
}

fn export_function(
    heap: &Heap,
    module: ObjectHandle,
    name: &str,
    callback: NativeCode,
) -> RuntimeResult<ObjectHandle> {
    let function = heap.builtin_function(NativeFunction {
        code: callback,
        environment: None,
        metadata: FunctionMetadata {
            name: name.into(),
            qualname: name.into(),
            module: MODULE.into(),
            signature: Signature {
                varargs: Some("args".into()),
                varkw: Some("kwargs".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    heap.set_attr(module, name, Value::Object(function))?;
    Ok(function)
}
