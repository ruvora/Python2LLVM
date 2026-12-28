//! Native module initialization and owner-thread import cache.
//! Initializers are compiled Rust function pointers, never Python interpreters.
use crate::import_errors::ImportErrorMember;
use crate::{
    BoundCall, Heap, ModuleProvenance, NativeCode, ObjectHandle, RootGuard, RuntimeError,
    RuntimeResult, Value,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleSpec {
    pub name: String,
    pub filename: Option<String>,
    pub package: String,
    /// Some, including an empty list, identifies a package or namespace.
    pub search_paths: Option<Vec<String>>,
}
impl ModuleSpec {
    pub fn source(name: &str, filename: &str, package: &str) -> Self {
        Self {
            name: name.into(),
            filename: Some(filename.into()),
            package: package.into(),
            search_paths: None,
        }
    }
    pub fn namespace(name: &str, paths: Vec<String>) -> Self {
        Self {
            name: name.into(),
            filename: None,
            package: name.into(),
            search_paths: Some(paths),
        }
    }
    pub fn with_search_paths(mut self, paths: Vec<String>) -> Self {
        self.search_paths = Some(paths);
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModuleInitialization {
    Unmanaged,
    Initializing,
    Initialized,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportFailureKind {
    Missing,
    ImportError,
}

/// CPython 3.14.8's source-backed bootstrap aliases admitted by the AOT linker.
#[doc(hidden)]
pub struct ImportlibBootstrapAlias {
    pub alias: &'static str,
    pub canonical: &'static str,
    pub source_sha256: &'static str,
}

#[doc(hidden)]
pub const IMPORTLIB_INIT_SOURCE_SHA256: &str =
    "b9db2f9b696913507da9fd83ecfc1f73cf6215d4c5a5cf4b4848688a8c710dc0";

#[doc(hidden)]
pub const IMPORTLIB_BOOTSTRAP_ALIASES: &[ImportlibBootstrapAlias] = &[
    ImportlibBootstrapAlias {
        alias: "_frozen_importlib",
        canonical: "importlib._bootstrap",
        source_sha256: "aa63c5a5332ca24a56f088fec5f24fdd2c96bd6e27443ff352cd20b4a0e9294b",
    },
    ImportlibBootstrapAlias {
        alias: "_frozen_importlib_external",
        canonical: "importlib._bootstrap_external",
        source_sha256: "fb5253e5a363eeb91c584faa4278a15201ae601d80f9d9928102ff583f016700",
    },
];

/// AOT metadata extracted from an exact pinned AnyIO package initializer.
#[doc(hidden)]
pub struct AnyioLazyImportMap {
    pub module: &'static str,
    pub source_sha256: &'static str,
    pub exports: &'static [(&'static str, &'static str, &'static str)],
    pub deprecated: &'static [(&'static str, &'static str)],
    pub submodules: &'static [&'static str],
}

#[derive(Clone)]
pub(crate) enum RegisteredModule {
    Native {
        spec: ModuleSpec,
        code: NativeCode,
        provenance: ModuleProvenance,
    },
    Unavailable {
        name: String,
        kind: ImportFailureKind,
        message: String,
    },
}
impl RegisteredModule {
    pub(crate) fn name(&self) -> &str {
        match self {
            Self::Native { spec, .. } => &spec.name,
            Self::Unavailable { name, .. } => name,
        }
    }
    pub(crate) fn unavailable(&self) -> bool {
        matches!(self, Self::Unavailable { .. })
    }
}

#[derive(Clone, Copy)]
enum FromLookup {
    Attributes,
    Cached,
    LoadChild,
}

struct Initializing {
    heap: Heap,
    cache: ObjectHandle,
    module: ObjectHandle,
    key: Value,
    done: bool,
}
impl Drop for Initializing {
    fn drop(&mut self) {
        if !self.done {
            // Also runs during Rust panic unwind. No initializer is invoked
            // while the arena or registry is borrowed.
            let _ = self
                .heap
                .set_module_initialization(self.module, ModuleInitialization::Failed);
            let _ = self.heap.dict_remove(self.cache, &self.key);
        }
    }
}

impl Heap {
    fn pinned_importlib_source(
        &self,
        name: &str,
        hash: &str,
    ) -> RuntimeResult<Option<RegisteredModule>> {
        let definition = self.module_definition(name)?;
        if matches!(&definition, Some(RegisteredModule::Native { spec, provenance, .. })
            if spec.filename.is_some()
                && provenance.source_origin.as_deref() == Some("pinned-inventory")
                && provenance.source_sha256.as_deref() == Some(hash))
        {
            Ok(definition)
        } else {
            Ok(None)
        }
    }

    fn importlib_bootstrap_source(
        &self,
        alias: &ImportlibBootstrapAlias,
    ) -> RuntimeResult<Option<RegisteredModule>> {
        if self.pinned_importlib_source("importlib", IMPORTLIB_INIT_SOURCE_SHA256)?.is_none()
            || (alias.alias == "_frozen_importlib_external"
                && self.pinned_importlib_source(
                    IMPORTLIB_BOOTSTRAP_ALIASES[0].canonical,
                    IMPORTLIB_BOOTSTRAP_ALIASES[0].source_sha256,
                )?.is_none())
        {
            return Ok(None);
        }
        self.pinned_importlib_source(alias.canonical, alias.source_sha256)
    }

    fn finish_importlib_bootstrap(
        &mut self,
        module: ObjectHandle,
        core: Option<&RootGuard>,
    ) -> RuntimeResult<()> {
        if let Some(core) = core {
            let initialize = self.get_attribute(Value::Object(module), "_set_bootstrap_module")?;
            let mut arguments = crate::CallArgs::default();
            arguments.positional(core.get()?);
            self.call_value(initialize.get()?, arguments)?;
            self.set_attribute(core.get()?, "_bootstrap_external", Value::Object(module))?;
        } else {
            for name in ["sys", "_imp", "_thread", "_warnings", "_weakref"] {
                let dependency = self.import_module(name)?;
                self.set_attr(module, name, dependency.get()?)?;
            }
        }
        Ok(())
    }

    fn cache_importlib_bootstrap_alias(
        &self,
        cache: ObjectHandle,
        alias: &ImportlibBootstrapAlias,
        module: &Value,
    ) -> RuntimeResult<()> {
        if self.module_definition(alias.alias)?.is_some() {
            return Ok(());
        }
        let key = Value::from(alias.alias);
        if self.dict_get(cache, &key)?.is_none() {
            self.dict_set(cache, key, module.clone())?;
        }
        Ok(())
    }

    /// Used at AnyIO's pinned source-introspection site. Python-visible module
    /// attributes and loader metadata cannot substitute for native provenance.
    #[doc(hidden)]
    pub fn source_anyio_lazy_imports(
        &self,
        module: Value,
        maps: &[AnyioLazyImportMap],
    ) -> RuntimeResult<Option<Value>> {
        let Some(handle) = module.object() else { return Ok(None) };
        if self.kind(handle)? != crate::ObjectKind::Module {
            return Ok(None);
        }
        let Some(actual_spec) = self.module_spec(handle)? else { return Ok(None) };
        let Some(map) = maps.iter().find(|map| map.module == actual_spec.name.as_str()) else {
            return Ok(None);
        };
        let Some(RegisteredModule::Native { spec, provenance, .. }) = self.module_definition(map.module)? else {
            return Ok(None);
        };
        if spec != actual_spec
            || spec.search_paths.is_none()
            || provenance.source_origin.as_deref() != Some("pinned-inventory")
            || provenance.source_sha256.as_deref() != Some(map.source_sha256)
            || !matches!(self.module_initialization(handle)?, ModuleInitialization::Initializing | ModuleInitialization::Initialized)
            || self.dict_get(self.modules_dict()?, &Value::from(map.module))? != Some(module)
        {
            return Ok(None);
        }

        let exports = self.dict()?;
        let _exports = self.root(Value::Object(exports))?;
        for (export, target, attribute) in map.exports {
            let pair = Value::Object(self.tuple(vec![Value::from(*target), Value::from(*attribute)])?);
            let _pair = self.root(pair.clone())?;
            self.dict_set(exports, Value::from(*export), pair)?;
        }
        let deprecated = self.dict()?;
        let _deprecated = self.root(Value::Object(deprecated))?;
        for (alias, target) in map.deprecated {
            self.dict_set(deprecated, Value::from(*alias), Value::from(*target))?;
        }
        let submodules = self.list(map.submodules.iter().copied().map(Value::from).collect())?;
        let _submodules = self.root(Value::Object(submodules))?;
        Ok(Some(Value::Object(self.tuple(vec![
            Value::Object(exports),
            Value::Object(deprecated),
            Value::Object(submodules),
        ])?)))
    }

    pub(crate) fn resolve_module_definition(&self, name: &str) -> RuntimeResult<Option<RegisteredModule>> {
        if name == "builtins" {
            return Ok(Some(RegisteredModule::Native {
                spec: ModuleSpec {
                    name: name.into(),
                    filename: None,
                    package: String::new(),
                    search_paths: None,
                },
                code: builtins_initializer,
                provenance: ModuleProvenance::default(),
            }));
        }
        if name == "sys" {
            return Ok(Some(crate::stdlib::sys_definition()));
        }
        if let Some(definition) = self.module_definition(name)? {
            return Ok(Some(definition));
        }
        if let Some(alias) = IMPORTLIB_BOOTSTRAP_ALIASES.iter().find(|alias| alias.alias == name) {
            return self.importlib_bootstrap_source(alias);
        }
        let definition = match name {
            #[cfg(target_os = "linux")]
            crate::native_sysconfig::DATA_MODULE => crate::native_sysconfig::definition(),
            #[cfg(target_os = "linux")]
            "_posixsubprocess" => crate::native_posix_subprocess::definition(),
            #[cfg(target_os = "linux")]
            "_signal" => crate::native_signal::definition(),
            #[cfg(target_os = "linux")]
            "select" => crate::native_select::definition(),
            #[cfg(target_os = "linux")]
            "_socket" => crate::native_socket::definition(),
            "importlib" => crate::stdlib::importlib_definition(),
            "_typing" => crate::type_parameters::typing_core_definition(),
            "_abc" => crate::abc::abc_definition(),
            "atexit" => crate::native_atexit::definition(),
            "_contextvars" => crate::context_vars::contextvars_definition(),
            "_thread" => crate::thread_locks::thread_definition(),
            "time" => crate::native_time::time_definition(),
            "_sre" => crate::sre::sre_definition(),
            "_codecs" => crate::native_codecs::definition(),
            "array" => crate::native_array::definition(),
            "_ast" => crate::native_ast::definition(),
            "_imp" => crate::native_imp::definition(),
            "_warnings" => crate::native_warnings::definition(),
            "marshal" => crate::native_marshal::definition(),
            "_tokenize" => crate::native_tokenize::definition(),
            #[cfg(any(target_os = "linux", windows))]
            "_struct" => crate::native_struct::definition(),
            "binascii" => crate::native_binascii::definition(),
            "unicodedata" => crate::native_unicodedata::definition(),
            "_string" => crate::native_string::definition(),
            "_random" => crate::native_random::definition(),
            #[cfg(target_os = "linux")]
            "zlib" => crate::native_zlib::definition(),
            "_md5" => crate::native_hashlib::definition("_md5"),
            "_sha1" => crate::native_hashlib::definition("_sha1"),
            "_sha2" => crate::native_hashlib::definition("_sha2"),
            "_sha3" => crate::native_hashlib::definition("_sha3"),
            "_blake2" => crate::native_hashlib::definition("_blake2"),
            "_opcode" => crate::native_opcode::definition(),
            "_weakref" => crate::native_weakref::weakref_definition(),
            "_collections" => crate::native_deque::definition(),
            "_sqlite3" => crate::native_sqlite::definition(),
            "itertools" => crate::itertools::itertools_definition(),
            "_operator" => crate::native_operator::operator_definition(),
            "math" => crate::native_math::math_definition(),
            name if name == crate::native_os_backend() => crate::platform::platform_definition(),
            _ => return Ok(None),
        };
        Ok(Some(definition))
    }

    pub(crate) fn is_builtin_module(&self, name: &str) -> RuntimeResult<bool> {
        if name.contains('.') {
            return Ok(false);
        }
        Ok(matches!(
            self.resolve_module_definition(name)?,
            Some(RegisteredModule::Native { spec, .. })
                if spec.filename.is_none() && spec.search_paths.is_none()
        ))
    }

    /// Register immutable build-time metadata plus compiled native initializer.
    /// Registering does not create a module or execute its source initializer.
    pub fn register_module(&self, spec: ModuleSpec, code: NativeCode) -> RuntimeResult<()> {
        self.register_module_with_provenance(spec, code, ModuleProvenance::default())
    }
    pub fn register_module_with_provenance(
        &self,
        spec: ModuleSpec,
        code: NativeCode,
        provenance: ModuleProvenance,
    ) -> RuntimeResult<()> {
        if spec.name == "_collections" || matches!(spec.name.as_str(), "builtins" | "sys" | "_abc" | "_typing" | "_contextvars" | "_thread" | "_sre" | "_codecs" | "_ast" | "_imp" | "_warnings" | "_opcode" | "_weakref" | "itertools" | "time" | "_operator" | "marshal" | "_tokenize")
            || matches!(spec.name.as_str(), "binascii" | "_string")
            || (cfg!(target_os = "linux") && spec.name == "_signal")
            || (cfg!(any(target_os = "linux", windows)) && spec.name == "_struct")
        {
            return Err(RuntimeError::ValueError(format!(
                "{} is reserved for its native builtin provider",
                spec.name
            )));
        }
        if !valid_name(&spec.name) {
            return Err(RuntimeError::ValueError(
                "module name must be a nonempty dotted identifier".into(),
            ));
        }
        if provenance.source_sha256.as_ref().is_some_and(|hash| {
            hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        }) {
            return Err(RuntimeError::ValueError(
                "source SHA-256 must be exactly 64 hexadecimal digits".into(),
            ));
        }
        self.store_module_definition(RegisteredModule::Native {
            spec,
            code,
            provenance,
        })
    }
    /// A deferred import error is a provider-table entry, never an empty Module.
    /// Cache values and user __import__ hooks are consulted before this failure.
    pub fn register_import_failure(
        &self,
        name: &str,
        kind: ImportFailureKind,
        message: &str,
    ) -> RuntimeResult<()> {
        self.store_module_definition(RegisteredModule::Unavailable {
            name: name.into(),
            kind,
            message: message.into(),
        })
    }
    /// Missing providers are not children to initialize during from-list
    /// probing. A real child's dependency failure and a binary adapter boundary
    /// still propagate, while an absent attribute eventually raises ImportError.
    pub(crate) fn module_child_provider(&self, name: &str) -> RuntimeResult<bool> {
        Ok(!matches!(
            self.module_definition(name)?,
            None | Some(RegisteredModule::Unavailable {
                kind: ImportFailureKind::Missing,
                ..
            })
        ))
    }
    pub fn register_namespace(&self, spec: ModuleSpec) -> RuntimeResult<()> {
        if spec.filename.is_some() || spec.search_paths.is_none() {
            return Err(RuntimeError::ValueError(
                "namespace requires search paths and no source filename".into(),
            ));
        }
        self.register_module(spec, namespace_initializer)
    }
    /// The actual mutable import cache. This dictionary is traced by State, so
    /// callers can later expose exactly this object as sys.modules.
    pub fn modules_dict(&self) -> RuntimeResult<ObjectHandle> {
        if let Some(cache) = self.module_cache_handle()? {
            return Ok(cache);
        }
        let cache = self.dict()?;
        self.store_module_cache(cache)?;
        Ok(cache)
    }
    /// A real Module whose namespace is exactly the canonical builtin mapping.
    /// Cache mutation (including None) retains the ordinary import semantics.
    pub fn ensure_builtins_module(&mut self) -> RuntimeResult<RootGuard> {
        self.import_module("builtins")
    }
    /// Consume only a handled AttributeError, including explicitly raised
    /// subclasses from PEP 562. Other raised exceptions retain their identity.
    pub(crate) fn import_attribute_missing(&self, error: &RuntimeError) -> RuntimeResult<bool> {
        if self.error_matches(error, crate::BuiltinType::AttributeError)? {
            if let RuntimeError::Raised(exception) = error {
                self.clear_exception(*exception)?;
            }
            return Ok(true);
        }
        Ok(false)
    }
    pub fn import_module(&mut self, name: &str) -> RuntimeResult<RootGuard> {
        if name.is_empty() {
            return Err(RuntimeError::ValueError("Empty module name".into()));
        }
        let cache = self.modules_dict()?;
        let key = Value::from(name);
        if let Some(value) = self.dict_get(cache, &key)? {
            return cached(self, name, value);
        }
        if !valid_name(name) {
            return Err(module_not_found(
                self,
                name,
                format!("No module named '{name}'"),
            )?);
        }
        if let Some(alias) = IMPORTLIB_BOOTSTRAP_ALIASES.iter().find(|alias| alias.alias == name)
            && self.module_definition(name)?.is_none()
            && self.importlib_bootstrap_source(alias)?.is_some()
        {
            let canonical = self.import_module(alias.canonical)?;
            let value = canonical.get()?;
            if let Some(module) = value.object()
                && self.kind(module)? == crate::ObjectKind::Module
                && self.module_spec(module)?.is_some_and(|spec| spec.name == alias.canonical)
                && self.module_initialization(module)? == ModuleInitialization::Initialized
            {
                self.cache_importlib_bootstrap_alias(cache, alias, &value)?;
            }
            return match self.dict_get(cache, &key)? {
                Some(cached_value) => cached(self, name, cached_value),
                None => Ok(canonical),
            };
        }

        // Parent initialization may itself populate the child cache entry.
        let parent = if let Some((parent_name, child_name)) = name.rsplit_once('.') {
            let parent = self.import_module(parent_name)?;
            if let Some(value) = self.dict_get(cache, &key)? {
                return cached(self, name, value);
            }
            let parent_value = parent.get()?;
            if parent_value.object().is_none() {
                return Err(module_not_found(
                    self,
                    name,
                    format!("No module named '{name}'; '{parent_name}' is not a package"),
                )?);
            }
            match self.get_attribute(parent_value, "__path__") {
                Ok(_) => {}
                Err(error) if self.import_attribute_missing(&error)? => {
                    return Err(module_not_found(
                        self,
                        name,
                        format!("No module named '{name}'; '{parent_name}' is not a package"),
                    )?);
                }
                Err(error) => return Err(error),
            }
            Some((parent, child_name.to_owned()))
        } else {
            None
        };
        let Some(definition) = self.resolve_module_definition(name)? else {
            return Err(module_not_found(self, name, format!("No module named '{name}'"))?);
        };
        let (spec, code, provenance) = match definition {
            RegisteredModule::Native {
                spec,
                code,
                provenance,
            } => (spec, code, provenance),
            RegisteredModule::Unavailable {
                name,
                kind,
                message,
            } => {
                return Err(match kind {
                    ImportFailureKind::Missing => {
                        module_not_found(self, &name, format!("No module named '{name}'"))?
                    }
                    ImportFailureKind::ImportError => RuntimeError::ImportError(message),
                });
            }
        };
        let bootstrap_alias = IMPORTLIB_BOOTSTRAP_ALIASES.iter().find(|alias| alias.canonical == name);
        let bootstrap_alias = match bootstrap_alias {
            Some(alias) if self.importlib_bootstrap_source(alias)?.is_some() => Some(alias),
            _ => None,
        };
        let bootstrap_core = if bootstrap_alias.is_some_and(|alias| alias.alias == "_frozen_importlib_external") {
            Some(self.import_module(IMPORTLIB_BOOTSTRAP_ALIASES[0].canonical)?)
        } else {
            None
        };
        let module = self.module(name)?;
        let module_root = self.root(Value::Object(module))?;
        self.configure_module(module, spec.clone())?;
        self.set_attr(module, "__name__", Value::from(name))?;
        self.set_attr(
            module,
            "__package__",
            if name == "__main__" && spec.package.is_empty() {
                Value::None
            } else {
                Value::from(spec.package.clone())
            },
        )?;
        if name == "__main__" {
            self.set_attr(module, "__spec__", Value::None)?;
        }
        if let Some(filename) = &spec.filename {
            self.set_attr(module, "__file__", Value::from(filename.clone()))?;
        } else if spec.search_paths.is_some() {
            self.set_attr(module, "__file__", Value::None)?;
        }
        if let Some(paths) = &spec.search_paths {
            let paths = self.list(paths.iter().cloned().map(Value::from).collect())?;
            self.set_attr(module, "__path__", Value::Object(paths))?;
        }
        self.install_module_metadata(module, &spec, &provenance)?;
        self.dict_set(cache, key.clone(), Value::Object(module))?;
        let mut initializing = Initializing {
            heap: self.clone(),
            cache,
            module,
            key: key.clone(),
            done: false,
        };
        let frame = self.begin_frame_with_builtins(None)?;
        match code(self, Some(module), BoundCall::default()) {
            Ok(value) => self.validate(&value)?,
            Err(error) => return Err(self.propagate_frame_error(error)),
        }
        if bootstrap_alias.is_some() {
            self.finish_importlib_bootstrap(module, bootstrap_core.as_ref())?;
        }
        self.set_module_initialization(module, ModuleInitialization::Initialized)?;
        initializing.done = true;
        // Python initialization can replace or delete its own cache entry. A
        // successful replacement is the import result; deletion raises KeyError.
        let result = self
            .dict_get(cache, &key)?
            .ok_or_else(|| RuntimeError::KeyError(name.into()))?;
        let result = self.root(result)?;
        if let Some((parent, child)) = parent {
            self.set_attribute(parent.get()?, &child, result.get()?)?;
        }
        if let Some(alias) = bootstrap_alias
            && result.get()? == Value::Object(module)
        {
            self.cache_importlib_bootstrap_alias(cache, alias, &Value::Object(module))?;
        }
        drop(frame);
        drop(module_root);
        Ok(result)
    }
    /// __import__ without a from-list binds the first component of a dotted name.
    pub fn import_name(&mut self, name: &str) -> RuntimeResult<RootGuard> {
        let loaded = self.import_module(name)?;
        if let Some((first, _)) = name.split_once('.') {
            self.import_module(first)
        } else {
            Ok(loaded)
        }
    }
    /// A dotted aliased import traverses current parent attributes, which may
    /// differ from the separately cached child after user mutation.
    pub fn import_alias(&mut self, name: &str) -> RuntimeResult<RootGuard> {
        let mut loaded = self.import_name(name)?;
        for component in name.split('.').skip(1) {
            loaded = self.import_from_value(loaded.get()?, component)?;
        }
        Ok(loaded)
    }
    pub fn import_from(&mut self, module: &str, name: &str) -> RuntimeResult<RootGuard> {
        let base = self.import_module(module)?;
        self.import_from_value(base.get()?, name)
    }
    /// A binary/stub child boundary matters only if the base lacks the requested
    /// attribute. Keep the inventory's exact diagnostic without a fake module.
    pub fn import_from_unavailable(
        &mut self,
        module: Value,
        name: &str,
        boundary: &str,
    ) -> RuntimeResult<RootGuard> {
        self.from_lookup(module, name, Some(boundary), FromLookup::Attributes)
    }
    /// Consult attributes before trying a package child, retaining the original
    /// base object across multiple from-imports even if sys.modules is mutated.
    pub fn import_from_value(&mut self, module: Value, name: &str) -> RuntimeResult<RootGuard> {
        self.from_lookup(module, name, None, FromLookup::LoadChild)
    }
    /// AOT IMPORT_FROM binding: the import hook has already run. Consult only
    /// the returned object's attribute and existing child cache, never execute
    /// a new registered initializer. A cached None is a legitimate binding here.
    pub fn import_attribute(&mut self, module: Value, name: &str) -> RuntimeResult<RootGuard> {
        self.from_lookup(module, name, None, FromLookup::Cached)
    }
    pub fn import_attribute_unavailable(
        &mut self,
        module: Value,
        name: &str,
        boundary: &str,
    ) -> RuntimeResult<RootGuard> {
        self.from_lookup(module, name, Some(boundary), FromLookup::Cached)
    }
    fn import_optional_attribute(
        &mut self,
        module: Value,
        name: &str,
    ) -> RuntimeResult<Option<Value>> {
        if module.object().is_none() {
            return Ok(None);
        }
        match self.get_attribute(module, name) {
            Ok(value) => Ok(Some(value.get()?)),
            Err(error) if self.import_attribute_missing(&error)? => Ok(None),
            Err(error) => Err(error),
        }
    }
    fn from_lookup(
        &mut self,
        module: Value,
        name: &str,
        boundary: Option<&str>,
        mode: FromLookup,
    ) -> RuntimeResult<RootGuard> {
        let _base = self.root(module.clone())?;
        if let Some(value) = self.import_optional_attribute(module.clone(), name)? {
            return self.root(value);
        }
        let module_name = self
            .import_optional_attribute(module.clone(), "__name__")?
            .and_then(|value| match value {
                Value::Unicode(name) => Some(name.to_string()),
                _ => None,
            });
        if let Some(module_name) = &module_name {
            let child = format!("{module_name}.{name}");
            if !matches!(mode, FromLookup::Attributes) {
                let cached = self.dict_get(self.modules_dict()?, &Value::from(child.as_str()))?;
                if matches!(mode, FromLookup::LoadChild) {
                    let package = self
                        .import_optional_attribute(module.clone(), "__path__")?
                        .is_some();
                    if cached.is_some() || package && self.module_child_provider(&child)? {
                        return self.import_module(&child);
                    }
                } else if let Some(value) = cached {
                    return self.root(value);
                }
            }
        }
        Err(self.from_import_error(module, name, module_name, boundary)?)
    }
    fn from_import_error(
        &mut self,
        module: Value,
        name: &str,
        module_name: Option<String>,
        boundary: Option<&str>,
    ) -> RuntimeResult<RuntimeError> {
        let _module = self.root(module.clone())?;
        let spec = self.import_optional_attribute(module.clone(), "__spec__")?;
        let _spec = spec
            .as_ref()
            .map(|value| self.root(value.clone()))
            .transpose()?;
        let mut origin = None;
        let mut initializing = false;
        if let Some(spec) = spec {
            if let Some(location) = self.import_optional_attribute(spec.clone(), "has_location")? {
                let _location = self.root(location.clone())?;
                if crate::truthy(self, &location)? {
                    origin = self
                        .import_optional_attribute(spec.clone(), "origin")?
                        .and_then(|value| match value {
                            Value::Unicode(path) => Some(path.to_string()),
                            _ => None,
                        });
                }
            }
            // CPython's real-module filename fallback reads its dictionary;
            // it deliberately does not invoke a PEP 562 __getattr__('__file__').
            if origin.is_none() {
                if let Some(handle) = module
                    .object()
                    .filter(|handle| self.kind(*handle) == Ok(crate::ObjectKind::Module))
                {
                    origin = self
                        .get_attr(handle, "__file__")?
                        .and_then(|value| match value {
                            Value::Unicode(path) => Some(path.to_string()),
                            _ => None,
                        });
                }
            }
            if let Some(value) = self.import_optional_attribute(spec, "_initializing")? {
                let _value = self.root(value.clone())?;
                initializing = crate::truthy(self, &value)?;
            }
        }
        let message = if let Some(boundary) = boundary {
            boundary.to_owned()
        } else {
            let name = crate::ops::unicode_repr(name);
            let display =
                crate::ops::unicode_repr(module_name.as_deref().unwrap_or("<unknown module name>"));
            if initializing {
                let base = format!(
                    "cannot import name {name} from partially initialized module {display} (most likely due to a circular import)"
                );
                origin
                    .as_ref()
                    .map(|origin| format!("{base} ({origin})"))
                    .unwrap_or(base)
            } else {
                format!(
                    "cannot import name {name} from {display} ({})",
                    origin.as_deref().unwrap_or("unknown location")
                )
            }
        };
        let exception = self.builtin_exception(
            crate::BuiltinType::ImportError,
            vec![Value::from(message)],
            None,
        )?;
        self.store_import_error_member(
            exception,
            ImportErrorMember::Name,
            module_name.map(Value::from).unwrap_or(Value::None),
        )?;
        self.store_import_error_member(
            exception,
            ImportErrorMember::Path,
            origin.map(Value::from).unwrap_or(Value::None),
        )?;
        self.store_import_error_member(exception, ImportErrorMember::NameFrom, Value::from(name))?;
        self.raise(exception)
    }
    pub fn import_star(&mut self, module: &str, globals: ObjectHandle) -> RuntimeResult<()> {
        let module = self.import_module(module)?;
        self.import_star_value(module.get()?, globals)
    }
    /// Apply each binding immediately, so a later bad __all__ item leaves the
    /// preceding successful bindings exactly as an ordinary star import does.
    pub fn import_star_value(&mut self, module: Value, globals: ObjectHandle) -> RuntimeResult<()> {
        self.import_star_into(module, globals, true)
    }
    /// AOT IMPORT_STAR copies attributes after the hook/from-list processing.
    /// Missing __all__ members raise AttributeError, without loading or binding
    /// a cache-only child. Prior bindings remain if a later member fails.
    pub fn import_star_attributes(
        &mut self,
        module: Value,
        globals: ObjectHandle,
    ) -> RuntimeResult<()> {
        self.import_star_into(module, globals, false)
    }
    fn import_star_into(
        &mut self,
        module: Value,
        globals: ObjectHandle,
        load_children: bool,
    ) -> RuntimeResult<()> {
        let _roots = [
            self.root(module.clone())?,
            self.root(Value::Object(globals))?,
        ];
        if !matches!(
            self.kind(globals)?,
            crate::ObjectKind::Module | crate::ObjectKind::Dict
        ) {
            return Err(RuntimeError::TypeError(
                "import globals must be a module or dictionary".into(),
            ));
        }
        let (iterator, names) = match self.get_attribute(module.clone(), "__all__") {
            Ok(all) => (Some(crate::get_iterator(self, all.get()?)?), Vec::new()),
            Err(error) if self.import_attribute_missing(&error)? => {
                let handle = module.object().ok_or_else(|| {
                    RuntimeError::TypeError("star import requires a module".into())
                })?;
                let names = self
                    .module_namespace_items(handle)?
                    .into_iter()
                    .filter(
                        |(name, _)| !matches!(name, Value::Unicode(name) if name.starts_with('_')),
                    )
                    .map(|(name, _)| name)
                    .collect();
                (None, names)
            }
            Err(error) => return Err(error),
        };
        let mut names = names.into_iter();
        loop {
            let next = if let Some(iterator) = &iterator {
                crate::iterator_next(self, &iterator.get()?)?
                    .map(|root| root.get())
                    .transpose()?
            } else {
                names.next()
            };
            let Some(name) = next else {
                break;
            };
            let Value::Unicode(name) = name else {
                return Err(RuntimeError::TypeError(
                    "Item in module __all__ must be str".into(),
                ));
            };
            let value = if iterator.is_some() && load_children {
                self.import_from_value(module.clone(), &name)?
            } else {
                self.get_attribute(module.clone(), &name)?
            };
            if self.kind(globals)? == crate::ObjectKind::Dict {
                self.dict_set(globals, Value::from(name.as_ref()), value.get()?)?;
            } else {
                self.set_attr(globals, name.as_ref(), value.get()?)?;
            }
        }
        Ok(())
    }
}

fn cached(heap: &Heap, name: &str, value: Value) -> RuntimeResult<RootGuard> {
    if value == Value::None {
        return Err(module_not_found(
            heap,
            name,
            format!("import of {name} halted; None in sys.modules"),
        )?);
    }
    heap.root(value)
}
fn module_not_found(heap: &Heap, name: &str, message: String) -> RuntimeResult<RuntimeError> {
    let exception = heap.builtin_exception(
        crate::BuiltinType::ModuleNotFoundError,
        vec![Value::from(message)],
        None,
    )?;
    heap.store_import_error_member(exception, ImportErrorMember::Name, Value::from(name))?;
    heap.raise(exception)
}
fn valid_name(name: &str) -> bool {
    // The generated platform data name includes the exact Rust target triple.
    #[cfg(target_os = "linux")]
    if name == crate::native_sysconfig::DATA_MODULE {
        return true;
    }
    name.split('.').all(|part| {
        !part.is_empty()
            && part.chars().all(|ch| {
                if ch.is_ascii() {
                    ch == '_' || ch.is_ascii_alphanumeric()
                } else {
                    !ch.is_control()
                        && !ch.is_whitespace()
                        && !matches!(ch, '\u{2028}' | '\u{2029}')
                }
            })
    })
}
fn namespace_initializer(
    _: &mut Heap,
    _: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::None)
}

fn builtins_initializer(
    heap: &mut Heap,
    module: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    let dictionary = heap.builtins()?;
    heap.bind_module_namespace(
        module.ok_or_else(|| {
            RuntimeError::TypeError("native builtin initializer requires its module".into())
        })?,
        dictionary,
    )?;
    Ok(Value::None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_lazy_import_maps_require_the_actual_cached_module() {
        const SHA256: &str = "39fae86118c8530fc9163d19c21d4901a6a331083856ab6802dd17a0e1c34701";
        let mut heap = Heap::new();
        let map = AnyioLazyImportMap {
            module: "anyio",
            source_sha256: SHA256,
            exports: &[("exported", ".target", "original")],
            deprecated: &[("old", "anyio.exported")],
            submodules: &["first", "second"],
        };
        let maps = &[map];
        let spec = ModuleSpec::source("anyio", "/hidden/anyio/__init__.py", "anyio")
            .with_search_paths(vec!["/hidden/anyio".into()]);
        heap.register_module_with_provenance(
            spec, namespace_initializer, ModuleProvenance::source(SHA256, "pinned-inventory"),
        ).unwrap();
        let actual = heap.import_module("anyio").unwrap();
        let result = heap.source_anyio_lazy_imports(actual.get().unwrap(), maps)
            .unwrap().unwrap();
        let _result = heap.root(result.clone()).unwrap();
        let items = heap.tuple_items(result.object().unwrap()).unwrap();
        let exports = items[0].object().unwrap();
        let aliases = items[1].object().unwrap();
        let submodules = items[2].object().unwrap();
        let target = heap.dict_get(exports, &Value::from("exported")).unwrap().unwrap();
        assert_eq!(heap.tuple_items(target.object().unwrap()).unwrap(), vec![
            Value::from(".target"), Value::from("original"),
        ]);
        assert_eq!(heap.dict_get(aliases, &Value::from("old")).unwrap(), Some(Value::from("anyio.exported")));
        assert_eq!(heap.list_items(submodules).unwrap(), vec![Value::from("first"), Value::from("second")]);
        assert_ne!(heap.source_anyio_lazy_imports(actual.get().unwrap(), maps).unwrap(), Some(result));

        let replacement = Value::Object(heap.module("anyio").unwrap());
        let _replacement = heap.root(replacement.clone()).unwrap();
        let modules = heap.modules_dict().unwrap();
        heap.dict_set(modules, Value::from("anyio"), replacement.clone()).unwrap();
        assert_eq!(heap.source_anyio_lazy_imports(replacement, maps).unwrap(), None);
        assert_eq!(heap.source_anyio_lazy_imports(actual.get().unwrap(), maps).unwrap(), None);
    }
}
