//! Native iterator used by the original Python 3.14 tokenize module.
use crate::modules::RegisteredModule;
use crate::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

mod lexer;
mod typing_expression;

pub(crate) use typing_expression::{TypingExpressionError, validate_typing_expression};

use lexer::{Lexer, Step, Token};

const MODULE: &str = "_tokenize";
pub(crate) const CLASS: &str = "_tokenize.TokenizerIter";
const ENDMARKER: i64 = 0;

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

#[derive(Debug)]
pub(crate) struct Tokenizer {
    readline: Value,
    encoding: Option<Rc<str>>,
    extra_tokens: bool,
    active: Cell<bool>,
    state: RefCell<Iteration>,
}

impl Tokenizer {
    pub(crate) fn edges(&self) -> Vec<Value> {
        vec![self.readline.clone()]
    }
}

#[derive(Debug)]
struct Iteration {
    lexer: Lexer,
    has_input: bool,
    input_ended: bool,
    exhausted: bool,
    unsupported: Option<&'static str>,
}

struct ActiveIteration<'a>(&'a Cell<bool>);

impl Drop for ActiveIteration<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

fn initialize(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = env.ok_or(RuntimeError::Unsupported("_tokenize module is unavailable"))?;
    let class = match heap.cached_native_class(CLASS)? {
        Some(class) => class,
        None => install_class(heap)?,
    };
    heap.set_attr(module, "TokenizerIter", Value::Object(class))?;
    Ok(Value::None)
}

fn install_class(heap: &Heap) -> RuntimeResult<ObjectHandle> {
    let class = heap.type_object(TypeMetadata {
        name: "TokenizerIter".into(),
        module: MODULE.into(),
        bases: vec![heap.builtin_type(BuiltinType::Object)?],
    })?;
    let _class = heap.root(Value::Object(class))?;
    heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type)?))?;
    let namespace = heap.dict()?;
    let _namespace = heap.root(Value::Object(namespace))?;
    let slots = heap.tuple(Vec::new())?;
    heap.dict_set(namespace, Value::from("__slots__"), Value::Object(slots))?;
    heap.configure_type_slots(class, namespace)?;
    heap.set_attr(class, "__module__", Value::from(MODULE))?;

    let constructor = heap.builtin_function(NativeFunction {
        code: construct,
        environment: Some(class),
        metadata: FunctionMetadata {
            name: "__new__".into(),
            qualname: "TokenizerIter.__new__".into(),
            module: MODULE.into(),
            signature: Signature {
                parameters: vec![
                    Parameter::required("cls", ParameterKind::PositionalOnly),
                    Parameter::required("readline", ParameterKind::PositionalOnly),
                    Parameter::required("extra_tokens", ParameterKind::KeywordOnly),
                ],
                varkw: Some("options".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    let _constructor = heap.root(Value::Object(constructor))?;
    let constructor = heap.static_method(constructor)?;
    heap.set_attr(class, "__new__", Value::Object(constructor))?;
    for (name, code) in [("__iter__", iter_self as NativeCode), ("__next__", next_token)] {
        let descriptor = heap.slot_wrapper_descriptor(class, name, None, code)?;
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    heap.cache_native_class(CLASS, class)?;
    Ok(class)
}

fn construct(heap: &mut Heap, class: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let class = class.ok_or(RuntimeError::Unsupported("TokenizerIter type was not initialized"))?;
    if call.get("cls").and_then(Value::object) != Some(class) {
        return Err(RuntimeError::TypeError(format!(
            "{CLASS}.__new__ requires the TokenizerIter type"
        )));
    }
    let extra_tokens = crate::truthy(heap, call.get("extra_tokens").expect("bound extra_tokens"))?;
    let encoding = match call.varkw.as_slice() {
        [] => None,
        [(name, value)] if name == "encoding" => {
            let encoding = heap.native_unicode(value)?.ok_or_else(|| {
                RuntimeError::TypeError("TokenizerIter() encoding must be str".into())
            })?;
            if encoding.contains('\0') {
                return Err(RuntimeError::ValueError("embedded null character".into()));
            }
            Some(encoding)
        }
        options => {
            let (name, _) = options
                .iter()
                .find(|(name, _)| name != "encoding")
                .unwrap_or(&options[0]);
            return Err(RuntimeError::TypeError(format!(
                "'{name}' is an invalid keyword argument for TokenizerIter()"
            )));
        }
    };
    let tokenizer = Tokenizer {
        readline: call.get("readline").expect("bound readline").clone(),
        encoding,
        extra_tokens,
        active: Cell::new(false),
        state: RefCell::new(Iteration {
            lexer: Lexer::new(extra_tokens),
            has_input: false,
            input_ended: false,
            exhausted: false,
            unsupported: None,
        }),
    };
    Ok(Value::Object(heap.allocate_instance_payload(
        class,
        Some(NativeInstancePayload::Tokenizer(Rc::new(tokenizer))),
    )?))
}

fn iter_self(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments("__iter__", &call)?;
    heap.native_method_receiver(env)
}

fn next_token(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    no_arguments("__next__", &call)?;
    let receiver = heap.native_method_receiver(env)?;
    let _receiver = heap.root(receiver.clone())?;
    let handle = receiver.object().ok_or_else(invalid_receiver)?;
    let Some(NativeInstancePayload::Tokenizer(tokenizer)) = heap.native_instance_payload(handle)?
    else {
        return Err(invalid_receiver());
    };
    if tokenizer.active.replace(true) {
        return Err(RuntimeError::RuntimeError(
            "TokenizerIter is already advancing".into(),
        ));
    }
    let _active = ActiveIteration(&tokenizer.active);

    loop {
        let (unsupported, exhausted) = {
            let state = tokenizer.state.borrow();
            (state.unsupported, state.exhausted)
        };
        if let Some(message) = unsupported {
            return Err(unsupported_source(heap, message)?);
        }
        if exhausted {
            return Err(stop_iteration(heap, true)?);
        }
        let step = tokenizer.state.borrow_mut().lexer.step();
        match step {
            Step::NeedInput => {
                if tokenizer.state.borrow().input_ended {
                    let exception = heap.builtin_exception(
                        BuiltinType::SystemError,
                        vec![Value::from("native tokenizer requested data after EOF")],
                        None,
                    )?;
                    return Err(heap.raise(exception)?);
                }
                // Neither the lexer state nor the heap arena is borrowed when
                // executing Python readline and any registered codec callbacks.
                let chunk = read_chunk(heap, &tokenizer)?;
                let mut state = tokenizer.state.borrow_mut();
                if let Some(chunk) = chunk {
                    state.has_input = true;
                    state.lexer.feed(chunk);
                } else {
                    state.input_ended = true;
                    state.lexer.finish_input();
                }
            }
            Step::Token(token) => {
                let endmarker = token.kind == ENDMARKER;
                let result = token_tuple(heap, token)?;
                if endmarker {
                    tokenizer.state.borrow_mut().exhausted = true;
                }
                return Ok(result);
            }
            Step::End => {
                let eof_message = {
                    let mut state = tokenizer.state.borrow_mut();
                    state.exhausted = true;
                    tokenizer.extra_tokens || state.has_input
                };
                return Err(stop_iteration(heap, eof_message)?);
            }
            Step::Unsupported(message) => {
                tokenizer.state.borrow_mut().unsupported = Some(message);
                return Err(unsupported_source(heap, message)?);
            }
        }
    }
}

fn no_arguments(method: &str, call: &BoundCall) -> RuntimeResult<()> {
    if call.values().next().is_some() {
        Err(RuntimeError::TypeError(format!(
            "{CLASS}.{method} takes no arguments"
        )))
    } else {
        Ok(())
    }
}

fn invalid_receiver() -> RuntimeError {
    RuntimeError::TypeError("expected a TokenizerIter instance".into())
}

fn read_chunk(heap: &mut Heap, tokenizer: &Tokenizer) -> RuntimeResult<Option<String>> {
    let line = match heap.call_value(tokenizer.readline.clone(), CallArgs::default()) {
        Ok(line) => line,
        Err(error) if heap.error_matches(&error, BuiltinType::StopIteration)? => {
            if let RuntimeError::Raised(exception) = error {
                heap.clear_exception(exception)?;
            }
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let line = line.get()?;
    let line = if let Some(encoding) = &tokenizer.encoding {
        if !matches!(&line, Value::Bytes(_))
            && !heap.is_subclass(heap.type_of(&line)?, heap.builtin_type(BuiltinType::Bytes)?)?
        {
            return Err(RuntimeError::TypeError(
                "readline() returned a non-bytes object".into(),
            ));
        }
        crate::native_codecs::decode_text(heap, &line, encoding, Rc::from("replace"))?
    } else {
        line
    };
    let source = heap.native_unicode(&line)?.ok_or_else(|| {
        RuntimeError::TypeError("readline() returned a non-string object".into())
    })?;
    Ok((!source.is_empty()).then(|| source.to_string()))
}

fn token_tuple(heap: &Heap, token: Token) -> RuntimeResult<Value> {
    let start = heap.tuple(vec![Value::from(token.start.0), Value::from(token.start.1)])?;
    let start = heap.root(Value::Object(start))?;
    let end = heap.tuple(vec![Value::from(token.end.0), Value::from(token.end.1)])?;
    let end = heap.root(Value::Object(end))?;
    Ok(Value::Object(heap.tuple(vec![
        Value::from(token.kind),
        Value::from(token.text),
        start.get()?,
        end.get()?,
        Value::from(token.line),
    ])?))
}

fn stop_iteration(heap: &Heap, eof_message: bool) -> RuntimeResult<RuntimeError> {
    let args = if eof_message {
        vec![Value::from("EOF")]
    } else {
        Vec::new()
    };
    heap.raise(heap.builtin_exception(BuiltinType::StopIteration, args, None)?)
}

fn unsupported_source(heap: &Heap, message: &'static str) -> RuntimeResult<RuntimeError> {
    heap.raise(heap.builtin_exception(
        BuiltinType::NotImplementedError,
        vec![Value::from(message)],
        None,
    )?)
}
