//! Python hash protocol over the actual native types and stored values.
//!
//! Numeric reduction and the tuple/frozenset mixing rules follow CPython
//! 3.14.8 (PSF-2.0): Python/pyhash.c, Objects/tupleobject.c,
//! Include/internal/pycore_tuple.h and Objects/setobject.c. Text hashing is
//! supplied by native_text_hash. This does not change dictionary/set storage.
use crate::*;
use num_bigint::BigInt;
use num_traits::ToPrimitive;

const TUPLE_PRIME_1: u64 = 11_400_714_785_074_694_791;
const TUPLE_PRIME_2: u64 = 14_029_467_366_897_019_727;
const TUPLE_PRIME_5: u64 = 2_870_177_450_012_600_261;
const NONE_HASH: i64 = 0xfca8_6420;

/// The native identity has the same lifetime as the object, not its arena slot.
/// object_address creates its anchor lazily; hashing does not allocate an
/// identity for unrelated objects or for unboxed primitive values.
pub(crate) fn identity_hash(heap: &Heap, handle: ObjectHandle) -> RuntimeResult<i64> {
    require_hash_width()?;
    Ok(remap(
        (heap.object_address(handle)? as u64).rotate_right(4) as i64
    ))
}

fn require_hash_width() -> RuntimeResult<()> {
    if usize::BITS != 64 {
        return Err(RuntimeError::Unsupported(
            "public native hashing currently requires a 64-bit target",
        ));
    }
    Ok(())
}
fn remap(value: i64) -> i64 {
    if value == -1 { -2 } else { value }
}

pub(crate) fn integer_hash(value: &BigInt) -> i64 {
    use crate::native_sys_hash_info::NUMERIC_HASH_MODULUS;
    remap(
        (value % BigInt::from(NUMERIC_HASH_MODULUS))
            .to_i64()
            .expect("numeric hash fits i64"),
    )
}

fn float_hash(value: f64) -> RuntimeResult<i64> {
    use crate::native_sys_hash_info::{
        NUMERIC_HASH_BITS, NUMERIC_HASH_INFINITY, NUMERIC_HASH_MODULUS,
    };
    if value.is_nan() {
        return Err(RuntimeError::Unsupported(
            "NaN hashing requires a stable boxed float identity",
        ));
    }
    if value.is_infinite() {
        return Ok(if value.is_sign_negative() {
            -NUMERIC_HASH_INFINITY
        } else {
            NUMERIC_HASH_INFINITY
        });
    }
    // Exact binary rational reduction modulo 2**61-1. Since 2**61 == 1
    // modulo that prime, negative binary exponents use the same rotation.
    let bits = value.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1 << 52) - 1);
    let (significand, shift) = if exponent == 0 {
        (fraction, -1074)
    } else {
        (fraction | (1 << 52), exponent - 1075)
    };
    let reduced = ((significand as u128) << shift.rem_euclid(NUMERIC_HASH_BITS))
        % NUMERIC_HASH_MODULUS as u128;
    Ok(remap(if value.is_sign_negative() {
        -(reduced as i64)
    } else {
        reduced as i64
    }))
}

fn primitive_hash(value: &Value) -> Option<RuntimeResult<i64>> {
    Some(match value {
        Value::None => Ok(NONE_HASH),
        Value::Bool(value) => Ok(i64::from(*value)),
        Value::Int(value) => Ok(integer_hash(value)),
        Value::Float(value) => float_hash(*value),
        Value::Unicode(value) => crate::native_text_hash::hash_str(value),
        Value::Bytes(value) => crate::native_text_hash::hash_bytes(value),
        Value::NotImplemented => Err(RuntimeError::Unsupported(
            "NotImplemented hashing requires a native singleton identity",
        )),
        Value::Object(_) => return None,
    })
}

pub(crate) fn builtin_hash(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "hash() takes no keyword arguments".into(),
        ));
    }
    let [value] = call.varargs.as_slice() else {
        return Err(RuntimeError::TypeError(format!(
            "hash() takes exactly one argument ({} given)",
            call.varargs.len()
        )));
    };
    native_hash_value(heap, value.clone()).map(Value::from)
}

/// Use the actual special slot: bypass instance shadows and __getattribute__,
/// but retain descriptor binding, callback exceptions and callback GC.
pub(crate) fn native_hash_value(heap: &mut Heap, value: Value) -> RuntimeResult<i64> {
    require_hash_width()?;
    let _depth = heap.begin_native_hash()?;
    let _value = heap.root(value.clone())?;
    if let Some(result) = primitive_hash(&value) {
        return result;
    }
    let class = heap.type_of(&value)?;
    let _class = heap.root(Value::Object(class))?;
    let slot = heap.lookup_type_attr(class, "__hash__")?;
    let Some(slot) = slot.filter(|slot| !matches!(slot, Value::None)) else {
        return Err(unhashable(heap, &value)?);
    };
    let method = heap.descriptor_get(slot, Some(value), class)?;
    let result = heap.call_value(method.get()?, CallArgs::default())?;
    // PyLong_Check semantics: bool and actual int-subtype payloads are valid;
    // __int__ / __index__ on an unrelated return object are never called.
    let integer = heap.native_integer(&result.get()?)?.ok_or_else(|| {
        RuntimeError::TypeError("__hash__ method should return an integer".into())
    })?;
    Ok(match integer.to_i64() {
        Some(value) => remap(value),
        None => integer_hash(&integer),
    })
}

fn unhashable(heap: &Heap, value: &Value) -> RuntimeResult<RuntimeError> {
    Ok(RuntimeError::TypeError(format!(
        "unhashable type: '{}'",
        heap.type_metadata(heap.type_of(value)?)?.name
    )))
}

impl Heap {
    /// Install after existing native slots. Existing explicit implementations
    /// (complex, int, GenericAlias, Union, ForwardRef, weakref) stay canonical.
    pub(crate) fn initialize_native_hash_type(
        &self,
        kind: BuiltinType,
        class: ObjectHandle,
    ) -> RuntimeResult<()> {
        let code = match kind {
            BuiltinType::Object => object_hash as NativeCode,
            BuiltinType::NoneType => none_hash,
            BuiltinType::Int => int_hash,
            BuiltinType::Float => double_hash,
            BuiltinType::Str => unicode_hash,
            BuiltinType::Bytes => bytes_hash,
            BuiltinType::Tuple => tuple_hash,
            BuiltinType::FrozenSet => frozen_hash,
            BuiltinType::BuiltinFunctionOrMethod => builtin_function_hash,
            BuiltinType::MappingProxy => proxy_hash,
            BuiltinType::List
            | BuiltinType::Dict
            | BuiltinType::Set
            | BuiltinType::ByteArray
            | BuiltinType::Deque
            | BuiltinType::Cell
            | BuiltinType::Context
            | BuiltinType::ContextToken
            | BuiltinType::DictKeys
            | BuiltinType::DictItems
            | BuiltinType::FrameLocalsProxy
            | BuiltinType::ProxyType
            | BuiltinType::CallableProxyType
            | BuiltinType::ParamSpecArgs
            | BuiltinType::ParamSpecKwargs => {
                return self.set_attr(class, "__hash__", Value::None);
            }
            // These values have structural or receiver-dependent CP hashes.
            // Inheriting object hash would be a false successful result.
            BuiltinType::Range
            | BuiltinType::Slice
            | BuiltinType::Code
            | BuiltinType::Method
            | BuiltinType::MethodWrapper
            | BuiltinType::MemoryView => pending_hash,
            _ => return Ok(()),
        };
        if self.get_attr(class, "__hash__")?.is_some() {
            return Ok(());
        }
        let descriptor =
            self.slot_wrapper_descriptor(class, "__hash__", Some("Return hash(self)."), code)?;
        self.set_attr(class, "__hash__", Value::Object(descriptor))
    }
}

fn receiver(
    heap: &Heap,
    environment: Option<ObjectHandle>,
    call: &BoundCall,
) -> RuntimeResult<Value> {
    require_hash_width()?;
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(
            "wrapper __hash__() takes no keyword arguments".into(),
        ));
    }
    if !call.varargs.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "expected 0 arguments, got {}",
            call.varargs.len()
        )));
    }
    heap.native_method_receiver(environment)
}
fn object_hash(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let value = receiver(heap, env, &call)?;
    let handle = value.object().ok_or(RuntimeError::Unsupported(
        "object.__hash__ of unboxed primitive identities is not implemented",
    ))?;
    identity_hash(heap, handle).map(Value::from)
}
fn none_hash(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    receiver(heap, env, &call)?;
    Ok(Value::from(NONE_HASH))
}
fn int_hash(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = receiver(heap, env, &call)?;
    let integer = heap
        .native_integer(&value)?
        .ok_or_else(|| RuntimeError::TypeError("expected int".into()))?;
    Ok(Value::from(integer_hash(&integer)))
}
fn double_hash(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let object = receiver(heap, env, &call)?;
    let value = heap.native_float(&object)?.ok_or_else(|| RuntimeError::TypeError("expected float".into()))?;
    if value.is_nan() {
        if let Some(handle) = object.object() {
            return identity_hash(heap, handle).map(Value::from);
        }
    }
    float_hash(value).map(Value::from)
}
fn unicode_hash(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let value = receiver(heap, env, &call)?;
    let text = heap
        .native_unicode(&value)?
        .ok_or_else(|| RuntimeError::TypeError("expected str".into()))?;
    crate::native_text_hash::hash_str(&text).map(Value::from)
}
fn bytes_hash(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let receiver = receiver(heap, env, &call)?;
    let value = heap
        .native_bytes(&receiver)?
        .ok_or_else(|| RuntimeError::TypeError("expected bytes".into()))?;
    crate::native_text_hash::hash_bytes(&value).map(Value::from)
}
fn tuple_hash(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = receiver(heap, env, &call)?;
    let handle = value
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected tuple".into()))?;
    let _owner = heap.root(value)?;
    if let Some(hash) = heap.cached_tuple_hash(handle)? {
        return Ok(Value::from(hash));
    }
    let values = heap.tuple_items(handle)?;
    container_hash(heap, values, ContainerHash::Tuple(Some(handle))).map(Value::from)
}
fn frozen_hash(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let value = receiver(heap, env, &call)?;
    let handle = value
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected frozenset".into()))?;
    let _owner = heap.root(value)?;
    frozen_insertion_hash(heap, handle).map(Value::from)
}
fn proxy_hash(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = receiver(heap, env, &call)?;
    let proxy = value
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected mappingproxy".into()))?;
    let dictionary = heap.mapping_proxy_dictionary(proxy)?;
    native_hash_value(heap, Value::Object(dictionary)).map(Value::from)
}
fn pending_hash(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    receiver(heap, env, &call)?;
    Err(pending_hash_error())
}

fn pending_hash_error() -> RuntimeError {
    RuntimeError::Unsupported(
        "this native type's structural/receiver-dependent hash is not implemented",
    )
}

fn builtin_function_hash(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let value = receiver(heap, env, &call)?;
    let function = value
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected builtin function".into()))?;
    module_builtin_hash(heap, function)?
        .map(Value::from)
        .ok_or_else(pending_hash_error)
}

fn module_builtin_hash(heap: &Heap, function: ObjectHandle) -> RuntimeResult<Option<i64>> {
    let Some(module) = heap.builtin_function_module(function)? else {
        return Ok(None);
    };
    // CPython 3.14 meth_hash uses the receiver and native definition identity,
    // bypassing the receiver's __hash__. For a canonical module export its
    // native callable object anchors the definition's identity.
    Ok(Some(remap(
        identity_hash(heap, module)? ^ identity_hash(heap, function)?,
    )))
}

#[derive(Clone, Copy)]
enum ContainerHash {
    Tuple(Option<ObjectHandle>),
}

/// Canonical insertion lanes, copied without running Python under a State
/// borrow. Tuple and weakref lanes already contain the insertion-time hash.
pub(crate) enum FrozenHashLane {
    Retained(i64),
    Value(Value),
    Complex { real: f64, imag: f64 },
}

pub(crate) fn frozen_insertion_hash(heap: &Heap, handle: ObjectHandle) -> RuntimeResult<i64> {
    let _owner = heap.root(Value::Object(handle))?;
    let lanes = heap.frozen_hash_lanes(handle)?;
    let mut hashes = Vec::with_capacity(lanes.len());
    for lane in lanes {
        hashes.push(frozen_hash_lane(heap, lane)?);
    }
    Ok(mix_frozen(&hashes))
}

/// Read the hash of a retained set key without invoking a mutable user slot.
pub(crate) fn frozen_hash_lane(heap: &Heap, lane: FrozenHashLane) -> RuntimeResult<i64> {
    match lane {
        FrozenHashLane::Retained(hash) => Ok(hash),
        FrozenHashLane::Complex { real, imag } => Ok(remap(float_hash(real)?.wrapping_add(
            float_hash(imag)?.wrapping_mul(
                crate::native_sys_hash_info::COMPLEX_HASH_IMAGINARY_MULTIPLIER,
            ),
        ))),
        FrozenHashLane::Value(value) => {
            if let Some(hash) = primitive_hash(&value) {
                return hash;
            }
            let object = value.object().expect("boxed set insertion lane");
            let kind = heap.kind(object)?;
            let builtin = kind == ObjectKind::Function && heap.function_is_builtin(object)?;
            if builtin && let Some(hash) = module_builtin_hash(heap, object)? {
                return Ok(hash);
            }
            // The storage admitted these keys with identity slots. Subsequent
            // class mutations cannot change the insertion-time hash.
            let verified_identity = matches!(
                kind,
                ObjectKind::Instance | ObjectKind::Exception | ObjectKind::Type
            ) || kind == ObjectKind::Function && !builtin;
            if verified_identity {
                return identity_hash(heap, object);
            }
            let class = heap.type_of(&value)?;
            let base = heap.builtin_type(BuiltinType::Object)?;
            if heap.lookup_type_attr(class, "__hash__")? == heap.get_attr(base, "__hash__")? {
                return identity_hash(heap, object);
            }
            Err(RuntimeError::Unsupported(
                "frozenset insertion hash for this native key is not retained",
            ))
        }
    }
}

enum Work {
    Value(Value),
    Complete(ContainerHash, usize),
}

fn enqueue(work: &mut Vec<Work>, values: Vec<Value>, container: ContainerHash) {
    work.push(Work::Complete(container, values.len()));
    work.extend(values.into_iter().rev().map(Work::Value));
}

/// Walk canonical nested tuples without growing the native stack. Enter the
/// hash protocol only for leaves with a distinct slot. Frozensets use their
/// retained insertion lanes, never fresh calls to their elements' hash slots.
fn container_hash(heap: &mut Heap, values: Vec<Value>, root: ContainerHash) -> RuntimeResult<i64> {
    let mut work = Vec::new();
    enqueue(&mut work, values, root);
    let mut hashes: Vec<i64> = Vec::new();
    while let Some(item) = work.pop() {
        match item {
            Work::Value(value) => {
                if let Some(result) = primitive_hash(&value) {
                    hashes.push(result?);
                    continue;
                }
                let handle = value.object().expect("nonprimitive boxed value");
                let kind = heap.kind(handle)?;
                let (values, container) = match kind {
                    ObjectKind::Tuple
                        if heap.tuple_native_class(handle)?.is_none()
                            || heap.type_of(&value)?
                                == heap.builtin_type(BuiltinType::Tuple)?
                            || heap.tuple_slot_is_canonical(&value, "__hash__")? =>
                    {
                        if let Some(hash) = heap.cached_tuple_hash(handle)? {
                            hashes.push(hash);
                            continue;
                        }
                        (
                            heap.tuple_items(handle)?,
                            ContainerHash::Tuple(Some(handle)),
                        )
                    }
                    ObjectKind::StatResult | ObjectKind::SysFlags | ObjectKind::TimeStruct => (
                        heap.tuple_items(handle)?,
                        ContainerHash::Tuple(Some(handle)),
                    ),
                    ObjectKind::FrozenSet
                        if heap.set_native_class(handle)?.is_none()
                            || heap.lookup_type_attr(heap.type_of(&value)?, "__hash__")?
                                == heap.get_attr(heap.builtin_type(BuiltinType::FrozenSet)?, "__hash__")? =>
                    {
                        hashes.push(frozen_insertion_hash(heap, handle)?);
                        continue;
                    }
                    ObjectKind::Ellipsis => {
                        hashes.push(identity_hash(heap, handle)?);
                        continue;
                    }
                    _ => {
                        hashes.push(native_hash_value(heap, value)?);
                        continue;
                    }
                };
                enqueue(&mut work, values, container);
            }
            Work::Complete(container, length) => {
                let start = hashes.len().checked_sub(length).expect("hash work stack");
                let lanes = &hashes[start..];
                let value = match container {
                    ContainerHash::Tuple(cache) => {
                        let hash = mix_tuple(lanes);
                        if let Some(handle) = cache {
                            heap.store_tuple_hash(handle, hash)?;
                        }
                        hash
                    }
                };
                hashes.truncate(start);
                hashes.push(value);
            }
        }
    }
    Ok(hashes.pop().expect("root container hash"))
}
fn mix_tuple(hashes: &[i64]) -> i64 {
    let mut accumulator = TUPLE_PRIME_5;
    for &lane in hashes {
        accumulator = accumulator.wrapping_add((lane as u64).wrapping_mul(TUPLE_PRIME_2));
        accumulator = accumulator.rotate_left(31).wrapping_mul(TUPLE_PRIME_1);
    }
    accumulator = accumulator.wrapping_add(hashes.len() as u64 ^ (TUPLE_PRIME_5 ^ 3_527_539));
    if accumulator == u64::MAX {
        1_546_275_796
    } else {
        accumulator as i64
    }
}
pub(crate) fn mix_frozen(hashes: &[i64]) -> i64 {
    let mut accumulator = 0u64;
    for &lane in hashes {
        let lane = lane as u64;
        accumulator ^= ((lane ^ 89_869_747) ^ lane.wrapping_shl(16)).wrapping_mul(3_644_798_167);
    }
    accumulator ^= (hashes.len() as u64 + 1).wrapping_mul(1_927_868_237);
    accumulator ^= (accumulator >> 11) ^ (accumulator >> 25);
    accumulator = accumulator.wrapping_mul(69_069).wrapping_add(907_133_923);
    if accumulator == u64::MAX {
        590_923_713
    } else {
        accumulator as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn decode(heap: &Heap, value: &serde_json::Value) -> RuntimeResult<Value> {
        Ok(match value[0].as_str().unwrap() {
            "none" => Value::None,
            "bool" => Value::Bool(value[1].as_bool().unwrap()),
            "int" => Value::Int(value[1].as_str().unwrap().parse().unwrap()),
            "float" => Value::Float(f64::from_bits(
                u64::from_str_radix(value[1].as_str().unwrap(), 16).unwrap(),
            )),
            kind @ ("tuple" | "frozen") => {
                let values = value[1]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| decode(heap, v))
                    .collect::<RuntimeResult<Vec<_>>>()?;
                Value::Object(if kind == "tuple" {
                    heap.tuple(values)?
                } else {
                    heap.frozenset_from_values(values)?
                })
            }
            _ => panic!("invalid hash reference value"),
        })
    }
    #[test]
    fn numeric_and_callback_free_container_hashes_match_308_cpython_observations() {
        let reference: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/native_hash_cpython314.json"
        ))
        .unwrap();
        assert_eq!(reference["cases"].as_array().unwrap().len(), 308);
        let heap = Heap::new();
        for (index, row) in reference["cases"].as_array().unwrap().iter().enumerate() {
            heap.native_host_scope(|heap| {
                let value = decode(heap, &row["value"])?;
                let expected = row["hash"].as_str().unwrap().parse::<i64>().unwrap();
                assert_eq!(native_hash_value(heap, value)?, expected, "CP row {index}");
                Ok(())
            })
            .unwrap();
        }
    }
    fn source_hash(
        heap: &mut Heap,
        env: Option<ObjectHandle>,
        _: BoundCall,
    ) -> RuntimeResult<Value> {
        let env = env.unwrap();
        let result = heap.get_attr(env, "result")?.unwrap();
        let class = heap.get_attr(env, "class")?.unwrap().object().unwrap();
        // Release the descriptor from its class while it is active. The
        // selected callable, receiver, class and return value must stay alive.
        heap.set_attr(class, "__hash__", Value::None)?;
        heap.collect()?;
        Ok(result)
    }
    fn recursive_hash(
        heap: &mut Heap,
        _: Option<ObjectHandle>,
        call: BoundCall,
    ) -> RuntimeResult<Value> {
        native_hash_value(heap, call.get("self").unwrap().clone()).map(Value::from)
    }
    fn source_function(
        heap: &Heap,
        code: NativeCode,
        env: Option<ObjectHandle>,
    ) -> RuntimeResult<ObjectHandle> {
        heap.function(NativeFunction {
            code,
            environment: env,
            metadata: FunctionMetadata {
                name: "__hash__".into(),
                signature: Signature {
                    parameters: vec![Parameter::required("self", ParameterKind::PositionalOnly)],
                    ..Default::default()
                },
                ..Default::default()
            },
        })
    }
    #[test]
    fn real_special_slot_ignores_instance_shadow_preserves_roots_and_normalizes_return_integers() {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            let object = heap.builtin_type(BuiltinType::Object)?;
            let class = heap.type_object(TypeMetadata {
                name: "Hashable".into(),
                module: "fixture".into(),
                bases: vec![object],
            })?;
            let instance = heap.instance(class)?;
            heap.set_attr(instance, "__hash__", Value::None)?;
            let env = heap.module("hash_environment")?;
            heap.set_attr(env, "class", Value::Object(class))?;
            let cases = [
                Value::from(-1),
                Value::from(true),
                Value::Int((BigInt::from(1) << 100usize) + 123),
            ];
            let expected = [
                -2,
                1,
                integer_hash(match &cases[2] {
                    Value::Int(n) => n,
                    _ => unreachable!(),
                }),
            ];
            for (result, expected) in cases.into_iter().zip(expected) {
                heap.set_attr(env, "result", result)?;
                let function = source_function(heap, source_hash, Some(env))?;
                heap.set_attr(class, "__hash__", Value::Object(function))?;
                assert_eq!(native_hash_value(heap, Value::Object(instance))?, expected);
                assert!(matches!(
                    native_hash_value(heap, Value::Object(instance)),
                    Err(RuntimeError::TypeError(_))
                ));
            }
            heap.set_attr(env, "result", Value::Float(1.0))?;
            let function = source_function(heap, source_hash, Some(env))?;
            heap.set_attr(class, "__hash__", Value::Object(function))?;
            assert_eq!(
                native_hash_value(heap, Value::Object(instance)),
                Err(RuntimeError::TypeError(
                    "__hash__ method should return an integer".into()
                ))
            );
            Ok(())
        })
        .unwrap();
    }
    #[test]
    fn identity_unhashable_and_pending_paths_do_not_fabricate_structural_hashes() {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            let class = heap.type_object(TypeMetadata {
                name: "Identity".into(),
                module: "fixture".into(),
                bases: vec![heap.builtin_type(BuiltinType::Object)?],
            })?;
            let instance = heap.instance(class)?;
            let value = Value::Object(instance);
            assert_eq!(
                native_hash_value(heap, value.clone())?,
                identity_hash(heap, instance)?
            );
            let address = heap.object_address(instance)?;
            heap.collect()?;
            assert_eq!(
                native_hash_value(heap, value.clone())?,
                remap((address as u64).rotate_right(4) as i64)
            );
            let list = heap.list(Vec::new())?;
            assert_eq!(
                native_hash_value(heap, Value::Object(list)),
                Err(RuntimeError::TypeError("unhashable type: 'list'".into()))
            );
            let containing_list = heap.tuple(vec![Value::Object(list)])?;
            assert_eq!(
                native_hash_value(heap, Value::Object(containing_list)),
                Err(RuntimeError::TypeError("unhashable type: 'list'".into()))
            );
            let dictionary = heap.dict()?;
            let proxy = heap.mapping_proxy(dictionary)?;
            assert_eq!(
                native_hash_value(heap, Value::Object(proxy)),
                Err(RuntimeError::TypeError("unhashable type: 'dict'".into()))
            );
            let tuple = heap.tuple(vec![value])?;
            assert_eq!(
                native_hash_value(heap, Value::Object(tuple))?,
                mix_tuple(&[identity_hash(heap, instance)?])
            );
            assert!(matches!(
                native_hash_value(heap, Value::Float(f64::NAN)),
                Err(RuntimeError::Unsupported(_))
            ));
            Ok(())
        })
        .unwrap();
    }

    fn counting_hash(
        heap: &mut Heap,
        env: Option<ObjectHandle>,
        _: BoundCall,
    ) -> RuntimeResult<Value> {
        let env = env.expect("counting hash environment");
        let Value::Int(count) = heap.get_attr(env, "calls")?.expect("callback count") else {
            unreachable!("callback count is an integer");
        };
        heap.set_attr(env, "calls", Value::Int(count + 1))?;
        heap.collect()?;
        if heap.get_attr(env, "fail")? == Some(Value::Bool(true)) {
            heap.set_attr(env, "fail", Value::Bool(false))?;
            return Err(RuntimeError::ValueError("retry element hash".into()));
        }
        Ok(heap.get_attr(env, "result")?.expect("callback result"))
    }

    #[test]
    fn tuple_hash_caches_each_completed_node_and_retries_only_failed_nodes() -> RuntimeResult<()> {
        let heap = Heap::new();
        let make_element = |name: &str, result: i64, fail: bool| {
            let class = heap.type_object(TypeMetadata {
                name: name.into(),
                module: "fixture".into(),
                bases: vec![heap.builtin_type(BuiltinType::Object)?],
            })?;
            let env = heap.module(name)?;
            heap.set_attr(env, "result", Value::from(result))?;
            heap.set_attr(env, "fail", Value::Bool(fail))?;
            heap.set_attr(env, "calls", Value::from(0))?;
            let hash = source_function(&heap, counting_hash, Some(env))?;
            heap.set_attr(class, "__hash__", Value::Object(hash))?;
            Ok::<_, RuntimeError>((heap.instance(class)?, env))
        };
        let (first, first_env) = make_element("First", 11, false)?;
        let (second, second_env) = make_element("Second", 13, true)?;
        let inner = heap.tuple(vec![Value::Object(first)])?;
        let outer = heap.tuple(vec![Value::Object(inner), Value::Object(second)])?;
        let _outer = heap.root(Value::Object(outer))?;

        heap.native_host_scope(|heap| {
            assert_eq!(
                native_hash_value(heap, Value::Object(outer)),
                Err(RuntimeError::ValueError("retry element hash".into()))
            );
            let inner_hash = mix_tuple(&[11]);
            assert_eq!(heap.cached_tuple_hash(inner)?, Some(inner_hash));
            assert_eq!(heap.cached_tuple_hash(outer)?, None);
            let expected = mix_tuple(&[inner_hash, 13]);
            assert_eq!(native_hash_value(heap, Value::Object(outer))?, expected);
            heap.set_attr(second_env, "result", Value::from(17))?;
            assert_eq!(native_hash_value(heap, Value::Object(outer))?, expected);
            assert_eq!(heap.get_attr(first_env, "calls")?, Some(Value::from(1)));
            assert_eq!(heap.get_attr(second_env, "calls")?, Some(Value::from(2)));
            Ok(())
        })
    }

    fn counted_element(
        heap: &Heap,
        name: &str,
        value: i64,
    ) -> RuntimeResult<(ObjectHandle, ObjectHandle, ObjectHandle)> {
        let class = heap.type_object(TypeMetadata {
            name: name.into(),
            module: "fixture".into(),
            bases: vec![heap.builtin_type(BuiltinType::Object)?],
        })?;
        let env = heap.module(name)?;
        heap.set_attr(env, "result", Value::from(value))?;
        heap.set_attr(env, "calls", Value::from(0))?;
        heap.set_attr(env, "fail", Value::Bool(false))?;
        let function = source_function(heap, counting_hash, Some(env))?;
        heap.set_attr(class, "__hash__", Value::Object(function))?;
        Ok((heap.instance(class)?, class, env))
    }

    #[test]
    fn frozenset_keeps_tuple_insertion_hashes_after_slot_changes_and_collection()
    -> RuntimeResult<()> {
        let mut heap = Heap::new();
        let (frozen, env, element, class, tuple, pair) = heap.native_host_scope(|heap| {
            let (element, class, env) = counted_element(heap, "FrozenElement", 11)?;
            let tuple = heap.tuple(vec![Value::Object(element)])?;
            let string_class = heap.builtin_type(BuiltinType::Str)?;
            let pair = heap.tuple(vec![Value::from("literal"), Value::Object(string_class)])?;
            let frozen =
                heap.frozenset_from_values(vec![Value::Object(tuple), Value::Object(pair)])?;
            Ok((
                heap.root(Value::Object(frozen))?,
                heap.root(Value::Object(env))?,
                element,
                class,
                tuple,
                pair,
            ))
        })?;
        heap.collect()?;
        assert_eq!(heap.kind(element)?, ObjectKind::Instance);
        let env = env.get()?.object().expect("callback environment");
        assert_eq!(heap.get_attr(env, "calls")?, Some(Value::from(1)));
        let expected = mix_frozen(&[
            heap.cached_tuple_hash(tuple)?.unwrap(),
            heap.cached_tuple_hash(pair)?.unwrap(),
        ]);
        heap.set_attr(env, "result", Value::from(19))?;
        heap.set_attr(class, "__hash__", Value::None)?;
        assert_eq!(native_hash_value(&mut heap, frozen.get()?)?, expected);
        assert_eq!(native_hash_value(&mut heap, frozen.get()?)?, expected);
        assert_eq!(heap.get_attr(env, "calls")?, Some(Value::from(1)));
        // A cached exact tuple remains valid under CP3.14 semantics, while a
        // fresh tuple must observe the now-unhashable actual element class.
        assert_eq!(
            native_hash_value(&mut heap, Value::Object(tuple))?,
            mix_tuple(&[11])
        );
        let fresh = heap.tuple(vec![Value::Object(element)])?;
        assert_eq!(
            native_hash_value(&mut heap, Value::Object(fresh)),
            Err(RuntimeError::TypeError(
                "unhashable type: 'FrozenElement'".into()
            ))
        );
        Ok(())
    }

    fn raising_hash(
        heap: &mut Heap,
        env: Option<ObjectHandle>,
        _: BoundCall,
    ) -> RuntimeResult<Value> {
        let env = env.expect("retry environment");
        let calls = heap.get_attr(env, "calls")?.expect("callback count");
        let fail = calls == Value::from(0);
        heap.set_attr(env, "calls", Value::from(if fail { 1 } else { 2 }))?;
        heap.collect()?;
        if fail {
            let exception = heap
                .get_attr(env, "exception")?
                .expect("retained callback error")
                .object()
                .unwrap();
            return Err(heap.raise(exception)?);
        }
        Ok(Value::from(17))
    }

    #[test]
    fn failed_frozenset_insertion_preserves_error_identity_and_retries_failed_hash()
    -> RuntimeResult<()> {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            let (element,class,env)=counted_element(heap,"RetryFrozen",17)?;
            let exception=heap.builtin_exception(BuiltinType::ValueError,vec![Value::from("retry hash")],None)?;
            heap.set_attr(env,"exception",Value::Object(exception))?;
            let function=source_function(heap,raising_hash,Some(env))?;
            heap.set_attr(class,"__hash__",Value::Object(function))?;
            let tuple=heap.tuple(vec![Value::Object(element)])?;
            assert!(matches!(heap.frozenset_from_values(vec![Value::Object(tuple)]),Err(RuntimeError::Raised(error)) if error==exception));
            assert_eq!(heap.cached_tuple_hash(tuple)?,None);
            heap.clear_exception(exception)?;
            let frozen=heap.frozenset_from_values(vec![Value::Object(tuple)])?;
            let expected=mix_frozen(&[mix_tuple(&[17])]);
            assert_eq!(native_hash_value(heap,Value::Object(frozen))?,expected);
            assert_eq!(native_hash_value(heap,Value::Object(frozen))?,expected);
            assert_eq!(heap.get_attr(env,"calls")?,Some(Value::from(2)));
            Ok(())
        })
    }

    #[test]
    fn tuple_subclass_override_is_not_masked_by_builtin_payload_cache() -> RuntimeResult<()> {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            let tuple_class = heap.builtin_type(BuiltinType::Tuple)?;
            let class = heap.type_object(TypeMetadata {
                name: "CustomTupleHash".into(),
                module: "fixture".into(),
                bases: vec![tuple_class],
            })?;
            let (_, _, env) = counted_element(heap, "TupleOverrideCounter", 101)?;
            let _env = heap.root(Value::Object(env))?;
            let hash = source_function(heap, counting_hash, Some(env))?;
            heap.set_attr(class, "__hash__", Value::Object(hash))?;
            let tuple = heap.tuple_subtype(class, vec![Value::from(1)])?;
            let _tuple = heap.root(Value::Object(tuple))?;
            let descriptor = heap
                .get_attr(tuple_class, "__hash__")?
                .expect("builtin tuple hash slot");
            let builtin =
                heap.descriptor_get(descriptor, Some(Value::Object(tuple)), tuple_class)?;
            assert_eq!(
                heap.call_value(builtin.get()?, CallArgs::default())?
                    .get()?,
                Value::from(mix_tuple(&[1]))
            );
            assert_eq!(native_hash_value(heap, Value::Object(tuple))?, 101);
            heap.set_attr(env, "result", Value::from(102))?;
            assert_eq!(native_hash_value(heap, Value::Object(tuple))?, 102);
            heap.set_attr(env, "result", Value::from(103))?;
            let outer = heap.tuple(vec![Value::Object(tuple)])?;
            let frozen = heap.frozenset_from_values(vec![Value::Object(outer)])?;
            let expected = mix_frozen(&[mix_tuple(&[103])]);
            heap.set_attr(class, "__hash__", Value::None)?;
            assert_eq!(native_hash_value(heap, Value::Object(frozen))?, expected);
            assert_eq!(heap.get_attr(env, "calls")?, Some(Value::from(3)));
            assert_eq!(
                native_hash_value(heap, Value::Object(tuple)),
                Err(RuntimeError::TypeError(
                    "unhashable type: 'CustomTupleHash'".into()
                ))
            );
            Ok(())
        })
    }
    #[test]
    fn deep_native_tuples_use_a_work_list_while_callback_recursion_has_an_explicit_resource_boundary()
     {
        let heap = Heap::new();
        heap.native_host_scope(|heap| {
            let mut value = Value::from(17);
            let mut expected = 17;
            for _ in 0..256 {
                value = Value::Object(heap.tuple(vec![value])?);
                expected = mix_tuple(&[expected]);
            }
            assert_eq!(native_hash_value(heap, value)?, expected);
            let class = heap.type_object(TypeMetadata {
                name: "RecursiveHash".into(),
                module: "fixture".into(),
                bases: vec![heap.builtin_type(BuiltinType::Object)?],
            })?;
            let function = source_function(heap, recursive_hash, None)?;
            heap.set_attr(class, "__hash__", Value::Object(function))?;
            let instance = heap.instance(class)?;
            assert!(matches!(
                native_hash_value(heap, Value::Object(instance)),
                Err(RuntimeError::Unsupported(_))
            ));
            // Every RAII depth lease was released after the failed call.
            assert_eq!(native_hash_value(heap, Value::from(17))?, 17);
            Ok(())
        })
        .unwrap();
    }
}
