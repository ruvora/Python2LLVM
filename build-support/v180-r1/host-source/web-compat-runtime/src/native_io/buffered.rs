//! Buffered binary wrappers around real readable and writable streams.
use super::*;
use std::{cell::Cell, collections::VecDeque};

const DEFAULT_CAPACITY: usize = 128 * 1024;

#[derive(Debug)]
struct State {
    input: Option<Value>,
    output: Option<Value>,
    read_ahead: VecDeque<u8>,
    pending: Vec<u8>,
    capacity: usize,
    closed: bool,
}

#[derive(Debug)]
pub(crate) struct Buffer {
    state: RefCell<State>,
    active: Cell<bool>,
}

impl Buffer {
    pub(crate) fn edges(&self) -> Vec<Value> {
        let state = self.state.borrow();
        state
            .input
            .iter()
            .chain(state.output.iter())
            .cloned()
            .collect()
    }

    fn enter(&self) -> RuntimeResult<Active<'_>> {
        if self.active.replace(true) {
            return Err(RuntimeError::RuntimeError(
                "reentrant call inside buffered stream".into(),
            ));
        }
        Ok(Active(&self.active))
    }

    fn check_open(&self) -> RuntimeResult<()> {
        if self.state.borrow().closed {
            Err(closed())
        } else {
            Ok(())
        }
    }
}

struct Active<'a>(&'a Cell<bool>);
impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

fn get(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<Rc<Buffer>> {
    match heap.native_instance_payload(receiver(heap, env)?)? {
        Some(NativeInstancePayload::IoBuffer(buffer)) => Ok(buffer),
        _ => Err(RuntimeError::ValueError(
            "I/O operation on uninitialized object".into(),
        )),
    }
}

fn call(heap: &mut Heap, raw: Value, name: &str, args: Vec<Value>) -> RuntimeResult<Value> {
    let method = heap.get_attribute(raw, name)?;
    heap.call_value(
        method.get()?,
        CallArgs {
            arguments: args.into_iter().map(Argument::Positional).collect(),
        },
    )?
    .get()
}

fn init(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    arguments: BoundCall,
    readable: bool,
    writable: bool,
    pair: bool,
) -> RuntimeResult<Value> {
    let keyword = ParameterKind::PositionalOrKeyword;
    let mut parameters = if pair {
        vec![
            Parameter::required("reader", keyword),
            Parameter::required("writer", keyword),
        ]
    } else {
        vec![Parameter::required("raw", keyword)]
    };
    parameters.push(Parameter::defaulted(
        "buffer_size",
        keyword,
        Value::Int(DEFAULT_CAPACITY.into()),
    ));
    let arguments = bind(arguments, parameters)?;
    let capacity = crate::os_errors::os_index(heap, arguments.get("buffer_size").unwrap(), false)?;
    if capacity <= 0 {
        return Err(RuntimeError::ValueError(
            "buffer size must be strictly positive".into(),
        ));
    }
    let input = readable.then(|| {
        arguments
            .get(if pair { "reader" } else { "raw" })
            .unwrap()
            .clone()
    });
    let output = writable.then(|| {
        arguments
            .get(if pair { "writer" } else { "raw" })
            .unwrap()
            .clone()
    });
    for (side, capability) in [(input.as_ref(), "readable"), (output.as_ref(), "writable")] {
        if let Some(side) = side {
            let permitted = call(heap, side.clone(), capability, vec![])?;
            if !crate::truthy(heap, &permitted)? {
                return Err(unsupported(
                    heap,
                    &format!("File or stream is not {capability}."),
                )?);
            }
        }
    }
    heap.set_native_instance_payload(
        receiver(heap, env)?,
        NativeInstancePayload::IoBuffer(Rc::new(Buffer {
            state: RefCell::new(State {
                input,
                output,
                capacity: capacity as usize,
                closed: false,
                read_ahead: VecDeque::new(),
                pending: vec![],
            }),
            active: Cell::new(false),
        })),
    )?;
    Ok(Value::None)
}

fn reader(heap: &mut Heap, env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    init(heap, env, args, true, false, false)
}
fn writer(heap: &mut Heap, env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    init(heap, env, args, false, true, false)
}
fn random(heap: &mut Heap, env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    init(heap, env, args, true, true, false)
}
fn pair(heap: &mut Heap, env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    init(heap, env, args, true, true, true)
}

fn is_closed(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let buffer = get(heap, env)?;
    let state = buffer.state.borrow();
    if state.closed {
        return Ok(Value::Bool(true));
    }
    let raw = state
        .output
        .as_ref()
        .or(state.input.as_ref())
        .unwrap()
        .clone();
    drop(state);
    heap.get_attribute(raw, "closed")?.get()
}

fn raw(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let buffer = get(heap, env)?;
    let state = buffer.state.borrow();
    Ok(state
        .input
        .as_ref()
        .or(state.output.as_ref())
        .unwrap()
        .clone())
}

fn fileno(heap: &mut Heap, env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    bind(args, vec![])?;
    let buffer = get(heap, env)?;
    buffer.check_open()?;
    let raw = raw(heap, env, BoundCall::default())?;
    call(heap, raw, "fileno", vec![])
}

fn pair_fileno(heap: &mut Heap, _: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    bind(args, vec![])?;
    // A pair can wrap two unrelated descriptors, so it has no single fd.
    Err(unsupported(heap, "fileno")?)
}

fn flush_pending(heap: &mut Heap, buffer: &Buffer) -> RuntimeResult<()> {
    loop {
        let (raw, pending) = {
            let state = buffer.state.borrow();
            if state.pending.is_empty() {
                return Ok(());
            }
            (
                state.output.as_ref().unwrap().clone(),
                state.pending.clone(),
            )
        };
        let result = call(heap, raw, "write", vec![Value::from(pending)])?;
        if result == Value::None {
            let err = heap.builtin_exception(
                BuiltinType::BlockingIOError,
                vec![Value::from("write could not complete")],
                None,
            )?;
            return Err(heap.raise(err)?);
        }
        let written = crate::os_errors::os_index(heap, &result, false)?;
        let mut state = buffer.state.borrow_mut();
        let written = usize::try_from(written)
            .ok()
            .filter(|written| *written <= state.pending.len());
        let Some(written) = written.filter(|written| *written != 0) else {
            return Err(RuntimeError::ValueError(
                "raw write() returned an invalid length".into(),
            ));
        };
        state.pending.drain(..written);
    }
}

fn pull(
    heap: &mut Heap,
    buffer: &Buffer,
    limit: Option<usize>,
    line: bool,
) -> RuntimeResult<Value> {
    let _active = buffer.enter()?;
    buffer.check_open()?;
    flush_pending(heap, buffer)?;
    let (raw, capacity) = {
        let state = buffer.state.borrow();
        let Some(raw) = state.input.clone() else {
            return Err(unsupported(heap, "read")?);
        };
        (raw, state.capacity)
    };
    let mut result = Vec::new();
    loop {
        let reached = {
            let mut state = buffer.state.borrow_mut();
            let left = limit.unwrap_or(usize::MAX) - result.len();
            let available = state.read_ahead.len().min(left);
            let newline = line
                .then(|| {
                    state
                        .read_ahead
                        .iter()
                        .take(available)
                        .position(|byte| *byte == b'\n')
                })
                .flatten();
            let take = newline.map_or(available, |index| index + 1);
            result.extend(state.read_ahead.drain(..take));
            limit == Some(result.len()) || newline.is_some()
        };
        if reached {
            return Ok(Value::from(result));
        }
        let arguments = match limit {
            None if !line => vec![],
            Some(limit) if !line => vec![Value::Int(capacity.max(limit - result.len()).into())],
            _ => vec![Value::Int(capacity.into())],
        };
        let batch = call(heap, raw.clone(), "read", arguments)?;
        match batch {
            Value::None if result.is_empty() => return Ok(Value::None),
            Value::None => return Ok(Value::from(result)),
            Value::Bytes(bytes) if bytes.is_empty() => return Ok(Value::from(result)),
            Value::Bytes(bytes) if limit.is_none() && !line => {
                result.extend_from_slice(&bytes);
                return Ok(Value::from(result));
            }
            Value::Bytes(bytes) => buffer
                .state
                .borrow_mut()
                .read_ahead
                .extend(bytes.iter().copied()),
            _ => {
                return Err(RuntimeError::TypeError(
                    "raw read() must return bytes".into(),
                ));
            }
        }
    }
}

fn read(heap: &mut Heap, env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    let buffer = get(heap, env)?;
    let size = size_arg(heap, args)?;
    pull(heap, &buffer, size, false)
}

fn readline(heap: &mut Heap, env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    let buffer = get(heap, env)?;
    let size = size_arg(heap, args)?;
    pull(heap, &buffer, size, true)
}

fn write(heap: &mut Heap, env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    let args = bind(args, vec![positional("data")])?;
    let bytes = bytes_like(heap, args.get("data").unwrap())?;
    let buffer = get(heap, env)?;
    let _active = buffer.enter()?;
    buffer.check_open()?;
    let (raw, ahead) = {
        let state = buffer.state.borrow();
        let Some(raw) = state.output.clone() else {
            return Err(unsupported(heap, "write")?);
        };
        let ahead = if state.input.as_ref() == state.output.as_ref() {
            state.read_ahead.len()
        } else {
            0
        };
        (raw, ahead)
    };
    if ahead > 0 {
        call(
            heap,
            raw,
            "seek",
            vec![Value::Int(-num_bigint::BigInt::from(ahead)), Value::from(1)],
        )?;
        buffer.state.borrow_mut().read_ahead.clear();
    }
    let length = bytes.len();
    let flush = {
        let mut state = buffer.state.borrow_mut();
        state.pending.extend(bytes);
        state.pending.len() >= state.capacity
    };
    if flush {
        flush_pending(heap, &buffer)?;
    }
    Ok(Value::Int(length.into()))
}

fn flush(heap: &mut Heap, env: Option<ObjectHandle>, arguments: BoundCall) -> RuntimeResult<Value> {
    bind(arguments, vec![])?;
    let buffer = get(heap, env)?;
    let _active = buffer.enter()?;
    buffer.check_open()?;
    flush_contents(heap, &buffer)
}

fn flush_contents(heap: &mut Heap, buffer: &Buffer) -> RuntimeResult<Value> {
    flush_pending(heap, buffer)?;
    let (raw, input, output, ahead) = {
        let state = buffer.state.borrow();
        (
            state.output.as_ref().or(state.input.as_ref()).unwrap().clone(),
            state.input.clone(),
            state.output.clone(),
            state.read_ahead.len(),
        )
    };
    if output.is_none() {
        return call(heap, raw, "flush", vec![]);
    }
    if input.is_some() && input == output {
        call(
            heap,
            raw,
            "seek",
            vec![Value::Int(-num_bigint::BigInt::from(ahead)), Value::from(1)],
        )?;
        buffer.state.borrow_mut().read_ahead.clear();
    }
    // BufferedWriter (and the writer half of RWPair) flushes pending writes;
    // invoking raw.flush here would introduce an extra Python callback.
    Ok(Value::None)
}

fn close_buffer(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    arguments: BoundCall,
) -> RuntimeResult<Value> {
    bind(arguments, vec![])?;
    let buffer = get(heap, env)?;
    let _active = buffer.enter()?;
    if buffer.state.borrow().closed {
        return Ok(Value::None);
    }
    let flushed = flush_contents(heap, &buffer);
    let (output, input) = {
        let mut state = buffer.state.borrow_mut();
        state.closed = true;
        let output = state.output.clone();
        let input = state
            .input
            .clone()
            .filter(|input| Some(input) != output.as_ref());
        (output, input)
    };
    let write_close = output
        .map(|raw| call(heap, raw, "close", vec![]))
        .transpose();
    let read_close = input
        .map(|raw| call(heap, raw, "close", vec![]))
        .transpose();
    flushed?;
    write_close?;
    read_close?;
    Ok(Value::None)
}

fn readable(heap: &mut Heap, env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    bind(args, vec![])?;
    let buffer = get(heap, env)?;
    buffer.check_open()?;
    Ok(Value::Bool(buffer.state.borrow().input.is_some()))
}

fn writable(heap: &mut Heap, env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    bind(args, vec![])?;
    let buffer = get(heap, env)?;
    buffer.check_open()?;
    Ok(Value::Bool(buffer.state.borrow().output.is_some()))
}

fn seekable(heap: &mut Heap, env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    bind(args, vec![])?;
    let buffer = get(heap, env)?;
    buffer.check_open()?;
    let raw = {
        let state = buffer.state.borrow();
        if state.input.is_some() && state.output.is_some() && state.input != state.output {
            return Ok(Value::Bool(false));
        }
        state
            .input
            .as_ref()
            .or(state.output.as_ref())
            .unwrap()
            .clone()
    };
    call(heap, raw, "seekable", vec![])
}

fn position_source(heap: &Heap, buffer: &Buffer) -> RuntimeResult<(Value, usize, usize)> {
    let state = buffer.state.borrow();
    if state.input.is_some() && state.output.is_some() && state.input != state.output {
        return Err(unsupported(heap, "seek")?);
    }
    Ok((
        state
            .input
            .as_ref()
            .or(state.output.as_ref())
            .unwrap()
            .clone(),
        state.read_ahead.len(),
        state.pending.len(),
    ))
}

fn tell(heap: &mut Heap, env: Option<ObjectHandle>, args: BoundCall) -> RuntimeResult<Value> {
    bind(args, vec![])?;
    let buffer = get(heap, env)?;
    let _active = buffer.enter()?;
    buffer.check_open()?;
    let (raw, ahead, pending) = position_source(heap, &buffer)?;
    let value = call(heap, raw, "tell", vec![])?;
    let Value::Int(actual) = crate::native_operator_index(heap, &value)? else {
        unreachable!("index returns an integer");
    };
    Ok(Value::Int(actual - ahead + pending))
}

fn seek_buffer(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    args: BoundCall,
) -> RuntimeResult<Value> {
    let args = bind(
        args,
        vec![positional("pos"), optional("whence", Value::from(0))],
    )?;
    let origin = crate::os_errors::os_index(heap, args.get("whence").unwrap(), false)?;
    let Value::Int(offset) = crate::native_operator_index(heap, args.get("pos").unwrap())? else {
        unreachable!("index returns an integer");
    };
    let buffer = get(heap, env)?;
    let _active = buffer.enter()?;
    buffer.check_open()?;
    flush_pending(heap, &buffer)?;
    let (raw, ahead, _) = position_source(heap, &buffer)?;
    let offset = if origin == 1 { offset - ahead } else { offset };
    let position = call(
        heap,
        raw,
        "seek",
        vec![Value::Int(offset), Value::Int(origin.into())],
    )?;
    buffer.state.borrow_mut().read_ahead.clear();
    Ok(position)
}

pub(super) fn install(heap: &Heap, module: ObjectHandle, base: ObjectHandle) -> RuntimeResult<()> {
    for (key, init) in [
        ("_io.BufferedReader", reader as NativeCode),
        ("_io.BufferedWriter", writer),
        ("_io.BufferedRandom", random),
        ("_io.BufferedRWPair", pair),
    ] {
        let class = make_class(heap, module, key, vec![base])?;
        for (name, code) in [
            ("__init__", init),
            ("read", read),
            ("readline", readline),
            ("write", write),
            ("flush", flush),
            ("close", close_buffer),
            ("readable", readable),
            ("writable", writable),
            ("seekable", seekable),
            ("seek", seek_buffer),
            ("tell", tell),
        ] {
            install_method(heap, class, name, code)?;
        }
        let closed = heap.getset_descriptor(class, "closed", None, Some(is_closed), None)?;
        heap.set_attr(class, "closed", Value::Object(closed))?;
        if key != "_io.BufferedRWPair" {
            let descriptor = heap.getset_descriptor(class, "raw", None, Some(raw), None)?;
            heap.set_attr(class, "raw", Value::Object(descriptor))?;
            install_method(heap, class, "fileno", fileno)?;
        } else {
            install_method(heap, class, "fileno", pair_fileno)?;
        }
    }
    Ok(())
}
