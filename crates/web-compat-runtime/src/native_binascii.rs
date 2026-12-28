//! Genuine finite binascii provider over native byte buffers.
//! Base64/hex behavior follows pinned CPython 3.14.8; unrelated codecs stay
//! outside this module's supported slice. No Python code is interpreted.
use crate::modules::RegisteredModule;
use crate::*;
use num_traits::ToPrimitive;
use std::rc::Rc;

mod engine;
const MODULE: &str = "binascii";

pub(crate) fn definition() -> RegisteredModule {
    RegisteredModule::Native {
        spec: ModuleSpec {name: MODULE.into(), filename: None, package: String::new(), search_paths: None},
        code: initialize_binascii, provenance: ModuleProvenance::default(),
    }
}

pub fn initialize_binascii(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = env.ok_or(RuntimeError::Unsupported("binascii initializer requires a native module"))?;
    let error = exception_class(heap, "binascii.Error", "Error", BuiltinType::ValueError)?;
    let incomplete = exception_class(heap, "binascii.Incomplete", "Incomplete", BuiltinType::Exception)?;
    heap.set_attr(module, "Error", Value::Object(error))?;
    heap.set_attr(module, "Incomplete", Value::Object(incomplete))?;
    let omitted = heap.list(Vec::new())?;
    let _omitted = heap.root(Value::Object(omitted))?;
    let environment = heap.tuple(vec![Value::Object(error), Value::Object(omitted)])?;
    let _environment = heap.root(Value::Object(environment))?;
    for (name, code, parameters, signature, doc) in [
        ("a2b_base64", decode64 as NativeCode, vec![
            Parameter::required("data", ParameterKind::PositionalOnly),
            Parameter::defaulted("strict_mode", ParameterKind::KeywordOnly, Value::Bool(false)),
        ], "($module, data, /, *, strict_mode=False)", "Decode a line of base64 data."),
        ("b2a_base64", encode64 as NativeCode, vec![
            Parameter::required("data", ParameterKind::PositionalOnly),
            Parameter::defaulted("newline", ParameterKind::KeywordOnly, Value::Bool(true)),
        ], "($module, data, /, *, newline=True)", "Base64-code line of data."),
        ("a2b_hex", decode_hex as NativeCode, vec![Parameter::required("hexstr", ParameterKind::PositionalOnly)],
            "($module, hexstr, /)", "Binary data of hexadecimal representation."),
        ("unhexlify", decode_hex as NativeCode, vec![Parameter::required("hexstr", ParameterKind::PositionalOnly)],
            "($module, hexstr, /)", "Binary data of hexadecimal representation."),
        ("b2a_hex", encode_hex as NativeCode, hex_parameters(omitted),
            "($module, /, data, sep=<unrepresentable>, bytes_per_sep=1)", "Hexadecimal representation of binary data."),
        ("hexlify", encode_hex as NativeCode, hex_parameters(omitted),
            "($module, /, data, sep=<unrepresentable>, bytes_per_sep=1)", "Hexadecimal representation of binary data."),
    ] {
        let function = heap.builtin_function(NativeFunction {
            code, environment: Some(environment), metadata: FunctionMetadata {
                name: name.into(), qualname: name.into(), module: MODULE.into(),
                signature: Signature {parameters, ..Default::default()}, ..Default::default()
            },
        })?;
        heap.bind_builtin_receiver(function, Value::Object(module))?;
        heap.store_native_method_text_signature(function, Some(signature.into()))?;
        heap.store_native_method_doc(function, Some(doc.into()))?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    heap.set_attr(module, "__doc__", Value::from("Conversion between binary data and ASCII"))?;
    Ok(Value::None)
}

fn hex_parameters(omitted: ObjectHandle) -> Vec<Parameter> {
    vec![Parameter::required("data", ParameterKind::PositionalOrKeyword),
        Parameter::defaulted("sep", ParameterKind::PositionalOrKeyword, Value::Object(omitted)),
        Parameter::defaulted("bytes_per_sep", ParameterKind::PositionalOrKeyword, Value::from(1))]
}
fn exception_class(heap: &Heap, key: &'static str, name: &str, base: BuiltinType) -> RuntimeResult<ObjectHandle> {
    if let Some(class) = heap.cached_native_class(key)? { return Ok(class); }
    let class = heap.type_object(TypeMetadata {name: name.into(), module: MODULE.into(), bases: vec![heap.builtin_type(base)?]})?;
    let _class = heap.root(Value::Object(class))?;
    heap.set_attr(class, "__module__", Value::from(MODULE))?;
    heap.set_attr(class, "__doc__", Value::None)?;
    heap.cache_native_class(key, class)?;
    Ok(class)
}
fn context(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<(ObjectHandle, ObjectHandle)> {
    let values = heap.tuple_items(env.ok_or(RuntimeError::Unsupported("binascii function environment is missing"))?)?;
    Ok((values[0].object().expect("binascii Error class"), values[1].object().expect("binascii omission marker")))
}
fn result(heap: &Heap, env: Option<ObjectHandle>, outcome: Result<Vec<u8>, engine::Error>) -> RuntimeResult<Value> {
    match outcome {
        Ok(bytes) => Ok(Value::from(bytes)),
        Err(error) if error.kind == engine::ErrorKind::Binascii => {
            let (class, _) = context(heap, env)?;
            let exception = heap.exception_of(class, vec![Value::from(error.message)], None)?;
            Err(heap.raise_explicit(exception)?)
        }
        Err(_) => Err(RuntimeError::Unsupported("native binascii output allocation is unavailable")),
    }
}

enum Buffer {
    Bytes(Rc<[u8]>),
    Ascii {text: Rc<str>, _root: RootGuard},
    Mutable {handle: ObjectHandle, _export: Rc<crate::heap::ByteArrayExport>, _root: RootGuard},
    View {view: crate::memory_views::MemoryView, _root: RootGuard, _owner: RootGuard},
}
impl Buffer {
    fn binary(heap: &Heap, value: &Value) -> RuntimeResult<Self> {
        match value {
            Value::Bytes(bytes) => Ok(Self::Bytes(bytes.clone())),
            Value::Object(handle) if heap.kind(*handle)? == ObjectKind::ByteArray => {
                let _root = heap.root(value.clone())?;
                let (_, _export) = heap.export_bytearray(*handle)?;
                Ok(Self::Mutable {handle: *handle, _export, _root})
            }
            Value::Object(handle) if heap.kind(*handle)? == ObjectKind::MemoryView => {
                let view = heap.memory_view(*handle)?;
                if !view.contiguous() { return Err(RuntimeError::BufferError("memoryview: underlying buffer is not C-contiguous".into())); }
                let _root = heap.root(value.clone())?;
                let _owner = heap.root(view.owner.clone())?;
                Ok(Self::View {view, _root, _owner})
            }
            _ => {
                if value.object().is_some() && heap.lookup_type_attr(heap.type_of(value)?, "__buffer__")?.is_some() {
                    return Err(RuntimeError::Unsupported("binascii custom native buffer exporters are not implemented"));
                }
                Err(RuntimeError::TypeError(format!("a bytes-like object is required, not '{}'", heap.type_metadata(heap.type_of(value)?)?.name)))
            }
        }
    }
    fn ascii(heap: &Heap, value: &Value) -> RuntimeResult<Self> {
        if let Some(text) = heap.native_unicode(value)? {
            if !text.is_ascii() { return Err(RuntimeError::ValueError("string argument should contain only ASCII characters".into())); }
            return Ok(Self::Ascii {text, _root: heap.root(value.clone())?});
        }
        match Self::binary(heap, value) {
            // The pinned ascii_buffer converter replaces ordinary Python
            // buffer-conversion errors, including a released/noncontiguous
            // view. Internal heap/capability failures are never swallowed.
            Err(RuntimeError::TypeError(_) | RuntimeError::ValueError(_) | RuntimeError::BufferError(_)) => {
                let name = heap.type_metadata(heap.type_of(value)?)?.name;
                let bytes = &name.as_bytes()[..name.len().min(100)];
                Err(RuntimeError::TypeError(format!("argument should be bytes, buffer or ASCII string, not '{}'", String::from_utf8_lossy(bytes))))
            }
            outcome => outcome,
        }
    }
    fn restrict_view_callback(&self, value: &Value) -> RuntimeResult<()> {
        if matches!(self, Self::View {..}) && value.object().is_some() {
            return Err(RuntimeError::Unsupported("binascii memoryview exports with boxed option/separator callbacks are not implemented"));
        }
        Ok(())
    }
    fn read(&self, heap: &Heap) -> RuntimeResult<Vec<u8>> {
        match self {
            Self::Bytes(bytes) => Ok(bytes.to_vec()), Self::Ascii {text, ..} => Ok(text.as_bytes().to_vec()),
            Self::Mutable {handle, ..} => heap.bytearray_data(*handle, |bytes| bytes.to_vec()),
            Self::View {view, ..} => view.bytes(heap),
        }
    }
}

fn decode64(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let buffer = Buffer::ascii(heap, call.get("data").expect("bound data"))?;
    let strict = call.get("strict_mode").expect("bound strict_mode");
    buffer.restrict_view_callback(strict)?;
    let strict = truthy(heap, strict)?;
    result(heap, env, engine::a2b_base64(&buffer.read(heap)?, strict))
}
fn encode64(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let buffer = Buffer::binary(heap, call.get("data").expect("bound data"))?;
    let newline = call.get("newline").expect("bound newline");
    buffer.restrict_view_callback(newline)?;
    let newline = truthy(heap, newline)?;
    result(heap, env, engine::b2a_base64(&buffer.read(heap)?, newline))
}
fn decode_hex(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let buffer = Buffer::ascii(heap, call.get("hexstr").expect("bound hexstr"))?;
    result(heap, env, engine::unhexlify(&buffer.read(heap)?))
}
fn c_int(heap: &Heap, value: &Value) -> RuntimeResult<i32> {
    let Value::Int(integer) = native_operator_index(heap, value)? else { unreachable!() };
    integer.to_i32().ok_or_else(|| RuntimeError::OverflowError("Python int too large to convert to C int".into()))
}
fn separator(heap: &Heap, value: &Value) -> RuntimeResult<u8> {
    if length(heap, value)? != 1 { return Err(RuntimeError::ValueError("sep must be length 1.".into())); }
    if let Some(text) = heap.native_unicode(value)? {
        // CP checks the whole Unicode storage kind, then reads its first
        // codepoint. A str subtype may override __len__ without changing that
        // immutable stored payload. The empty payload has its real NUL terminator.
        if text.chars().any(|c| c as u32 > 255) { return Err(RuntimeError::ValueError("sep must be ASCII.".into())); }
        return Ok(text.chars().next().map_or(0, |c| c as u8));
    }
    if let Value::Bytes(bytes) = value { return Ok(bytes[0]); }
    Err(RuntimeError::TypeError("sep must be str or bytes.".into()))
}
fn encode_hex(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let (_, omitted) = context(heap, env)?;
    let buffer = Buffer::binary(heap, call.get("data").expect("bound data"))?;
    let group = call.get("bytes_per_sep").expect("bound bytes_per_sep");
    buffer.restrict_view_callback(group)?;
    let group = c_int(heap, group)?;
    let sep = call.get("sep").expect("bound sep");
    let sep = if sep.object() == Some(omitted) { None } else {
        buffer.restrict_view_callback(sep)?;
        Some(separator(heap, sep)?)
    };
    result(heap, env, engine::hexlify(&buffer.read(heap)?, sep, group))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn install(heap: &mut Heap) -> RuntimeResult<RootGuard> {
        let module = heap.module(MODULE)?;
        initialize_binascii(heap, Some(module), BoundCall::default())?;
        heap.root(Value::Object(module))
    }
    fn invoke(heap: &mut Heap, module: ObjectHandle, name: &str, values: Vec<Value>, keywords: Vec<(&str, Value)>) -> RuntimeResult<Value> {
        let function = heap.get_attr(module, name)?.expect("native binascii function");
        let arguments = CallArgs {arguments: values.into_iter().map(Argument::Positional)
            .chain(keywords.into_iter().map(|(name, value)| Argument::Keyword(name.into(), value))).collect()};
        heap.call_value(function, arguments)?.get()
    }
    fn source_function(heap: &Heap, code: NativeCode, env: Option<ObjectHandle>) -> RuntimeResult<ObjectHandle> {
        heap.function(NativeFunction {code, environment: env, metadata: FunctionMetadata {
            signature: Signature {parameters: vec![Parameter::required("self", ParameterKind::PositionalOnly)], ..Default::default()},
            ..Default::default()
        }})
    }
    #[test]
    fn real_exception_classes_builtin_receivers_and_aliases_are_preserved() {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            let module = install(heap)?;
            let module = module.get()?.object().unwrap();
            let error = heap.get_attr(module, "Error")?.unwrap().object().unwrap();
            let incomplete = heap.get_attr(module, "Incomplete")?.unwrap().object().unwrap();
            assert_ne!(error, heap.builtin_type(BuiltinType::ValueError)?);
            assert!(heap.is_subclass(error, heap.builtin_type(BuiltinType::ValueError)?)?);
            assert!(heap.is_subclass(incomplete, heap.builtin_type(BuiltinType::Exception)?)?);
            assert!(!heap.is_subclass(incomplete, heap.builtin_type(BuiltinType::ValueError)?)?);
            for name in ["a2b_base64", "b2a_base64", "a2b_hex", "b2a_hex", "hexlify", "unhexlify"] {
                let function = heap.get_attr(module, name)?.unwrap();
                assert_eq!(heap.get_attribute(function.clone(), "__self__")?.get()?, Value::Object(module));
                assert_eq!(heap.get_attribute(function, "__name__")?.get()?, Value::from(name));
            }
            assert_eq!(invoke(heap, module, "b2a_base64", vec![Value::from(b"abc".to_vec())], vec![("newline", Value::Bool(false))])?, Value::from(b"YWJj".to_vec()));
            assert_eq!(invoke(heap, module, "a2b_base64", vec![Value::from("YQ==Yg==")], vec![])?, Value::from(vec![0x61, 0x06, 0x20]));
            for name in ["hexlify", "b2a_hex"] {
                assert_eq!(invoke(heap, module, name, vec![Value::from(b"abcde".to_vec()), Value::from("é"), Value::from(-2)], vec![])?, Value::from(b"6162\xe96364\xe965".to_vec()));
            }
            for name in ["unhexlify", "a2b_hex"] {
                assert_eq!(invoke(heap, module, name, vec![Value::from("00fF81")], vec![])?, Value::from(vec![0,255,129]));
            }
            // Module rebinding must not change the C-provider-style Error
            // class captured by already-created function objects.
            heap.set_attr(module, "Error", Value::None)?;
            let failure = invoke(heap, module, "a2b_base64", vec![Value::from("AA===")], vec![("strict_mode", Value::Bool(true))]).unwrap_err();
            let RuntimeError::Raised(exception) = failure else { panic!("expected actual binascii.Error") };
            let info = heap.exception_info(exception)?;
            assert_eq!(info.class, Some(error));
            assert_eq!(info.arguments, vec![Value::from("Excess padding not allowed")]);
            heap.clear_exception(exception)?;
            Ok(())
        }).unwrap();
    }
    fn mutate_flag(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
        let env = env.unwrap();
        let buffer = heap.get_attr(env, "buffer")?.unwrap().object().unwrap();
        let Value::Bytes(replacement) = heap.get_attr(env, "replacement")?.unwrap() else { unreachable!() };
        heap.mutate_bytearray(buffer, false, |bytes| { bytes.copy_from_slice(&replacement); Ok(()) })?;
        assert!(matches!(heap.mutate_bytearray(buffer, true, |bytes| {bytes.push(0); Ok(())}), Err(RuntimeError::BufferError(_))));
        heap.collect()?;
        heap.get_attr(env, "flag")?.ok_or_else(|| RuntimeError::RuntimeError("missing flag".into()))
    }
    #[test]
    fn mutable_buffer_contents_and_export_lifetime_survive_actual_boolean_callbacks_and_gc() {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            let module = install(heap)?;
            let module = module.get()?.object().unwrap();
            for (name, option, before, after, flag, expected) in [
                ("a2b_base64", "strict_mode", &b"QQ=="[..], &b"Qg=="[..], true, &b"B"[..]),
                ("b2a_base64", "newline", &b"ABC"[..], &b"XYZ"[..], false, &b"WFla"[..]),
            ] {
                let buffer = heap.bytearray(before.to_vec())?;
                let env = heap.module("binascii_flag_environment")?;
                heap.set_attr(env, "buffer", Value::Object(buffer))?;
                heap.set_attr(env, "replacement", Value::from(after.to_vec()))?;
                heap.set_attr(env, "flag", Value::Bool(flag))?;
                let class = heap.type_object(TypeMetadata {name: "Flag".into(), module: "fixture".into(), bases: vec![heap.builtin_type(BuiltinType::Object)?]})?;
                let function = source_function(heap, mutate_flag, Some(env))?;
                heap.set_attr(class, "__bool__", Value::Object(function))?;
                let flag = heap.instance(class)?;
                assert_eq!(invoke(heap, module, name, vec![Value::Object(buffer)], vec![(option, Value::Object(flag))])?, Value::from(expected.to_vec()));
                heap.mutate_bytearray(buffer, true, |bytes| {bytes.push(0); Ok(())})?;
            }
            Ok(())
        }).unwrap();
    }
    fn index_callback(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
        let log = heap.get_attr(env.unwrap(), "log")?.unwrap().object().unwrap();
        heap.list_append(log, Value::from("index"))?; heap.collect()?; Ok(Value::from(2))
    }
    fn length_callback(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
        let log = heap.get_attr(env.unwrap(), "log")?.unwrap().object().unwrap();
        heap.list_append(log, Value::from("len"))?; heap.collect()?; Ok(Value::from(1))
    }
    #[test]
    fn separator_validation_follows_index_then_length_and_actual_unicode_storage() {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            let module = install(heap)?;
            let module = module.get()?.object().unwrap();
            let env = heap.module("hex_validation_environment")?;
            let log = heap.list(Vec::new())?;
            heap.set_attr(env, "log", Value::Object(log))?;
            let index_class = heap.type_object(TypeMetadata {name:"Count".into(),module:"fixture".into(),bases:vec![heap.builtin_type(BuiltinType::Object)?]})?;
            let function = source_function(heap, index_callback, Some(env))?;
            heap.set_attr(index_class, "__index__", Value::Object(function))?;
            let count = heap.instance(index_class)?;
            let sep_class = heap.type_object(TypeMetadata {name:"Sep".into(),module:"fixture".into(),bases:vec![heap.builtin_type(BuiltinType::Object)?]})?;
            let function = source_function(heap, length_callback, Some(env))?;
            heap.set_attr(sep_class, "__len__", Value::Object(function))?;
            let sep = heap.instance(sep_class)?;
            let error = invoke(heap, module, "hexlify", vec![Value::from(b"abc".to_vec()), Value::Object(sep), Value::Object(count)], vec![]).unwrap_err();
            assert!(heap.error_matches(&error, BuiltinType::TypeError)?);
            if let RuntimeError::Raised(exception) = error {heap.clear_exception(exception)?;}
            assert_eq!(heap.list_items(log)?, vec![Value::from("index"), Value::from("len")]);
            let str_class = heap.type_object(TypeMetadata {name:"StrSep".into(),module:"fixture".into(),bases:vec![heap.builtin_type(BuiltinType::Str)?]})?;
            let function = source_function(heap, length_callback, Some(env))?;
            heap.set_attr(str_class, "__len__", Value::Object(function))?;
            for (payload, expected) in [("", vec![b'6',b'1',0,b'6',b'2']), ("éé", b"61\xe962".to_vec()), (":x", b"61:62".to_vec())] {
                let sep = heap.allocate_unicode_subclass(str_class, Rc::from(payload))?;
                assert_eq!(invoke(heap, module, "hexlify", vec![Value::from(b"ab".to_vec()), Value::Object(sep)], vec![])?, Value::from(expected));
            }
            let sep = heap.allocate_unicode_subclass(str_class, Rc::from(":漢"))?;
            let error = invoke(heap, module, "hexlify", vec![Value::from(b"ab".to_vec()), Value::Object(sep)], vec![]).unwrap_err();
            assert!(heap.error_matches(&error, BuiltinType::ValueError)?);
            if let RuntimeError::Raised(exception) = error {heap.clear_exception(exception)?;}
            Ok(())
        }).unwrap();
    }
    #[test]
    fn ordinary_memoryviews_work_and_callback_export_gaps_remain_explicit() {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            let module = install(heap)?;
            let module = module.get()?.object().unwrap();
            let view = heap.construct_memory_view(&CallArgs {arguments: vec![Argument::Positional(Value::from(b"abc".to_vec()))]})?;
            assert_eq!(invoke(heap, module, "hexlify", vec![view.get()?], vec![])?, Value::from(b"616263".to_vec()));
            let class = heap.type_object(TypeMetadata {name:"Option".into(),module:"fixture".into(),bases:vec![heap.builtin_type(BuiltinType::Object)?]})?;
            let option = heap.instance(class)?;
            assert!(matches!(invoke(heap, module, "b2a_base64", vec![view.get()?], vec![("newline", Value::Object(option))]), Err(RuntimeError::Unsupported(_))));
            Ok(())
        }).unwrap();
    }
}
