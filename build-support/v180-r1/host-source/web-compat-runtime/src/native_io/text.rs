//! Text wrappers and incremental universal-newline decoding.
use super::*;
use std::{cell::Cell, collections::VecDeque};

#[derive(Debug)]
pub(crate) enum TextObject {
    Stream(TextStream),
    Decoder(RefCell<Decoder>),
}

#[derive(Debug)]
pub(crate) struct TextStream {
    mutable: RefCell<TextState>,
    active: Cell<bool>,
}

#[derive(Debug)]
struct TextState {
    buffer: Value,
    encoding: Value,
    errors: Value,
    newline: Option<String>,
    line_buffering: bool,
    write_through: bool,
    decoded: VecDeque<char>,
    eof: bool,
}

#[derive(Debug)]
pub(crate) struct Decoder {
    decoder: Value,
    translate: bool,
    pending_cr: bool,
    seen: u8,
}

impl TextObject {
    pub(crate) fn edges(&self) -> Vec<Value> {
        match self {
            Self::Stream(stream) => {
                let state = stream.mutable.borrow();
                vec![
                    state.buffer.clone(),
                    state.encoding.clone(),
                    state.errors.clone(),
                ]
            }
            Self::Decoder(decoder) => vec![decoder.borrow().decoder.clone()],
        }
    }
}

fn invoke(
    heap: &mut Heap,
    object: Value,
    name: &str,
    arguments: Vec<Value>,
) -> RuntimeResult<Value> {
    let method = heap.get_attribute(object, name)?;
    heap.call_value(
        method.get()?,
        CallArgs {
            arguments: arguments.into_iter().map(Argument::Positional).collect(),
        },
    )?
    .get()
}

fn get(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<Rc<TextObject>> {
    match heap.native_instance_payload(receiver(heap, env)?)? {
        Some(NativeInstancePayload::IoText(state)) => Ok(state),
        _ => Err(RuntimeError::ValueError(
            "I/O operation on uninitialized object".into(),
        )),
    }
}

fn attach_text(heap: &Heap, env: Option<ObjectHandle>, value: TextObject) -> RuntimeResult<Value> {
    heap.set_native_instance_payload(
        receiver(heap, env)?,
        NativeInstancePayload::IoText(Rc::new(value)),
    )?;
    Ok(Value::None)
}

fn text_state(value: &TextObject) -> RuntimeResult<&TextStream> {
    match value {
        TextObject::Stream(stream) => Ok(stream),
        _ => Err(RuntimeError::TypeError("expected a text stream".into())),
    }
}

fn checked_newline(value: &Value) -> RuntimeResult<Option<String>> {
    match value {
        Value::None => Ok(None),
        Value::Unicode(text) if matches!(text.as_ref(), "" | "\n" | "\r" | "\r\n") => {
            Ok(Some(text.to_string()))
        }
        Value::Unicode(_) => Err(RuntimeError::ValueError("illegal newline value".into())),
        _ => Err(RuntimeError::TypeError(
            "newline must be str or None".into(),
        )),
    }
}

fn init_wrapper(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let keyword = ParameterKind::PositionalOrKeyword;
    let args = bind(
        call,
        vec![
            Parameter::required("buffer", keyword),
            Parameter::defaulted("encoding", keyword, Value::None),
            Parameter::defaulted("errors", keyword, Value::None),
            Parameter::defaulted("newline", keyword, Value::None),
            Parameter::defaulted("line_buffering", keyword, Value::Bool(false)),
            Parameter::defaulted("write_through", keyword, Value::Bool(false)),
        ],
    )?;
    let buffer = args.get("buffer").unwrap().clone();
    let encoding = match args.get("encoding").unwrap() {
        Value::None => Value::from("utf-8"),
        value if *value == Value::from("locale") => Value::from("utf-8"),
        value @ Value::Unicode(_) => value.clone(),
        _ => {
            return Err(RuntimeError::TypeError(
                "encoding must be str or None".into(),
            ));
        }
    };
    let errors = match args.get("errors").unwrap() {
        Value::None => Value::from("strict"),
        value @ Value::Unicode(_) => value.clone(),
        _ => return Err(RuntimeError::TypeError("errors must be str or None".into())),
    };
    let newline = checked_newline(args.get("newline").unwrap())?;
    let line_buffering = crate::truthy(heap, args.get("line_buffering").unwrap())?;
    let write_through = crate::truthy(heap, args.get("write_through").unwrap())?;
    // The codec is validated even for a new, empty file.
    invoke(
        heap,
        Value::from(Vec::new()),
        "decode",
        vec![encoding.clone(), errors.clone()],
    )?;
    attach_text(
        heap,
        env,
        TextObject::Stream(TextStream {
            mutable: RefCell::new(TextState {
                buffer,
                encoding,
                errors,
                newline,
                line_buffering,
                write_through,
                decoded: VecDeque::new(),
                eof: false,
            }),
            active: Cell::new(false),
        }),
    )
}

struct Active<'a>(&'a Cell<bool>);
impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

fn active(stream: &TextStream) -> RuntimeResult<Active<'_>> {
    if stream.active.replace(true) {
        return Err(RuntimeError::RuntimeError(
            "reentrant call inside text stream".into(),
        ));
    }
    Ok(Active(&stream.active))
}

fn closed_value(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let state = get(heap, env)?;
    let buffer = text_state(&state)?.mutable.borrow().buffer.clone();
    heap.get_attribute(buffer, "closed")?.get()
}

fn buffer_value(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let state = get(heap, env)?;
    Ok(text_state(&state)?.mutable.borrow().buffer.clone())
}

fn encoding_value(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let state = get(heap, env)?;
    Ok(text_state(&state)?.mutable.borrow().encoding.clone())
}

fn errors_value(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let state = get(heap, env)?;
    Ok(text_state(&state)?.mutable.borrow().errors.clone())
}

fn load(heap: &mut Heap, stream: &TextStream) -> RuntimeResult<()> {
    let (buffer, encoding, errors, universal) = {
        let state = stream.mutable.borrow();
        if state.eof {
            return Ok(());
        }
        (
            state.buffer.clone(),
            state.encoding.clone(),
            state.errors.clone(),
            state.newline.is_none(),
        )
    };
    let bytes = invoke(heap, buffer, "read", vec![])?;
    let decoded = invoke(heap, bytes, "decode", vec![encoding, errors])?;
    let Value::Unicode(text) = decoded else {
        return Err(RuntimeError::TypeError(
            "text codec returned a non-string value".into(),
        ));
    };
    let mut state = stream.mutable.borrow_mut();
    state.decoded.extend(if universal {
        normalize_newlines(&text, None)
    } else {
        text.chars().collect::<Vec<_>>()
    });
    state.eof = true;
    Ok(())
}

fn consume(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    line: bool,
) -> RuntimeResult<Value> {
    let size = size_arg(heap, call)?;
    open_receiver(heap, env)?;
    if size == Some(0) {
        return Ok(Value::from(""));
    }
    let object = get(heap, env)?;
    let stream = text_state(&object)?;
    let _active = active(stream)?;
    load(heap, stream)?;
    let mut state = stream.mutable.borrow_mut();
    let limit = size.unwrap_or(state.decoded.len()).min(state.decoded.len());
    let used = if line {
        let data: Vec<_> = state.decoded.iter().take(limit).copied().collect();
        line_length(&data, state.newline.as_deref())
    } else {
        limit
    };
    Ok(Value::from(state.decoded.drain(..used).collect::<String>()))
}

fn read_text(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    consume(heap, env, call, false)
}

fn read_line(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    consume(heap, env, call, true)
}

fn write_text(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let args = bind(call, vec![positional("text")])?;
    let text = heap
        .native_unicode(args.get("text").unwrap())?
        .ok_or_else(|| RuntimeError::TypeError("write() argument must be str".into()))?;
    open_receiver(heap, env)?;
    let object = get(heap, env)?;
    let stream = text_state(&object)?;
    let _active = active(stream)?;
    let (buffer, encoding, errors, translated, flush) = {
        let state = stream.mutable.borrow();
        if !state.decoded.is_empty() {
            return Err(unsupported(
                heap,
                "write after buffered text read requires seek",
            )?);
        }
        let newline = state
            .newline
            .as_deref()
            .unwrap_or(if cfg!(windows) { "\r\n" } else { "\n" });
        let translated = match newline {
            "\r" | "\r\n" => text.replace('\n', newline),
            _ => text.to_string(),
        };
        let flush = state.write_through
            || state.line_buffering && (text.contains('\n') || text.contains('\r'));
        (
            state.buffer.clone(),
            state.encoding.clone(),
            state.errors.clone(),
            translated,
            flush,
        )
    };
    let bytes = invoke(
        heap,
        Value::from(translated),
        "encode",
        vec![encoding, errors],
    )?;
    invoke(heap, buffer.clone(), "write", vec![bytes])?;
    if flush {
        invoke(heap, buffer, "flush", vec![])?;
    }
    Ok(Value::Int(text.chars().count().into()))
}

macro_rules! forward_text {
    ($($name:ident),* $(,)?) => {$(
        fn $name(heap: &mut Heap, env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
            bind(args, vec![])?;
            let object = get(heap, env)?;
            let buffer = text_state(&object)?.mutable.borrow().buffer.clone();
            invoke(heap, buffer, stringify!($name), vec![])
        }
    )*};
}
forward_text!(readable, writable, seekable, flush, close, fileno);

fn seek_text(heap: &mut Heap, env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    let args = bind(
        args,
        vec![positional("cookie"), optional("whence", Value::from(0))],
    )?;
    let cookie = crate::os_errors::os_index(heap, args.get("cookie").unwrap(), false)?;
    let origin = crate::os_errors::os_index(heap, args.get("whence").unwrap(), false)?;
    if cookie != 0 || !matches!(origin, 0 | 2) {
        return Err(unsupported(
            heap,
            "native text seek supports the start or end of the stream",
        )?);
    }
    let object = get(heap, env)?;
    let stream = text_state(&object)?;
    let _active = active(stream)?;
    let buffer = stream.mutable.borrow().buffer.clone();
    let position = invoke(
        heap,
        buffer,
        "seek",
        vec![Value::from(0), Value::Int(origin.into())],
    )?;
    let mut state = stream.mutable.borrow_mut();
    state.decoded.clear();
    state.eof = false;
    Ok(position)
}

fn tell_text(heap: &mut Heap, env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    bind(args, vec![])?;
    let object = get(heap, env)?;
    let state = text_state(&object)?.mutable.borrow();
    if !state.decoded.is_empty() {
        return Err(unsupported(
            heap,
            "text position cookie with buffered characters",
        )?);
    }
    let buffer = state.buffer.clone();
    drop(state);
    invoke(heap, buffer, "tell", vec![])
}

fn decoder_state(object: &TextObject) -> RuntimeResult<&RefCell<Decoder>> {
    match object {
        TextObject::Decoder(cell) => Ok(cell),
        _ => Err(RuntimeError::TypeError(
            "expected an incremental decoder".into(),
        )),
    }
}

fn init_decoder(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let keyword = ParameterKind::PositionalOrKeyword;
    let call = bind(
        call,
        vec![
            Parameter::required("decoder", keyword),
            Parameter::required("translate", keyword),
            Parameter::defaulted("errors", keyword, Value::from("strict")),
        ],
    )?;
    let translate = crate::truthy(heap, call.get("translate").unwrap())?;
    attach_text(
        heap,
        env,
        TextObject::Decoder(RefCell::new(Decoder {
            decoder: call.get("decoder").unwrap().clone(),
            translate,
            pending_cr: false,
            seen: 0,
        })),
    )
}

fn decode(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let keyword = ParameterKind::PositionalOrKeyword;
    let call = bind(
        call,
        vec![
            Parameter::required("input", keyword),
            Parameter::defaulted("final", keyword, Value::Bool(false)),
        ],
    )?;
    let final_chunk = crate::truthy(heap, call.get("final").unwrap())?;
    let input = call.get("input").unwrap().clone();
    let object = get(heap, env)?;
    let cell = decoder_state(&object)?;
    let decoder = cell.borrow().decoder.clone();
    let value = if decoder == Value::None {
        input
    } else {
        invoke(
            heap,
            decoder,
            "decode",
            vec![input, Value::Bool(final_chunk)],
        )?
    };
    let text = heap
        .native_unicode(&value)?
        .ok_or_else(|| RuntimeError::TypeError("decoder did not return a string".into()))?;
    let mut state = cell.borrow_mut();
    let mut data = String::new();
    if state.pending_cr {
        data.push('\r');
    }
    data.push_str(&text);
    state.pending_cr = !final_chunk && data.ends_with('\r');
    if state.pending_cr {
        data.pop();
    }
    let mut chars = data.chars().peekable();
    let mut result = String::new();
    while let Some(item) = chars.next() {
        if item == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
                state.seen |= 4;
                result.push_str(if state.translate { "\n" } else { "\r\n" });
            } else {
                state.seen |= 1;
                result.push(if state.translate { '\n' } else { '\r' });
            }
        } else {
            if item == '\n' {
                state.seen |= 2;
            }
            result.push(item);
        }
    }
    Ok(Value::from(result))
}

fn reset(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    bind(call, vec![])?;
    let object = get(heap, env)?;
    let cell = decoder_state(&object)?;
    let decoder = cell.borrow().decoder.clone();
    if decoder != Value::None {
        invoke(heap, decoder, "reset", vec![])?;
    }
    let mut state = cell.borrow_mut();
    state.pending_cr = false;
    state.seen = 0;
    Ok(Value::None)
}

fn newlines(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let object = get(heap, env)?;
    let seen = decoder_state(&object)?.borrow().seen;
    let values = [(1, "\r"), (2, "\n"), (4, "\r\n")]
        .into_iter()
        .filter_map(|(mask, newline)| (seen & mask != 0).then_some(Value::from(newline)))
        .collect::<Vec<_>>();
    Ok(match values.as_slice() {
        [] => Value::None,
        [one] => one.clone(),
        _ => Value::Object(heap.tuple(values)?),
    })
}

pub(super) fn install(heap: &Heap, module: ObjectHandle, base: ObjectHandle) -> RuntimeResult<()> {
    let wrapper = make_class(heap, module, "_io.TextIOWrapper", vec![base])?;
    for (name, method) in [
        ("__init__", init_wrapper as NativeCode),
        ("read", read_text),
        ("readline", read_line),
        ("write", write_text),
        ("readable", readable),
        ("writable", writable),
        ("seekable", seekable),
        ("flush", flush),
        ("close", close),
        ("seek", seek_text),
        ("tell", tell_text),
        ("fileno", fileno),
    ] {
        install_method(heap, wrapper, name, method)?;
    }
    for (name, getter) in [
        ("closed", closed_value as NativeCode),
        ("buffer", buffer_value),
        ("encoding", encoding_value),
        ("errors", errors_value),
    ] {
        let descriptor = heap.getset_descriptor(wrapper, name, None, Some(getter), None)?;
        heap.set_attr(wrapper, name, Value::Object(descriptor))?;
    }
    let object = heap.builtin_type(BuiltinType::Object)?;
    let decoder = make_class(heap, module, "_io.IncrementalNewlineDecoder", vec![object])?;
    for (name, method) in [
        ("__init__", init_decoder as NativeCode),
        ("decode", decode),
        ("reset", reset),
    ] {
        install_method(heap, decoder, name, method)?;
    }
    let descriptor = heap.getset_descriptor(decoder, "newlines", None, Some(newlines), None)?;
    heap.set_attr(decoder, "newlines", Value::Object(descriptor))?;
    Ok(())
}
