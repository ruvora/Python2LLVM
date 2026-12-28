//! Actual native ModuleSpec instances and AOT loader metadata.
//!
//! The spec's parent, location, cache and initialization properties are backed
//! by mutable state, rather than successful placeholder values. AOT loaders do
//! not supply Python bytecode or reopen source files; unsupported source/code,
//! reload and custom-loader operations remain explicit boundaries.
use crate::{
    BoundCall, BuiltinType, FunctionMetadata, Heap, ModuleSpec, NativeCode, NativeFunction,
    ObjectHandle, Parameter, ParameterKind, RuntimeError, RuntimeResult, Signature, TypeMetadata,
    Value,
};

/// Build-time provenance is additional metadata, independent of Python's
/// mutable spec.origin and the native loader's actual implementation identity.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModuleProvenance {
    pub source_sha256: Option<String>,
    pub source_origin: Option<String>,
}
impl ModuleProvenance {
    pub fn source(sha256: &str, origin: &str) -> Self {
        Self {
            source_sha256: Some(sha256.into()),
            source_origin: Some(origin.into()),
        }
    }
}

fn required(call: &BoundCall, name: &str) -> RuntimeResult<Value> {
    call.get(name)
        .cloned()
        .ok_or_else(|| RuntimeError::TypeError(format!("missing {name}")))
}
fn handle(call: &BoundCall, name: &str) -> RuntimeResult<ObjectHandle> {
    required(call, name)?
        .object()
        .ok_or_else(|| RuntimeError::TypeError(format!("{name} must be an object")))
}
fn raw(heap: &Heap, object: ObjectHandle, name: &str) -> RuntimeResult<Value> {
    heap.get_attr(object, name)?
        .ok_or_else(|| RuntimeError::AttributeMissing {
            object,
            name: name.into(),
        })
}
fn parameters(names: &[&str]) -> Signature {
    Signature {
        parameters: names
            .iter()
            .map(|name| Parameter::required(name, ParameterKind::PositionalOnly))
            .collect(),
        ..Default::default()
    }
}
fn method(
    heap: &Heap,
    owner: ObjectHandle,
    name: &str,
    code: NativeCode,
    signature: Signature,
) -> RuntimeResult<()> {
    let class = heap.type_metadata(owner)?;
    let function = heap.function(NativeFunction {
        code,
        environment: None,
        metadata: FunctionMetadata {
            name: name.into(),
            qualname: format!("{}.{}", class.name, name),
            module: class.module,
            signature,
            ..Default::default()
        },
    })?;
    heap.set_attr(owner, name, Value::Object(function))
}
fn native_class(
    heap: &Heap,
    key: &'static str,
    name: &str,
    module: &str,
) -> RuntimeResult<(ObjectHandle, bool)> {
    if let Some(class) = heap.cached_native_class(key)? {
        return Ok((class, false));
    }
    let class = heap.type_object(TypeMetadata {
        name: name.into(),
        module: module.into(),
        bases: vec![heap.builtin_type(BuiltinType::Object)?],
    })?;
    heap.cache_native_class(key, class)?;
    Ok((class, true))
}

impl Heap {
    /// Native implementation of the supported ModuleSpec state and properties.
    /// The loaded module and registry discovery use the same spec representation.
    pub fn module_spec_class(&self) -> RuntimeResult<ObjectHandle> {
        let (class, new) = native_class(self, "module-spec", "ModuleSpec", "_frozen_importlib")?;
        if !new {
            return Ok(class);
        }
        let (properties, _) = native_class(
            self,
            "module-spec-property",
            "NativeModuleSpecProperty",
            "pyrustc",
        )?;
        method(
            self,
            properties,
            "__get__",
            property_get,
            parameters(&["self", "instance", "owner"]),
        )?;
        method(
            self,
            properties,
            "__set__",
            property_set,
            parameters(&["self", "instance", "value"]),
        )?;
        for name in ["parent", "has_location", "cached", "_initializing"] {
            let property = self.instance(properties)?;
            self.set_attr(property, "field", Value::from(name))?;
            self.set_attr(class, name, Value::Object(property))?;
        }
        method(
            self,
            class,
            "__init__",
            spec_init,
            Signature {
                parameters: vec![
                    Parameter::required("self", ParameterKind::PositionalOnly),
                    Parameter::required("name", ParameterKind::PositionalOrKeyword),
                    Parameter::required("loader", ParameterKind::PositionalOrKeyword),
                    Parameter::defaulted("origin", ParameterKind::KeywordOnly, Value::None),
                    Parameter::defaulted("loader_state", ParameterKind::KeywordOnly, Value::None),
                    Parameter::defaulted("is_package", ParameterKind::KeywordOnly, Value::None),
                ],
                ..Default::default()
            },
        )?;
        Ok(class)
    }

    pub(crate) fn install_module_metadata(
        &mut self,
        module: ObjectHandle,
        spec: &ModuleSpec,
        provenance: &ModuleProvenance,
    ) -> RuntimeResult<()> {
        let loader = self.aot_module_loader(spec, provenance)?;
        let _loader_root = self.root(Value::Object(loader))?;
        self.set_attr(module, "__loader__", Value::Object(loader))?;
        if spec.name == "__main__" {
            return self.set_attr(module, "__spec__", Value::None);
        }
        let paths = self.get_attr(module, "__path__")?.unwrap_or(Value::None);
        let cell = self.module_initializing_cell(module)?;
        let object = self.aot_module_spec(spec, provenance, loader, paths, Some(cell))?;
        self.set_attr(module, "__spec__", Value::Object(object))
    }

    pub(crate) fn aot_discovery_spec(
        &self,
        spec: &ModuleSpec,
        provenance: &ModuleProvenance,
    ) -> RuntimeResult<Value> {
        let loader = self.aot_module_loader(spec, provenance)?;
        let _loader_root = self.root(Value::Object(loader))?;
        let paths = match &spec.search_paths {
            Some(paths) => Value::Object(self.list(paths.iter().cloned().map(Value::from).collect())?),
            None => Value::None,
        };
        let _paths_root = self.root(paths.clone())?;
        self.aot_module_spec(spec, provenance, loader, paths, None)
            .map(Value::Object)
    }

    fn aot_module_loader(
        &self,
        spec: &ModuleSpec,
        provenance: &ModuleProvenance,
    ) -> RuntimeResult<ObjectHandle> {
        let (loader_class, new) =
            native_class(self, "aot-module-loader", "NativeAotLoader", "pyrustc")?;
        if new {
            method(
                self,
                loader_class,
                "is_package",
                loader_is_package,
                parameters(&["self", "fullname"]),
            )?;
            method(
                self,
                loader_class,
                "get_filename",
                loader_filename,
                parameters(&["self", "fullname"]),
            )?;
            for name in ["get_code", "get_source"] {
                method(
                    self,
                    loader_class,
                    name,
                    loader_no_source_or_code,
                    parameters(&["self", "fullname"]),
                )?;
            }
        }
        let loader = self.instance(loader_class)?;
        let _loader_root = self.root(Value::Object(loader))?;
        self.set_attr(loader, "name", Value::from(spec.name.clone()))?;
        self.set_attr(
            loader,
            "path",
            spec.filename
                .clone()
                .map(Value::from)
                .unwrap_or(Value::None),
        )?;
        self.set_attr(
            loader,
            "_is_package",
            Value::Bool(spec.search_paths.is_some()),
        )?;
        self.set_attr(
            loader,
            "source_sha256",
            provenance
                .source_sha256
                .clone()
                .map(Value::from)
                .unwrap_or(Value::None),
        )?;
        self.set_attr(
            loader,
            "source_origin",
            provenance
                .source_origin
                .clone()
                .map(Value::from)
                .unwrap_or(Value::None),
        )?;
        Ok(loader)
    }

    fn aot_module_spec(
        &self,
        spec: &ModuleSpec,
        provenance: &ModuleProvenance,
        loader: ObjectHandle,
        search_locations: Value,
        initializing_cell: Option<ObjectHandle>,
    ) -> RuntimeResult<ObjectHandle> {
        let class = self.module_spec_class()?;
        let object = self.instance(class)?;
        let _spec_root = self.root(Value::Object(object))?;
        self.set_attr(object, "name", Value::from(spec.name.clone()))?;
        self.set_attr(object, "loader", Value::Object(loader))?;
        let origin = if let Some(path) = &spec.filename {
            Value::from(path.clone())
        } else if matches!(spec.name.as_str(), "builtins" | "sys" | "_abc" | "_typing" | "_contextvars" | "_thread" | "_sre" | "_weakref" | "itertools" | "time" | "_operator") {
            Value::from("built-in")
        } else if spec.search_paths.is_some() && spec.name != "importlib" {
            Value::None
        } else {
            Value::from("pyrustc-native")
        };
        self.set_attr(object, "origin", origin)?;
        self.set_attr(object, "loader_state", Value::None)?;
        self.set_attr(object, "submodule_search_locations", search_locations)?;
        self.set_attr(
            object,
            "_set_fileattr",
            Value::Bool(spec.filename.is_some()),
        )?;
        // There is no CPython .pyc cache for native AOT code.
        self.set_attr(object, "_cached", Value::None)?;
        if let Some(cell) = initializing_cell {
            self.set_attr(object, "_pyrustc_initializing_cell", Value::Object(cell))?;
        }
        if let Some(hash) = &provenance.source_sha256 {
            self.set_attr(object, "_pyrustc_source_sha256", Value::from(hash.clone()))?;
        }
        if let Some(origin) = &provenance.source_origin {
            self.set_attr(
                object,
                "_pyrustc_source_origin",
                Value::from(origin.clone()),
            )?;
        }
        Ok(object)
    }
}

fn spec_init(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let object = handle(&call, "self")?;
    for name in ["name", "loader", "origin", "loader_state"] {
        heap.set_attr(object, name, required(&call, name)?)?;
    }
    let package = required(&call, "is_package")?;
    let locations = if crate::truthy(heap, &package)? {
        Value::Object(heap.list(vec![])?)
    } else {
        Value::None
    };
    heap.set_attr(object, "submodule_search_locations", locations)?;
    heap.set_attr(object, "_set_fileattr", Value::Bool(false))?;
    heap.set_attr(object, "_cached", Value::None)?;
    Ok(Value::None)
}

fn property_get(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let property = handle(&call, "self")?;
    let instance = required(&call, "instance")?;
    if matches!(instance, Value::None) {
        return Ok(Value::Object(property));
    }
    let object = instance
        .object()
        .ok_or_else(|| RuntimeError::TypeError("expected ModuleSpec instance".into()))?;
    let Value::Unicode(field) = raw(heap, property, "field")? else {
        return Err(RuntimeError::TypeError(
            "invalid ModuleSpec property".into(),
        ));
    };
    match field.as_ref() {
        "parent" => {
            let Value::Unicode(name) = raw(heap, object, "name")? else {
                return Err(RuntimeError::Unsupported(
                    "custom ModuleSpec.name rpartition protocol is not implemented",
                ));
            };
            if !matches!(
                raw(heap, object, "submodule_search_locations")?,
                Value::None
            ) {
                return Ok(Value::Unicode(name));
            }
            Ok(Value::from(
                name.rsplit_once('.')
                    .map(|(parent, _)| parent)
                    .unwrap_or(""),
            ))
        }
        "has_location" => Ok(Value::Bool(crate::truthy(
            heap,
            &raw(heap, object, "_set_fileattr")?,
        )?)),
        "cached" => raw(heap, object, "_cached"),
        "_initializing" => {
            let cell = heap
                .get_attr(object, "_pyrustc_initializing_cell")?
                .and_then(|value| value.object())
                .ok_or_else(|| RuntimeError::AttributeMissing {
                    object,
                    name: "_initializing".into(),
                })?;
            heap.list_items(cell)?.first().cloned().ok_or_else(|| {
                RuntimeError::RuntimeError("invalid ModuleSpec initialization cell".into())
            })
        }
        _ => Err(RuntimeError::Unsupported("unknown ModuleSpec property")),
    }
}
fn property_set(heap: &mut Heap, _: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    let property = handle(&call, "self")?;
    let object = handle(&call, "instance")?;
    let value = required(&call, "value")?;
    let Value::Unicode(field) = raw(heap, property, "field")? else {
        return Err(RuntimeError::TypeError(
            "invalid ModuleSpec property".into(),
        ));
    };
    match field.as_ref() {
        "parent" => {
            let exception = heap.builtin_exception(
                BuiltinType::AttributeError,
                vec![Value::from(
                    "property 'parent' of 'ModuleSpec' object has no setter",
                )],
                None,
            )?;
            return Err(heap.raise(exception)?);
        }
        "has_location" => heap.set_attr(object, "_set_fileattr", value)?,
        "cached" => heap.set_attr(object, "_cached", value)?,
        "_initializing" => {
            if let Some(cell) = heap
                .get_attr(object, "_pyrustc_initializing_cell")?
                .and_then(|value| value.object())
            {
                heap.list_set(cell, 0, value)?;
            } else {
                let cell = heap.list(vec![value])?;
                heap.set_attr(object, "_pyrustc_initializing_cell", Value::Object(cell))?;
            }
        }
        _ => return Err(RuntimeError::Unsupported("unknown ModuleSpec property")),
    }
    Ok(Value::None)
}
fn loader_name(heap: &Heap, call: &BoundCall) -> RuntimeResult<ObjectHandle> {
    let object = handle(call, "self")?;
    if required(call, "fullname")? != raw(heap, object, "name")? {
        return Err(RuntimeError::ImportError(
            "native loader cannot handle a different module name".into(),
        ));
    }
    Ok(object)
}
fn loader_is_package(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let object = loader_name(heap, &call)?;
    raw(heap, object, "_is_package")
}
fn loader_filename(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    let object = loader_name(heap, &call)?;
    let filename = raw(heap, object, "path")?;
    if matches!(filename, Value::None) {
        return Err(RuntimeError::ImportError(
            "native module has no source filename".into(),
        ));
    }
    Ok(filename)
}
fn loader_no_source_or_code(
    heap: &mut Heap,
    _: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    loader_name(heap, &call)?;
    // InspectLoader uses None for native modules with no Python source or code.
    Ok(Value::None)
}
