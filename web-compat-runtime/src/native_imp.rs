//! Import metadata for the statically linked Python module registry.
use crate::import_errors::ImportErrorMember;
use crate::modules::RegisteredModule;
use crate::*;
use std::rc::Rc;

const MODULE: &str = "_imp";
// CPython 3.14.8's reference token, as required by the original importlib
// wrapper. The native runtime has no .pyc reader or CPython code evaluator.
const REFERENCE_PYC_MAGIC_NUMBER_TOKEN: i64 = 0x0a0d_0e2b;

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

fn initialize(heap: &mut Heap, environment: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = environment.expect("native _imp module initializer");
    heap.set_attr(
        module,
        "__doc__",
        Value::from("Import metadata for statically linked native modules."),
    )?;
    heap.set_attr(
        module,
        "pyc_magic_number_token",
        Value::from(REFERENCE_PYC_MAGIC_NUMBER_TOKEN),
    )?;
    heap.set_attr(module, "check_hash_based_pycs", Value::from("never"))?;

    let positional = ParameterKind::PositionalOnly;
    let name = || Parameter::required("name", positional);
    for (function_name, code, parameters) in [
        ("is_builtin", is_builtin as NativeCode, vec![name()]),
        ("is_frozen", is_frozen, vec![name()]),
        ("is_frozen_package", unavailable_frozen, vec![name()]),
        (
            "find_frozen",
            find_frozen,
            vec![
                name(),
                Parameter::defaulted("withdata", ParameterKind::KeywordOnly, Value::Bool(false)),
            ],
        ),
        (
            "get_frozen_object",
            get_frozen_object,
            vec![name(), Parameter::defaulted("data", positional, Value::None)],
        ),
        ("_frozen_module_names", empty_list, Vec::new()),
        ("extension_suffixes", empty_list, Vec::new()),
    ] {
        let function = heap.builtin_function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: function_name.into(),
                qualname: function_name.into(),
                module: MODULE.into(),
                signature: Signature { parameters, ..Default::default() },
                ..Default::default()
            },
        })?;
        heap.bind_builtin_receiver(function, Value::Object(module))?;
        heap.set_attr(module, function_name, Value::Object(function))?;
    }
    Ok(Value::None)
}

fn module_name(heap: &Heap, call: &BoundCall, function: &str) -> RuntimeResult<Rc<str>> {
    let value = call.get("name").expect("bound module name");
    if let Some(name) = heap.native_unicode(value)? {
        return Ok(name);
    }
    let kind = heap.type_metadata(heap.type_of(value)?)?.name;
    Err(RuntimeError::TypeError(format!(
        "{function}() argument must be str, not '{kind}'",
    )))
}

fn is_builtin(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let name = module_name(heap, &call, "is_builtin")?;
    let status = if !heap.is_builtin_module(&name)? {
        0
    } else if matches!(name.as_ref(), "sys" | "builtins") {
        // These core modules have their own bootstrap path.
        -1
    } else {
        1
    };
    Ok(Value::from(status))
}

fn is_frozen(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    module_name(heap, &call, "is_frozen")?;
    Ok(Value::Bool(false))
}

fn find_frozen(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    module_name(heap, &call, "find_frozen")?;
    truthy(heap, call.get("withdata").expect("bound withdata flag"))?;
    Ok(Value::None)
}

fn unavailable_frozen(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let name = module_name(heap, &call, "is_frozen_package")?;
    Err(frozen_import_error(heap, name)?)
}

fn get_frozen_object(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let name = module_name(heap, &call, "get_frozen_object")?;
    if call.get("data") != Some(&Value::None) {
        return Err(RuntimeError::Unsupported(
            "native runtime cannot decode frozen CPython bytecode",
        ));
    }
    Err(frozen_import_error(heap, name)?)
}

fn frozen_import_error(heap: &Heap, name: Rc<str>) -> RuntimeResult<RuntimeError> {
    let value = Value::Unicode(name);
    let printed = representation_value(heap, &value)?;
    let error = heap.builtin_exception(
        BuiltinType::ImportError,
        vec![Value::from(format!("No such frozen object named {printed}"))],
        None,
    )?;
    heap.store_import_error_member(error, ImportErrorMember::Name, value)?;
    heap.raise(error)
}

fn empty_list(heap: &mut Heap, _: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::Object(heap.list(Vec::new())?))
}
