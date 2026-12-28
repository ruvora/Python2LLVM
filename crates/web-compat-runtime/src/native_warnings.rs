//! Builtin entry points backed by the original Python warnings implementation.
use crate::modules::RegisteredModule;
use crate::*;

pub(crate) fn definition() -> RegisteredModule {
    RegisteredModule::Native {
        spec: ModuleSpec {
            name: "_warnings".into(),
            filename: None,
            package: String::new(),
            search_paths: None,
        },
        code: initialize,
        provenance: ModuleProvenance::default(),
    }
}

fn initialize(heap: &mut Heap, environment: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let module = environment.expect("native _warnings module initializer");
    heap.set_attr(
        module,
        "__doc__",
        Value::from("Warning entry points using the original Python warning filters."),
    )?;
    for (name, code) in [("warn", warn as NativeCode), ("warn_explicit", warn_explicit)] {
        let function = heap.builtin_function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: name.into(),
                module: "_warnings".into(),
                signature: Signature {
                    varargs: Some("args".into()),
                    varkw: Some("kwargs".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        heap.bind_builtin_receiver(function, Value::Object(module))?;
        heap.set_attr(module, name, Value::Object(function))?;
    }
    Ok(Value::None)
}

fn warn(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    dispatch(heap, "warn", call)
}

fn warn_explicit(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    dispatch(heap, "warn_explicit", call)
}

fn dispatch(heap: &mut Heap, name: &str, call: BoundCall) -> RuntimeResult<Value> {
    // warnings.py sets the original _py_warnings module's context and filters
    // after trying the optional C lock hooks. Leave those hooks absent so that
    // its ordinary ImportError path installs all of its Python defaults.
    let warnings = heap.import_module("warnings")?;
    let module = warnings.get()?.object().ok_or_else(|| {
        RuntimeError::ImportError("warnings requires its original module namespace".into())
    })?;
    if heap.module_initialization(module)? == ModuleInitialization::Initializing {
        return Err(RuntimeError::ImportError(
            "cannot issue a warning while the warnings module is initializing".into(),
        ));
    }

    let implementation = heap.import_module("_py_warnings")?;
    let callback = heap.get_attribute(implementation.get()?, name)?;
    let arguments = CallArgs {
        arguments: call
            .varargs
            .into_iter()
            .map(Argument::Positional)
            .chain(call.varkw.into_iter().map(|(name, value)| Argument::Keyword(name, value)))
            .collect(),
    };
    // Native entry points have no source frame. Forward stacklevel unchanged
    // so the original implementation locates the actual Python caller.
    heap.call_value(callback.get()?, arguments)?.get()
}
