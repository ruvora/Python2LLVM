//! Finite data-only CPython 3.14 marshal format, not Python code execution.
//! Wire tags/layout follow CPython v3.14.8 Python/marshal.c (PSF-2.0).
//! File APIs, code objects, cycles and unsupported native layouts are explicit
//! boundaries. Acyclic container aliases are genuine traced object aliases.
use crate::*;
use num_bigint::{BigInt, Sign};
use num_traits::ToPrimitive;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

const VERSION: i64 = 5;
const FLAG_REF: u8 = 0x80;
const MAX_DEPTH: usize = if cfg!(windows) { 1000 } else { 2000 };

pub fn initialize_marshal(heap: &mut Heap, environment: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = environment.ok_or_else(|| RuntimeError::TypeError("marshal initializer requires a module".into()))?;
    for (name, code, parameters, signature) in [
        ("dumps", dumps as NativeCode, vec![
            Parameter::required("value", ParameterKind::PositionalOnly),
            Parameter::defaulted("version", ParameterKind::PositionalOnly, Value::from(VERSION)),
            Parameter::defaulted("allow_code", ParameterKind::KeywordOnly, Value::Bool(true)),
        ], "($module, value, version=5, /, *, allow_code=True)"),
        ("loads", loads as NativeCode, vec![
            Parameter::required("bytes", ParameterKind::PositionalOnly),
            Parameter::defaulted("allow_code", ParameterKind::KeywordOnly, Value::Bool(true)),
        ], "($module, bytes, /, *, allow_code=True)"),
    ] {
        let function = heap.builtin_function(NativeFunction {
            code, environment: None, metadata: FunctionMetadata {
                name: name.into(), qualname: name.into(), module: "marshal".into(),
                signature: Signature {parameters, ..Default::default()}, ..Default::default()
            },
        })?;
        heap.bind_builtin_receiver(function, Value::Object(module))?;
        heap.store_native_method_text_signature(function, Some(signature.into()))?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    heap.set_attr(module, "version", Value::from(VERSION))?;
    heap.set_attr(module, "__doc__", Value::from("Native marshal data serialization for ordinary Python values."))?;
    Ok(Value::None)
}

pub(crate) fn definition() -> crate::modules::RegisteredModule {
    crate::modules::RegisteredModule::Native {
        spec: ModuleSpec {name: "marshal".into(), filename: None, package: String::new(), search_paths: None},
        code: initialize_marshal, provenance: ModuleProvenance::default(),
    }
}

fn dumps(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let Value::Int(version) = native_operator_index(heap, call.get("version").expect("bound version"))? else { unreachable!() };
    let version = version.to_i32().ok_or_else(|| RuntimeError::OverflowError("Python int too large to convert to C long".into()))?;
    let allow_code = truthy(heap, call.get("allow_code").expect("bound allow_code"))?;
    if !(0..=VERSION as i32).contains(&version) {
        return Err(RuntimeError::Unsupported("marshal writing supports format versions 0 through 5"));
    }
    let value = call.get("value").expect("bound value").clone();
    let _value = heap.root(value.clone())?;
    Writer::new(heap, version, allow_code).encode(value).map(Value::from)
}

fn loads(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    // The CP buffer converter precedes allow_code's boolean conversion.
    let buffer = InputBuffer::acquire(heap, call.get("bytes").expect("bound bytes"))?;
    let allow_code = call.get("allow_code").expect("bound allow_code");
    if matches!(&buffer, InputBuffer::View {..}) && allow_code.object().is_some() {
        return Err(RuntimeError::Unsupported("marshal memoryview exports during custom allow_code callbacks are not implemented"));
    }
    let allow_code = truthy(heap, allow_code)?;
    let bytes = buffer.read(heap)?;
    Reader::new(heap, &bytes, allow_code).decode()
}

enum InputBuffer {
    Bytes(Rc<[u8]>),
    Mutable {handle: ObjectHandle, _export: Rc<crate::heap::ByteArrayExport>, _root: RootGuard},
    View {view: crate::memory_views::MemoryView, _root: RootGuard, _owner: RootGuard},
}
impl InputBuffer {
    fn acquire(heap: &Heap, value: &Value) -> RuntimeResult<Self> {
        match value {
            Value::Bytes(bytes) => Ok(Self::Bytes(bytes.clone())),
            Value::Object(handle) if heap.kind(*handle)? == ObjectKind::ByteArray => {
                let _root = heap.root(value.clone())?;
                let (_, _export) = heap.export_bytearray(*handle)?;
                Ok(Self::Mutable {handle: *handle, _export, _root})
            }
            Value::Object(handle) if heap.kind(*handle)? == ObjectKind::MemoryView => {
                let view = heap.memory_view(*handle)?;
                if !view.contiguous() {
                    return Err(RuntimeError::BufferError("memoryview: underlying buffer is not C-contiguous".into()));
                }
                let _root = heap.root(value.clone())?;
                let _owner = heap.root(view.owner.clone())?;
                Ok(Self::View {view, _root, _owner})
            }
            _ => Err(RuntimeError::TypeError(format!("a bytes-like object is required, not '{}'", heap.type_metadata(heap.type_of(value)?)?.name))),
        }
    }
    fn read(&self, heap: &Heap) -> RuntimeResult<Vec<u8>> {
        match self {
            Self::Bytes(bytes) => Ok(bytes.to_vec()),
            Self::Mutable {handle, ..} => heap.bytearray_data(*handle, |bytes| bytes.to_vec()),
            Self::View {view, ..} => view.bytes(heap),
        }
    }
}

fn bytes_like(heap: &Heap, value: &Value) -> RuntimeResult<Vec<u8>> {
    match value {
        Value::Bytes(bytes) => Ok(bytes.to_vec()),
        Value::Object(handle) if heap.kind(*handle)? == ObjectKind::ByteArray => heap.bytearray_data(*handle, |bytes| bytes.to_vec()),
        Value::Object(handle) if heap.kind(*handle)? == ObjectKind::MemoryView => {
            let view = heap.memory_view(*handle)?;
            if !view.contiguous() {
                return Err(RuntimeError::BufferError("memoryview: underlying buffer is not C-contiguous".into()));
            }
            view.bytes(heap)
        }
        _ => Err(RuntimeError::TypeError(format!("a bytes-like object is required, not '{}'", heap.type_metadata(heap.type_of(value)?)?.name))),
    }
}
fn unmarshallable() -> RuntimeError { RuntimeError::ValueError("unmarshallable object".into()) }
fn too_deep() -> RuntimeError { RuntimeError::ValueError("object too deeply nested to marshal".into()) }
fn bad(message: &str) -> RuntimeError { RuntimeError::ValueError(format!("bad marshal data ({message})")) }

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum RefKey { Object(ObjectHandle), Unicode(usize), Bytes(usize) }
enum WriteWork { Value(Value, usize), Exit(ObjectHandle), Null }
struct Writer<'a> {
    heap: &'a Heap,
    version: i32,
    allow_code: bool,
    output: Vec<u8>,
    references: HashMap<RefKey, i32>,
    active: HashSet<ObjectHandle>,
}
impl<'a> Writer<'a> {
    fn new(heap: &'a Heap, version: i32, allow_code: bool) -> Self {
        Self {heap, version, allow_code, output: Vec::new(), references: HashMap::new(), active: HashSet::new()}
    }
    fn size(&mut self, size: usize) -> RuntimeResult<()> {
        let size = i32::try_from(size).map_err(|_| unmarshallable())?;
        self.output.extend_from_slice(&size.to_le_bytes());
        Ok(())
    }
    fn reference(&mut self, key: RefKey) -> RuntimeResult<Option<u8>> {
        if self.version < 3 { return Ok(Some(0)); }
        if let Some(index) = self.references.get(&key) {
            self.output.push(b'r');
            self.output.extend_from_slice(&index.to_le_bytes());
            return Ok(None);
        }
        let index = i32::try_from(self.references.len()).map_err(|_| RuntimeError::ValueError("too many objects".into()))?;
        self.references.insert(key, index);
        Ok(Some(FLAG_REF))
    }
    fn string(&mut self, tag: u8, flag: u8, bytes: &[u8]) -> RuntimeResult<()> {
        self.output.push(tag | flag);
        self.size(bytes.len())?;
        self.output.extend_from_slice(bytes);
        Ok(())
    }
    fn integer(&mut self, integer: &BigInt) -> RuntimeResult<()> {
        if let Some(value) = integer.to_i32() {
            self.output.push(b'i');
            self.output.extend_from_slice(&value.to_le_bytes());
            return Ok(());
        }
        let (sign, bytes) = integer.to_bytes_le();
        let mut digits = Vec::new();
        let (mut accumulator, mut bits) = (0u32, 0u32);
        for byte in bytes {
            accumulator |= u32::from(byte) << bits;
            bits += 8;
            if bits >= 15 {
                digits.push((accumulator & 0x7fff) as u16);
                accumulator >>= 15;
                bits -= 15;
            }
        }
        if accumulator != 0 { digits.push(accumulator as u16); }
        while digits.last() == Some(&0) { digits.pop(); }
        let count = i32::try_from(digits.len()).map_err(|_| unmarshallable())?;
        self.output.push(b'l');
        self.output.extend_from_slice(&(if sign == Sign::Minus { -count } else { count }).to_le_bytes());
        for digit in digits { self.output.extend_from_slice(&digit.to_le_bytes()); }
        Ok(())
    }
    fn encode(mut self, value: Value) -> RuntimeResult<Vec<u8>> {
        let mut work = vec![WriteWork::Value(value, 1)];
        while let Some(item) = work.pop() {
            match item {
                WriteWork::Exit(handle) => { self.active.remove(&handle); }
                WriteWork::Null => self.output.push(b'0'),
                WriteWork::Value(value, depth) => {
                    if depth > MAX_DEPTH { return Err(too_deep()); }
                    match value {
                        Value::None => self.output.push(b'N'),
                        Value::Bool(value) => self.output.push(if value { b'T' } else { b'F' }),
                        Value::Int(value) => self.integer(&value)?,
                        Value::Float(value) => {
                            if self.version >= 2 {
                                self.output.push(b'g');
                                self.output.extend_from_slice(&value.to_le_bytes());
                            } else {
                                // Any correctly rounded decimal representation is
                                // a valid legacy marshal float; byte-identical
                                // CP formatting is not a wire-format requirement.
                                let text = format!("{value:.17e}");
                                self.output.extend_from_slice(&[b'f', text.len() as u8]);
                                self.output.extend_from_slice(text.as_bytes());
                            }
                        }
                        Value::Unicode(text) => {
                            let key = RefKey::Unicode(Rc::as_ptr(&text) as *const u8 as usize);
                            if let Some(flag) = self.reference(key)? { self.string(b'u', flag, text.as_bytes())?; }
                        }
                        Value::Bytes(bytes) => {
                            let key = RefKey::Bytes(Rc::as_ptr(&bytes) as *const u8 as usize);
                            if let Some(flag) = self.reference(key)? { self.string(b's', flag, &bytes)?; }
                        }
                        Value::NotImplemented => return Err(unmarshallable()),
                        Value::Object(handle) => {
                            let kind = self.heap.kind(handle)?;
                            if kind == ObjectKind::Ellipsis { self.output.push(b'.'); continue; }
                            if kind == ObjectKind::Type && handle == self.heap.builtin_type(BuiltinType::StopIteration)? {
                                self.output.push(b'S'); continue;
                            }
                            if kind == ObjectKind::Code {
                                return Err(if self.allow_code { RuntimeError::Unsupported("marshalling native code objects as CPython bytecode is not implemented") }
                                    else { RuntimeError::ValueError("marshalling code objects is disallowed".into()) });
                            }
                            if matches!(kind, ObjectKind::Set | ObjectKind::FrozenSet | ObjectKind::Slice) {
                                if kind == ObjectKind::Slice && self.version < 5 { return Err(unmarshallable()); }
                                return Err(RuntimeError::Unsupported("marshal set, frozenset and slice payloads are not implemented"));
                            }
                            if kind == ObjectKind::Instance && self.heap.type_of(&Value::Object(handle))? == self.heap.builtin_type(BuiltinType::Complex)? {
                                return Err(RuntimeError::Unsupported("marshal complex payloads are not implemented"));
                            }
                            let exact = match kind {
                                ObjectKind::Tuple => self.heap.tuple_native_class(handle)?.is_none(),
                                ObjectKind::List => self.heap.list_native_class(handle)?.is_none(),
                                ObjectKind::Dict => self.heap.dictionary_native_class(handle)?.is_none(),
                                ObjectKind::ByteArray | ObjectKind::MemoryView => true,
                                _ => false,
                            };
                            if !exact { return Err(unmarshallable()); }
                            // Unlike CP's recursive container support, an active
                            // reference is an explicit native capability boundary.
                            if self.active.contains(&handle) {
                                return Err(RuntimeError::Unsupported("marshal recursive containers are not implemented"));
                            }
                            let Some(flag) = self.reference(RefKey::Object(handle))? else { continue; };
                            if matches!(kind, ObjectKind::ByteArray | ObjectKind::MemoryView) {
                                let bytes = bytes_like(self.heap, &Value::Object(handle))?;
                                self.string(b's', flag, &bytes)?;
                                continue;
                            }
                            self.active.insert(handle);
                            work.push(WriteWork::Exit(handle));
                            match kind {
                                ObjectKind::Tuple | ObjectKind::List => {
                                    let values = if kind == ObjectKind::Tuple { self.heap.tuple_items(handle)? } else { self.heap.list_items(handle)? };
                                    self.output.push((if kind == ObjectKind::Tuple { b'(' } else { b'[' }) | flag);
                                    self.size(values.len())?;
                                    work.extend(values.into_iter().rev().map(|value| WriteWork::Value(value, depth + 1)));
                                }
                                ObjectKind::Dict => {
                                    self.output.push(b'{' | flag);
                                    work.push(WriteWork::Null);
                                    for (key, value) in self.heap.dict_items(handle)?.into_iter().rev() {
                                        work.push(WriteWork::Value(value, depth + 1));
                                        work.push(WriteWork::Value(key, depth + 1));
                                    }
                                }
                                _ => unreachable!(),
                            }
                        }
                    }
                }
            }
        }
        Ok(self.output)
    }
}

enum Reference { Pending, Complete(RootGuard) }
#[derive(Clone, Copy)]
enum Container { Tuple, List, Dict }
struct Frame {
    kind: Container,
    remaining: usize,
    values: Vec<RootGuard>,
    reference: Option<usize>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value as Json, json};
    fn unhex(text: &str) -> Vec<u8> {
        text.as_bytes().chunks_exact(2).map(|bytes| u8::from_str_radix(std::str::from_utf8(bytes).unwrap(), 16).unwrap()).collect()
    }
    fn hex(bytes: &[u8]) -> String { bytes.iter().map(|byte| format!("{byte:02x}")).collect() }
    fn from_json(heap: &Heap, node: &Json) -> RuntimeResult<Value> {
        Ok(match node[0].as_str().unwrap() {
            "none" => Value::None, "bool" => Value::Bool(node[1].as_bool().unwrap()),
            "int" => Value::Int(node[1].as_str().unwrap().parse().unwrap()),
            "float" => Value::Float(f64::from_le_bytes(unhex(node[1].as_str().unwrap()).try_into().unwrap())),
            "str" => Value::from(node[1].as_str().unwrap()), "bytes" => Value::from(unhex(node[1].as_str().unwrap())),
            kind @ ("tuple" | "list") => {
                let values = node[1].as_array().unwrap().iter().map(|value| from_json(heap, value)).collect::<RuntimeResult<_>>()?;
                Value::Object(if kind == "tuple" { heap.tuple(values)? } else { heap.list(values)? })
            }
            "dict" => {
                let dictionary = heap.dict()?;
                for pair in node[1].as_array().unwrap() {
                    let key = from_json(heap, &pair[0])?;
                    let value = from_json(heap, &pair[1])?;
                    heap.dict_set(dictionary, key, value)?;
                }
                Value::Object(dictionary)
            }
            _ => panic!("unsupported marshal oracle type"),
        })
    }
    fn to_json(heap: &Heap, value: Value) -> RuntimeResult<Json> {
        Ok(match value {
            Value::None => json!(["none", null]), Value::Bool(value) => json!(["bool", value]),
            Value::Int(value) => json!(["int", value.to_string()]),
            Value::Float(value) => json!(["float", hex(&value.to_le_bytes())]),
            Value::Unicode(value) => json!(["str", value.as_ref()]), Value::Bytes(value) => json!(["bytes", hex(&value)]),
            Value::Object(handle) => match heap.kind(handle)? {
                ObjectKind::Tuple | ObjectKind::List => {
                    let kind = heap.kind(handle)?;
                    let values = if kind == ObjectKind::Tuple { heap.tuple_items(handle)? } else { heap.list_items(handle)? };
                    let values = values.into_iter().map(|value| to_json(heap, value)).collect::<RuntimeResult<Vec<_>>>()?;
                    json!([if kind == ObjectKind::Tuple { "tuple" } else { "list" }, values])
                }
                ObjectKind::Dict => {
                    let entries = heap.dict_items(handle)?.into_iter().map(|(key, value)| {
                        Ok(json!([to_json(heap, key)?, to_json(heap, value)?]))
                    }).collect::<RuntimeResult<Vec<_>>>()?;
                    json!(["dict", entries])
                }
                _ => panic!("unexpected decoded native type"),
            },
            _ => panic!("unexpected decoded scalar"),
        })
    }
    fn reference() -> Json { serde_json::from_str(include_str!("../tests/fixtures/native_marshal_cpython314.json")).unwrap() }
    #[test]
    fn reads_actual_cpython_streams_and_writes_cpython_accepted_data_plans_across_six_versions() {
        let reference = reference();
        assert_eq!(reference["cases"].as_array().unwrap().len(), 210);
        let heap = Heap::new();
        for (index, row) in reference["cases"].as_array().unwrap().iter().enumerate() {
            heap.native_host_scope(|heap| {
                let bytes = unhex(row["cp_hex"].as_str().unwrap());
                let decoded = Reader::new(heap, &bytes, true).decode()?;
                assert_eq!(to_json(heap, decoded)?, row["decoded"], "CP read row {index}");
                let value = from_json(heap, &row["value"])?;
                let bytes = Writer::new(heap, row["version"].as_i64().unwrap() as i32, true).encode(value)?;
                if let Some(expected) = row["native_plan_hex"].as_str() {
                    // These exact finite-plan bytes were accepted by the actual
                    // CPython reader. They are not CP's canonical dumps bytes.
                    assert_eq!(hex(&bytes), expected, "CP accepted write row {index}");
                }
                let decoded = Reader::new(heap, &bytes, true).decode()?;
                assert_eq!(to_json(heap, decoded)?, row["decoded"], "round trip row {index}");
                Ok(())
            }).unwrap();
        }
    }
    #[test]
    fn reference_aliases_are_actual_live_container_handles_and_old_formats_duplicate_them() {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            let fixture = reference();
            let bytes = unhex(fixture["aliases"][0]["hex"].as_str().unwrap());
            let value = Reader::new(heap, &bytes, true).decode()?;
            let _value = heap.root(value.clone())?;
            let children = heap.tuple_items(value.object().unwrap())?;
            assert_eq!(children[0].object(), children[1].object());
            heap.collect()?;
            assert_eq!(heap.list_items(children[0].object().unwrap())?, vec![Value::from(1), Value::from(2)]);
            for version in [2, 3, 4, 5] {
                let bytes = Writer::new(heap, version, true).encode(value.clone())?;
                let decoded = Reader::new(heap, &bytes, true).decode()?;
                let items = heap.tuple_items(decoded.object().unwrap())?;
                assert_eq!(items[0].object() == items[1].object(), version >= 3);
            }
            let mut bytes = Writer::new(heap, 5, true).encode(Value::from(17))?;
            bytes.extend_from_slice(b"ignored trailing input");
            assert_eq!(Reader::new(heap, &bytes, true).decode()?, Value::from(17));
            Ok(())
        }).unwrap();
    }
    #[test]
    fn malformed_supported_data_has_cpython_errors_and_pending_paths_remain_failures() {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            for row in reference()["errors"].as_array().unwrap() {
                let bytes = unhex(row["hex"].as_str().unwrap());
                let error = Reader::new(heap, &bytes, true).decode().unwrap_err();
                let (kind, message) = match error {
                    RuntimeError::Raised(exception) => {
                        let info = heap.exception_info(exception)?;
                        let Value::Unicode(message) = &info.arguments[0] else { panic!("expected error message") };
                        let result = (info.type_name, message.to_string());
                        heap.clear_exception(exception)?;
                        result
                    }
                    RuntimeError::ValueError(message) => ("ValueError".into(), message),
                    RuntimeError::TypeError(message) => ("TypeError".into(), message),
                    other => panic!("unexpected malformed-data error {other:?}"),
                };
                assert_eq!(kind, row["type"].as_str().unwrap());
                assert_eq!(message, row["message"].as_str().unwrap());
            }
            let list = heap.list(Vec::new())?;
            heap.list_append(list, Value::Object(list))?;
            assert!(matches!(Writer::new(heap, 5, true).encode(Value::Object(list)), Err(RuntimeError::Unsupported(_))));
            let cyclic = unhex("db010000007200000000");
            assert!(matches!(Reader::new(heap, &cyclic, true).decode(), Err(RuntimeError::Unsupported(_))));
            assert!(matches!(Reader::new(heap, b"c", true).decode(), Err(RuntimeError::Unsupported(_))));
            assert_eq!(Reader::new(heap, b"c", false).decode(), Err(RuntimeError::ValueError("unmarshalling code objects is disallowed".into())));
            Ok(())
        }).unwrap();
    }
    #[test]
    fn builtin_functions_have_actual_module_receivers_signatures_and_bytes_like_loads() {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            let module = heap.module("marshal")?;
            initialize_marshal(heap, Some(module), BoundCall::default())?;
            assert_eq!(heap.get_attr(module, "version")?, Some(Value::from(5)));
            let dumps = heap.get_attr(module, "dumps")?.unwrap();
            let loads = heap.get_attr(module, "loads")?.unwrap();
            assert_eq!(heap.get_attribute(dumps.clone(), "__self__")?.get()?, Value::Object(module));
            let mut arguments = CallArgs::default(); arguments.positional(Value::from("é漢🙂"));
            let bytes = heap.call_value(dumps.clone(), arguments)?.get()?;
            let mut arguments = CallArgs::default(); arguments.positional(bytes.clone());
            assert_eq!(heap.call_value(loads.clone(), arguments)?.get()?, Value::from("é漢🙂"));
            let Value::Bytes(bytes) = bytes else { panic!("dumps did not return bytes") };
            let buffer = heap.bytearray(bytes.to_vec())?;
            let mut arguments = CallArgs::default(); arguments.positional(Value::Object(buffer));
            assert_eq!(heap.call_value(loads, arguments)?.get()?, Value::from("é漢🙂"));
            let mut arguments = CallArgs::default(); arguments.positional(Value::None); arguments.positional(Value::from(6));
            assert!(matches!(heap.call_value(dumps, arguments), Err(RuntimeError::Unsupported(_))));
            Ok(())
        }).unwrap();
    }
    fn change_buffer_during_allow_code(heap: &mut Heap, environment: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
        let buffer = heap.get_attr(environment.unwrap(), "buffer")?.unwrap().object().unwrap();
        heap.mutate_bytearray(buffer, false, |bytes| { bytes[1] = 29; Ok(()) })?;
        assert!(matches!(heap.mutate_bytearray(buffer, true, |bytes| { bytes.push(0); Ok(()) }), Err(RuntimeError::BufferError(_))));
        heap.collect()?;
        Ok(Value::Bool(true))
    }
    #[test]
    fn loads_holds_a_real_mutable_buffer_export_through_allow_code_callbacks_and_gc() {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            let module = heap.module("marshal")?;
            initialize_marshal(heap, Some(module), BoundCall::default())?;
            let loads = heap.get_attr(module, "loads")?.unwrap();
            let data = Writer::new(heap, 2, true).encode(Value::from(17))?;
            let buffer = heap.bytearray(data)?;
            let environment = heap.module("marshal_buffer_callback")?;
            heap.set_attr(environment, "buffer", Value::Object(buffer))?;
            let class = heap.type_object(TypeMetadata {name: "Flag".into(), module: "fixture".into(), bases: vec![heap.builtin_type(BuiltinType::Object)?]})?;
            let function = heap.function(NativeFunction {code: change_buffer_during_allow_code, environment: Some(environment), metadata: FunctionMetadata {
                signature: Signature {parameters: vec![Parameter::required("self", ParameterKind::PositionalOnly)], ..Default::default()}, ..Default::default()
            }})?;
            heap.set_attr(class, "__bool__", Value::Object(function))?;
            let flag = heap.instance(class)?;
            let mut arguments = CallArgs::default();
            arguments.positional(Value::Object(buffer));
            arguments.keyword("allow_code", Value::Object(flag));
            assert_eq!(heap.call_value(loads, arguments)?.get()?, Value::from(29));
            // The export lease must be released on the actual native return.
            heap.mutate_bytearray(buffer, true, |bytes| { bytes.push(0); Ok(()) })?;
            Ok(())
        }).unwrap();
    }
}
enum Token { Value(RootGuard), Container(Frame), Null }
struct Reader<'a> {
    heap: &'a Heap,
    bytes: &'a [u8],
    position: usize,
    allow_code: bool,
    references: Vec<Reference>,
}
impl<'a> Reader<'a> {
    fn new(heap: &'a Heap, bytes: &'a [u8], allow_code: bool) -> Self {
        Self {heap, bytes, position: 0, allow_code, references: Vec::new()}
    }
    fn eof(&self, message: &str) -> RuntimeResult<RuntimeError> {
        let exception = self.heap.builtin_exception(BuiltinType::EOFError, vec![Value::from(message)], None)?;
        self.heap.raise_explicit(exception)
    }
    fn take(&mut self, size: usize) -> RuntimeResult<&'a [u8]> {
        let Some(end) = self.position.checked_add(size).filter(|end| *end <= self.bytes.len()) else {
            return Err(self.eof("marshal data too short")?);
        };
        let bytes = &self.bytes[self.position..end];
        self.position = end;
        Ok(bytes)
    }
    fn byte(&mut self) -> RuntimeResult<u8> {
        if self.position == self.bytes.len() { return Err(self.eof("EOF read where not expected")?); }
        let value = self.bytes[self.position]; self.position += 1; Ok(value)
    }
    fn signed(&mut self) -> RuntimeResult<i32> { Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap())) }
    fn size(&mut self, name: &str) -> RuntimeResult<usize> {
        usize::try_from(self.signed()?).map_err(|_| bad(&format!("{name} size out of range")))
    }
    fn reserve(&mut self, flag: bool) -> Option<usize> {
        if !flag { return None; }
        let index = self.references.len(); self.references.push(Reference::Pending); Some(index)
    }
    fn complete(&mut self, reference: Option<usize>, value: Value) -> RuntimeResult<RootGuard> {
        let value = self.heap.root(value)?;
        if let Some(index) = reference { self.references[index] = Reference::Complete(self.heap.root(value.get()?)?); }
        Ok(value)
    }
    fn long(&mut self) -> RuntimeResult<BigInt> {
        let signed = self.signed()?;
        let count = signed.checked_abs().ok_or_else(|| bad("long size out of range"))? as usize;
        // Check the available input before reserving any storage from a hostile
        // advertised size. Missing digits are actual truncated marshal data.
        let bytes = self.take(count.checked_mul(2).ok_or_else(|| bad("long size out of range"))?)?;
        let mut words = Vec::new();
        let (mut accumulator, mut bits) = (0u64, 0u32);
        for (index, bytes) in bytes.chunks_exact(2).enumerate() {
            let digit = u16::from_le_bytes(bytes.try_into().unwrap());
            if digit > 0x7fff { return Err(bad("digit out of range in long")); }
            if index + 1 == count && digit == 0 { return Err(bad("unnormalized long data")); }
            accumulator |= u64::from(digit) << bits; bits += 15;
            if bits >= 32 {
                words.push(accumulator as u32); accumulator >>= 32; bits -= 32;
            }
        }
        if accumulator != 0 { words.push(accumulator as u32); }
        Ok(BigInt::new(if signed < 0 { Sign::Minus } else { Sign::Plus }, words))
    }
    fn token(&mut self) -> RuntimeResult<Token> {
        if self.position == self.bytes.len() { return Err(self.eof("EOF read where object expected")?); }
        let tag = self.byte()?;
        let flag = tag & FLAG_REF != 0;
        let tag = tag & !FLAG_REF;
        let simple = match tag {
            b'0' => return Ok(Token::Null),
            b'N' => Some(Value::None), b'F' => Some(Value::Bool(false)), b'T' => Some(Value::Bool(true)),
            b'.' => Some(Value::Object(self.heap.ellipsis()?)),
            b'S' => Some(Value::Object(self.heap.builtin_type(BuiltinType::StopIteration)?)),
            _ => None,
        };
        // Singleton tags do not occupy the reference table, even if a
        // malformed producer supplies FLAG_REF (matching the CP reader).
        if let Some(value) = simple { return self.heap.root(value).map(Token::Value); }
        if tag == b'r' {
            let index = usize::try_from(self.signed()?).map_err(|_| bad("invalid reference"))?;
            return match self.references.get(index) {
                Some(Reference::Complete(value)) => self.heap.root(value.get()?).map(Token::Value),
                Some(Reference::Pending) => Err(RuntimeError::Unsupported("marshal recursive or unfinished references are not implemented")),
                None => Err(bad("invalid reference")),
            };
        }
        let reference = self.reserve(flag);
        let value = match tag {
            b'i' => Value::from(i64::from(self.signed()?)),
            b'I' => Value::from(i64::from_le_bytes(self.take(8)?.try_into().unwrap())),
            b'l' => Value::Int(self.long()?),
            b'g' => Value::Float(f64::from_le_bytes(self.take(8)?.try_into().unwrap())),
            b'f' => {
                let length = usize::from(self.byte()?);
                let bytes = self.take(length)?;
                let text = std::str::from_utf8(bytes).map_err(|_| RuntimeError::Unsupported("malformed marshal float text requires UnicodeDecodeError"))?;
                let number = text.parse::<f64>().map_err(|_| RuntimeError::ValueError(format!("could not convert string to float: {}", representation_value(self.heap, &Value::from(text)).unwrap_or_default())))?;
                Value::Float(number)
            }
            b's' => { let length = self.size("bytes object")?; Value::from(self.take(length)?.to_vec()) }
            b'u' | b't' => {
                let length = self.size("string")?;
                let text = std::str::from_utf8(self.take(length)?)
                    .map_err(|_| RuntimeError::Unsupported("marshal surrogatepass or malformed UTF-8 requires native surrogate/UnicodeDecodeError storage"))?;
                let value = Value::from(text);
                if tag == b't' { self.heap.intern_unicode(value)? } else { value }
            }
            b'a' | b'A' | b'z' | b'Z' => {
                let length = if matches!(tag, b'z' | b'Z') { usize::from(self.byte()?) } else { self.size("string")? };
                // CP's 1-byte-kind constructor also accepts Latin-1 bytes in
                // these tags; it does not validate the advertised ASCII bit.
                let text: String = self.take(length)?.iter().map(|byte| char::from(*byte)).collect();
                let value = Value::from(text);
                if matches!(tag, b'A' | b'Z') { self.heap.intern_unicode(value)? } else { value }
            }
            b'(' | b')' | b'[' | b'{' => {
                let kind = match tag { b'[' => Container::List, b'{' => Container::Dict, _ => Container::Tuple };
                let remaining = match tag { b')' => usize::from(self.byte()?), b'{' => usize::MAX, b'[' => self.size("list")?, _ => self.size("tuple")? };
                return Ok(Token::Container(Frame {kind, remaining, values: Vec::new(), reference}));
            }
            b'c' => return Err(if self.allow_code { RuntimeError::Unsupported("unmarshalling CPython code objects is not implemented") }
                else { RuntimeError::ValueError("unmarshalling code objects is disallowed".into()) }),
            b'<' | b'>' | b':' | b'x' | b'y' => return Err(RuntimeError::Unsupported("marshal set, frozenset, slice and complex wire values are not implemented")),
            _ => return Err(bad("unknown type code")),
        };
        self.complete(reference, value).map(Token::Value)
    }
    fn finish(&mut self, frame: Frame) -> RuntimeResult<RootGuard> {
        let values = frame.values.iter().map(RootGuard::get).collect::<RuntimeResult<Vec<_>>>()?;
        let value = match frame.kind {
            Container::Tuple => Value::Object(self.heap.tuple(values)?),
            Container::List => Value::Object(self.heap.list(values)?),
            Container::Dict => {
                let dictionary = self.heap.dict()?;
                let _dictionary = self.heap.root(Value::Object(dictionary))?;
                for pair in values.chunks_exact(2) { self.heap.dict_set(dictionary, pair[0].clone(), pair[1].clone())?; }
                Value::Object(dictionary)
            }
        };
        self.complete(frame.reference, value)
    }
    fn decode(mut self) -> RuntimeResult<Value> {
        let mut frames: Vec<Frame> = Vec::new();
        loop {
            if frames.len() >= MAX_DEPTH { return Err(bad("recursion limit exceeded")); }
            let mut current = match self.token()? {
                Token::Container(frame) if frame.remaining == 0 => Some(self.finish(frame)?),
                Token::Container(frame) => { frames.push(frame); continue; }
                Token::Value(value) => Some(value),
                Token::Null => match frames.pop() {
                    Some(mut frame) if matches!(frame.kind, Container::Dict) => {
                        // A NULL value also terminates CP's dict loop; drop an
                        // unmatched key instead of manufacturing a None value.
                        if frame.values.len() % 2 != 0 { frame.values.pop(); }
                        Some(self.finish(frame)?)
                    }
                    Some(frame) => return Err(RuntimeError::TypeError(format!("NULL object in marshal data for {}", if matches!(frame.kind, Container::Tuple) { "tuple" } else { "list" }))),
                    None => return Err(RuntimeError::TypeError("NULL object in marshal data for object".into())),
                },
            };
            while let Some(value) = current.take() {
                let Some(frame) = frames.last_mut() else { return value.get(); };
                frame.values.push(value);
                if matches!(frame.kind, Container::Dict) { break; }
                frame.remaining -= 1;
                if frame.remaining == 0 {
                    let frame = frames.pop().expect("completed marshal container");
                    current = Some(self.finish(frame)?);
                }
            }
        }
    }
}
