//! Build-time source graph for native compatibility compilation.
//!
//! Sources stay separate and keep their Python names and ASTs. This graph is
//! not an initialization order: runtime import must insert a module before its
//! initializer, reuse partial modules in cycles, and initialize each cache key
//! once. No Python code or extension module executes while building this graph.
#[path = "compat_stdlib.rs"]
mod stdlib_supplement;
use crate::{
    frontend::Diagnostic,
    package_sources::{
        InventoryResolveError, ModuleSource, ResolveError, SourceInventory, SourceKind,
        SourceResolver, sha256,
    },
};
use rustpython_parser::ast::{self, Ranged};
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    path::{Path, PathBuf},
};

pub type ModuleId = usize;
pub use pyrustc_web_compat_runtime::ImportFailureKind;
use pyrustc_web_compat_runtime::{
    IMPORTLIB_BOOTSTRAP_ALIASES, IMPORTLIB_INIT_SOURCE_SHA256, ImportlibBootstrapAlias,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingImportFailure {
    /// None when a relative request's package is determined only at runtime.
    pub name: Option<String>,
    pub kind: ImportFailureKind,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceOrigin {
    Project,
    PinnedInventory,
    Native,
}

/// Only adapters with an actual native initializer belong here. This is not a
/// placeholder for unavailable standard-library or framework modules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeProvider {
    Abc,
    Atexit,
    ContextVars,
    Thread,
    Operator,
    Time,
    Sre,
    Codecs,
    Array,
    Ast,
    Imp,
    Warnings,
    Marshal,
    Tokenize,
    Struct,
    Binascii,
    Unicodedata,
    StringFormat,
    Random,
    Zlib,
    Md5,
    Sha1,
    Sha2,
    Sha3,
    Blake2,
    Opcode,
    PosixSubprocess,
    Signal,
    Select,
    Socket,
    PydanticCore,
    Sqlite,
    Weakref,
    Collections,
    Itertools,
    Math,
    TypingCore,
    Platform,
    Errno,
    Io,
    Builtins,
    Sys,
    Importlib,
    Future,
    Annotationlib,
    Types,
    CompatWeb,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopeKind {
    Function,
    Class,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportScope {
    /// Original lexical scopes, outermost first. Offsets distinguish redefinitions.
    pub scopes: Vec<(ScopeKind, String, u32)>,
    /// Execution is controlled by a surrounding source construct. This is
    /// metadata, never permission to discard imports or preinitialize modules.
    pub conditional: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportAlias {
    pub name: String,
    pub asname: Option<String>,
    pub binding: String,
    pub target: Option<ModuleId>,
    /// Static target in an unmodified package. Runtime dotted aliased imports
    /// must traverse parent attributes, which user code may replace separately
    /// from the child import cache.
    pub bound_module: Option<ModuleId>,
    pub unavailable: Option<PendingImportFailure>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChildCandidate {
    /// Runtime must first consult the base module's attribute dictionary.
    Module(ModuleId),
    Missing,
    /// A potential child is not assumed to be needed when the attribute exists.
    /// Code generation must retain this boundary, never fabricate a module.
    Unavailable(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FromAlias {
    pub name: String,
    pub asname: Option<String>,
    pub binding: String,
    pub child: ChildCandidate,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportKind {
    Import(Vec<ImportAlias>),
    From {
        base: Option<ModuleId>,
        unavailable: Option<PendingImportFailure>,
        original_module: Option<String>,
        level: usize,
        names: Vec<FromAlias>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportSite {
    pub start: u32,
    pub end: u32,
    pub scope: ImportScope,
    pub kind: ImportKind,
    pub pending: Vec<PendingImportFailure>,
}

#[derive(Debug)]
pub struct SourceModule {
    pub id: ModuleId,
    /// Runtime cache key and __name__. Entry-file execution uses __main__.
    pub name: String,
    pub package: String,
    pub parent: Option<ModuleId>,
    pub kind: SourceKind,
    pub path: PathBuf,
    pub root: PathBuf,
    pub origin: SourceOrigin,
    pub native_provider: Option<NativeProvider>,
    /// Empty when no source snapshot was used by a native provider. A selected
    /// stdlib adapter retains its verified source hash as additional provenance;
    /// the implementation itself is still identified by the native runtime ABI.
    pub source_sha256: String,
    pub source: String,
    pub body: ast::Suite,
    pub templates: std::sync::Arc<crate::compat_parser::TemplatePlans>,
    pub search_paths: Vec<PathBuf>,
    pub imports: Vec<ImportSite>,
}

#[derive(Debug)]
pub struct ModuleGraph {
    pub entry: ModuleId,
    pub project_root: PathBuf,
    pub modules: Vec<SourceModule>,
    pub by_name: BTreeMap<String, ModuleId>,
    /// Provider errors are not SourceModule nodes and allocate no ghost modules.
    pub pending_imports: BTreeMap<String, PendingImportFailure>,
}
impl ModuleGraph {
    pub fn module(&self, name: &str) -> Option<&SourceModule> {
        self.by_name.get(name).map(|id| &self.modules[*id])
    }
}

/// Resource bound for a closed AOT source graph, independent of import depth.
/// The iterative work queue can otherwise follow internal directory symlinks
/// under ever longer canonical Python names without exhausting the Rust stack.
#[derive(Clone, Copy, Debug)]
pub struct GraphLimits {
    pub max_modules: usize,
}
impl Default for GraphLimits {
    fn default() -> Self {
        Self {
            max_modules: 16_384,
        }
    }
}

pub fn load_project(
    entry: &Path,
    inventory: Option<&SourceInventory>,
) -> Result<ModuleGraph, Vec<Diagnostic>> {
    load_project_with_limits(entry, inventory, GraphLimits::default())
}

pub fn load_project_with_limits(
    entry: &Path,
    inventory: Option<&SourceInventory>,
    limits: GraphLimits,
) -> Result<ModuleGraph, Vec<Diagnostic>> {
    load_project_with_modules(entry, inventory, limits, &[])
}

/// Include modules selected by deployment configuration in the closed graph.
/// Registration leaves initialization lazy, as with modules found in imports.
pub fn load_project_with_modules(
    entry: &Path,
    inventory: Option<&SourceInventory>,
    limits: GraphLimits,
    modules: &[String],
) -> Result<ModuleGraph, Vec<Diagnostic>> {
    let entry = fs::canonicalize(entry)
        .map_err(|error| vec![at(entry, "", 0, format!("cannot open entry file: {error}"))])?;
    if entry.extension().and_then(|value| value.to_str()) != Some("py") {
        return Err(vec![at(
            &entry,
            "",
            0,
            "entry point must be a .py implementation file".into(),
        )]);
    }
    let root = entry
        .parent()
        .expect("canonical entry has a parent")
        .to_path_buf();
    let source = fs::read_to_string(&entry).map_err(|error| {
        vec![at(
            &entry,
            "",
            0,
            format!("cannot read entry file: {error}"),
        )]
    })?;
    load_entry(entry, root, source, inventory, limits, modules)
}

/// Enter a callable through its imported module so relative imports retain
/// the package context of the module, independent of the executable's entry.
pub fn load_console_project(
    root: &Path,
    module: &str,
    callable: &str,
    inventory: Option<&SourceInventory>,
    modules: &[String],
) -> Result<ModuleGraph, Vec<Diagnostic>> {
    if !crate::package_sources::valid_name(module)
        || !crate::package_sources::valid_name(callable)
        || callable.contains('.')
    {
        return Err(vec![at(root, "", 0, "expected a console module and callable name".into())]);
    }
    let root = fs::canonicalize(root)
        .map_err(|error| vec![at(root, "", 0, format!("cannot open console source root: {error}"))])?;
    let entry = root.join("<pyrustc-console>");
    let source = format!(
        "from {module} import {callable} as _pyrustc_console_call\nraise SystemExit(_pyrustc_console_call())\n"
    );
    let included = [vec![module.to_owned()], modules.to_vec()].concat();
    let graph = load_entry(entry, root, source, inventory, GraphLimits::default(), &included)?;
    let selected = graph.module(module).expect("included console module");
    if !selected.body.iter().any(|statement| {
        matches!(statement, ast::Stmt::FunctionDef(function) if function.name.as_str() == callable)
    }) {
        return Err(vec![at(
            &selected.path,
            &selected.source,
            0,
            format!("console entry must name a module-level function: {callable}"),
        )]);
    }
    Ok(graph)
}

fn load_entry(
    entry: PathBuf,
    root: PathBuf,
    source: String,
    inventory: Option<&SourceInventory>,
    limits: GraphLimits,
    modules: &[String],
) -> Result<ModuleGraph, Vec<Diagnostic>> {
    let resolver = SourceResolver::new([root.clone()])
        .map_err(|error| vec![at(&entry, "", 0, error.to_string())])?;
    let mut builder = Builder {
        inventory,
        resolver,
        limits,
        graph: ModuleGraph {
            entry: 0,
            project_root: root.clone(),
            modules: Vec::new(),
            by_name: BTreeMap::new(),
            pending_imports: BTreeMap::new(),
        },
        queue: VecDeque::new(),
        errors: Vec::new(),
    };
    let entry_id = builder
        .add(
            "__main__",
            ModuleSource {
                name: "__main__".into(),
                path: entry.clone(),
                root,
                kind: SourceKind::Module,
                namespace_portions: Vec::new(),
            },
            source,
            SourceOrigin::Project,
            None,
        )
        .map_err(|error| vec![error.diagnostic(&entry, "", 0)])?;
    builder.graph.entry = entry_id;
    for name in modules {
        if !crate::package_sources::valid_name(name) || name == "__main__" {
            return Err(vec![at(&entry, "", 0, format!("invalid --include-module name {name:?}"))]);
        }
        builder
            .ensure_chain(name)
            .map_err(|error| vec![error.diagnostic(&entry, "", 0)])?;
    }
    while let Some(id) = builder.queue.pop_front() {
        let requests = collect_imports(&builder.graph.modules[id].body);
        for (statement, scope) in requests {
            let start = u32::from(statement.start());
            let end = u32::from(statement.end());
            // CPython's generic-class intrinsic imports typing lazily. This
            // only registers its real source graph; it does not invent a
            // Python ImportSite or execute the dependency during compilation.
            if matches!(statement, RawImport::GenericClass(_)) {
                if let Err(error) = builder.ensure_chain("typing") {
                    if error.deferable() {
                        builder.defer(id, start, Some("typing"), error);
                    } else {
                        builder.error(id, start, error);
                    }
                }
                continue;
            }
            let kind = match statement {
                RawImport::Import(node) => builder.import(id, &node),
                RawImport::From(node) => builder.import_from(id, &node),
                RawImport::GenericClass(_) => unreachable!(),
            };
            match kind {
                Ok(kind) => {
                    let pending = match &kind {
                        ImportKind::Import(aliases) => aliases
                            .iter()
                            .filter_map(|alias| alias.unavailable.clone())
                            .collect(),
                        ImportKind::From { unavailable, .. } => {
                            unavailable.clone().into_iter().collect()
                        }
                    };
                    builder.graph.modules[id].imports.push(ImportSite {
                        start,
                        end,
                        scope,
                        kind,
                        pending,
                    })
                }
                Err(error) => builder.error(id, start, error),
            }
        }
    }
    if builder.errors.is_empty() {
        Ok(builder.graph)
    } else {
        Err(builder.errors)
    }
}

struct Builder<'a> {
    inventory: Option<&'a SourceInventory>,
    resolver: SourceResolver,
    limits: GraphLimits,
    graph: ModuleGraph,
    queue: VecDeque<ModuleId>,
    errors: Vec<Diagnostic>,
}

enum BuildError {
    AtImport(String),
    AtSource(Diagnostic),
    Resolution {
        name: String,
        error: InventoryResolveError,
    },
    Limit(String),
}
impl From<String> for BuildError {
    fn from(message: String) -> Self {
        Self::AtImport(message)
    }
}
impl From<&str> for BuildError {
    fn from(message: &str) -> Self {
        Self::AtImport(message.into())
    }
}
impl BuildError {
    fn diagnostic(self, path: &Path, source: &str, offset: u32) -> Diagnostic {
        match self {
            Self::AtImport(message) => at(path, source, offset, message),
            Self::AtSource(diagnostic) => diagnostic,
            Self::Resolution { error, .. } => at(path, source, offset, error.to_string()),
            Self::Limit(message) => at(path, source, offset, message),
        }
    }
    fn deferable(&self) -> bool {
        matches!(self, Self::AtImport(_) | Self::Resolution { .. })
    }
}
impl Builder<'_> {
    fn error(&mut self, id: ModuleId, offset: u32, error: BuildError) {
        let module = &self.graph.modules[id];
        self.errors
            .push(error.diagnostic(&module.path, &module.source, offset));
    }
    fn defer(
        &mut self,
        id: ModuleId,
        offset: u32,
        requested: Option<&str>,
        error: BuildError,
    ) -> PendingImportFailure {
        let (name, kind) = match &error {
            BuildError::Resolution {
                name,
                error: InventoryResolveError::Source(ResolveError::Missing { .. }),
            } => (Some(name.clone()), ImportFailureKind::Missing),
            BuildError::Resolution { name, .. } => {
                (Some(name.clone()), ImportFailureKind::ImportError)
            }
            _ => (requested.map(str::to_owned), ImportFailureKind::ImportError),
        };
        let module = &self.graph.modules[id];
        let diagnostic = error
            .diagnostic(&module.path, &module.source, offset)
            .to_string();
        let message = if kind == ImportFailureKind::Missing {
            format!(
                "No module named '{}'; {diagnostic}",
                name.as_deref().unwrap_or("")
            )
        } else {
            diagnostic
        };
        let failure = PendingImportFailure {
            name,
            kind,
            message,
        };
        if let Some(name) = &failure.name {
            self.graph
                .pending_imports
                .entry(name.clone())
                .or_insert_with(|| failure.clone());
        }
        failure
    }

    fn resolve(&self, name: &str) -> Result<ModuleSource, InventoryResolveError> {
        match self.inventory {
            Some(inventory) => {
                inventory.resolve_with_preceding_roots(name, [self.graph.project_root.clone()])
            }
            None => self
                .resolver
                .resolve(name)
                .map_err(InventoryResolveError::Source),
        }
    }

    fn read(
        &self,
        name: &str,
        selected: ModuleSource,
    ) -> Result<(ModuleSource, String, SourceOrigin), String> {
        if selected.root == self.graph.project_root {
            let source = if selected.kind == SourceKind::Namespace {
                String::new()
            } else {
                fs::read_to_string(&selected.path).map_err(|error| error.to_string())?
            };
            return Ok((selected, source, SourceOrigin::Project));
        }
        let inventory = self
            .inventory
            .ok_or("external module requires a source inventory")?;
        let (actual, source) = inventory.read_module(name)?;
        if actual.path != selected.path
            || actual.root != selected.root
            || actual.kind != selected.kind
        {
            return Err(format!(
                "module '{name}' changed provider during source resolution"
            ));
        }
        Ok((selected, source, SourceOrigin::PinnedInventory))
    }

    fn add(
        &mut self,
        name: &str,
        selected: ModuleSource,
        source: String,
        origin: SourceOrigin,
        parent: Option<ModuleId>,
    ) -> Result<ModuleId, BuildError> {
        if self.graph.modules.len() >= self.limits.max_modules {
            return Err(BuildError::Limit(format!(
                "compat source graph module limit ({}) exceeded while importing '{name}'",
                self.limits.max_modules
            )));
        }
        let parsed = crate::compat_parser::parse_suite(&source, &selected.path.to_string_lossy())
            .map_err(|error| {
            BuildError::AtSource(at(
                &selected.path,
                &source,
                error.offset.into(),
                format!("SyntaxError: {error}"),
            ))
        })?;
        let body = parsed.body;
        let templates = parsed.templates;
        let package = if selected.kind == SourceKind::Module {
            name.rsplit_once('.')
                .map(|(parent, _)| parent)
                .unwrap_or("")
        } else {
            name
        }
        .to_owned();
        let search_paths = match selected.kind {
            SourceKind::Module => Vec::new(),
            SourceKind::Package => vec![
                selected
                    .path
                    .parent()
                    .expect("initializer has parent")
                    .to_path_buf(),
            ],
            SourceKind::Namespace => selected
                .namespace_portions
                .iter()
                .map(|part| part.path.clone())
                .collect(),
        };
        let id = self.graph.modules.len();
        self.graph.by_name.insert(name.into(), id);
        self.graph.modules.push(SourceModule {
            id,
            name: name.into(),
            package,
            parent,
            kind: selected.kind,
            path: selected.path,
            root: selected.root,
            origin,
            native_provider: None,
            source_sha256: sha256(source.as_bytes()),
            source,
            body,
            templates,
            search_paths,
            imports: Vec::new(),
        });
        self.queue.push_back(id);
        Ok(id)
    }

    fn ensure_chain(&mut self, name: &str) -> Result<Vec<ModuleId>, BuildError> {
        let mut prefix = String::new();
        let mut chain: Vec<ModuleId> = Vec::new();
        for component in name.split('.') {
            if let Some(parent) = chain.last().copied() {
                if self.graph.modules[parent].kind == SourceKind::Module {
                    return Err(format!(
                        "module '{}' is not a package; cannot import '{name}'",
                        self.graph.modules[parent].name
                    )
                    .into());
                }
                if self.graph.modules[parent].native_provider == Some(NativeProvider::Importlib)
                    && self.graph.modules[parent].search_paths.is_empty()
                {
                    return Err(format!("native importlib child module '{name}' requires an adapter or pinned stdlib source; it is not implemented").into());
                }
            }
            if !prefix.is_empty() {
                prefix.push('.');
            }
            prefix.push_str(component);
            if !self.graph.by_name.contains_key(&prefix)
                && let Some(alias) = IMPORTLIB_BOOTSTRAP_ALIASES.iter().find(|alias| alias.alias == prefix)
            {
                self.link_importlib_bootstrap_alias(alias)?;
            }
            let id = match self.graph.by_name.get(&prefix) {
                Some(id) => *id,
                None if prefix == "builtins" => self.add_native(NativeProvider::Builtins)?,
                None if prefix == "sys" => self.add_native(NativeProvider::Sys)?,
                None if prefix == "_abc" => self.add_native(NativeProvider::Abc)?,
                None if prefix == "atexit" => self.add_native(NativeProvider::Atexit)?,
                None if prefix == "_contextvars" => self.add_native(NativeProvider::ContextVars)?,
                None if prefix == "_thread" => self.add_native(NativeProvider::Thread)?,
                None if prefix == "_operator" => self.add_native(NativeProvider::Operator)?,
                None if prefix == "time" => self.add_native(NativeProvider::Time)?,
                None if prefix == "_sre" => self.add_native(NativeProvider::Sre)?,
                None if prefix == "_codecs" => self.add_codecs()?,
                None if prefix == "array" => self.add_extension_adapter(&prefix, NativeProvider::Array)?,
                None if prefix == "_ast" => self.add_native(NativeProvider::Ast)?,
                None if prefix == "_imp" => self.add_native(NativeProvider::Imp)?,
                None if prefix == "_warnings" => self.add_warnings()?,
                None if prefix == "marshal" => self.add_native(NativeProvider::Marshal)?,
                None if prefix == "_tokenize" => self.add_native(NativeProvider::Tokenize)?,
                None if cfg!(any(target_os = "linux", windows)) && prefix == "_struct" => {
                    self.add_native(NativeProvider::Struct)?
                }
                None if prefix == "binascii" => self.add_native(NativeProvider::Binascii)?,
                None if prefix == "unicodedata" => {
                    self.add_extension_adapter(&prefix, NativeProvider::Unicodedata)?
                }
                None if prefix == "_string" => self.add_native(NativeProvider::StringFormat)?,
                None if prefix == "_random" => self.add_extension_adapter(&prefix, NativeProvider::Random)?,
                None if cfg!(target_os = "linux") && prefix == "zlib" => {
                    self.add_extension_adapter(&prefix, NativeProvider::Zlib)?
                }
                None if prefix == "_md5" => self.add_extension_adapter(&prefix, NativeProvider::Md5)?,
                None if prefix == "_sha1" => self.add_extension_adapter(&prefix, NativeProvider::Sha1)?,
                None if prefix == "_sha2" => self.add_extension_adapter(&prefix, NativeProvider::Sha2)?,
                None if prefix == "_sha3" => self.add_extension_adapter(&prefix, NativeProvider::Sha3)?,
                None if prefix == "_blake2" => self.add_extension_adapter(&prefix, NativeProvider::Blake2)?,
                None if prefix == "_opcode" => self.add_native(NativeProvider::Opcode)?,
                None if cfg!(target_os = "linux") && prefix == "_posixsubprocess" => {
                    self.add_extension_adapter(&prefix, NativeProvider::PosixSubprocess)?
                }
                None if cfg!(target_os = "linux") && prefix == "_signal" => {
                    self.add_native(NativeProvider::Signal)?
                }
                None if cfg!(target_os = "linux") && prefix == "select" => {
                    self.add_extension_adapter(&prefix, NativeProvider::Select)?
                }
                None if cfg!(target_os = "linux") && prefix == "_socket" => {
                    self.add_extension_adapter(&prefix, NativeProvider::Socket)?
                }
                None if prefix == "pydantic_core._pydantic_core"
                    && self.has_pinned_pydantic_core(chain.last().copied()) =>
                {
                    // The extension's TzInfo derives from the original
                    // datetime.tzinfo, so that source must also be linked.
                    self.ensure_chain("datetime")?;
                    self.add_native(NativeProvider::PydanticCore)?
                }
                None if prefix == "_sqlite3" => match self.resolver.resolve(&prefix) {
                    Ok(selected) if selected.kind != SourceKind::Namespace => {
                        let (selected, source, origin) = self.read(&prefix, selected)?;
                        self.add(&prefix, selected, source, origin, None)?
                    }
                    Ok(_) | Err(ResolveError::Missing { .. } | ResolveError::StubOnly { .. }) => {
                        self.add_native(NativeProvider::Sqlite)?
                    }
                    Err(error) => {
                        return Err(BuildError::Resolution {
                            name: prefix,
                            error: error.into(),
                        });
                    }
                },
                None if prefix == "_weakref" => self.add_native(NativeProvider::Weakref)?,
                None if prefix == "_collections" => self.add_native(NativeProvider::Collections)?,
                None if prefix == "itertools" => self.add_native(NativeProvider::Itertools)?,
                None if prefix == "math" => self.add_stdlib_adapter("math", NativeProvider::Math)?,
                None if prefix == "_typing" => self.add_native(NativeProvider::TypingCore)?,
                None if prefix == pyrustc_web_compat_runtime::native_os_backend() => {
                    self.add_stdlib_adapter(&prefix, NativeProvider::Platform)?
                }
                None if prefix == "errno" => self.add_stdlib_adapter("errno", NativeProvider::Errno)?,
                None if prefix == "_io" => self.add_stdlib_adapter("_io", NativeProvider::Io)?,
                None if prefix == "importlib" => self.add_importlib()?,
                None if prefix == "__future__" => {
                    self.add_stdlib_adapter("__future__", NativeProvider::Future)?
                }
                None if prefix == "annotationlib" => {
                    self.add_stdlib_adapter("annotationlib", NativeProvider::Annotationlib)?
                }
                None if prefix == "types" => {
                    self.add_stdlib_adapter("types", NativeProvider::Types)?
                }
                None if prefix == "pyrustc_web" => {
                    self.add_stdlib_adapter("pyrustc_web", NativeProvider::CompatWeb)?
                }
                None => {
                    let selected =
                        self.resolve(&prefix)
                            .map_err(|error| BuildError::Resolution {
                                name: prefix.clone(),
                                error,
                            })?;
                    let (selected, source, origin) = self.read(&prefix, selected)?;
                    self.add(&prefix, selected, source, origin, chain.last().copied())?
                }
            };
            chain.push(id);
            let external = &IMPORTLIB_BOOTSTRAP_ALIASES[1];
            let core = &IMPORTLIB_BOOTSTRAP_ALIASES[0];
            if prefix == external.canonical
                && self.graph.modules[id].origin == SourceOrigin::PinnedInventory
                && self.graph.modules[id].source_sha256 == external.source_sha256
                && !self.graph.by_name.contains_key(core.canonical)
                && self.has_pinned_importlib_source("importlib", IMPORTLIB_INIT_SOURCE_SHA256)?
                && self.has_pinned_importlib_source(core.canonical, core.source_sha256)?
            {
                self.ensure_chain(core.canonical)?;
            }
        }
        Ok(chain)
    }

    fn has_pinned_importlib_source(&self, name: &str, hash: &str) -> Result<bool, BuildError> {
        let Ok(selected) = self.resolve(name) else { return Ok(false) };
        if selected.kind == SourceKind::Namespace || selected.root == self.graph.project_root {
            return Ok(false);
        }
        let (_, source, origin) = self.read(name, selected)?;
        Ok(origin == SourceOrigin::PinnedInventory && sha256(source.as_bytes()) == hash)
    }

    fn link_importlib_bootstrap_alias(&mut self, alias: &ImportlibBootstrapAlias) -> Result<(), BuildError> {
        if !matches!(self.resolve(alias.alias), Err(InventoryResolveError::Source(
            ResolveError::Missing { .. } | ResolveError::StubOnly { .. },
        )))
            || !self.has_pinned_importlib_source("importlib", IMPORTLIB_INIT_SOURCE_SHA256)?
            || !self.has_pinned_importlib_source(alias.canonical, alias.source_sha256)?
        {
            return Ok(());
        }
        let core = &IMPORTLIB_BOOTSTRAP_ALIASES[0];
        if alias.canonical != core.canonical {
            if !self.has_pinned_importlib_source(core.canonical, core.source_sha256)? {
                return Ok(());
            }
            self.ensure_chain(core.canonical)?;
        }
        let id = *self.ensure_chain(alias.canonical)?.last().expect("bootstrap module chain");
        self.graph.by_name.insert(alias.alias.into(), id);
        Ok(())
    }

    fn add_native(&mut self, provider: NativeProvider) -> Result<ModuleId, BuildError> {
        self.add_native_source(provider, None, String::new(), None)
    }

    fn add_warnings(&mut self) -> Result<ModuleId, BuildError> {
        let id = self.add_native(NativeProvider::Warnings)?;
        for name in ["warnings", "_py_warnings"] {
            if self.inventory.is_some_and(|inventory| {
                inventory.files.iter().any(|file| {
                    file.package.as_deref() == Some("cpython-stdlib")
                        && file.relative_path == PathBuf::from(format!("{name}.py"))
                })
            }) {
                self.ensure_chain(name)?;
            }
        }
        Ok(id)
    }

    fn add_codecs(&mut self) -> Result<ModuleId, BuildError> {
        let id = self.add_native(NativeProvider::Codecs)?;
        let Some(inventory) = self.inventory else {
            return Ok(id);
        };
        if !inventory.packages.iter().any(|package| {
            package.name == "cpython-stdlib"
                && package.version == "3.14.8"
                && package
                    .provenance
                    .get("origin")
                    .and_then(serde_json::Value::as_str)
                    == Some("selected-interpreter-installed-stdlib")
        }) {
            return Ok(id);
        }
        let selected = match self.resolve("encodings") {
            Ok(selected) if selected.kind == SourceKind::Package => selected,
            Ok(_) | Err(InventoryResolveError::Source(
                ResolveError::Missing { .. } | ResolveError::StubOnly { .. },
            )) => return Ok(id),
            Err(error) => return Err(error.to_string().into()),
        };
        let pinned = |relative: &str| {
            inventory.files.iter().any(|file| {
                file.package.as_deref() == Some("cpython-stdlib")
                    && file.relative_path == Path::new(relative)
                    && inventory
                        .roots
                        .iter()
                        .any(|root| root.id == file.root_id && root.path == selected.root)
            })
        };
        if !pinned("encodings/__init__.py") {
            return Ok(id);
        }
        self.ensure_chain("encodings")?;
        // The original registry imports codec modules by the normalized name
        // at runtime; register the pinned source modules as ordinary providers.
        for name in ["ascii", "latin_1", "utf_8", "utf_8_sig"] {
            if pinned(&format!("encodings/{name}.py")) {
                self.ensure_chain(&format!("encodings.{name}"))?;
            }
        }
        Ok(id)
    }

    fn has_pinned_pydantic_core(&self, parent: Option<ModuleId>) -> bool {
        let Some((parent, inventory)) = parent.zip(self.inventory) else { return false };
        let parent = &self.graph.modules[parent];
        parent.origin == SourceOrigin::PinnedInventory
            && inventory.packages.iter().any(|package| {
                package.name == "pydantic-core" && package.version == "2.50.5"
            })
            && inventory.binary_extensions.iter().any(|extension| {
                extension.module_name.as_deref() == Some("pydantic_core._pydantic_core")
                    && extension.package.as_deref() == Some("pydantic-core")
                    && inventory.roots.iter().any(|root| {
                        Some(&root.id) == extension.root_id.as_ref() && root.path == parent.root
                    })
            })
    }

    fn add_native_source(
        &mut self,
        provider: NativeProvider,
        source: Option<ModuleSource>,
        source_hash: String,
        source_text: Option<String>,
    ) -> Result<ModuleId, BuildError> {
        let name = match provider {
            NativeProvider::Abc => "_abc",
            NativeProvider::Atexit => "atexit",
            NativeProvider::ContextVars => "_contextvars",
            NativeProvider::Thread => "_thread",
            NativeProvider::Operator => "_operator",
            NativeProvider::Time => "time",
            NativeProvider::Sre => "_sre",
            NativeProvider::Codecs => "_codecs",
            NativeProvider::Array => "array",
            NativeProvider::Ast => "_ast",
            NativeProvider::Imp => "_imp",
            NativeProvider::Warnings => "_warnings",
            NativeProvider::Marshal => "marshal",
            NativeProvider::Tokenize => "_tokenize",
            NativeProvider::Struct => "_struct",
            NativeProvider::Binascii => "binascii",
            NativeProvider::Unicodedata => "unicodedata",
            NativeProvider::StringFormat => "_string",
            NativeProvider::Random => "_random",
            NativeProvider::Zlib => "zlib",
            NativeProvider::Md5 => "_md5",
            NativeProvider::Sha1 => "_sha1",
            NativeProvider::Sha2 => "_sha2",
            NativeProvider::Sha3 => "_sha3",
            NativeProvider::Blake2 => "_blake2",
            NativeProvider::Opcode => "_opcode",
            NativeProvider::PosixSubprocess => "_posixsubprocess",
            NativeProvider::Signal => "_signal",
            NativeProvider::Select => "select",
            NativeProvider::Socket => "_socket",
            NativeProvider::PydanticCore => "pydantic_core._pydantic_core",
            NativeProvider::Sqlite => "_sqlite3",
            NativeProvider::Weakref => "_weakref",
            NativeProvider::Collections => "_collections",
            NativeProvider::Itertools => "itertools",
            NativeProvider::Math => "math",
            NativeProvider::TypingCore => "_typing",
            NativeProvider::Platform => pyrustc_web_compat_runtime::native_os_backend(),
            NativeProvider::Errno => "errno",
            NativeProvider::Io => "_io",
            NativeProvider::Builtins => "builtins",
            NativeProvider::Sys => "sys",
            NativeProvider::Importlib => "importlib",
            NativeProvider::Future => "__future__",
            NativeProvider::Annotationlib => "annotationlib",
            NativeProvider::Types => "types",
            NativeProvider::CompatWeb => "pyrustc_web",
        };
        if self.graph.modules.len() >= self.limits.max_modules {
            return Err(BuildError::Limit(format!(
                "compat source graph module limit ({}) exceeded while importing '{name}'",
                self.limits.max_modules
            )));
        }
        let id = self.graph.modules.len();
        let package = provider == NativeProvider::Importlib;
        let parent_name = name.rsplit_once('.').map(|(parent, _)| parent).unwrap_or("");
        let parent = self.graph.by_name.get(parent_name).copied();
        let search_paths = source
            .as_ref()
            .map(|source| {
                vec![
                    source
                        .path
                        .parent()
                        .expect("stdlib initializer parent")
                        .to_path_buf(),
                ]
            })
            .unwrap_or_default();
        let mut path = source
            .as_ref()
            .map(|source| source.path.clone())
            .unwrap_or_else(|| PathBuf::from(format!("<native:{name}>")));
        let root = source
            .as_ref()
            .map(|source| source.root.clone())
            .unwrap_or_else(|| self.graph.project_root.clone());
        let mut source_hash = source_hash;
        let mut source_text = source_text.unwrap_or_default();
        let (body, templates) = if provider == NativeProvider::Types {
            if source.is_none() {
                source_text = stdlib_supplement::TYPES_SOURCE.into();
                source_hash = sha256(source_text.as_bytes());
                path = PathBuf::from(stdlib_supplement::TYPES_FILENAME);
            }
            match stdlib_supplement::types_supplement(&source_text, &path.to_string_lossy())? {
                Some(parsed) => (parsed.body, parsed.templates),
                None => { source_text.clear(); (Vec::new(), Default::default()) }
            }
        } else { source_text.clear(); (Vec::new(), Default::default()) };
        self.graph.by_name.insert(name.into(), id);
        self.graph.modules.push(SourceModule {
            id,
            name: name.into(),
            package: if package { name.into() } else { parent_name.into() },
            parent,
            kind: if package {
                SourceKind::Package
            } else {
                SourceKind::Module
            },
            path,
            root,
            origin: SourceOrigin::Native,
            native_provider: Some(provider),
            source_sha256: source_hash,
            source: source_text,
            body,
            templates,
            search_paths,
            imports: Vec::new(),
        });
        Ok(id)
    }

    fn add_importlib(&mut self) -> Result<ModuleId, BuildError> {
        match self.resolve("importlib") {
            Ok(selected) if selected.kind == SourceKind::Namespace => {
                self.add_native(NativeProvider::Importlib)
            }
            Ok(selected) => {
                // Only the explicit, pinned CPython 3.14.8 stdlib package is an
                // eligible source-backed native adapter. Ordinary project and
                // external package providers retain their original Python AST.
                let stdlib = selected.kind == SourceKind::Package
                    && self.inventory.is_some_and(|inventory| {
                        inventory.packages.iter().any(|package| {
                            package.name == "cpython-stdlib"
                                && package.version == "3.14.8"
                                && package
                                    .provenance
                                    .get("origin")
                                    .and_then(serde_json::Value::as_str)
                                    == Some("selected-interpreter-installed-stdlib")
                        }) && inventory.files.iter().any(|file| {
                            file.package.as_deref() == Some("cpython-stdlib")
                                && file.relative_path == Path::new("importlib/__init__.py")
                                && inventory.roots.iter().any(|root| {
                                    root.id == file.root_id && root.path == selected.root
                                })
                        })
                    });
                let (selected, source, origin) = self.read("importlib", selected)?;
                if stdlib {
                    self.add_native_source(
                        NativeProvider::Importlib,
                        Some(selected),
                        sha256(source.as_bytes()),
                        Some(source),
                    )
                } else {
                    self.add("importlib", selected, source, origin, None)
                }
            }
            Err(InventoryResolveError::Source(
                ResolveError::Missing { .. } | ResolveError::StubOnly { .. },
            )) => self.add_native(NativeProvider::Importlib),
            Err(error) => Err(error.to_string().into()),
        }
    }

    fn add_extension_adapter(
        &mut self,
        name: &str,
        provider: NativeProvider,
    ) -> Result<ModuleId, BuildError> {
        // A project source module ahead of the standard-library extension
        // on the path keeps its usual import priority.
        match self.resolver.resolve(name) {
            Ok(selected) if selected.kind != SourceKind::Namespace => {
                let (selected, source, origin) = self.read(name, selected)?;
                self.add(name, selected, source, origin, None)
            }
            Ok(_) | Err(ResolveError::Missing { .. } | ResolveError::StubOnly { .. }) => {
                self.add_native(provider)
            }
            Err(error) => Err(BuildError::Resolution {
                name: name.into(),
                error: error.into(),
            }),
        }
    }

    fn add_stdlib_adapter(
        &mut self,
        name: &str,
        provider: NativeProvider,
    ) -> Result<ModuleId, BuildError> {
        match self.resolve(name) {
            Ok(selected) if selected.kind == SourceKind::Namespace => self.add_native(provider),
            Ok(selected) => {
                let relative = PathBuf::from(format!("{name}.py"));
                let pinned = self.inventory.is_some_and(|inventory| {
                    inventory.packages.iter().any(|package| {
                        package.name == "cpython-stdlib"
                            && package.version == "3.14.8"
                            && package
                                .provenance
                                .get("origin")
                                .and_then(serde_json::Value::as_str)
                                == Some("selected-interpreter-installed-stdlib")
                    }) && inventory.files.iter().any(|file| {
                        file.package.as_deref() == Some("cpython-stdlib")
                            && file.relative_path == relative
                            && inventory
                                .roots
                                .iter()
                                .any(|root| root.id == file.root_id && root.path == selected.root)
                    })
                });
                let (selected, source, origin) = self.read(name, selected)?;
                if pinned {
                    self.add_native_source(provider, Some(selected), sha256(source.as_bytes()), Some(source))
                } else {
                    self.add(name, selected, source, origin, None)
                }
            }
            Err(InventoryResolveError::Source(
                ResolveError::Missing { .. } | ResolveError::StubOnly { .. },
            )) => self.add_native(provider),
            Err(error) => Err(error.to_string().into()),
        }
    }

    fn import(&mut self, id: ModuleId, node: &ast::StmtImport) -> Result<ImportKind, BuildError> {
        let mut aliases = Vec::new();
        for alias in &node.names {
            let name = alias.name.to_string();
            let (chain, unavailable) = match self.ensure_chain(&name) {
                Ok(chain) => (Some(chain), None),
                Err(error) if error.deferable() => (
                    None,
                    Some(self.defer(id, node.start().into(), Some(&name), error)),
                ),
                Err(error) => return Err(error),
            };
            let target = chain.as_ref().and_then(|chain| chain.last().copied());
            let asname = alias.asname.as_ref().map(ToString::to_string);
            let binding = asname
                .clone()
                .unwrap_or_else(|| name.split('.').next().unwrap().into());
            let bound_module = if asname.is_some() {
                target
            } else {
                chain.as_ref().and_then(|chain| chain.first().copied())
            };
            aliases.push(ImportAlias {
                name,
                asname,
                binding,
                target,
                bound_module,
                unavailable,
            });
        }
        Ok(ImportKind::Import(aliases))
    }

    fn import_from(
        &mut self,
        id: ModuleId,
        node: &ast::StmtImportFrom,
    ) -> Result<ImportKind, BuildError> {
        let level = node.level.map(|value| value.to_usize()).unwrap_or(0);
        let original_module = node.module.as_ref().map(ToString::to_string);
        let suffix = original_module.as_deref().unwrap_or("");
        let resolved = (|| -> Result<String, BuildError> {
            Ok(if level == 0 {
                suffix.to_owned()
            } else {
                let package = &self.graph.modules[id].package;
                if package.is_empty() {
                    return Err("attempted relative import with no known parent package".into());
                }
                let mut parts = package.split('.').collect::<Vec<_>>();
                if level > parts.len() {
                    return Err("attempted relative import beyond top-level package".into());
                }
                parts.truncate(parts.len() - (level - 1));
                let mut base = parts.join(".");
                if !suffix.is_empty() {
                    base.push('.');
                    base.push_str(suffix);
                }
                base
            })
        })()
        .and_then(|name| {
            self.ensure_chain(&name)
                .map(|chain| (name, *chain.last().expect("from-import chain")))
        });
        let (name, base, unavailable) = match resolved {
            Ok((name, base)) => (name, Some(base), None),
            Err(error) if error.deferable() => (
                suffix.into(),
                None,
                Some(self.defer(
                    id,
                    node.start().into(),
                    if level == 0 { Some(suffix) } else { None },
                    error,
                )),
            ),
            Err(error) => return Err(error),
        };
        let mut names = Vec::new();
        for alias in &node.names {
            let imported = alias.name.to_string();
            let asname = alias.asname.as_ref().map(ToString::to_string);
            let binding = asname.clone().unwrap_or_else(|| imported.clone());
            let candidate = format!("{name}.{imported}");
            let child = if imported == "*"
                || base.is_none_or(|base| self.graph.modules[base].kind == SourceKind::Module)
            {
                ChildCandidate::Missing
            } else {
                match self.resolve(&candidate) {
                    Ok(_) => match self.ensure_chain(&candidate) {
                        Ok(chain) => {
                            ChildCandidate::Module(*chain.last().expect("child import chain"))
                        }
                        Err(error) => {
                            let module = &self.graph.modules[id];
                            ChildCandidate::Unavailable(
                                error
                                    .diagnostic(&module.path, &module.source, node.start().into())
                                    .to_string(),
                            )
                        }
                    },
                    Err(InventoryResolveError::Source(ResolveError::Missing { .. })) => {
                        ChildCandidate::Missing
                    }
                    Err(error) => ChildCandidate::Unavailable(error.to_string()),
                }
            };
            names.push(FromAlias {
                name: imported,
                asname,
                binding,
                child,
            });
        }
        Ok(ImportKind::From {
            base,
            unavailable,
            original_module,
            level,
            names,
        })
    }
}

fn at(path: &Path, source: &str, offset: u32, message: String) -> Diagnostic {
    let prefix = source
        .get(..(offset as usize).min(source.len()))
        .unwrap_or("");
    Diagnostic {
        filename: path.to_string_lossy().into_owned(),
        offset,
        line: prefix.bytes().filter(|byte| *byte == b'\n').count() + 1,
        column: prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1,
        message: format!("compat-native imports: {message}"),
    }
}

enum RawImport {
    Import(ast::StmtImport),
    From(ast::StmtImportFrom),
    GenericClass(rustpython_parser::text_size::TextRange),
}
impl Ranged for RawImport {
    fn range(&self) -> rustpython_parser::text_size::TextRange {
        match self {
            Self::Import(node) => node.range,
            Self::From(node) => node.range,
            Self::GenericClass(range) => *range,
        }
    }
}

fn collect_imports(body: &[ast::Stmt]) -> Vec<(RawImport, ImportScope)> {
    let mut pending = body
        .iter()
        .rev()
        .map(|stmt| {
            (
                stmt,
                ImportScope {
                    scopes: Vec::new(),
                    conditional: false,
                },
            )
        })
        .collect::<Vec<_>>();
    let mut imports = Vec::new();
    while let Some((stmt, scope)) = pending.pop() {
        let mut suites: Vec<(&[ast::Stmt], ImportScope)> = Vec::new();
        match stmt {
            ast::Stmt::Import(node) => imports.push((RawImport::Import(node.clone()), scope)),
            ast::Stmt::ImportFrom(node) => imports.push((RawImport::From(node.clone()), scope)),
            ast::Stmt::FunctionDef(node) => {
                let mut nested = scope;
                nested.scopes.push((
                    ScopeKind::Function,
                    node.name.to_string(),
                    node.start().into(),
                ));
                suites.push((&node.body, nested));
            }
            ast::Stmt::AsyncFunctionDef(node) => {
                let mut nested = scope;
                nested.scopes.push((
                    ScopeKind::Function,
                    node.name.to_string(),
                    node.start().into(),
                ));
                suites.push((&node.body, nested));
            }
            ast::Stmt::ClassDef(node) => {
                if !node.type_params.is_empty() {
                    imports.push((RawImport::GenericClass(node.range), scope.clone()));
                }
                let mut nested = scope;
                nested
                    .scopes
                    .push((ScopeKind::Class, node.name.to_string(), node.start().into()));
                suites.push((&node.body, nested));
            }
            ast::Stmt::If(node) => {
                let mut nested = scope;
                nested.conditional = true;
                suites.push((&node.body, nested.clone()));
                suites.push((&node.orelse, nested));
            }
            ast::Stmt::For(node) => {
                let mut nested = scope;
                nested.conditional = true;
                suites.push((&node.body, nested.clone()));
                suites.push((&node.orelse, nested));
            }
            ast::Stmt::AsyncFor(node) => {
                let mut nested = scope;
                nested.conditional = true;
                suites.push((&node.body, nested.clone()));
                suites.push((&node.orelse, nested));
            }
            ast::Stmt::While(node) => {
                let mut nested = scope;
                nested.conditional = true;
                suites.push((&node.body, nested.clone()));
                suites.push((&node.orelse, nested));
            }
            ast::Stmt::With(node) => {
                let mut nested = scope;
                nested.conditional = true;
                suites.push((&node.body, nested));
            }
            ast::Stmt::AsyncWith(node) => {
                let mut nested = scope;
                nested.conditional = true;
                suites.push((&node.body, nested));
            }
            ast::Stmt::Try(node) => {
                let mut nested = scope;
                nested.conditional = true;
                suites.push((&node.body, nested.clone()));
                for ast::ExceptHandler::ExceptHandler(handler) in &node.handlers {
                    suites.push((&handler.body, nested.clone()));
                }
                suites.push((&node.orelse, nested.clone()));
                suites.push((&node.finalbody, nested));
            }
            ast::Stmt::TryStar(node) => {
                let mut nested = scope;
                nested.conditional = true;
                suites.push((&node.body, nested.clone()));
                for ast::ExceptHandler::ExceptHandler(handler) in &node.handlers {
                    suites.push((&handler.body, nested.clone()));
                }
                suites.push((&node.orelse, nested.clone()));
                suites.push((&node.finalbody, nested));
            }
            ast::Stmt::Match(node) => {
                let mut nested = scope;
                nested.conditional = true;
                for case in &node.cases {
                    suites.push((&case.body, nested.clone()));
                }
            }
            _ => {}
        }
        for (suite, nested) in suites.into_iter().rev() {
            for child in suite.iter().rev() {
                pending.push((child, nested.clone()));
            }
        }
    }
    imports
}
