//! Path-hook discovery over the immutable native module registry.
use crate::import_errors::ImportErrorMember;
use crate::modules::RegisteredModule;
use crate::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub(crate) fn install(heap: &Heap, sys: ObjectHandle) -> RuntimeResult<()> {
    let finder = heap.type_object(TypeMetadata {
        name: "NativePathFinder".into(),
        module: "sys".into(),
        bases: vec![heap.builtin_type(BuiltinType::Object)?],
    })?;
    let _finder = heap.root(Value::Object(finder))?;
    heap.set_metaclass(finder, Some(heap.builtin_type(BuiltinType::Type)?))?;
    heap.set_attr(finder, "__module__", Value::from("sys"))?;
    let self_parameter = || Parameter::required("self", ParameterKind::PositionalOnly);
    let methods: [(_, NativeCode, _); 2] = [
        ("find_spec", find_spec, vec![
            self_parameter(),
            Parameter::required("fullname", ParameterKind::PositionalOrKeyword),
            Parameter::defaulted("target", ParameterKind::PositionalOrKeyword, Value::None),
        ]),
        ("iter_modules", iter_modules, vec![
            self_parameter(),
            Parameter::defaulted("prefix", ParameterKind::PositionalOrKeyword, Value::from("")),
        ]),
    ];
    for (name, code, parameters) in methods {
        let function = heap.function(NativeFunction {
            code,
            environment: None,
            metadata: FunctionMetadata {
                name: name.into(),
                qualname: format!("NativePathFinder.{name}"),
                module: "sys".into(),
                signature: Signature { parameters, ..Default::default() },
                ..Default::default()
            },
        })?;
        heap.set_attr(finder, name, Value::Object(function))?;
    }

    let hook = heap.builtin_function(NativeFunction {
        code: path_hook,
        environment: Some(finder),
        metadata: FunctionMetadata {
            name: "_aot_path_hook".into(),
            qualname: "_aot_path_hook".into(),
            module: "sys".into(),
            signature: Signature {
                parameters: vec![Parameter::required("path", ParameterKind::PositionalOnly)],
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    let _hook = heap.root(Value::Object(hook))?;
    let hooks = heap.list(vec![Value::Object(hook)])?;
    let _hooks = heap.root(Value::Object(hooks))?;
    let cache = heap.dict()?;
    heap.set_attr(sys, "path_importer_cache", Value::Object(cache))?;
    heap.set_attr(sys, "path_hooks", Value::Object(hooks))
}

fn absolute_path(heap: &Heap, value: &Value, path: &str) -> RuntimeResult<PathBuf> {
    let path = if path.is_empty() { Path::new(".") } else { Path::new(path) };
    match std::path::absolute(path) {
        Ok(path) => Ok(path),
        Err(error) => Err(heap.raise(heap.os_error_from_io(error, Some(value.clone()), None)?)?),
    }
}

fn path_contains_module(path: &Path, spec: &ModuleSpec) -> bool {
    if let Some(paths) = &spec.search_paths {
        paths.iter().any(|entry| Path::new(entry).parent() == Some(path))
    } else {
        spec.filename.as_deref().and_then(|file| Path::new(file).parent()) == Some(path)
    }
}

fn known_package_path(path: &Path, spec: &ModuleSpec) -> bool {
    spec.search_paths.as_ref().is_some_and(|paths| paths.iter().any(|entry| Path::new(entry) == path))
}

fn path_hook(heap: &mut Heap, environment: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let value = call.get("path").expect("bound path");
    let text = heap.native_unicode(value)?
        .ok_or_else(|| RuntimeError::TypeError("path hook requires a string path".into()))?;
    let path = absolute_path(heap, value, &text)?;
    if !heap.registered_module_specs()?.iter().any(|spec| {
        spec.name != "__main__" && (path_contains_module(&path, spec) || known_package_path(&path, spec))
    }) {
        let exception = heap.builtin_exception(
            BuiltinType::ImportError,
            vec![Value::from(format!("no statically linked modules for path: {text}"))],
            None,
        )?;
        heap.store_import_error_member(exception, ImportErrorMember::Path, value.clone())?;
        return Err(heap.raise(exception)?);
    }
    let path = path.into_os_string().into_string().map_err(|_| {
        RuntimeError::Unsupported("non-UTF-8 native discovery paths require surrogate-escape support")
    })?;
    let finder = heap.instance(environment.expect("native path finder class"))?;
    let _finder = heap.root(Value::Object(finder))?;
    heap.set_attr(finder, "path", Value::from(path))?;
    Ok(Value::Object(finder))
}

fn finder_path(heap: &mut Heap, call: &BoundCall) -> RuntimeResult<PathBuf> {
    let finder = call.get("self").expect("bound path finder receiver");
    let attribute = heap.get_attribute(finder.clone(), "path")?;
    let value = attribute.get()?;
    let path = heap.native_unicode(&value)?
        .ok_or_else(|| RuntimeError::TypeError("path finder path must be str".into()))?;
    absolute_path(heap, &value, &path)
}

fn find_spec(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let path = finder_path(heap, &call)?;
    let fullname = heap.native_unicode(call.get("fullname").expect("bound full name"))?
        .ok_or_else(|| RuntimeError::TypeError("module name must be str".into()))?;
    let Some(RegisteredModule::Native { spec, provenance, .. }) = heap.module_definition(&fullname)? else {
        return Ok(Value::None);
    };
    if spec.name == "__main__" || !path_contains_module(&path, &spec) {
        return Ok(Value::None);
    }
    heap.aot_discovery_spec(&spec, &provenance)
}

fn iter_modules(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let path = finder_path(heap, &call)?;
    let prefix = heap.native_unicode(call.get("prefix").expect("bound prefix"))?
        .ok_or_else(|| RuntimeError::TypeError("module prefix must be str".into()))?;
    let mut children = BTreeMap::new();
    for spec in heap.registered_module_specs()? {
        // As with pkgutil's FileFinder walk, namespace directories without an
        // initializer are visible to find_spec, but are not enumerated here.
        if spec.name == "__main__" || spec.filename.is_none() || !path_contains_module(&path, &spec) {
            continue;
        }
        let name = spec.name.rsplit('.').next().expect("registered module name");
        let is_package = spec.search_paths.is_some();
        children.entry(name.to_owned()).and_modify(|previous| *previous |= is_package).or_insert(is_package);
    }
    let result = heap.list(Vec::new())?;
    let _result = heap.root(Value::Object(result))?;
    for (name, is_package) in children {
        let child = heap.tuple(vec![Value::from(format!("{prefix}{name}")), Value::Bool(is_package)])?;
        heap.list_append(result, Value::Object(child))?;
    }
    Ok(Value::Object(result))
}
