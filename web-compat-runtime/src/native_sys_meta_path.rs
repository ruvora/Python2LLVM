//! The native compiler uses its closed module registry for imports. Python's
//! metadata discovery consults the mutable `sys.meta_path` list.
use crate::modules::RegisteredModule;
use crate::*;
use std::path::Path;

pub(crate) fn install(heap: &Heap, sys: ObjectHandle) -> RuntimeResult<()> {
    let class = heap.type_object(TypeMetadata {
        name: "NativeDistributionFinder".into(),
        module: "sys".into(),
        bases: vec![heap.builtin_type(BuiltinType::Object)?],
    })?;
    let _class = heap.root(Value::Object(class))?;
    heap.set_metaclass(class, Some(heap.builtin_type(BuiltinType::Type)?))?;
    heap.set_attr(class, "__module__", Value::from("sys"))?;
    let method = heap.method_descriptor(
        class,
        "find_distributions",
        Some("Find installed distribution metadata on the requested paths."),
        find_distributions,
    )?;
    heap.set_attr(class, "find_distributions", Value::Object(method))?;
    let method = heap.function(NativeFunction {
        code: find_spec,
        environment: None,
        metadata: FunctionMetadata {
            name: "find_spec".into(),
            qualname: "NativeDistributionFinder.find_spec".into(),
            module: "sys".into(),
            signature: Signature {
                parameters: vec![
                    Parameter::required("self", ParameterKind::PositionalOnly),
                    Parameter::required("fullname", ParameterKind::PositionalOrKeyword),
                    Parameter::defaulted("path", ParameterKind::PositionalOrKeyword, Value::None),
                    Parameter::defaulted("target", ParameterKind::PositionalOrKeyword, Value::None),
                ],
                ..Default::default()
            },
            ..Default::default()
        },
    })?;
    heap.set_attr(class, "find_spec", Value::Object(method))?;
    let finder = heap.instance(class)?;
    let _finder = heap.root(Value::Object(finder))?;
    let finders = heap.list(vec![Value::Object(finder)])?;
    heap.set_attr(sys, "meta_path", Value::Object(finders))
}

impl Heap {
    /// Used by the compiler for the exact pinned CPython import bootstrap.
    #[doc(hidden)]
    pub fn source_install_aot_find_spec(&self, bootstrap: ObjectHandle) -> RuntimeResult<()> {
        let function = self.function(NativeFunction {
            code: bootstrap_find_spec,
            environment: None,
            metadata: FunctionMetadata {
                name: "_find_spec".into(),
                qualname: "_find_spec".into(),
                module: "importlib._bootstrap".into(),
                signature: Signature {
                    parameters: vec![
                        Parameter::required("name", ParameterKind::PositionalOrKeyword),
                        Parameter::required("path", ParameterKind::PositionalOrKeyword),
                        Parameter::defaulted("target", ParameterKind::PositionalOrKeyword, Value::None),
                    ],
                    ..Default::default()
                },
                ..Default::default()
            },
        })?;
        self.set_attr(bootstrap, "_find_spec", Value::Object(function))
    }
}

fn bootstrap_find_spec(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let name = call.get("name").expect("bound name");
    let path = call.get("path").expect("bound path");
    let target = call.get("target").expect("bound target");
    let sys = heap.import_module("sys")?;
    let meta_path = heap.get_attribute(sys.get()?, "meta_path")?;
    if meta_path.get()? == Value::None {
        return Err(RuntimeError::ImportError(
            "sys.meta_path is None, Python is likely shutting down".into(),
        ));
    }
    // Snapshot the finders so a callback can change sys.meta_path safely.
    let mut args = CallArgs::default();
    args.positional(meta_path.get()?);
    let list = heap.builtin_type(BuiltinType::List)?;
    let finders = heap.call_value(Value::Object(list), args)?;
    let finders_object = finders.get()?.object().expect("list constructor result");
    let finders_values = heap.list_items(finders_object)?;
    if finders_values.is_empty() {
        let warnings = heap.import_module("_warnings")?;
        let warn = heap.get_attribute(warnings.get()?, "warn")?;
        let mut args = CallArgs::default();
        args.positional(Value::from("sys.meta_path is empty"));
        args.positional(Value::Object(heap.builtin_type(BuiltinType::ImportWarning)?));
        heap.call_value(warn.get()?, args)?;
    }
    let is_reload = cached_module(heap, &sys, name)?.is_some();
    for finder in finders_values {
        let method = match heap.get_attribute(finder, "find_spec") {
            Ok(method) => method,
            Err(error) if heap.import_attribute_missing(&error)? => continue,
            Err(error) => return Err(error),
        };
        let mut args = CallArgs::default();
        args.positional(name.clone());
        args.positional(path.clone());
        args.positional(target.clone());
        let found = heap.call_value(method.get()?, args)?;
        if found.get()? == Value::None {
            continue;
        }
        if !is_reload && let Some(module) = cached_module(heap, &sys, name)? {
            match heap.get_attribute(module.get()?, "__spec__") {
                Ok(spec) if spec.get()? != Value::None => return spec.get(),
                Ok(_) => {}
                Err(error) if heap.import_attribute_missing(&error)? => {}
                Err(error) => return Err(error),
            }
        }
        return found.get();
    }
    Ok(Value::None)
}

fn cached_module(heap: &mut Heap, sys: &RootGuard, name: &Value) -> RuntimeResult<Option<RootGuard>> {
    let cache = heap.get_attribute(sys.get()?, "modules")?;
    let cache_handle = cache.get()?.object().ok_or_else(|| {
        RuntimeError::TypeError("sys.modules is not a dictionary".into())
    })?;
    heap.dict_get(cache_handle, name)?
        .map(|module| heap.root(module))
        .transpose()
}

fn find_spec(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let path = call.get("path").expect("bound path");
    let Some(name) = heap.native_unicode(call.get("fullname").expect("bound full name"))? else {
        return Err(RuntimeError::TypeError("module name must be str".into()));
    };
    let Some(RegisteredModule::Native { spec, provenance, .. }) =
        heap.resolve_module_definition(&name)?
    else {
        return Ok(Value::None);
    };
    if let Some((parent, _)) = name.rsplit_once('.') {
        if *path == Value::None || !matches_package_path(heap, parent, &spec, path)? {
            return Ok(Value::None);
        }
    }
    heap.aot_discovery_spec(&spec, &provenance)
}

fn matches_package_path(
    heap: &mut Heap,
    parent: &str,
    spec: &ModuleSpec,
    path: &Value,
) -> RuntimeResult<bool> {
    let candidates = match (&spec.filename, &spec.search_paths) {
        (Some(file), None) => Path::new(file).parent().map(Path::to_path_buf).into_iter().collect(),
        (_, Some(paths)) => paths.iter().filter_map(|path| Path::new(path).parent())
            .map(Path::to_path_buf).collect::<Vec<_>>(),
        (None, None) => match heap.resolve_module_definition(parent)? {
            Some(RegisteredModule::Native { spec, .. }) => spec.search_paths.unwrap_or_default()
                .into_iter().map(std::path::PathBuf::from).collect(),
            _ => return Ok(false),
        },
    };
    let iterator = get_iterator(heap, path.clone())?;
    let iterator_value = iterator.get()?;
    while let Some(entry) = iterator_next(heap, &iterator_value)? {
        if let Some(path) = heap.native_unicode(&entry.get()?)?
            && candidates.iter().any(|candidate| candidate.as_path() == Path::new(path.as_ref()))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn find_distributions(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let metadata = heap.import_module("importlib.metadata")?;
    let finder = heap.get_attribute(metadata.get()?, "MetadataPathFinder")?;
    let method = heap.get_attribute(finder.get()?, "find_distributions")?;
    let arguments = CallArgs {
        arguments: call
            .varargs
            .into_iter()
            .map(Argument::Positional)
            .chain(call.varkw.into_iter().map(|(name, value)| Argument::Keyword(name, value)))
            .collect(),
    };
    heap.call_value(method.get()?, arguments)?.get()
}
