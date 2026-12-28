//! Read-only CPython 3.14.8 opcode metadata used by stock opcode and dis.
//! AOT code uses neither CPython bytecode nor its adaptive executors.
use crate::{
    BoundCall, FunctionMetadata, Heap, ModuleSpec, NativeCode, NativeFunction, ObjectHandle,
    ObjectKind, Parameter, ParameterKind, RootGuard, RuntimeError, RuntimeResult, Signature, Value,
    modules::RegisteredModule, native_operator_index,
};
use num_traits::ToPrimitive;
use std::ffi::{c_int, c_long};

mod metadata;

const MODULE: &str = "_opcode";

pub(crate) fn definition() -> RegisteredModule {
    RegisteredModule::Native {
        spec: ModuleSpec {
            name: MODULE.into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize,
        provenance: Default::default(),
    }
}

fn argument<'a>(call: &'a BoundCall, name: &str) -> &'a Value {
    call.get(name).expect("bound opcode argument")
}

fn c_integer(heap: &Heap, value: &Value) -> RuntimeResult<c_int> {
    let Value::Int(integer) = native_operator_index(heap, value)? else {
        unreachable!("index protocol returned a non-integer")
    };
    integer.to_i32().ok_or_else(|| {
        RuntimeError::OverflowError("Python int too large to convert to C int".into())
    })
}

fn flags(opcode: c_int) -> u8 {
    usize::try_from(opcode)
        .ok()
        .and_then(|opcode| metadata::FLAGS.get(opcode).copied())
        .unwrap_or(0)
}

fn predicate<const FLAG: u8>(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let opcode = c_integer(heap, argument(&call, "opcode"))?;
    Ok(Value::Bool(flags(opcode) & FLAG != 0))
}

fn string_list(heap: &Heap, entries: &[&str]) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.list(entries.iter().copied().map(Value::from).collect())?))
}

fn intrinsic1(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    string_list(heap, metadata::INTRINSIC1_DESCRIPTIONS)
}

fn intrinsic2(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    string_list(heap, metadata::INTRINSIC2_DESCRIPTIONS)
}

fn special_methods(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    string_list(heap, metadata::SPECIAL_METHOD_NAMES)
}

fn number_operations(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let mut operations = Vec::with_capacity(metadata::NUMBER_OPERATIONS.len());
    for &(name, symbol) in metadata::NUMBER_OPERATIONS {
        let pair = heap.tuple(vec![Value::from(name), Value::from(symbol)])?;
        operations.push(heap.root(Value::Object(pair))?);
    }
    let values = operations.iter().map(RootGuard::get).collect::<RuntimeResult<_>>()?;
    Ok(Value::Object(heap.list(values)?))
}

fn stack_effect(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let opcode = c_integer(heap, argument(&call, "opcode"))?;
    let oparg = argument(&call, "oparg");
    if *oparg != Value::None {
        let Value::Int(integer) = native_operator_index(heap, oparg)? else {
            unreachable!("index protocol returned a non-integer")
        };
        integer.to_i64().and_then(|n| c_long::try_from(n).ok()).ok_or_else(|| {
            RuntimeError::OverflowError("Python int too large to convert to C long".into())
        })?;
    }
    if !matches!(argument(&call, "jump"), Value::None | Value::Bool(_)) {
        return Err(RuntimeError::ValueError(
            "stack_effect: jump must be False, True or None".into(),
        ));
    }
    if flags(opcode) & metadata::IS_VALID == 0 {
        return Err(RuntimeError::ValueError("invalid opcode or oparg".into()));
    }
    Err(RuntimeError::Unsupported("CPython opcode stack-effect formulas are unavailable"))
}

fn get_executor(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let code = argument(&call, "code");
    c_integer(heap, argument(&call, "offset"))?;
    let kind = code.object().map(|object| heap.kind(object)).transpose()?;
    if kind != Some(ObjectKind::Code) {
        return Err(RuntimeError::TypeError(format!(
            "expected a code object, not '{}'",
            heap.type_metadata(heap.type_of(code)?)?.name,
        )));
    }
    Err(RuntimeError::RuntimeError("Executors are not available in this build".into()))
}

fn specialization_stats(_: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    // As in a CPython build without Py_STATS, there are no specialization counters.
    Ok(Value::None)
}

fn initialize(heap: &mut Heap, module: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = module.expect("native opcode module initializer");
    let named = ParameterKind::PositionalOrKeyword;
    let positional = ParameterKind::PositionalOnly;
    let opcode_parameter = || vec![Parameter::required("opcode", named)];
    for (name, code, parameters) in [
        ("is_valid", predicate::<{ metadata::IS_VALID }> as NativeCode, opcode_parameter()),
        ("has_arg", predicate::<{ metadata::HAS_ARG }>, opcode_parameter()),
        ("has_const", predicate::<{ metadata::HAS_CONST }>, opcode_parameter()),
        ("has_name", predicate::<{ metadata::HAS_NAME }>, opcode_parameter()),
        ("has_jump", predicate::<{ metadata::HAS_JUMP }>, opcode_parameter()),
        ("has_free", predicate::<{ metadata::HAS_FREE }>, opcode_parameter()),
        ("has_local", predicate::<{ metadata::HAS_LOCAL }>, opcode_parameter()),
        ("has_exc", predicate::<{ metadata::HAS_EXC }>, opcode_parameter()),
        ("get_nb_ops", number_operations, Vec::new()),
        ("get_intrinsic1_descs", intrinsic1, Vec::new()),
        ("get_intrinsic2_descs", intrinsic2, Vec::new()),
        ("get_special_method_names", special_methods, Vec::new()),
        ("get_specialization_stats", specialization_stats, Vec::new()),
        ("get_executor", get_executor, vec![
            Parameter::required("code", named),
            Parameter::required("offset", named),
        ]),
        ("stack_effect", stack_effect, vec![
            Parameter::required("opcode", positional),
            Parameter::defaulted("oparg", positional, Value::None),
            Parameter::defaulted("jump", ParameterKind::KeywordOnly, Value::None),
        ]),
    ] {
        let function = heap.builtin_function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: name.into(),
                module: MODULE.into(),
                signature: Signature { parameters, ..Default::default() },
                ..Default::default()
            },
        })?;
        heap.bind_builtin_receiver(function, Value::Object(module))?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    // These flags describe this runtime's interpreter capabilities. The CPython
    // oracle's build flags are independent of its opcode metadata.
    heap.set_attr(module, "ENABLE_SPECIALIZATION", Value::from(0i64))?;
    heap.set_attr(module, "ENABLE_SPECIALIZATION_FT", Value::from(0i64))?;
    Ok(Value::None)
}
