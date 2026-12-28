use crate::{
    BoundCall, BuiltinType, CallArgs, FunctionMetadata, Heap, NativeFunction, ObjectHandle, ObjectKind,
    RootGuard, RuntimeError, RuntimeResult, Signature, Value, get_iterator, invoke_special,
    iterator_next,
};
use num_traits::ToPrimitive;
mod format;
mod expandtabs;
mod remove_affix;
mod methods;
mod percent;
mod splitlines;
mod title;
mod translation;
mod uppercase;
pub use format::unicode_format;
pub(crate) use format::{FieldAccess, decimal_digit, next_field_access, next_format_part, split_field_name};
pub use percent::unicode_percent_format;

impl Heap {
    pub(crate) fn initialize_unicode_methods(&self,class:ObjectHandle)->RuntimeResult<()>{
        methods::initialize(self,class)?;
        remove_affix::initialize(self, class)?;
        expandtabs::initialize(self, class)?;
        splitlines::initialize(self, class)?;
        title::initialize(self, class)?;
        let encode = self.method_descriptor(
            class,
            "encode",
            Some("Encode the string using the codec registered for encoding."),
            crate::text_codecs::encode,
        )?;
        self.set_attr(class, "encode", Value::Object(encode))?;
        let descriptor=self.method_descriptor(class,"lower",Some("Return a copy of the string converted to lowercase."),lower_ascii)?;
        self.set_attr(class,"lower",Value::Object(descriptor))?;
        let upper = self.method_descriptor(class, "upper", Some("Return a copy of the string converted to uppercase."), unicode_upper)?;
        self.set_attr(class, "upper", Value::Object(upper))?;
        let space = self.method_descriptor(
            class,
            "isspace",
            Some("Return True if the string is a whitespace string, False otherwise.\n\nA string is whitespace if all characters in the string are\nwhitespace and there is at least one character in the string."),
            isspace,
        )?;
        self.set_attr(class, "isspace", Value::Object(space))?;
        let decimal = self.method_descriptor(
            class,
            "isdecimal",
            Some("Return True if the string is a decimal string, False otherwise."),
            isdecimal,
        )?;
        self.set_attr(class, "isdecimal", Value::Object(decimal))?;
        let descriptor=self.method_descriptor(class,"join",Some("Concatenate any number of strings.\n\nThe string whose method is called is inserted in between each given string.\nThe result is returned as a new string.\n\nExample: '.'.join(['ab', 'pq', 'rs']) -> 'ab.pq.rs'"),joined)?;
        self.set_attr(class,"join",Value::Object(descriptor))?;
        format::initialize(self,class)
    }
}
fn unicode_upper(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError("str.upper() takes no keyword arguments".into()));
    }
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(format!("str.upper() takes no arguments ({} given)", call.varargs.len())));
    }
    let receiver = heap.native_method_receiver(environment)?;
    let text = heap.native_unicode(&receiver)?.expect("Unicode upper receiver");
    if text.is_ascii() {
        return Ok(Value::from(text.to_ascii_uppercase()));
    }
    let mut result = String::with_capacity(text.len());
    for character in text.chars() {
        uppercase::push_upper(character, &mut result);
    }
    Ok(Value::from(result))
}

fn lower_ascii(heap:&mut Heap,environment:Option<ObjectHandle>,call:BoundCall)->RuntimeResult<Value>{
    if !call.varkw.is_empty(){return Err(RuntimeError::TypeError("str.lower() takes no keyword arguments".into()));}
    if !call.varargs.is_empty(){return Err(RuntimeError::TypeError(format!("str.lower() takes no arguments ({} given)",call.varargs.len())));}
    let value=heap.native_method_receiver(environment)?;
    let text=heap.native_unicode(&value)?.expect("Unicode method receiver");
    if !text.is_ascii(){return Err(RuntimeError::Unsupported("Unicode lowercase outside ASCII is not implemented"));}
    Ok(Value::from(text.to_ascii_lowercase()))
}

/// Observe the Python length-hint protocol without using the hint as a promise
/// about the number of values or an unchecked allocation size.
pub fn iterable_length_hint(heap: &Heap, value: &Value) -> RuntimeResult<Option<usize>> {
    let _root = heap.root(value.clone())?;
    let has_len = match value {
        Value::Unicode(_) | Value::Bytes(_) => true,
        Value::Object(handle)
            if matches!(
                heap.kind(*handle)?,
                ObjectKind::List
                    | ObjectKind::Tuple
                    | ObjectKind::Dict
                    | ObjectKind::FrameLocalsProxy
            ) =>
        {
            true
        }
        _ => heap
            .special_class(value)?
            .map(|class| heap.lookup_type_attr(class, "__len__"))
            .transpose()?
            .flatten()
            .is_some(),
    };
    if has_len {
        match crate::length(heap, value) {
            Ok(length) => return Ok(Some(length)),
            Err(error) if heap.error_matches(&error, BuiltinType::TypeError)? => {
                if let RuntimeError::Raised(exception) = error {
                    heap.clear_exception(exception)?;
                }
            }
            Err(error) => return Err(error),
        }
    }
    let Some(result) = invoke_special(heap, value, "__length_hint__", &[])? else {
        return Ok(None);
    };
    let result = result.get()?;
    let integer = match result {
        Value::NotImplemented => return Ok(None),
        Value::Int(integer) => integer,
        Value::Bool(boolean) => u8::from(boolean).into(),
        other => {
            return Err(RuntimeError::TypeError(format!(
                "__length_hint__ must be an integer, not {}",
                heap.type_metadata(heap.type_of(&other)?)?.name
            )));
        }
    };
    if integer < 0.into() {
        return Err(RuntimeError::ValueError(
            "__length_hint__() should return >= 0".into(),
        ));
    }
    integer
        .to_isize()
        .map(|length| Some(length as usize))
        .ok_or_else(|| {
            RuntimeError::OverflowError("Python int too large to convert to C ssize_t".into())
        })
}

pub fn unicode_join(heap: &Heap, separator: &str, iterable: Value) -> RuntimeResult<String> {
    let _iterable = heap.root(iterable.clone())?;
    let mut roots = Vec::new();
    let values = match iterable.object() {
        Some(handle) if heap.kind(handle)? == ObjectKind::List => heap.list_items(handle)?,
        Some(handle) if heap.kind(handle)? == ObjectKind::Tuple => heap.tuple_items(handle)?,
        _ => {
            let initial = match get_iterator(heap, iterable) {
                Err(error) if heap.error_matches(&error, BuiltinType::TypeError)? => {
                    if let RuntimeError::Raised(exception) = error {
                        heap.clear_exception(exception)?;
                    }
                    return Err(RuntimeError::TypeError("can only join an iterable".into()));
                }
                result => result?,
            };
            let iterator = get_iterator(heap, initial.get()?)?;
            iterable_length_hint(heap, &initial.get()?)?;
            let mut values = Vec::new();
            while let Some(value) = iterator_next(heap, &iterator.get()?)? {
                values.push(value.get()?);
                roots.push(value);
            }
            values
        }
    };
    let mut strings = Vec::with_capacity(values.len());
    for (index, value) in values.iter().enumerate() {
        let Some(text) = heap.native_unicode(value)? else {
            return Err(RuntimeError::TypeError(format!(
                "sequence item {index}: expected str instance, {} found",
                heap.type_metadata(heap.type_of(value)?)?.name
            )));
        };
        strings.push(text);
    }
    Ok(strings.iter().map(|text|text.as_ref()).collect::<Vec<_>>().join(separator))
}
fn joined(
    heap: &mut Heap,
    environment: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "str.join() takes no keyword arguments".into(),
        ));
    }
    if call.varargs.len() != 1 {
        return Err(RuntimeError::TypeError(format!(
            "str.join() takes exactly one argument ({} given)",
            call.varargs.len()
        )));
    }
    let values = heap.tuple_items(environment.expect("native string method receiver"))?;
    let Some(separator) = heap.native_unicode(&values[0])? else {
        return Err(RuntimeError::TypeError(
            "invalid native string method receiver".into(),
        ));
    };
    Ok(Value::from(unicode_join(
        heap,
        &separator,
        call.varargs[0].clone(),
    )?))
}

pub(crate) fn isidentifier(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError("str.isidentifier() takes no keyword arguments".into()));
    }
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(format!("str.isidentifier() takes no arguments ({} given)",call.varargs.len())));
    }
    let receiver=heap.native_method_receiver(env)?;
    let Some(text) = heap.native_unicode(&receiver)? else {
        return Err(RuntimeError::TypeError("str.isidentifier requires a string".into()));
    };
    Ok(Value::Bool(crate::slots::valid_identifier(&text)))
}

fn character_predicate(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    name: &str,
    test: impl FnOnce(&str) -> bool,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!("str.{name}() takes no keyword arguments")));
    }
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "str.{name}() takes no arguments ({} given)", call.varargs.len(),
        )));
    }
    let receiver = heap.native_method_receiver(env)?;
    let text = heap.native_unicode(&receiver)?.ok_or_else(|| {
        RuntimeError::TypeError(format!("str.{name} requires a string"))
    })?;
    Ok(Value::Bool(test(&text)))
}

pub(crate) fn isalnum(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    character_predicate(heap, env, call, "isalnum", |text| {
        !text.is_empty() && text.chars().all(crate::sre::unicode_alphanumeric)
    })
}

pub(crate) fn isascii(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    character_predicate(heap, env, call, "isascii", str::is_ascii)
}

pub(crate) fn isupper(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    character_predicate(heap, env, call, "isupper", crate::sre::unicode_isupper)
}

pub(crate) fn islower(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    character_predicate(heap, env, call, "islower", crate::sre::unicode_islower)
}

pub(crate) fn isdigit(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    character_predicate(heap, env, call, "isdigit", |text| {
        !text.is_empty() && text.chars().all(crate::sre::unicode_is_digit)
    })
}

fn isspace(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    character_predicate(heap, env, call, "isspace", |text| {
        !text.is_empty() && text.chars().all(methods::whitespace)
    })
}

fn isdecimal(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    character_predicate(heap, env, call, "isdecimal", |text| {
        !text.is_empty() && text.chars().all(|character| decimal_digit(character).is_some())
    })
}

pub enum ExactStringMethod<'a> {
    Strip,
    LeftStrip,
    RightStrip,
    StartsWith(&'a str),
    EndsWith(&'a str),
}

pub enum TextTrim {
    Strip,
    LeftStrip,
    RightStrip,
}

/// Exact Unicode operation shared by source kernels and the compatibility ABI.
pub fn owned_text_trim(text: &str, side: TextTrim) -> std::rc::Rc<str> {
    let method = match side {
        TextTrim::Strip => "strip",
        TextTrim::LeftStrip => "lstrip",
        TextTrim::RightStrip => "rstrip",
    };
    methods::strip(text, method, None).into()
}

pub fn trace_native_region(qualname: &str) {
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *TRACE.get_or_init(|| std::env::var_os("PYRUSTC_TRACE_NATIVE_FUNCTIONS").is_some_and(|value| value == "1")) {
        eprintln!("pyrustc_native_function {qualname}");
    }
}

pub fn trace_owned_text_call(qualname: &str) {
    trace_native_region(qualname);
}

/// Specialize exact strings only. The built-in `str` type is immutable, and a
/// string subclass or a proxy instead goes through normal attribute lookup.
pub fn call_exact_string_method(
    heap: &mut Heap,
    receiver: Value,
    method: ExactStringMethod<'_>,
) -> RuntimeResult<Value> {
    use ExactStringMethod::*;
    let (name, arg) = match method {
        Strip => ("strip", None),
        LeftStrip => ("lstrip", None),
        RightStrip => ("rstrip", None),
        StartsWith(prefix) => ("startswith", Some(prefix)),
        EndsWith(suffix) => ("endswith", Some(suffix)),
    };
    if let Value::Unicode(text) = &receiver {
        return Ok(match method {
            Strip => Value::Unicode(owned_text_trim(text, TextTrim::Strip)),
            LeftStrip => Value::Unicode(owned_text_trim(text, TextTrim::LeftStrip)),
            RightStrip => Value::Unicode(owned_text_trim(text, TextTrim::RightStrip)),
            StartsWith(prefix) => Value::Bool(text.starts_with(prefix)),
            EndsWith(suffix) => Value::Bool(text.ends_with(suffix)),
        });
    }
    let callee = heap.get_attribute(receiver, name)?;
    let callable = callee.get()?;
    let mut arguments = CallArgs::default();
    if let Some(text) = arg {
        arguments.positional(Value::from(text));
    }
    heap.call_value(callable, arguments)?.get()
}

pub(crate) fn unicode_attribute(
    heap: &Heap,
    receiver: &Value,
    name: &str,
) -> RuntimeResult<Option<RootGuard>> {
    if !matches!(receiver, Value::Unicode(_)) {
        return Ok(None);
    }
    unicode_subclass_attribute(heap,receiver,name)
}
pub(crate) fn unicode_subclass_attribute(
    heap:&Heap,receiver:&Value,name:&str,
)->RuntimeResult<Option<RootGuard>>{
    let class=heap.builtin_type(BuiltinType::Str)?;
    if name=="__class__"{return heap.root(Value::Object(class)).map(Some);}
    let candidate=heap.get_attr(class,name)?;
    let candidate=if candidate.is_none() && !crate::native_unicode::intrinsic_unicode_attribute(name){heap.lookup_type_attr(class,name)?}else{candidate};
    if let Some(value)=candidate {
        if let Some(descriptor)=value.object(){match heap.kind(descriptor)? {
            ObjectKind::MethodDescriptor|ObjectKind::WrapperDescriptor=>return heap.bind_method_descriptor(descriptor,receiver.clone()).map(Some),
            ObjectKind::StaticMethod=>return heap.root(heap.decorator_value(descriptor)?).map(Some),
            _=>{}
        }}
        return heap.root(value).map(Some);
    }
    if let Some(value) = translation::attribute(heap, receiver, name)? {
        return Ok(Some(value));
    }
    if name == "isidentifier" {
        let class = heap.builtin_type(BuiltinType::Str)?;
        let descriptor = heap.get_attr(class, name)?.and_then(|value| value.object())
            .ok_or_else(|| RuntimeError::RuntimeError("str.isidentifier descriptor is missing".into()))?;
        return heap.bind_method_descriptor(descriptor, receiver.clone()).map(Some);
    }
    if name == "format" {
        return format::attribute(heap, receiver).map(Some);
    }
    if name != "join" {
        let method=methods::attribute(heap, receiver, name)?;
        if method.is_some(){return Ok(method);}
        if crate::native_unicode::known_unicode_attribute(name){return Err(RuntimeError::Unsupported("this canonical str attribute is not implemented"));}
        if matches!(receiver,Value::Unicode(_)){
            let exception=heap.builtin_exception(BuiltinType::AttributeError,vec![Value::from(format!("'str' object has no attribute '{name}'"))],None)?;
            let error=heap.raise(exception)?;
            return Err(heap.property_access_error(error,receiver.clone(),name)?);
        }
        return Ok(None);
    }
    let _receiver = heap.root(receiver.clone())?;
    let environment = heap.tuple(vec![receiver.clone()])?;
    let _environment = heap.root(Value::Object(environment))?;
    let function = heap.builtin_function(NativeFunction {
        code: joined,
        environment: Some(environment),
        metadata: FunctionMetadata {
            name: "join".into(),
            qualname: "str.join".into(),
            module: "builtins".into(),
            signature: Signature {
                varargs: Some("arguments".into()),
                varkw: Some("keywords".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    heap.bind_builtin_receiver(function, receiver.clone())?;
    heap.set_function_attribute(function, "__module__", Value::None)?;
    heap.root(Value::Object(function)).map(Some)
}
