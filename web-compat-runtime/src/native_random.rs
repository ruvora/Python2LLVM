//! MT19937 state and methods for CPython 3.14.8's `_random.Random` base.
//! The stock random.py subclass owns higher-level distributions and seed policy.
use crate::{
    BoundCall, BuiltinType, FunctionMetadata, Heap, ModuleSpec, NativeCode, NativeFunction,
    ObjectHandle, ObjectKind, Parameter, ParameterKind, RuntimeError, RuntimeResult, Signature,
    TypeMetadata, Value,
    heap::{NativeInstancePayload, slots::NativeSlotLayout},
    modules::RegisteredModule,
    native_hash::native_hash_value,
    native_operator_index, native_time_call,
};
use num_bigint::{BigInt, BigUint, Sign};
use num_traits::ToPrimitive;
use std::{
    cell::RefCell,
    ffi::{c_long, c_ulong},
    rc::Rc,
};

mod mt19937;
pub(crate) use mt19937::Mt19937;
use mt19937::STATE_WORDS;

const MODULE: &str = "_random";
const CLASS: &str = "_random.Random";

pub(crate) fn definition() -> RegisteredModule {
    RegisteredModule::Native {
        spec: ModuleSpec {
            name: MODULE.into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize_module,
        provenance: Default::default(),
    }
}

fn initialize_module(heap: &mut Heap, environment: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = environment.ok_or(RuntimeError::Unsupported("_random module is unavailable"))?;
    initialize(heap, module)?;
    Ok(Value::None)
}

pub(crate) fn initialize(heap: &Heap, module: ObjectHandle) -> RuntimeResult<()> {
    let class = match heap.cached_native_class(CLASS)? {
        Some(class) => class,
        None => install_class(heap)?,
    };
    heap.set_attr(
        module,
        "__doc__",
        Value::from("Module implements the Mersenne Twister random number generator."),
    )?;
    heap.set_attr(module, "Random", Value::Object(class))
}

fn install_class(heap: &Heap) -> RuntimeResult<ObjectHandle> {
    let class = heap.type_object(TypeMetadata {
        name: "Random".into(),
        module: MODULE.into(),
        bases: vec![heap.builtin_type(BuiltinType::Object)?],
    })?;
    let _class = heap.root(Value::Object(class))?;
    heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type)?))?;
    heap.store_type_slot_layout(class, NativeSlotLayout {
        dictionary: false,
        weakrefs: false,
        entries: Vec::new(),
        solid_base: Some(class),
    })?;
    heap.set_attr(class, "__module__", Value::from(MODULE))?;
    heap.set_attr(
        class,
        "__doc__",
        Value::from("Random() -> create a random number generator with its own internal state."),
    )?;
    let new = heap.builtin_function(NativeFunction {
        code: random_new,
        environment: Some(class),
        metadata: FunctionMetadata {
            name: "__new__".into(),
            qualname: "Random.__new__".into(),
            module: MODULE.into(),
            signature: Signature {
                parameters: vec![Parameter::required("type", ParameterKind::PositionalOnly)],
                varargs: Some("args".into()),
                varkw: Some("kwargs".into()),
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    let _new = heap.root(Value::Object(new))?;
    heap.set_attr(class, "__new__", Value::Object(heap.static_method(new)?))?;
    let init = heap.slot_wrapper_descriptor(class, "__init__", None, random_init)?;
    heap.set_attr(class, "__init__", Value::Object(init))?;
    for (name, implementation) in [
        ("random", random as NativeCode),
        ("seed", seed),
        ("getstate", getstate),
        ("setstate", setstate),
        ("getrandbits", getrandbits),
    ] {
        let descriptor = heap.method_descriptor(class, name, None, implementation)?;
        heap.set_attr(class, name, Value::Object(descriptor))?;
    }
    heap.cache_native_class(CLASS, class)?;
    Ok(class)
}

fn random_new(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let base = environment.ok_or(RuntimeError::Unsupported("_random.Random is unavailable"))?;
    let class = call
        .get("type")
        .and_then(Value::object)
        .filter(|class| heap.kind(*class) == Ok(ObjectKind::Type))
        .ok_or_else(|| RuntimeError::TypeError("Random.__new__() requires a type".into()))?;
    if !heap.is_subclass(class, base)? {
        return Err(RuntimeError::TypeError("Random.__new__() requires a Random subtype".into()));
    }
    let payload = NativeInstancePayload::Random(Rc::new(RefCell::new(Mt19937::unseeded())));
    Ok(Value::Object(heap.allocate_instance_payload(class, Some(payload))?))
}

fn receiver(heap: &Heap, environment: Option<ObjectHandle>) -> RuntimeResult<Rc<RefCell<Mt19937>>> {
    let instance = heap.native_method_receiver(environment)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected a Random receiver".into()))?;
    match heap.native_instance_payload(instance)? {
        Some(NativeInstancePayload::Random(random)) => Ok(random),
        _ => Err(RuntimeError::TypeError("expected a Random receiver".into())),
    }
}

fn require_positional(call: &BoundCall, method: &str, count: usize) -> RuntimeResult<()> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{method}() takes no keyword arguments"
        )));
    }
    let given = call.varargs.len();
    if given != count {
        let expected = if count == 0 { "no arguments" } else { "exactly one argument" };
        return Err(RuntimeError::TypeError(format!(
            "{method}() takes {expected} ({given} given)"
        )));
    }
    Ok(())
}

fn seed_argument<'a>(
    call: &'a BoundCall,
    method: &str,
    arity_name: &str,
) -> RuntimeResult<&'a Value> {
    if !call.varkw.is_empty() {
        return Err(RuntimeError::TypeError(format!(
            "{method}() takes no keyword arguments"
        )));
    }
    if call.varargs.len() > 1 {
        return Err(RuntimeError::TypeError(format!(
            "{arity_name} expected at most 1 argument, got {}", call.varargs.len()
        )));
    }
    Ok(call.varargs.first().unwrap_or(&Value::None))
}

fn random_init(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    reseed(heap, environment, seed_argument(&call, "Random", "Random")?)
}

fn seed(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    reseed(heap, environment, seed_argument(&call, "Random.seed", "seed")?)
}

fn reseed(heap: &mut Heap, environment: Option<ObjectHandle>, input: &Value) -> RuntimeResult<Value> {
    let rng = receiver(heap, environment)?;
    // Seeding may invoke Python __hash__. The current generator must remain
    // accessible during the callback and retain its state if conversion fails.
    let next = if matches!(input, Value::None) {
        seed_from_system(heap)?
    } else if let Some(integer) = heap.native_integer(input)? {
        Mt19937::from_seed_words(&integer.magnitude().to_u32_digits())
    } else {
        let hash = native_hash_value(heap, input.clone())? as usize;
        Mt19937::from_seed_words(&BigUint::from(hash).to_u32_digits())
    };
    *rng.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)? = next;
    Ok(Value::None)
}

fn seed_from_system(heap: &Heap) -> RuntimeResult<Mt19937> {
    let mut bytes = [0; STATE_WORDS * size_of::<u32>()];
    if crate::native_text_hash::fill_random(&mut bytes).is_ok() {
        let mut words = [0; STATE_WORDS];
        for (word, part) in words.iter_mut().zip(bytes.chunks_exact(size_of::<u32>())) {
            *word = u32::from_ne_bytes(part.try_into().expect("exact word-sized chunk"));
        }
        return Ok(Mt19937::from_seed_words(&words));
    }

    // CPython falls back to the wall clock, PID and monotonic clock when
    // OS entropy is unavailable. The native clocks supply nanoseconds.
    let wall = clock_nanoseconds(heap, "time_ns")? as u64;
    let monotonic = clock_nanoseconds(heap, "monotonic_ns")? as u64;
    Ok(Mt19937::from_seed_words(&[
        wall as u32,
        (wall >> 32) as u32,
        std::process::id(),
        monotonic as u32,
        (monotonic >> 32) as u32,
    ]))
}

fn clock_nanoseconds(heap: &Heap, clock: &str) -> RuntimeResult<i64> {
    let Value::Int(nanoseconds) = native_time_call(heap, clock, BoundCall::default())? else {
        unreachable!("native nanosecond clocks return integers");
    };
    nanoseconds.to_i64().ok_or_else(|| {
        RuntimeError::OverflowError("clock value is out of range".into())
    })
}

fn random(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    require_positional(&call, "Random.random", 0)?;
    let rng = receiver(heap, environment)?;
    let value = rng.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?.random();
    Ok(Value::Float(value))
}

fn getrandbits(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    require_positional(&call, "Random.getrandbits", 1)?;
    let Value::Int(bits) = native_operator_index(heap, &call.varargs[0])? else {
        unreachable!("index conversion returns an integer");
    };
    if bits.sign() == Sign::Minus {
        return Err(RuntimeError::ValueError("Cannot convert negative int".into()));
    }
    let bits = bits.to_u64().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large for C uint64_t".into())
    })?;
    let rng = receiver(heap, environment)?;
    let words = rng.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)?
        .getrandbits_words(bits);
    let Some(words) = words else {
        let error = heap.builtin_exception(BuiltinType::MemoryError, Vec::new(), None)?;
        return Err(heap.raise(error)?);
    };
    Ok(Value::Int(BigInt::from_biguint(Sign::Plus, BigUint::new(words))))
}

fn getstate(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    require_positional(&call, "Random.getstate", 0)?;
    let rng = receiver(heap, environment)?;
    let rng = rng.try_borrow().map_err(|_| RuntimeError::BorrowConflict)?;
    let (words, index) = rng.state();
    let mut result: Vec<_> = words.iter().map(|word| Value::from(i64::from(*word))).collect();
    result.push(Value::from(index as i64));
    Ok(Value::Object(heap.tuple(result)?))
}

fn setstate(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    require_positional(&call, "Random.setstate", 1)?;
    let source = &call.varargs[0];
    let state = source.object().ok_or_else(|| {
        RuntimeError::TypeError("state vector must be a tuple".into())
    })?;
    if !heap.is_subclass(heap.type_of(source)?, heap.builtin_type(BuiltinType::Tuple)?)? {
        return Err(RuntimeError::TypeError("state vector must be a tuple".into()));
    }
    let values = heap.tuple_items(state)?;
    if values.len() != STATE_WORDS + 1 {
        return Err(RuntimeError::ValueError("state vector is the wrong size".into()));
    }
    let mut words = [0; STATE_WORDS];
    for (word, value) in words.iter_mut().zip(&values) {
        let integer = heap.native_integer(value)?.ok_or_else(|| {
            RuntimeError::TypeError("an integer is required".into())
        })?;
        if integer.sign() == Sign::Minus {
            return Err(RuntimeError::OverflowError(
                "can't convert negative value to unsigned int".into(),
            ));
        }
        let integer = integer.to_u64().and_then(|value| c_ulong::try_from(value).ok())
            .ok_or_else(|| RuntimeError::OverflowError(
                "Python int too large to convert to C unsigned long".into(),
            ))?;
        *word = integer as u32;
    }
    let Value::Int(index) = native_operator_index(heap, &values[STATE_WORDS])? else {
        unreachable!("index conversion returns an integer");
    };
    let index = index.to_i64().and_then(|value| c_long::try_from(value).ok())
        .ok_or_else(|| RuntimeError::OverflowError(
            "Python int too large to convert to C long".into(),
        ))?;
    let restored = usize::try_from(index).ok()
        .and_then(|index| Mt19937::from_state(words, index))
        .ok_or_else(|| RuntimeError::ValueError("invalid state".into()))?;
    let rng = receiver(heap, environment)?;
    *rng.try_borrow_mut().map_err(|_| RuntimeError::BorrowConflict)? = restored;
    Ok(Value::None)
}
